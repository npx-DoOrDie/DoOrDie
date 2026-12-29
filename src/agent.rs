//! Agents: their loop, their conversations on disk, and the messages between them.

use crate::config::{Agent, Config, EVALUATOR, allowed, wants_server};
use crate::llm::{Failure, Llm, Reply};
use crate::mcp::{self, Server};
use crate::tools::{self, Job};
use crate::util::{Res, clip, ctx, fill, iso_time, lock, now, one_line, text, unbase64};
use crate::{events, oauth, run, sys, ui};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(100);
pub const FROM_USER: &str = "Message from the user: ";

type Slot = Arc<Mutex<Option<(Instant, Res<Arc<Server>>)>>>;

pub struct App {
    pub config: Config,
    pub llm: Llm,
    pub model: String,
    /// Directory of this run.
    pub run: PathBuf,
    /// Progress that survives a restart, see `run.rs`.
    pub state: Mutex<Value>,
    /// Taken once at the start, so that no agent can change its own judge.
    pub evaluator: Agent,
    pub agents: Mutex<BTreeMap<String, Arc<Handle>>>,
    pub jobs: Mutex<Vec<Arc<Job>>>,
    pub started: Instant,
    /// Seconds this run took before it was resumed.
    pub earlier: u64,
    pub counter: AtomicUsize,
    pub over_budget: Mutex<Option<String>>,
    pub closing: AtomicBool,
    /// Whether the model has answered since the program started, so that key and model are right.
    pub answered: AtomicBool,
    pub servers: Mutex<HashMap<String, (Value, Slot)>>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Status {
    Working,
    Finished,
    Stopped,
    Failed,
}

#[derive(Debug)]
pub struct Inbox {
    pub messages: Vec<String>,
    pub status: Status,
    pub report: String,
    /// Nobody waits for the report, so it is sent to the parent as a message.
    background: bool,
}

pub struct Handle {
    pub id: String,
    pub agent: String,
    pub parent: Option<String>,
    pub depth: u64,
    pub inbox: Mutex<Inbox>,
    changed: Condvar,
    stop: AtomicBool,
}

impl Handle {
    pub fn new(id: &str, agent: &str, parent: Option<String>, depth: u64) -> Arc<Self> {
        Arc::new(Self {
            id: id.to_string(),
            agent: agent.to_string(),
            parent,
            depth,
            inbox: Mutex::new(Inbox {
                messages: Vec::new(),
                status: Status::Stopped,
                report: String::new(),
                background: false,
            }),
            changed: Condvar::new(),
            stop: AtomicBool::new(false),
        })
    }

    pub fn stopping(&self, app: &App) -> bool {
        self.stop.load(Ordering::Relaxed) || app.halted()
    }

    pub fn working(&self) -> bool {
        lock(&self.inbox).status == Status::Working
    }

    pub fn tell(&self, message: String) {
        lock(&self.inbox).messages.push(message);
        self.changed.notify_all();
    }

    /// Ends the work unless a message has arrived meanwhile.
    fn finish(&self, report: &str) -> bool {
        let mut inbox = lock(&self.inbox);
        if !inbox.messages.is_empty() {
            return false;
        }
        inbox.status = Status::Finished;
        inbox.report = report.to_string();
        true
    }

    /// Sleeps until something changes, at most one tick.
    fn pause(&self) {
        let inbox = lock(&self.inbox);
        drop(self.changed.wait_timeout(inbox, TICK).unwrap_or_else(PoisonError::into_inner));
    }
}

impl App {
    pub fn halted(&self) -> bool {
        self.closing.load(Ordering::Relaxed)
            || sys::interrupted()
            || lock(&self.over_budget).is_some()
    }

    pub fn next_number(&self) -> usize {
        self.counter.fetch_add(1, Ordering::Relaxed) + 1
    }

    pub fn vision_model(&self) -> String {
        let set = text(self.config.get("vision_model"));
        let env = || std::env::var("OPENAI_MODEL_MODALITIES_TEXT_IMAGE_AUDIO_VIDEO").ok();
        Some(set)
            .filter(|model| !model.is_empty())
            .or_else(env)
            .filter(|model| !model.is_empty())
            .unwrap_or_else(|| self.model.clone())
    }

    /// Delivers a message to an agent, or to its closest ancestor that is still working.
    pub fn notify(&self, id: &str, message: String) {
        let agents = lock(&self.agents).clone();
        let mut target = agents.get(id);
        while let Some(handle) = target {
            let parent = handle.parent.as_ref().and_then(|parent| agents.get(parent));
            if handle.working() || parent.is_none() {
                return handle.tell(message);
            }
            target = parent;
        }
    }

    pub fn children(&self, id: &str) -> Vec<Arc<Handle>> {
        let agents = lock(&self.agents);
        let children = agents.values().filter(|h| h.parent.as_deref() == Some(id));
        children.cloned().collect()
    }

    pub fn transcript(&self, id: &str) -> PathBuf {
        self.run.join("agents").join(format!("{id}.jsonl"))
    }

    pub fn create(&self, agent: &str, parent: Option<&Handle>) -> Arc<Handle> {
        let mut agents = lock(&self.agents);
        let number = agents.values().filter(|h| h.agent == agent).count() + 1;
        // The name becomes a file name.
        let safe = agent.replace(|c: char| !c.is_alphanumeric() && c != '-' && c != '_', "-");
        let handle = Handle::new(
            &format!("{safe}-{number}"),
            agent,
            parent.map(|parent| parent.id.clone()),
            parent.map_or(0, |parent| parent.depth + 1),
        );
        agents.insert(handle.id.clone(), handle.clone());
        drop(agents);
        self.save();
        handle
    }

    /// Starts an agent, or continues one that has ended, with a message.
    pub fn launch(self: &Arc<Self>, handle: &Arc<Handle>, message: String, background: bool) {
        let mut inbox = lock(&handle.inbox);
        inbox.messages.push(message);
        inbox.background = background;
        if inbox.status == Status::Working {
            return;
        }
        inbox.status = Status::Working;
        inbox.report.clear();
        handle.stop.store(false, Ordering::Relaxed);
        drop(inbox);
        let (app, me) = (self.clone(), handle.clone());
        std::thread::spawn(move || {
            let result = work(&app, &me);
            let mut inbox = lock(&me.inbox);
            let (status, report) = match result {
                // `finish` has published this already.
                Ok(report) => (Status::Finished, report),
                Err(error) => {
                    let stopped = me.stopping(&app);
                    inbox.status = if stopped { Status::Stopped } else { Status::Failed };
                    inbox.report = error.clone();
                    (inbox.status, error)
                }
            };
            let tell = inbox.background && status != Status::Stopped;
            drop(inbox);
            me.changed.notify_all();
            if status == Status::Failed {
                ui::warn(&format!("{} failed: {report}", me.id));
            }
            if let (true, Some(parent)) = (tell, &me.parent) {
                app.notify(parent, describe_end(&me.id, status, &report));
            }
        });
    }

    /// Stops an agent with everything below it.
    pub fn stop(&self, handle: &Handle) {
        handle.stop.store(true, Ordering::Relaxed);
        for child in self.children(&handle.id) {
            self.stop(&child);
        }
        while handle.working() {
            handle.pause();
        }
        for job in lock(&self.jobs).iter() {
            if job.owner == handle.id && !job.detached {
                job.kill();
            }
        }
    }

    /// Waits for an agent. `None` means that a message for `waiting` came first.
    pub fn wait(&self, handle: &Handle, waiting: Option<&Handle>) -> Option<(Status, String)> {
        loop {
            let mut inbox = lock(&handle.inbox);
            if inbox.status != Status::Working {
                return Some((inbox.status, inbox.report.clone()));
            }
            if waiting.is_some_and(|me| me.stop.load(Ordering::Relaxed)) {
                return Some((Status::Stopped, String::new()));
            }
            if waiting.is_some_and(|me| !lock(&me.inbox).messages.is_empty()) {
                inbox.background = true;
                return None;
            }
            drop(inbox);
            handle.pause();
        }
    }

    pub fn save(&self) {
        let agents: BTreeMap<_, _> = lock(&self.agents)
            .values()
            .map(|h| {
                let info = json!({"agent": h.agent, "parent": h.parent, "depth": h.depth});
                (h.id.clone(), info)
            })
            .collect();
        let mut state = lock(&self.state);
        state["agents"] = json!(agents);
        state["counter"] = json!(self.counter.load(Ordering::Relaxed));
        run::write_state(&self.run, &state);
    }

    /// Input tokens, output tokens, USD and seconds, earlier sessions of this run included.
    pub fn usage(&self) -> (u64, u64, f64, u64) {
        let state = lock(&self.state);
        let usage = &state["usage"];
        (
            usage["input"].as_u64().unwrap_or(0),
            usage["output"].as_u64().unwrap_or(0),
            usage["cost"].as_f64().unwrap_or(0.0),
            self.earlier + self.started.elapsed().as_secs(),
        )
    }

    pub fn usage_text(&self) -> String {
        let (input, output, cost, seconds) = self.usage();
        let cost = if cost > 0.0 { format!(", ${cost:.4}") } else { String::new() };
        format!(
            "{} min {} s, {input} input and {output} output tokens{cost}",
            seconds / 60,
            seconds % 60
        )
    }

    pub fn check_budget(&self) {
        let (input, output, cost, seconds) = self.usage();
        let over = |limit: u64, used: u64| limit > 0 && used >= limit;
        let reason = if over(self.config.limit("tokens"), input + output) {
            "token"
        } else if over(self.config.seconds_limit(), seconds) {
            "time"
        } else if self.config.cost_limit() > 0.0 && cost >= self.config.cost_limit() {
            "cost"
        } else {
            return;
        };
        lock(&self.over_budget).get_or_insert(format!("The {reason} limit is reached"));
    }

    /// One model request with retries. Returns at once when the agent is stopped.
    pub fn chat(self: &Arc<Self>, me: &Handle, body: Value) -> Result<Reply, Failure> {
        let body = Arc::new(body);
        let mut attempt = 0;
        loop {
            self.check_budget();
            let (app, request) = (self.clone(), body.clone());
            let result = unless_stopped(self, me, move || app.llm.chat(&request))
                .ok_or(Failure::Fatal("stopped".into()))?;
            let (error, wait) = match result {
                Ok(reply) => {
                    self.answered.store(true, Ordering::Relaxed);
                    let mut state = lock(&self.state);
                    let usage = &mut state["usage"];
                    usage["input"] = json!(usage["input"].as_u64().unwrap_or(0) + reply.input);
                    usage["output"] = json!(usage["output"].as_u64().unwrap_or(0) + reply.output);
                    usage["cost"] = json!(usage["cost"].as_f64().unwrap_or(0.0) + reply.cost);
                    return Ok(reply);
                }
                Err(Failure::Retry(error, wait)) => (error, wait),
                Err(Failure::Offline(error)) => (error, None),
                Err(other) => return Err(other),
            };
            attempt += 1;
            if attempt > self.config.limit("retries") {
                return Err(Failure::Retry(error, None));
            }
            let wait = wait.unwrap_or(Duration::from_secs(1 << attempt.min(6)));
            let wait = wait.min(Duration::from_secs(300));
            ui::warn(&format!("{}: {error}; next try in {} s", me.id, wait.as_secs()));
            let until = Instant::now() + wait;
            while Instant::now() < until && !me.stopping(self) {
                std::thread::sleep(TICK);
            }
        }
    }

    /// Connects to a server, or returns the existing connection.
    pub fn server(&self, name: &str, config: &Value) -> Res<Arc<Server>> {
        let slot = {
            let mut servers = lock(&self.servers);
            let entry = servers.entry(name.to_string());
            let entry = entry.or_insert_with(|| (config.clone(), Slot::default()));
            if entry.0 != *config {
                *entry = (config.clone(), Slot::default());
            }
            entry.1.clone()
        };
        let mut slot = lock(&slot);
        match &*slot {
            Some((_, Ok(server))) => return Ok(server.clone()),
            // Try a broken server again, but not for every agent that starts.
            Some((at, Err(error))) if at.elapsed().as_secs() < 300 => return Err(error.clone()),
            _ => {}
        }
        let file = name.replace(|c: char| !c.is_alphanumeric(), "-");
        let log = self.run.join("out").join(format!("mcp-{file}.log"));
        let http = self.llm.http.clone();
        let server = Server::connect(name, config.clone(), http, &self.config.root, log);
        let server = server.map(Arc::new);
        if let Err(error) = &server {
            ui::warn(&format!("MCP server {name}: {error}"));
        }
        *slot = Some((Instant::now(), server.clone()));
        server
    }

    /// Connects in parallel to the servers an agent may use.
    pub fn servers_for(&self, agent: &Agent) -> Vec<(String, Res<Arc<Server>>)> {
        let servers = match self.config.mcp() {
            Ok(servers) => servers,
            Err(error) => {
                ui::warn(&error);
                return vec![("mcp.json".into(), Err(error))];
            }
        };
        std::thread::scope(|scope| {
            let threads: Vec<_> = servers
                .into_iter()
                .filter(|(name, _)| wants_server(agent, name))
                .map(|(name, config)| {
                    scope.spawn(move || {
                        let server = config.and_then(|config| self.server(&name, &config));
                        (name, server)
                    })
                })
                .collect();
            threads.into_iter().filter_map(|t| t.join().ok()).collect()
        })
    }

    /// The servers used so far: their tools, or why they can't be used.
    pub fn known_servers(&self) -> Value {
        let servers = lock(&self.servers).clone();
        let mut known: Vec<_> = servers.into_iter().collect();
        known.sort_by(|a, b| a.0.cmp(&b.0));
        let known = known.into_iter().map(|(name, (_, slot))| match slot.try_lock().as_deref() {
            Ok(Some((_, Ok(server)))) => {
                let tools: Vec<_> = server.tools.iter().map(|tool| &tool.name).collect();
                json!({"name": name, "tools": tools})
            }
            Ok(Some((_, Err(error)))) => {
                json!({"name": name, "error": error, "sign_in": oauth::wanted(&name)})
            }
            _ => json!({"name": name, "connecting": true}),
        });
        known.collect()
    }

    /// Asks once more for a sign-in that nobody has completed.
    pub fn sign_in(&self, name: &str) -> Res<()> {
        let servers = lock(&self.servers).clone();
        let (config, slot) = servers.get(name).ok_or(format!("unknown MCP server \"{name}\""))?;
        oauth::forgive(name);
        *slot.try_lock().map_err(|_| "this server is connecting already")? = None;
        self.server(name, config).map(drop)
    }

    pub fn shut_down(&self) {
        self.closing.store(true, Ordering::Relaxed);
        std::thread::sleep(TICK * 2);
        for job in lock(&self.jobs).iter().filter(|job| !job.detached) {
            job.kill();
        }
        for (_, slot) in lock(&self.servers).values() {
            // A slot that is still locked is connecting; its process ends with its input.
            if let Ok(slot) = slot.try_lock()
                && let Some((_, Ok(server))) = &*slot
            {
                server.close();
            }
        }
        let seconds = self.usage().3;
        lock(&self.state)["usage"]["seconds"] = json!(seconds);
        self.save();
    }
}

fn describe_end(id: &str, status: Status, report: &str) -> String {
    match status {
        Status::Finished => format!("Report of {id}:\n{report}"),
        Status::Failed => format!("{id} failed: {report}"),
        _ => format!("{id} was stopped"),
    }
}

/// Runs a blocking call in a thread that is left behind when the agent is stopped.
fn unless_stopped<T: Send + 'static>(
    app: &App,
    me: &Handle,
    call: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (sender, receiver) = channel();
    std::thread::spawn(move || sender.send(call()));
    loop {
        if me.stopping(app) {
            return None;
        }
        match receiver.recv_timeout(TICK) {
            Ok(value) => return Some(value),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return None,
        }
    }
}

/// A conversation, mirrored line by line in a file.
struct Session {
    messages: Vec<Value>,
    path: PathBuf,
    file: File,
    /// Size of the next request, as far as known.
    tokens: u64,
    /// The size right after the last summary; summarizing again at once would gain nothing.
    base: u64,
    /// What the model accepts. Shrinks when the API refuses a request as too long.
    window: u64,
    /// Tokens of the tool definitions, which are a part of every request.
    overhead: u64,
}

fn estimate(messages: &[Value]) -> u64 {
    messages.iter().map(|message| message.to_string().len() as u64).sum::<u64>() / 4
}

impl Session {
    fn open(path: &Path, system: &str, window: u64, overhead: u64) -> Res<Self> {
        let old = std::fs::read_to_string(path).unwrap_or_default();
        let old: Vec<Value> = old.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
        let mut messages = vec![json!({"role": "system", "content": system})];
        messages.extend(repair(old));
        let tokens = estimate(&messages) + overhead;
        let mut session = Self {
            messages,
            path: path.to_path_buf(),
            file: File::options()
                .create(true)
                .append(true)
                .open(path)
                .map_err(ctx(path.display()))?,
            tokens,
            base: 0,
            // 0 means unknown: summarize only when the API refuses a request.
            window: if window == 0 { 1 << 40 } else { window },
            overhead,
        };
        session.rewrite()?;
        Ok(session)
    }

    fn rewrite(&mut self) -> Res<()> {
        let lines: String = self.messages.iter().map(|m| format!("{m}\n")).collect();
        let fresh = self.path.with_extension("tmp");
        std::fs::write(&fresh, lines).map_err(ctx(fresh.display()))?;
        std::fs::rename(&fresh, &self.path).map_err(ctx(self.path.display()))?;
        let file = File::options().append(true).open(&self.path);
        self.file = file.map_err(ctx(self.path.display()))?;
        Ok(())
    }

    fn push(&mut self, message: Value) -> Res<()> {
        writeln!(self.file, "{message}").map_err(ctx(self.path.display()))?;
        self.messages.push(message);
        Ok(())
    }

    fn say(&mut self, content: String) -> Res<()> {
        self.tokens += content.len() as u64 / 4;
        self.push(json!({"role": "user", "content": content}))
    }

    fn is_full(&self) -> bool {
        self.messages.len() >= 4
            && self.tokens > (self.window * 85 / 100).max(self.base + self.window / 10)
    }

    /// The API has refused the conversation, so the window is smaller than assumed.
    fn shrink(&mut self) {
        self.window = (self.window.min(self.tokens) * 3 / 4).max(4000);
    }
}

/// Drops the old system prompt and answers tool calls that a crash or a stop left open.
fn repair(messages: Vec<Value>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let mut open: Vec<Value> = Vec::new();
    let close = |open: &mut Vec<Value>, out: &mut Vec<Value>| {
        for id in open.drain(..) {
            out.push(json!({"role": "tool", "tool_call_id": id, "content": "Error: interrupted"}));
        }
    };
    for message in messages {
        match message["role"].as_str() {
            Some("tool") => open.retain(|id| *id != message["tool_call_id"]),
            Some("system") | None => continue,
            _ => {
                close(&mut open, &mut out);
                let calls = message["tool_calls"].as_array().into_iter().flatten();
                open = calls.map(|call| call["id"].clone()).collect();
            }
        }
        out.push(message);
    }
    close(&mut open, &mut out);
    out
}

/// The tools of one agent as the API wants them.
pub struct Toolset {
    pub defs: Vec<Value>,
    mcp: HashMap<String, (Arc<Server>, String)>,
}

impl Toolset {
    pub fn build(app: &App, agent: &Agent, depth: u64) -> Self {
        let config = &app.config;
        let evaluator = agent.name == EVALUATOR;
        let skills = config.skills_for(agent);
        let agents: Vec<_> = config
            .agents()
            .into_iter()
            .filter_map(|(_, other)| other.ok())
            .filter(|other| other.name != EVALUATOR && other.name != agent.name)
            .filter(|other| allowed(agent.agents.as_ref(), &[&other.name]))
            .collect();
        let may_delegate =
            !agent.agents.as_ref().is_some_and(Vec::is_empty) && depth < config.limit("depth");
        let listing = |items: Vec<(&str, &str)>| {
            let lines = items.iter().map(|(n, d)| format!("- {n}: {}", one_line(d, 1024)));
            lines.collect::<Vec<_>>().join("\n")
        };
        let skill_list = listing(skills.iter().map(|s| (&*s.name, &*s.description)).collect());
        let agent_list = listing(agents.iter().map(|a| (&*a.name, &*a.description)).collect());
        let values = [
            ("shell", &*tools::shell_command(config.get("shell"))[0]),
            ("system", std::env::consts::OS),
            ("skills", &skill_list),
            ("agents", if agent_list.is_empty() { "(none yet)" } else { &agent_list }),
            ("shell_seconds", &config.limit("shell_seconds").to_string()),
            ("shell_seconds_max", &config.limit("shell_seconds_max").to_string()),
        ];
        let mut set = Self { defs: Vec::new(), mcp: HashMap::new() };
        for (name, tool) in config.get("tools").as_object().into_iter().flatten() {
            let fits = match &**name {
                "decide" => evaluator,
                "skill" => !skills.is_empty(),
                "agent_start" | "agent_stop" => may_delegate,
                "agent_send" | "agent_wait" | "agent_list" => may_delegate || depth > 0,
                _ => true,
            };
            // Without `decide` an evaluator could never end.
            let wanted = allowed(agent.tools.as_ref(), &[name]) && !config.off("tool", name);
            if fits && (wanted || (evaluator && name == "decide")) {
                let mut parameters = tool["parameters"].clone();
                fill_all(&mut parameters, &values);
                let description = fill(&text(&tool["description"]), &values);
                set.define(name, &description, parameters);
            }
        }
        for (name, server) in app.servers_for(agent) {
            let Ok(server) = server else { continue };
            for tool in &server.tools {
                if config.mcp_allowed(agent, &name, &tool.name, &server.config) {
                    let id = set.unique_name(&name, &tool.name);
                    set.define(&id, &tool.description, tool.schema.clone());
                    set.mcp.insert(id, (server.clone(), tool.name.clone()));
                }
            }
        }
        set
    }

    fn define(&mut self, name: &str, description: &str, parameters: Value) {
        self.defs.push(json!({"type": "function", "function": {
            "name": name, "description": description, "parameters": parameters}}));
    }

    /// APIs accept 64 letters, digits, `_` and `-`.
    fn unique_name(&self, server: &str, tool: &str) -> String {
        let name = format!("mcp__{server}__{tool}");
        let mut name = name.replace(|c: char| !c.is_ascii_alphanumeric() && c != '-', "_");
        name.truncate(64);
        let base = name.clone();
        let mut number = 2;
        while self.mcp.contains_key(&name) {
            name = format!("{}_{number}", &base[..base.len().min(60)]);
            number += 1;
        }
        name
    }
}

fn fill_all(value: &mut Value, values: &[(&str, &str)]) {
    match value {
        Value::String(s) => *s = fill(s, values),
        Value::Array(items) => items.iter_mut().for_each(|item| fill_all(item, values)),
        Value::Object(map) => map.values_mut().for_each(|item| fill_all(item, values)),
        _ => {}
    }
}

/// The facts about the machine that open every conversation.
pub fn environment(app: &App) -> String {
    let names = crate::config::env_names(&app.config.root.join(".env")).join(", ");
    let system = format!("{} {}", std::env::consts::OS, std::env::consts::ARCH);
    fill(
        &app.config.prompt("environment"),
        &[
            ("date", &iso_time(now())),
            ("system", &system),
            ("cwd", &app.config.root.display().to_string()),
            ("notes", &app.run.join("notes.md").display().to_string()),
            ("env", if names.is_empty() { "(none)" } else { &names }),
        ],
    )
}

/// The request body without messages.
pub fn request(app: &App, agent: &Agent, tools: &Toolset) -> Value {
    let model = if agent.model.is_empty() { &app.model } else { &agent.model };
    let mut body = json!({"model": model});
    if !tools.defs.is_empty() {
        body["tools"] = json!(tools.defs);
    }
    for extra in [app.config.get("request"), &agent.request] {
        if extra.is_object() {
            crate::util::merge(&mut body, extra);
        }
    }
    body
}

/// The agent loop: ask the model, run its tools, until it answers without a tool call.
fn work(app: &Arc<App>, me: &Arc<Handle>) -> Res<String> {
    let agent =
        if me.agent == EVALUATOR { app.evaluator.clone() } else { app.config.agent(&me.agent)? };
    let tools = Toolset::build(app, &agent, me.depth);
    let base = request(app, &agent, &tools);
    let window = app.config.limit("context_tokens");
    let overhead = estimate(&tools.defs);
    let mut session = Session::open(&app.transcript(&me.id), &agent.prompt, window, overhead)?;
    let max_steps = agent.max_steps.unwrap_or(app.config.limit("steps")).max(1);
    let (mut step, mut stumbles) = (0, 0);
    loop {
        if me.stopping(app) {
            return Err("stopped".into());
        }
        if session.is_full() {
            compact(app, me, &mut session, &base)?;
        }
        step += 1;
        let last = step > max_steps;
        let mut news = std::mem::take(&mut lock(&me.inbox).messages);
        if session.messages.len() == 1 {
            news.insert(0, environment(app));
        }
        if last {
            news.push(app.config.prompt("last_step"));
        }
        news.retain(|message| !message.is_empty());
        if !news.is_empty() {
            let news = news.join("\n\n");
            events::record("input", &me.id, json!({"text": news}));
            session.say(news)?;
        }

        let mut body = base.clone();
        body["messages"] = json!(session.messages);
        if last && body.get("tools").is_some() {
            body["tool_choice"] = json!("none");
        }
        let reply = match app.chat(me, body) {
            Ok(reply) => reply,
            Err(Failure::TooLong(error)) if stumbles < 3 => {
                stumbles += 1;
                ui::warn(&format!("{}: {error}", me.id));
                session.shrink();
                compact(app, me, &mut session, &base)?;
                continue;
            }
            Err(failure) => return Err(failure.to_string()),
        };
        if reply.input > 0 {
            session.tokens = reply.input + reply.output;
        }
        let mut message = reply.message;
        let calls = take_calls(&mut message);
        let content = text(&message["content"]);
        ui::speech(&me.id, &content);

        if calls.is_empty() || last {
            if content.trim().is_empty() || reply.finish == "length" {
                stumbles += 1;
                if stumbles > 4 {
                    return Err("the model keeps returning empty or cut off messages".into());
                }
                if !content.trim().is_empty() {
                    session.push(message)?;
                }
                session.say(app.config.prompt("truncated"))?;
                continue;
            }
            if last && let Some(map) = message.as_object_mut() {
                map.remove("tool_calls");
            }
            session.push(message)?;
            let children = app.children(&me.id);
            if last {
                children.iter().for_each(|child| app.stop(child));
                lock(&me.inbox).messages.clear();
            } else {
                // The work is not over while subagents are busy: their reports come first.
                while children.iter().any(|child| child.working())
                    && lock(&me.inbox).messages.is_empty()
                    && !me.stopping(app)
                {
                    me.pause();
                }
            }
            if !me.stopping(app) && me.finish(&content) {
                return Ok(content);
            }
            continue;
        }

        stumbles = 0;
        session.push(message)?;
        for (id, result) in run_calls(app, me, &agent, &tools, &calls) {
            let result = result.unwrap_or_else(|error| format!("Error: {error}"));
            session.tokens += result.len() as u64 / 4;
            session.push(json!({"role": "tool", "tool_call_id": id, "content": result}))?;
        }
        if me.agent == EVALUATOR && lock(&app.state).get("decision").is_some() {
            me.finish("");
            lock(&me.inbox).status = Status::Finished;
            return Ok(String::new());
        }
    }
}

struct Call {
    id: Value,
    name: String,
    args: Res<Value>,
}

/// Reads the tool calls. Broken arguments are emptied, since some providers reject them later.
fn take_calls(message: &mut Value) -> Vec<Call> {
    let Some(calls) = message.get_mut("tool_calls").and_then(Value::as_array_mut) else {
        return Vec::new();
    };
    calls
        .iter_mut()
        .enumerate()
        .map(|(index, call)| {
            if call["id"].as_str().is_none_or(str::is_empty) {
                call["id"] = json!(format!("call_{}_{index}", now()));
            }
            let raw = match &call["function"]["arguments"] {
                Value::String(raw) if raw.trim().is_empty() => "{}".to_string(),
                other => text(other),
            };
            let args = serde_json::from_str::<Value>(&raw).ok().filter(Value::is_object).ok_or(
                "the arguments are not a valid JSON object; send the call again".to_string(),
            );
            let clean = if args.is_ok() { raw } else { "{}".into() };
            call["function"]["arguments"] = json!(clean);
            Call { id: call["id"].clone(), name: text(&call["function"]["name"]), args }
        })
        .collect()
}

fn run_calls(
    app: &Arc<App>,
    me: &Arc<Handle>,
    agent: &Agent,
    tools: &Toolset,
    calls: &[Call],
) -> Vec<(Value, Res<String>)> {
    let mut results: Vec<Res<String>> = Vec::new();
    let mut children = Vec::new();
    let record = |call: &Call, result: &Res<String>| {
        let (failed, text) = match result {
            Ok(text) => (false, text),
            Err(error) => (true, error),
        };
        let event = json!({"id": call.id, "failed": failed, "text": text});
        events::record("result", &me.id, event);
    };
    for (index, call) in calls.iter().enumerate() {
        let args = call.args.as_ref().unwrap_or(&Value::Null);
        let event = json!({"id": call.id, "tool": call.name, "args": args});
        events::record("call", &me.id, event);
        let defined = tools.defs.iter().any(|def| def["function"]["name"] == call.name);
        let result = match &call.args {
            _ if me.stopping(app) => Err("stopped".into()),
            Err(error) => Err(error.clone()),
            Ok(_) if !defined => Err(format!("there is no tool \"{}\"", call.name)),
            Ok(args) if call.name == "agent_start" => {
                start(app, me, agent, args).map(|(child, background)| {
                    if background {
                        format!("Started {}; its report will arrive as a message.", child.id)
                    } else {
                        children.push((index, child));
                        String::new()
                    }
                })
            }
            Ok(args) => run_call(app, me, agent, tools, &call.name, args),
        };
        if let Err(error) = &result {
            ui::detail(&me.id, error);
        }
        if children.last().is_none_or(|(waiting, _)| *waiting != index) {
            record(call, &result);
        }
        results.push(result);
    }
    // All of them have been started, so they run in parallel while we wait.
    for (index, child) in children {
        results[index] = Ok(match app.wait(&child, Some(me)) {
            Some((status, report)) => describe_end(&child.id, status, &report),
            None => format!(
                "{} is still working; its report will arrive as a message. A message for you came first.",
                child.id
            ),
        });
        record(&calls[index], &results[index]);
    }
    calls.iter().map(|call| call.id.clone()).zip(results).collect()
}

fn start(
    app: &Arc<App>,
    me: &Arc<Handle>,
    agent: &Agent,
    args: &Value,
) -> Res<(Arc<Handle>, bool)> {
    let name = args["agent"].as_str().ok_or("`agent` is required")?;
    let task = args["task"].as_str().ok_or("`task` is required")?;
    let definition = app.config.agent(name)?;
    if definition.name == EVALUATOR || !allowed(agent.agents.as_ref(), &[&definition.name]) {
        return Err(format!("you may not start \"{name}\""));
    }
    let working = lock(&app.agents).values().filter(|h| h.working()).count() as u64;
    if working >= app.config.limit("parallel").max(2) {
        return Err(format!("{working} agents are working already; wait for one to finish"));
    }
    let background = args["background"] == true;
    let child = app.create(&definition.name, Some(me));
    ui::action(&me.id, &format!("starts {}: {task}", child.id));
    app.launch(&child, task.to_string(), background);
    Ok((child, background))
}

fn run_call(
    app: &Arc<App>,
    me: &Arc<Handle>,
    agent: &Agent,
    tools: &Toolset,
    name: &str,
    args: &Value,
) -> Res<String> {
    let find = |key: &str| {
        let id = args[key].as_str().ok_or(format!("`{key}` is required"))?;
        let id = match (id, &me.parent) {
            ("parent", Some(parent)) => parent,
            _ => id,
        };
        let agents = lock(&app.agents);
        agents.get(id).cloned().ok_or_else(|| {
            let known: Vec<_> = agents.keys().map(String::as_str).collect();
            format!("there is no agent \"{id}\"; known: {}", known.join(", "))
        })
    };
    match name {
        "shell" => {
            // Most models begin with a change to the folder they are in already.
            let command = text(&args["command"]);
            let shown = command.strip_prefix(&format!("cd {} && ", app.config.root.display()));
            ui::action(&me.id, &format!("$ {}", shown.unwrap_or(&command)));
            tools::shell(app, me, args)
        }
        "edit" => {
            ui::action(&me.id, &format!("edit {}", text(&args["path"])));
            tools::edit(app, args)
        }
        "view" => {
            ui::action(&me.id, &format!("view {}", text(&args["path"])));
            tools::view(app, me, args)
        }
        "skill" => {
            let wanted = text(&args["name"]);
            ui::action(&me.id, &format!("skill {wanted}"));
            let skills = app.config.skills_for(agent);
            let skill = skills.iter().find(|skill| skill.name == wanted);
            let skill = skill.ok_or_else(|| format!("there is no skill \"{wanted}\""))?;
            Ok(format!("Files of this skill are in {}\n\n{}", skill.dir.display(), skill.body))
        }
        "decide" => run::decide(app, args),
        "agent_send" => {
            let other = find("id")?;
            let message = args["message"].as_str().ok_or("`message` is required")?;
            ui::action(&me.id, &format!("to {}: {message}", other.id));
            let message = format!("Message from {}: {message}", me.id);
            if other.id == me.id {
                return Err("this is your own ID".into());
            }
            if other.parent.as_ref() == Some(&me.id) && !other.working() {
                app.launch(&other, message, true);
                return Ok(format!("{} continues; its report will arrive as a message.", other.id));
            }
            if !other.working() && me.parent.as_ref() != Some(&other.id) {
                return Err(format!("{} is not working and not yours to wake up", other.id));
            }
            other.tell(message);
            Ok("Sent".into())
        }
        "agent_wait" => {
            let max = app.config.limit("shell_seconds_max");
            let seconds = args["seconds"].as_u64().unwrap_or(max).min(max);
            ui::action(&me.id, &format!("waits up to {seconds} s"));
            let until = Instant::now() + Duration::from_secs(seconds);
            while Instant::now() < until && !me.stopping(app) {
                if !lock(&me.inbox).messages.is_empty() {
                    return Ok("See the message below.".into());
                }
                me.pause();
            }
            Ok(format!("Nothing arrived within {seconds} s.\n{}", list_all(app)))
        }
        "agent_stop" => {
            let other = find("id")?;
            if other.parent.as_ref() != Some(&me.id) {
                return Err(format!("{} is not a subagent of yours", other.id));
            }
            ui::action(&me.id, &format!("stops {}", other.id));
            app.stop(&other);
            Ok(format!("{} is stopped", other.id))
        }
        "agent_list" => Ok(list_all(app)),
        _ => {
            let (server, tool) = tools.mcp.get(name).ok_or("unknown tool")?.clone();
            ui::action(&me.id, &format!("{}/{tool} {args}", server.name));
            let args = args.clone();
            let result = unless_stopped(app, me, move || server.call(&tool, &args));
            let result = result.ok_or("stopped")??;
            let save = |mime: &str, data: &str| {
                let kind = mime.rsplit('/').next().unwrap_or("bin").replace("svg+xml", "svg");
                let path = app.run.join("out").join(format!("mcp-{}.{kind}", app.next_number()));
                match std::fs::write(&path, unbase64(data)) {
                    Ok(()) => format!("[{mime} saved to {}]", path.display()),
                    Err(error) => format!("[{mime} could not be saved: {error}]"),
                }
            };
            let result = mcp::result_text(&result, &save);
            let shorten = |output: String| {
                let max = app.config.limit("output_chars") as usize;
                if output.len() <= max {
                    return output;
                }
                let path = app.run.join("out").join(format!("mcp-{}.txt", app.next_number()));
                let _ = std::fs::write(&path, &output);
                clip(&output, max, &format!("; everything is in {}", path.display()))
            };
            if let Ok(output) = &result {
                ui::detail(&me.id, output);
            }
            result.map(shorten).map_err(shorten)
        }
    }
}

/// Agents and jobs of this run. In a long one, those that ended long ago are only counted.
pub fn list_all(app: &App) -> String {
    const ENDED: usize = 30;
    let agents = lock(&app.agents).clone();
    let changed = |id: &str| std::fs::metadata(app.transcript(id)).and_then(|m| m.modified()).ok();
    let (mut shown, mut ended): (Vec<_>, Vec<_>) = agents
        .into_values()
        .filter(|handle| handle.agent != EVALUATOR || handle.working())
        .partition(|handle| handle.working());
    ended.sort_by_key(|handle| std::cmp::Reverse(changed(&handle.id)));
    let hidden = ended.len().saturating_sub(ENDED);
    shown.extend(ended.into_iter().take(ENDED));
    let mut lines: Vec<String> = shown
        .iter()
        .map(|handle| {
            let inbox = lock(&handle.inbox);
            let parent = handle.parent.as_deref().unwrap_or("nobody");
            let status = format!("{:?}", inbox.status).to_lowercase();
            format!(
                "- {}: {status}, started by {parent}. {}",
                handle.id,
                one_line(&inbox.report, 200)
            )
        })
        .collect();
    if hidden > 0 {
        let folder = app.run.join("agents");
        lines.push(format!("- {hidden} more ended earlier, see {}", folder.display()));
    }
    for job in lock(&app.jobs).iter() {
        let command = one_line(&job.command, 120);
        lines.push(format!("- job {} of {}: {}. {command}", job.id, job.owner, job.status()));
    }
    lines.join("\n")
}

/// Where the part of a conversation begins that is kept word for word: as many of the latest
/// messages as fit into `keep` tokens. Tool results are never separated from their calls.
fn recent(messages: &[Value], keep: u64) -> usize {
    let (mut start, mut size) = (messages.len(), 0);
    for index in (3..messages.len()).rev() {
        size += estimate(&messages[index..=index]);
        if size > keep {
            break;
        }
        if messages[index]["role"] != "tool" {
            start = index;
        }
    }
    start
}

/// Shortens tool traffic, and with a small `max` everything else as well.
fn shorten(messages: &mut [Value], max: usize) {
    for message in messages {
        let limit = if message["role"] == "tool" { max } else { max * 10 };
        if message["content"].is_string() {
            message["content"] = json!(clip(&text(&message["content"]), limit, ""));
        }
        let calls = message.get_mut("tool_calls").and_then(Value::as_array_mut);
        for call in calls.into_iter().flatten() {
            let args = text(&call["function"]["arguments"]);
            if args.len() > max {
                let short = json!({"shortened": clip(&args, max, "")});
                call["function"]["arguments"] = json!(short.to_string());
            }
        }
    }
}

/// Stands in for a summary when the model can't write one: the beginning and the end of what
/// was said and done.
fn digest(messages: &[Value]) -> String {
    let mut lines = Vec::new();
    for (index, message) in messages.iter().enumerate() {
        // The first one may be an earlier summary.
        let max = if index == 0 { 4000 } else { 300 };
        let content = text(&message["content"]);
        if !content.trim().is_empty() {
            lines.push(format!("{}: {}", text(&message["role"]), clip(content.trim(), max, "")));
        }
        for call in message["tool_calls"].as_array().into_iter().flatten() {
            let call = &call["function"];
            let args = one_line(&text(&call["arguments"]), 200);
            lines.push(format!("call: {} {args}", text(&call["name"])));
        }
    }
    clip(&lines.join("\n"), 12_000, "")
}

/// Makes room in a full conversation. The system prompt, the task and the latest messages stay as
/// they are; the agent's own summary replaces everything between, earlier summaries included.
fn compact(app: &Arc<App>, me: &Handle, session: &mut Session, base: &Value) -> Res<()> {
    if session.messages.len() < 4 {
        return Err("the task alone does not fit into the context of the model".into());
    }
    ui::status(&format!("{} summarizes its context", me.id));
    let keep = app.config.limit("keep_tokens").min(session.window / 4);
    let start = recent(&session.messages, keep);
    let summary = match summarize(app, me, &session.messages[..start], base)? {
        Ok(summary) => summary,
        Err(error) => {
            ui::warn(&format!("{}: no summary, going on with excerpts: {error}", me.id));
            digest(&session.messages[2..start])
        }
    };
    // The full conversation stays available for the agent, the evaluator and people.
    let archive = format!("{}.full-{}.jsonl", me.id, app.next_number());
    let archive = session.path.with_file_name(archive);
    std::fs::copy(&session.path, &archive).map_err(ctx(archive.display()))?;
    let values = [("archive", &*archive.display().to_string()), ("summary", &summary)];
    let summary = fill(&app.config.prompt("compacted"), &values);
    let latest = session.messages.split_off(start);
    session.messages.truncate(2);
    session.messages.push(json!({"role": "assistant", "content": summary}));
    // Some models insist on alternating roles.
    if latest.first().is_none_or(|message| message["role"] != "user") {
        session.messages.push(json!({"role": "user", "content": app.config.prompt("go_on")}));
    }
    session.messages.extend(latest);
    session.tokens = estimate(&session.messages) + session.overhead;
    session.base = session.tokens;
    session.rewrite()
}

/// Lets the agent summarize a conversation. The inner error means that this model can't do it,
/// the outer one that it is not the time to try: the API is down or the agent was stopped.
fn summarize(app: &Arc<App>, me: &Handle, messages: &[Value], base: &Value) -> Res<Res<String>> {
    let mut error = String::new();
    for max in [4000, 600, 100] {
        let mut messages = messages.to_vec();
        shorten(&mut messages[2..], max);
        let prompt = app.config.prompt("compact");
        match messages.last_mut() {
            Some(last) if last["role"] == "user" => {
                last["content"] = json!(format!("{}\n\n{prompt}", text(&last["content"])));
            }
            _ => messages.push(json!({"role": "user", "content": prompt})),
        }
        let mut body = base.clone();
        body["messages"] = json!(messages);
        if body.get("tools").is_some() {
            body["tool_choice"] = json!("none");
        }
        match app.chat(me, body) {
            Ok(reply) => {
                let summary = text(&reply.message["content"]);
                if !summary.trim().is_empty() {
                    return Ok(Ok(summary));
                }
                error = "the model returned an empty summary".into();
            }
            Err(Failure::TooLong(text)) => error = text,
            Err(Failure::Refused(_, text)) if !me.stopping(app) => return Ok(Err(text)),
            Err(failure) => return Err(failure.to_string()),
        }
    }
    Ok(Err(error))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repairs_interrupted_conversations() {
        let repaired = repair(vec![
            json!({"role": "system", "content": "old"}),
            json!({"role": "user", "content": "x"}),
            json!({"role": "assistant", "tool_calls": [{"id": "1"}, {"id": "2"}]}),
            json!({"role": "tool", "tool_call_id": "1", "content": "ok"}),
        ]);
        let roles: Vec<_> = repaired.iter().map(|m| m["role"].as_str().unwrap()).collect();
        assert_eq!(roles, ["user", "assistant", "tool", "tool"]);
        assert_eq!(repaired[3]["tool_call_id"], "2");
    }

    #[test]
    fn keeps_the_latest_messages_with_whole_tool_calls() {
        let message = |role: &str, size: usize| json!({"role": role, "content": "x".repeat(size)});
        let messages = [
            message("system", 9),
            message("user", 9),
            message("assistant", 4000),
            message("tool", 4000),
            message("assistant", 400),
            message("tool", 4000),
            message("tool", 400),
            message("assistant", 400),
            message("tool", 400),
        ];
        assert_eq!(recent(&messages, 0), 9);
        // The call of message 8 does not fit any more.
        assert_eq!(recent(&messages, 150), 9);
        assert_eq!(recent(&messages, 300), 7);
        // Message 6 would fit, but not the other result of the same call.
        assert_eq!(recent(&messages, 400), 7);
        assert_eq!(recent(&messages, 1500), 4);
        // Something is always left to summarize.
        assert_eq!(recent(&messages, 1_000_000), 4);
        assert_eq!(recent(&messages[..2], 1_000_000), 2);
    }

    #[test]
    fn digests_a_conversation_without_a_model() {
        let digest = digest(&[
            json!({"role": "assistant", "content": "earlier summary"}),
            json!({"role": "assistant", "content": "", "tool_calls": [
                {"id": "1", "function": {"name": "shell", "arguments": "{\"command\":\"ls\"}"}}]}),
            json!({"role": "tool", "tool_call_id": "1", "content": "y".repeat(5000)}),
        ]);
        assert!(digest.starts_with("assistant: earlier summary\ncall: shell {"));
        assert!(digest.len() < 700);
    }

    #[test]
    fn cleans_broken_calls() {
        let mut message = json!({"tool_calls": [
            {"id": "", "function": {"name": "a", "arguments": "{\"x\": "}},
            {"id": "2", "function": {"name": "b", "arguments": ""}}]});
        let calls = take_calls(&mut message);
        assert!(calls[0].args.is_err() && calls[1].args.is_ok());
        assert_eq!(message["tool_calls"][0]["function"]["arguments"], "{}");
        assert!(!message["tool_calls"][0]["id"].as_str().unwrap().is_empty());
        assert!(take_calls(&mut json!({"content": "x"})).is_empty());
    }
}
