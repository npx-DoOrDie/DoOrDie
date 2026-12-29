//! The evaluation loop: intake, work, review, until the evaluator accepts.

use crate::agent::{App, FROM_USER, Handle, Status, list_all};
use crate::config::{Agent, EVALUATOR};
use crate::util::{Res, clip, ctx, fill, list, lock, one_line, text};
use crate::{events, oauth, sys, ui};
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub enum End {
    /// Accepted, or done without evaluation: the report for the user.
    Done(String),
    /// The evaluator declined the task or found it impossible.
    Rejected(String),
    /// Out of budget or interrupted; `--resume` goes on.
    Unfinished(String),
}

pub fn new_state(task: &str) -> Value {
    json!({
        "task": task,
        "phase": "intake",
        "round": 0,
        "criteria": [],
        "history": [],
        "reviews": 0,
        "usage": {},
    })
}

pub fn write_state(run: &Path, state: &Value) {
    let (path, fresh) = (run.join("state.json"), run.join("state.tmp"));
    let written = std::fs::write(&fresh, format!("{state:#}\n"));
    if let Err(error) = written.and_then(|()| std::fs::rename(&fresh, &path)) {
        ui::warn(&format!("{}: {error}", path.display()));
    }
}

/// The newest run in the folder.
pub fn latest(runs: &Path) -> Res<(PathBuf, Value)> {
    let mut dirs: Vec<_> = std::fs::read_dir(runs)
        .map_err(|_| "there is no run to resume in this folder")?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.join("state.json").is_file())
        .collect();
    dirs.sort();
    let run = dirs.pop().ok_or("there is no run to resume in this folder")?;
    let path = run.join("state.json");
    let source = std::fs::read_to_string(&path).map_err(ctx(path.display()))?;
    Ok((run, serde_json::from_str(&source).map_err(ctx(path.display()))?))
}

fn get(app: &App, key: &str) -> String {
    text(&lock(&app.state)[key])
}

fn set(app: &App, values: Value) {
    crate::util::merge(&mut lock(&app.state), &values);
    app.save();
}

fn bullets(value: &Value) -> String {
    let items = value.as_array().into_iter().flatten();
    let items: Vec<_> = items.map(|item| format!("- {}", text(item))).collect();
    if items.is_empty() { "(none)".into() } else { items.join("\n") }
}

/// The latest decisions. All of them would fill the evaluator's context in a run without end.
fn latest_decisions(history: &Value) -> String {
    const SHOWN: usize = 20;
    let all = list(history);
    let hidden = all.len().saturating_sub(SHOWN);
    let shown = all.iter().skip(hidden).map(|decision| clip(decision, 2000, "").into()).collect();
    let shown = bullets(&Value::Array(shown));
    if hidden == 0 {
        return shown;
    }
    format!("({hidden} earlier ones are under \"history\" in state.json of this run)\n{shown}")
}

/// What the evaluator can build on.
fn catalog(app: &App) -> String {
    let mut out = String::from("Agents:\n");
    for (name, agent) in app.config.agents() {
        match agent {
            Ok(agent) if agent.name != EVALUATOR => {
                out += &format!("- {name}: {}\n", one_line(&agent.description, 300));
            }
            Err(error) => out += &format!("- {name}: not usable, {error}\n"),
            Ok(_) => {}
        }
    }
    out += "Skills:\n";
    for skill in app.config.skills().into_iter().filter_map(|(_, skill)| skill.ok()) {
        out += &format!("- {}: {}\n", skill.name, one_line(&skill.description, 300));
    }
    out += "MCP servers:\n";
    for (name, server) in app.servers_for(&Agent::default()) {
        match server {
            Ok(server) => {
                let tools: Vec<_> = server.tools.iter().map(|tool| &*tool.name).collect();
                out += &format!("- {name}: {}\n", clip(&tools.join(", "), 3000, ""));
            }
            Err(error) => out += &format!("- {name}: not usable, {error}\n"),
        }
    }
    let programs = [
        "bash", "curl", "git", "gh", "jq", "node", "npx", "python3", "uv", "docker", "apk", "apt",
        "brew", "winget",
    ];
    let found: Vec<_> = programs.into_iter().filter(|name| sys::on_path(name)).collect();
    out + "Programs: " + &found.join(", ")
}

/// The `decide` tool: checks the decision, then records it.
pub fn decide(app: &App, args: &Value) -> Res<String> {
    let decision = args["decision"].as_str().unwrap_or("");
    let message = args["message"].as_str().unwrap_or("").trim();
    let choices: &[&str] = if get(app, "phase") == "intake" {
        &["start", "reject"]
    } else {
        &["accept", "continue", "replan", "reject"]
    };
    if !choices.contains(&decision) {
        return Err(format!("`decision` must be one of: {}", choices.join(", ")));
    }
    if message.is_empty() {
        return Err("`message` is required".into());
    }
    if decision == "start" && list(&args["criteria"]).is_empty() {
        return Err("`criteria` is required: a list of verifiable acceptance criteria".into());
    }
    let mut lead = Value::Null;
    if decision == "start" || decision == "replan" {
        let agent = app.config.agent(args["lead"].as_str().ok_or("`lead` is required")?)?;
        if agent.name == EVALUATOR {
            return Err("the evaluator can't lead the work it judges".into());
        }
        // A mistake in any file of the team would otherwise surface hours later.
        let broken: Vec<_> = app
            .config
            .agents()
            .into_iter()
            .filter_map(|(name, agent)| Some((name, agent.err()?)))
            .filter(|(_, error)| error != "disabled")
            .map(|(name, error)| format!("{name}: {error}"))
            .collect();
        if !broken.is_empty() {
            return Err(format!("fix these agent files first: {}", broken.join("; ")));
        }
        app.config.mcp()?;
        lead = agent.name.into();
    }
    lock(&app.state)["decision"] = json!({
        "decision": decision, "message": message, "lead": lead, "criteria": args["criteria"],
    });
    Ok("Recorded".into())
}

/// Runs a fresh evaluator until it decides.
fn evaluate(app: &Arc<App>, message: String) -> Res<Value> {
    if let Some(state) = lock(&app.state).as_object_mut() {
        state.remove("decision");
    }
    let evaluator = app.create(EVALUATOR, None);
    let mut message = message;
    for _ in 0..4 {
        app.launch(&evaluator, message, false);
        let (status, report) =
            app.wait(&evaluator, None).unwrap_or((Status::Stopped, String::new()));
        let decision = lock(&app.state).as_object_mut().and_then(|s| s.remove("decision"));
        if let Some(decision) = decision {
            return Ok(decision);
        }
        if status != Status::Finished {
            return Err(report);
        }
        message = app.config.prompt("undecided");
    }
    Err("the evaluator does not decide; check .agents/agents/evaluator.md and the model".into())
}

fn intake(app: &Arc<App>) -> Res<Option<End>> {
    ui::status("The evaluator examines the task");
    let message = fill(
        &app.config.prompt("intake"),
        &[("task", &get(app, "task")), ("catalog", &catalog(app))],
    );
    let decision = evaluate(app, message)?;
    if decision["decision"] == "reject" {
        set(app, json!({"phase": "rejected"}));
        return Ok(Some(End::Rejected(text(&decision["message"]))));
    }
    let criteria = &decision["criteria"];
    let criteria = if criteria.is_array() { criteria.clone() } else { json!([criteria]) };
    ui::success(&format!("The task is clear. It is done when:\n{}", bullets(&criteria)));
    set(app, json!({"criteria": criteria}));
    assign(app, &decision);
    Ok(None)
}

/// Hands the work to a lead with a clean memory.
fn assign(app: &App, decision: &Value) {
    set(
        app,
        json!({
            "phase": "work", "lead": decision["lead"], "lead_id": null, "message": decision["message"],
        }),
    );
}

fn lead(app: &Arc<App>) -> Arc<Handle> {
    let id = get(app, "lead_id");
    if let Some(handle) = lock(&app.agents).get(&id) {
        return handle.clone();
    }
    let handle = app.create(&get(app, "lead"), None);
    set(app, json!({"lead_id": handle.id}));
    handle
}

/// Why the lead has to pick up its work again.
enum Break {
    None,
    /// The whole program was restarted.
    Resumed,
    /// The lead itself failed; it has its message already.
    Failed(String),
}

fn work(app: &Arc<App>, pause: Break) -> Res<()> {
    let handle = lead(app);
    let message = get(app, "message");
    let fresh = !app.transcript(&handle.id).exists();
    let round = lock(&app.state)["round"].as_u64().unwrap_or(0) + 1;
    ui::status(&format!("Round {round}: {} works", handle.id));
    let mut message = if fresh {
        let state = lock(&app.state).clone();
        fill(
            &app.config.prompt("start"),
            &[
                ("task", &text(&state["task"])),
                ("criteria", &bullets(&state["criteria"])),
                ("brief", &message),
            ],
        )
    } else if message.is_empty() {
        String::new()
    } else {
        fill(&app.config.prompt("continue"), &[("message", &message)])
    };
    match pause {
        Break::Resumed if !fresh => {
            message = format!("{}\n\n{message}", app.config.prompt("resumed"));
        }
        Break::Failed(error) => {
            message = fill(&app.config.prompt("recovered"), &[("error", &error)]);
        }
        _ => {}
    }
    app.launch(&handle, message, false);
    let (status, report) = app.wait(&handle, None).unwrap_or((Status::Stopped, String::new()));
    if status != Status::Finished {
        return Err(report);
    }
    set(app, json!({"phase": "review", "report": report, "round": round, "message": ""}));
    Ok(())
}

fn review(app: &Arc<App>) -> Res<Option<End>> {
    let state = lock(&app.state).clone();
    let round = text(&state["round"]);
    ui::status(&format!("Round {round}: the evaluator checks the result"));
    let report = text(&state["report"]);
    let catalog = format!("{}\nAgents and jobs of this run:\n{}", catalog(app), list_all(app));
    let message = fill(
        &app.config.prompt("review"),
        &[
            ("round", &round),
            ("task", &text(&state["task"])),
            ("criteria", &bullets(&state["criteria"])),
            ("history", &latest_decisions(&state["history"])),
            ("lead", &text(&state["lead"])),
            ("report", &report),
            ("usage", &app.usage_text()),
            ("transcripts", &app.run.join("agents").display().to_string()),
            ("catalog", &catalog),
        ],
    );
    let decision = evaluate(app, message)?;
    let (kind, message) = (text(&decision["decision"]), text(&decision["message"]));
    let verdict = format!("Round {round}: {kind}. {message}");
    if kind == "accept" {
        ui::success(&verdict)
    } else {
        ui::status(&verdict)
    }
    if let Some(history) = lock(&app.state)["history"].as_array_mut() {
        let lead = text(&state["lead"]);
        history.push(format!("Round {round}, lead {lead}: {kind}. {message}").into());
    }
    let lead = lead(app);
    match &*kind {
        "accept" => {
            let news = std::mem::take(&mut lock(&lead.inbox).messages);
            let wishes: Vec<_> = news.into_iter().filter(|m| m.starts_with(FROM_USER)).collect();
            if wishes.is_empty() {
                set(app, json!({"phase": "done"}));
                return Ok(Some(End::Done(report)));
            }
            // The user asked for more while the evaluator was checking.
            set(app, json!({"phase": "work", "message": wishes.join("\n")}));
        }
        "reject" => {
            set(app, json!({"phase": "rejected"}));
            return Ok(Some(End::Rejected(message)));
        }
        "replan" => {
            app.stop(&lead);
            assign(app, &decision);
        }
        _ => set(app, json!({"phase": "work", "message": message})),
    }
    Ok(None)
}

/// Prepares the next attempt after an error. Returns how the lead goes on.
fn recover(app: &App, error: String, failures: u32, evaluate: bool) -> Break {
    // The latest message of a lead may be what breaks it, so it does not get endless attempts.
    const ATTEMPTS: u32 = 3;
    let mut next = Break::None;
    if get(app, "phase") == "work" {
        if failures.is_multiple_of(ATTEMPTS) {
            let report = fill(&app.config.prompt("lead_failed"), &[("error", &error)]);
            if evaluate {
                let round = lock(&app.state)["round"].as_u64().unwrap_or(0) + 1;
                set(
                    app,
                    json!({"phase": "review", "report": report, "round": round, "message": ""}),
                );
            } else {
                let lead = lock(&app.agents).get(&get(app, "lead_id")).cloned();
                if let Some(lead) = lead {
                    app.stop(&lead);
                }
                let message = format!("{}\n\n{report}", get(app, "message"));
                set(app, json!({"lead_id": null, "message": message.trim()}));
            }
        } else {
            next = Break::Failed(error.clone());
        }
    }
    let wait = Duration::from_secs(1 << failures.min(9)).min(Duration::from_secs(300));
    ui::warn(&format!("{error}; next attempt in {} s", wait.as_secs()));
    let until = Instant::now() + wait;
    while Instant::now() < until && !app.halted() {
        std::thread::sleep(Duration::from_millis(100));
        app.check_budget();
    }
    next
}

/// Drives the run from wherever its state says it is.
pub fn run(app: &Arc<App>, evaluate: bool, resumed: bool) -> Res<End> {
    let mut pause = if resumed { Break::Resumed } else { Break::None };
    // Since the lead last finished its work: a review in between does not mean that it can.
    let mut failures = 0;
    let first = lock(&app.state)["round"].as_u64().unwrap_or(0);
    loop {
        let step = match &*get(app, "phase") {
            "intake" => intake(app),
            "work" => {
                let done = work(app, std::mem::replace(&mut pause, Break::None));
                done.map(|()| {
                    failures = 0;
                    None
                })
            }
            "review" if !evaluate => {
                set(app, json!({"phase": "done"}));
                return Ok(End::Done(get(app, "report")));
            }
            "review" => review(app).inspect(|_| pause = Break::None),
            other => return Err(format!("this run has already ended ({other})")),
        };
        if let Ok(Some(end)) = step {
            return Ok(end);
        }
        if sys::interrupted() {
            return Ok(End::Unfinished("Interrupted".into()));
        }
        if let Some(reason) = lock(&app.over_budget).clone() {
            return Ok(End::Unfinished(reason));
        }
        if let Err(error) = step {
            // Without a single answer the settings are probably wrong, and waiting won't help.
            if app.config.stop_on_error || !app.answered.load(Ordering::Relaxed) {
                return Err(error);
            }
            failures += 1;
            pause = recover(app, error, failures, evaluate);
            continue;
        }
        let rounds = lock(&app.state)["round"].as_u64().unwrap_or(0) - first;
        let max = app.config.limit("rounds");
        if max > 0 && rounds >= max && get(app, "phase") == "work" {
            return Ok(End::Unfinished(format!("Not accepted after {rounds} rounds")));
        }
    }
}

/// Text the user adds later: part of the task for the evaluator, a message for the lead.
pub fn add_wish(app: &App, wish: &str) {
    let task = format!("{}\n\nAdded later by the user: {wish}", get(app, "task"));
    set(app, json!({"task": task}));
    let id = get(app, "lead_id");
    if let Some(lead) = lock(&app.agents).get(&id) {
        lead.tell(format!("{FROM_USER}{wish}"));
    }
}

/// Leaves a message for the latest run. It reads it while it works, or when it is resumed.
pub fn send(runs: &Path, message: &str) -> Res<ExitCode> {
    leave_message(&latest(runs)?.0, message)?;
    println!("Sent. The lead reads it at its next step, or after --resume");
    Ok(ExitCode::SUCCESS)
}

pub fn leave_message(run: &Path, message: &str) -> Res<()> {
    let folder = run.join("inbox");
    std::fs::create_dir_all(&folder).map_err(ctx(folder.display()))?;
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let name = format!("{:020}-{}", since.as_nanos(), std::process::id());
    // Renamed at the end, so that nobody reads half of it.
    let fresh = folder.join(format!("{name}.tmp"));
    std::fs::write(&fresh, message).map_err(ctx(fresh.display()))?;
    std::fs::rename(&fresh, folder.join(format!("{name}.txt"))).map_err(ctx(fresh.display()))
}

/// Passes on what `send` has left, as long as the program runs.
pub fn collect_messages(app: &Arc<App>) {
    let app = app.clone();
    std::thread::spawn(move || {
        let folder = app.run.join("inbox");
        while !app.halted() {
            let files = std::fs::read_dir(&folder).into_iter().flatten().flatten();
            let mut files: Vec<_> = files.map(|file| file.path()).collect();
            files.retain(|file| file.extension().is_some_and(|kind| kind == "txt"));
            files.sort();
            for file in files {
                let Ok(message) = std::fs::read_to_string(&file) else { continue };
                // First gone, then passed on: a file that stays would be read again and again.
                if std::fs::remove_file(&file).is_ok() && !oauth::offer(&message) {
                    add_wish(&app, message.trim());
                    events::record("message", "", json!({"text": message.trim(), "to": ""}));
                    ui::hint(&format!("Message passed on: {}", one_line(&message, 200)));
                }
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

pub fn print_status(runs: &Path) -> Res<ExitCode> {
    let (run, state) = latest(runs)?;
    let usage = &state["usage"];
    let phase = match &*text(&state["phase"]) {
        "intake" => "the evaluator examines the task".to_string(),
        "work" => format!("{} works", text(&state["lead"])),
        "review" => "the evaluator checks the result".to_string(),
        "done" => "accepted".to_string(),
        other => other.to_string(),
    };
    // A round counts when its report is there.
    let round = state["round"].as_u64().unwrap_or(0) + u64::from(state["phase"] == "work");
    let agents = state["agents"].as_object().into_iter().flatten();
    let agents: Vec<_> = agents.map(|(id, _)| id.as_str()).collect();
    println!("Task:     {}", one_line(&text(&state["task"]), 500));
    println!("State:    round {round}, {phase}");
    println!("Done when:\n{}", bullets(&state["criteria"]));
    println!("Decisions:\n{}", latest_decisions(&state["history"]));
    println!("Agents:   {}", agents.join(", "));
    let count = |key: &str| usage[key].as_u64().unwrap_or(0);
    let cost = usage["cost"].as_f64().filter(|cost| *cost > 0.0);
    let cost = cost.map(|cost| format!(", ${cost:.4}")).unwrap_or_default();
    println!("Usage:    {} input and {} output tokens{cost}", count("input"), count("output"));
    println!("Files:    {}", run.display());
    Ok(ExitCode::SUCCESS)
}

/// A conversation in a form that people can read.
pub fn print_transcript(runs: &Path, id: &str) -> Res<ExitCode> {
    let (run, state) = latest(runs)?;
    let known = state["agents"].as_object().into_iter().flatten();
    let known: Vec<_> = known.map(|(id, _)| id.as_str()).collect();
    if !known.contains(&id) {
        return Err(format!("there is no agent \"{id}\"; known: {}", known.join(", ")));
    }
    let path = run.join("agents").join(format!("{id}.jsonl"));
    let source = std::fs::read_to_string(&path).map_err(ctx(path.display()))?;
    let mut out = String::new();
    for message in source.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()) {
        out += &format!("## {}\n", text(&message["role"]));
        let content = text(&message["content"]);
        if !content.trim().is_empty() {
            out += &format!("{}\n", content.trim());
        }
        for call in message["tool_calls"].as_array().into_iter().flatten() {
            let call = &call["function"];
            out += &format!("-> {} {}\n", text(&call["name"]), text(&call["arguments"]));
        }
        out.push('\n');
    }
    // Not `print!`: `| head` closes the pipe early, and that is no reason to panic.
    let _ = std::io::stdout().write_all(out.as_bytes());
    Ok(ExitCode::SUCCESS)
}
