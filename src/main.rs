//! doordie: an autonomous agent that works until an independent evaluator accepts the result.

mod agent;
mod config;
mod crypto;
mod docker;
mod events;
mod files;
mod http;
mod hub;
mod link;
mod llm;
mod mcp;
mod oauth;
mod preflight;
mod run;
mod runs;
mod servers;
mod sys;
mod tools;
mod ui;
mod util;
mod web;

use agent::{App, Handle, Toolset};
use config::{Config, EVALUATOR};
use llm::{Llm, VERSION};
use run::End;
use runs::Run;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use util::{Res, ctx, lock, one_line, text};

const HELP: &str = "\
Do or die: works on a task until an independent evaluator accepts the result.

Usage: doordie                      Open the web client: type a task and watch it
       doordie [OPTIONS] TASK...
       doordie [OPTIONS] URL
       doordie --resume [--id N] [MORE INSTRUCTIONS...]
       doordie mcp add NAME --url URL [--header NAME=VALUE]...
       doordie mcp add NAME [--env NAME=VALUE]... COMMAND [ARGUMENTS...]
       doordie mcp remove NAME

Works in Docker, where agents reach only this folder. Ctrl+C or closing the
terminal does not stop it.

The task needs no quotes unless it contains shell characters such as ' $ & ? * ( ).
Options come before the task. Without a terminal it is read from standard input.
If the task is only a URL such as example.com/prompt, the text there is the task.

MCP servers are kept in .agents/mcp.json. {env:NAME} in a value stands for a
variable, for example --header \"Authorization=Bearer {env:TOKEN}\".

Options:
  -m, --model NAME       Model for this run
  -a, --agent NAME       Skip the intake and give the task to this agent
      --no-eval          Accept the first report without review (needs --agent)
      --disable PATTERN  Switch something off: tool:view, agent:NAME, skill:NAME,
                         mcp:SERVER, \"mcp:SERVER/delete_*\". Repeatable
      --max-rounds N     Stop after N rounds
      --max-cost USD     Stop at this cost, if the API reports it
      --max-minutes N    Stop after this time
      --max-tokens N     Stop after this many tokens
      --stop-on-error    Stop when the lead or the evaluator fails, instead of
                         trying again
  -r, --resume           Continue a run with the options it had
  -d, --detach           Start in the background, print the number of the run
      --no-docker        Work directly on this computer, with all your rights
  -C, --dir DIR          Work in this folder

The runs in this folder; several can work at the same time:
      --runs             List them with their numbers
      --id N             Choose one for --resume and for the options below.
                         Without it: the one at work, or else the latest
      --web              Open it in the browser: see everything, write to agents,
                         sign in, stop, resume. With a task: open it from the start
      --logs             Show what the agents do; Ctrl+C leaves it running
      --status           Show progress, criteria, agents and usage
      --transcript ID    Show the whole conversation of an agent
      --send MESSAGE...  Send a message to the lead agent
      --stop             Stop it; --resume goes on

Setup:
      --init             Write all default files into .agents, to edit them
      --list             Show agents, skills and tools, and test the MCP servers
      --login SERVER     Sign in to an MCP server before a run needs it
      --logout SERVER    Forget the sign-in
      --show NAME        Print exactly what an agent sends to the model
      --serve            Start the server of the web client, print its address
      --quit             Stop the runs of all folders and that server
  -v, --verbose          Show tool output as well
  -q, --quiet            Print only the result
  -h, --help
  -V, --version

Environment, also read from .env here and in ~/.doordie:
  OPENAI_API_KEY         Key of the provider
  OPENAI_BASE_URL        https://openrouter.ai/api/v1 by default
  OPENAI_MODEL           openrouter/free by default

While you watch, type a line and press Enter to send a message to the lead agent.
Enter alone opens the browser.
Documentation: https://npx-doordie.github.io/DoOrDie/
Exit codes: 0 accepted, 1 error, 2 usage, 3 rejected, 4 unfinished (use --resume).
";

#[derive(Default)]
struct Options {
    task: String,
    model: Option<String>,
    agent: Option<String>,
    no_eval: bool,
    stop_on_error: bool,
    detach: bool,
    no_docker: bool,
    logs: bool,
    status: bool,
    web: bool,
    transcript: Option<String>,
    send: bool,
    stop: bool,
    disable: Vec<String>,
    limits: Vec<(&'static str, f64)>,
    resume: bool,
    id: Option<u64>,
    runs: bool,
    /// Start the server of the web client; `hub` is that server.
    serve: bool,
    hub: bool,
    quit: bool,
    dir: Option<PathBuf>,
    init: bool,
    list: bool,
    login: Option<String>,
    logout: Option<String>,
    show: Option<String>,
    mcp: Option<servers::Edit>,
    verbosity: u8,
    help: bool,
    version: bool,
}

fn parse(args: impl IntoIterator<Item = String>) -> Res<Options> {
    let mut options = Options { verbosity: 1, ..Options::default() };
    let mut args = args.into_iter().peekable();
    let mut literal = false;
    while let Some(arg) = args.next_if(|arg| arg.starts_with('-') && arg.len() > 1) {
        if arg == "--" {
            literal = true;
            break;
        }
        let (name, inline) = match arg.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value.to_string())),
            _ => (&*arg, None),
        };
        let mut value = || {
            let next = inline.clone().or_else(|| args.next());
            next.ok_or(format!("{name} needs a value"))
        };
        let number = |value: String| {
            let number = value.parse::<f64>().ok().filter(|n| *n >= 0.0);
            number.ok_or(format!("{name}: \"{value}\" is not a number"))
        };
        match name {
            "-m" | "--model" => options.model = Some(value()?),
            "-a" | "--agent" => options.agent = Some(value()?),
            "--no-eval" => options.no_eval = true,
            "--stop-on-error" => options.stop_on_error = true,
            // The default since 0.3, except that it also overrules the settings.
            "--forever" => options.limits.push(("rounds", 0.0)),
            "--disable" => options.disable.push(value()?),
            "--max-rounds" => options.limits.push(("rounds", number(value()?)?)),
            "--max-cost" => options.limits.push(("cost_usd", number(value()?)?)),
            "--max-minutes" => options.limits.push(("minutes", number(value()?)?)),
            "--max-tokens" => options.limits.push(("tokens", number(value()?)?)),
            "-d" | "--detach" => options.detach = true,
            "--no-docker" => options.no_docker = true,
            "--logs" => options.logs = true,
            "--status" => options.status = true,
            "--web" => options.web = true,
            "--transcript" => options.transcript = Some(value()?),
            "--send" => options.send = true,
            "--stop" => options.stop = true,
            "-r" | "--resume" => options.resume = true,
            "--id" => {
                let id = value()?;
                let id = id.parse().map_err(|_| format!("--id: \"{id}\" is not a number"))?;
                options.id = Some(id);
            }
            "--runs" => options.runs = true,
            "--serve" => options.serve = true,
            "--quit" => options.quit = true,
            "--hub" => options.hub = true,
            "-C" | "--dir" => options.dir = Some(value()?.into()),
            "--init" => options.init = true,
            "--list" => options.list = true,
            "--login" => options.login = Some(value()?),
            "--logout" => options.logout = Some(value()?),
            "--show" => options.show = Some(value()?),
            "-v" | "--verbose" => options.verbosity = 2,
            "-q" | "--quiet" => options.verbosity = 0,
            "-h" | "--help" => options.help = true,
            "-V" | "--version" => options.version = true,
            _ => return Err(format!("unknown option {name}; see doordie --help")),
        }
    }
    let words: Vec<_> = args.collect();
    if !literal && !options.send && !options.resume && servers::is_command(&words) {
        options.mcp = Some(servers::parse(&words[1..])?);
        return Ok(options);
    }
    options.task = words.join(" ").trim().to_string();
    if options.no_eval && options.agent.is_none() && !options.resume {
        return Err("--no-eval needs --agent, because the evaluator builds the team".into());
    }
    Ok(options)
}

impl Options {
    /// What a run keeps, so that it goes on in the same way. Docker is missing on purpose: agents
    /// can write to the folder of the run, and must not get out of the container that way.
    fn stored(&self) -> Value {
        let limits = self.limits.iter().map(|(key, value)| (key.to_string(), json!(value)));
        json!({
            "model": self.model,
            "no_eval": self.no_eval,
            "stop_on_error": self.stop_on_error,
            "disable": self.disable,
            "limits": Value::Object(limits.collect()),
        })
    }

    /// Adds what a run has kept; what is given now wins.
    fn recall(&mut self, stored: &Value) {
        self.model = self.model.take().or_else(|| stored["model"].as_str().map(str::to_string));
        self.no_eval |= stored["no_eval"] == true;
        self.stop_on_error |= stored["stop_on_error"] == true;
        for pattern in util::list(&stored["disable"]) {
            if !self.disable.contains(&pattern) {
                self.disable.push(pattern);
            }
        }
        for key in ["rounds", "cost_usd", "minutes", "tokens"] {
            let given = self.limits.iter().any(|(name, _)| *name == key);
            if let Some(value) = stored["limits"][key].as_f64().filter(|_| !given) {
                self.limits.push((key, value));
            }
        }
    }

    /// The arguments with which another process does the run.
    fn arguments(&self, id: u64) -> Vec<String> {
        let mut args = vec!["--resume".to_string(), "--id".into(), id.to_string()];
        match self.verbosity {
            0 => args.push("--quiet".into()),
            1 => {}
            _ => args.push("--verbose".into()),
        }
        args
    }
}

fn base_url() -> String {
    let url = std::env::var("OPENAI_BASE_URL").unwrap_or_default();
    let url = url.trim().trim_end_matches('/');
    if url.is_empty() { llm::DEFAULT_URL.into() } else { url.into() }
}

fn api(config: &Config) -> Llm {
    Llm {
        http: llm::http(),
        base_url: base_url(),
        key: std::env::var("OPENAI_API_KEY").unwrap_or_default().trim().to_string(),
        timeout: Duration::from_secs(config.limit("request_seconds").max(1)),
    }
}

fn model_name(options: &Options, config: &Config) -> Res<String> {
    let set = options.model.clone().unwrap_or_default();
    let env = std::env::var("OPENAI_MODEL").unwrap_or_default();
    let model = [set, text(config.get("model")), env].into_iter().find(|model| !model.is_empty());
    // The default belongs to the default provider; another one would not know it.
    let default = || (base_url() == llm::DEFAULT_URL).then(|| llm::DEFAULT_MODEL.to_string());
    model.or_else(default).ok_or_else(|| {
        let set = "set OPENAI_MODEL in the environment or in .env, or use --model";
        format!("no model for {}: {set}", base_url())
    })
}

fn build(options: &Options, config: Config, run: PathBuf, state: Value) -> Res<Arc<App>> {
    let model = model_name(options, &config)?;
    let evaluator = config.agent(EVALUATOR);
    let evaluator = match evaluator {
        Err(_) if options.no_eval || options.show.is_some() => config::Agent::default(),
        other => other?,
    };
    let agents = state["agents"].as_object().into_iter().flatten().map(|(id, info)| {
        let parent = info["parent"].as_str().map(str::to_string);
        let depth = info["depth"].as_u64().unwrap_or(0);
        (id.clone(), Handle::new(id, &text(&info["agent"]), parent, depth))
    });
    Ok(Arc::new(App {
        llm: api(&config),
        model,
        evaluator,
        agents: Mutex::new(agents.collect()),
        jobs: Mutex::default(),
        started: Instant::now(),
        earlier: state["usage"]["seconds"].as_u64().unwrap_or(0),
        counter: AtomicUsize::new(state["counter"].as_u64().unwrap_or(0) as usize),
        over_budget: Mutex::default(),
        closing: AtomicBool::new(false),
        answered: AtomicBool::new(false),
        servers: Mutex::default(),
        config,
        run,
        state: Mutex::new(state),
    }))
}

fn show_all(config: &Config) -> Res<()> {
    let line = |name: &str, state: &str, about: &str| {
        let max = if state == "bad" { 500 } else { 110 };
        println!("  {state:<4} {name:<24} {}", one_line(about, max));
    };
    println!("Agents");
    for (name, agent) in config.agents() {
        match agent {
            Ok(agent) => line(&name, "on", &agent.description),
            Err(error) if error == "disabled" => line(&name, "off", ""),
            Err(error) => line(&name, "bad", &error),
        }
    }
    println!("Skills");
    for (name, skill) in config.skills() {
        match skill {
            Ok(skill) => line(&name, "on", &skill.description),
            Err(_) => line(&name, "off", ""),
        }
    }
    println!("Tools");
    for (name, tool) in config.get("tools").as_object().into_iter().flatten() {
        let state = if config.off("tool", name) { "off" } else { "on" };
        line(name, state, &text(&tool["description"]));
    }
    println!("MCP servers");
    if let Some(warning) = config.misnamed_mcp() {
        ui::warn(&warning);
    }
    for (name, server) in check_servers(config)? {
        match server {
            Ok(about) => {
                let signed_in = oauth::file(&config.dir("auth"), &name).exists();
                let note = if signed_in { " (signed in)" } else { "" };
                line(&name, "on", &(about + note));
            }
            Err(error) if error == "disabled" => line(&name, "off", ""),
            Err(_) if oauth::wanted(&name) => {
                line(&name, "bad", &format!("needs a sign-in: doordie --login {name}"));
            }
            Err(error) => line(&name, "bad", &error),
        }
    }
    Ok(())
}

/// Connects to all MCP servers in parallel; returns a description or why one can't be used.
fn check_servers(config: &Config) -> Res<Vec<(String, Res<String>)>> {
    let servers = config.mcp()?;
    let logs = std::env::temp_dir().join(format!("doordie-list-{}", std::process::id()));
    std::fs::create_dir_all(&logs).map_err(ctx(logs.display()))?;
    let check = |name: &str, server: Value, log: PathBuf| {
        let about = mcp::describe(&server);
        let connected = mcp::Server::connect(name, server, llm::http(), &config.root, log)?;
        connected.close();
        Ok(format!("{} tools, {about}", connected.tools.len()))
    };
    let checked = std::thread::scope(|scope| {
        let threads: Vec<_> = servers
            .into_iter()
            .enumerate()
            .map(|(number, (name, server))| {
                let log = logs.join(format!("{number}.log"));
                scope.spawn(move || {
                    let about = server.and_then(|server| check(&name, server, log));
                    (name, about)
                })
            })
            .collect();
        threads.into_iter().filter_map(|t| t.join().ok()).collect()
    });
    let _ = std::fs::remove_dir_all(logs);
    Ok(checked)
}

/// Prints the request an agent would send, without sending it.
fn show(app: &App, name: &str) -> Res<()> {
    let agent = app.config.agent(name)?;
    let mut body = agent::request(app, &agent, &Toolset::build(app, &agent, 0));
    body["messages"] = json!([
        {"role": "system", "content": agent.prompt},
        {"role": "user", "content": agent::environment(app)},
    ]);
    println!("{body:#}");
    Ok(())
}

/// Signs in to an MCP server, whether or not there was a sign-in before.
fn login(config: &Config, name: &str) -> Res<()> {
    let servers = config.mcp()?;
    let known: Vec<_> = servers.iter().map(|(name, _)| &**name).collect();
    let unknown = format!("there is no MCP server \"{name}\"; known: {}", known.join(", "));
    let (_, server) = servers.iter().find(|(other, _)| other == name).ok_or(unknown)?;
    let server = server.clone()?;
    logout(config, name)?;
    oauth::set_attended(true);
    sys::catch_interrupts();
    std::thread::spawn(|| {
        std::io::stdin().lines().map_while(Result::ok).for_each(|line| {
            oauth::offer(&line);
        });
    });
    let log = std::env::temp_dir().join(format!("doordie-login-{}.log", std::process::id()));
    let connect = || mcp::Server::connect(name, server.clone(), llm::http(), &config.root, log);
    let connected = connect()?;
    let signed_in = connected.login();
    connected.close();
    signed_in?;
    println!("{name} is ready, {} tools", connected.tools.len());
    Ok(())
}

fn logout(config: &Config, name: &str) -> Res<bool> {
    let file = oauth::file(&config.dir("auth"), name);
    match std::fs::remove_file(&file) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(ctx(file.display())(e)),
    }
}

/// Adds an MCP server or removes it together with its sign-in.
fn edit_servers(config: &Config, edit: servers::Edit) -> Res<()> {
    if let Some(warning) = config.misnamed_mcp() {
        ui::warn(&warning);
    }
    let (done, name, program) = match &edit {
        servers::Edit::Add(name, server) => ("Added", name.clone(), text(&server["command"])),
        servers::Edit::Remove(name) => ("Removed", name.clone(), String::new()),
    };
    let added = matches!(edit, servers::Edit::Add(..));
    let path = servers::apply(config, edit)?;
    println!("{done} {name} in {}", path.display());
    if !added {
        return logout(config, &name).map(drop);
    }
    ui::hint("Test it with: doordie --list");
    let plain = config.get("docker") != false && text(config.get("docker_image")).is_empty();
    if plain && !program.is_empty() {
        ui::hint(&format!(
            "Runs work in Docker, and the standard image is nearly empty. If it lacks {program}, \
             see https://npx-doordie.github.io/DoOrDie/guide/safety#programs-for-mcp-servers"
        ));
    }
    Ok(())
}

/// Replaces a task that is only an address by the text there. Agents open web pages themselves.
fn follow_link(config: &Config, task: &mut String) -> Res<()> {
    let Some(url) = link::address(task).filter(|_| !config.root.join(&*task).exists()) else {
        return Ok(());
    };
    *task = match link::read(&llm::http(), &url)? {
        Some(text) => {
            ui::success(&format!("Read the task from {url}"));
            text
        }
        None => {
            ui::status(&format!("{url} is no short plain text, so the agents open it themselves"));
            util::fill(&config.prompt("linked"), &[("url", &url)])
        }
    };
    Ok(())
}

/// Opens what the user is asked for in this run, or else its page.
fn open_page(run: &Run, page: Option<&str>) {
    let asked = run.ask("alive", None).and_then(Res::ok).unwrap_or_default();
    if let Some(url) = asked["request"]["url"].as_str().or(page) {
        sys::open_browser(url);
    }
}

/// Shows the way to the web client, and passes lines typed by the user on to the lead.
fn attend(root: &Path, id: u64, open: bool, leaves: &str) {
    if docker::inside() || !(open || docker::terminal()) {
        return;
    }
    let page = match hub::page(root, Some(id)) {
        Ok(page) => Some(page),
        Err(error) => {
            ui::warn(&format!("There is no page in the browser: {error}"));
            None
        }
    };
    if let Some(page) = &page {
        ui::page(page);
        if open {
            sys::open_browser(page);
        }
    }
    if !docker::terminal() || leaves.is_empty() {
        return;
    }
    ui::hint(&format!("Enter opens it, a line of text goes to the lead, Ctrl+C {leaves}\n"));
    let root = root.to_path_buf();
    std::thread::spawn(move || {
        let Ok(run) = runs::find(&root, id) else { return };
        for line in std::io::stdin().lines().map_while(Result::ok) {
            if line.trim().is_empty() {
                open_page(&run, page.as_deref());
            } else if !oauth::offer(&line)
                && let Err(error) = run.send(line.trim())
            {
                ui::warn(&error);
            }
        }
    });
}

/// Opens the web client at this folder, or at one of its runs.
fn open_client(root: &Path, id: Option<u64>) -> Res<ExitCode> {
    let page = hub::page(root, id)?;
    println!("{page}");
    sys::open_browser(&page);
    Ok(ExitCode::SUCCESS)
}

fn start(mut options: Options) -> Res<ExitCode> {
    if options.help {
        print!("{HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    if options.version {
        println!("doordie {VERSION}");
        return Ok(ExitCode::SUCCESS);
    }
    if options.hub {
        return hub::serve();
    }
    if options.quit {
        let count = hub::quit()?;
        ui::success(&format!("Stopped, with {count} runs at work; --resume goes on"));
        return Ok(ExitCode::SUCCESS);
    }
    if options.serve {
        println!("{}", hub::ensure()?);
        return Ok(ExitCode::SUCCESS);
    }
    let root = options.dir.clone().unwrap_or(".".into());
    let root = sys::folder(&root).map_err(ctx(root.display()))?;
    if !root.is_dir() {
        return Err(format!("{} is not a folder", root.display()));
    }
    // On the way into a container, these are missing in `.env`.
    let mut outside: HashSet<String> =
        std::env::vars_os().filter_map(|(name, _)| name.into_string().ok()).collect();
    config::load_env(&root.join(".env"));
    if !docker::inside()
        && let Ok(settings) = hub::settings()
    {
        outside.extend(config::load_env(&settings));
    }
    let resumed = match options.resume {
        true => Some(runs::pick_idle(&root, options.id)?),
        false => None,
    };
    if let Some(run) = &resumed {
        options.recall(&run.state()?["options"]);
    }
    let mut config = Config::load(&root, &options.disable)?;
    config.stop_on_error = options.stop_on_error;
    for (key, value) in &options.limits {
        config.set_limit(key, *value);
    }
    if options.init {
        for path in config.init()? {
            println!("Created {}", path.display());
        }
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(edit) = options.mcp.take() {
        return edit_servers(&config, edit).map(|()| ExitCode::SUCCESS);
    }
    if options.list {
        return show_all(&config).map(|()| ExitCode::SUCCESS);
    }
    if let Some(name) = &options.login {
        return login(&config, name).map(|()| ExitCode::SUCCESS);
    }
    if let Some(name) = &options.logout {
        let gone = logout(&config, name)?;
        println!("{}", if gone { "Signed out" } else { "There was no sign-in" });
        return Ok(ExitCode::SUCCESS);
    }
    if options.runs {
        return runs::print_all(&root);
    }
    if options.send && options.task.is_empty() {
        return Err("--send needs a message".into());
    }
    if options.logs || options.stop || options.send || options.status {
        let run = runs::pick(&root, options.id)?;
        if options.logs {
            if run.live() {
                attend(&root, run.id, false, "leaves");
            }
            return run.logs(&root);
        }
        if options.status {
            return run::print_status(&run);
        }
        if options.send {
            run.send(&options.task)?;
            println!("Sent. The lead reads it at its next step, or after --resume");
        } else {
            run.stop(&root)?;
            ui::status(&format!("Run {0} stops. Go on with: doordie --resume --id {0}", run.id));
        }
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(agent) = &options.transcript {
        return run::print_transcript(&runs::pick(&root, options.id)?, agent);
    }
    let mut stdin = std::io::stdin();
    if options.task.is_empty() && !options.resume && options.show.is_none() {
        if options.web {
            // With several at work, the client is the place to choose.
            let run = match options.id {
                Some(id) => Some(runs::find(&root, id)?),
                None => runs::pick(&root, None).ok(),
            };
            return open_client(&root, run.map(|run| run.id));
        }
        if docker::terminal() && !docker::inside() {
            return open_client(&root, None);
        }
    }
    oauth::set_attended(docker::attended());
    if let Some(warning) = config.misnamed_mcp() {
        ui::warn(&warning);
    }
    if let Some(name) = &options.show {
        let run = std::env::temp_dir().join(format!("doordie-{}", std::process::id()));
        std::fs::create_dir_all(run.join("out")).map_err(ctx(run.display()))?;
        let app = build(&options, config, run.clone(), run::new_state(""))?;
        let shown = show(&app, name);
        app.shut_down();
        let _ = std::fs::remove_dir_all(run);
        return shown.map(|()| ExitCode::SUCCESS);
    }
    if let Some(run) = resumed.as_ref().filter(|_| docker::started_by_us()) {
        // Everything has been checked and shown outside.
        return work(&options, config, run);
    }

    if (options.task.is_empty() && !options.resume && !stdin.is_terminal()) || options.task == "-" {
        options.task.clear();
        stdin.read_to_string(&mut options.task).map_err(ctx("standard input"))?;
        options.task = options.task.trim().to_string();
    }
    if !options.resume {
        follow_link(&config, &mut options.task)?;
        if options.task.is_empty() {
            eprint!("{HELP}");
            return Ok(ExitCode::from(2));
        }
    }
    begin(&options, config, &outside, resumed)
}

/// Checks and shows what the run starts with, and lets it begin where it should work.
fn begin(
    options: &Options,
    config: Config,
    outside: &HashSet<String>,
    resumed: Option<Run>,
) -> Res<ExitCode> {
    let root = config.root.clone();
    let mut state = match &resumed {
        Some(run) => run.state()?,
        None => run::new_state(&options.task),
    };
    if resumed.is_some() && run::ended(&state) && options.task.is_empty() {
        return Err("this run has ended; add instructions after --resume to go on".into());
    }
    let model = model_name(options, &config)?;
    let contained = !docker::inside() && config.get("docker") != false && !options.no_docker;
    let api = api(&config);
    let setup = preflight::rows(
        &config,
        &api,
        &model,
        &text(&state["task"]),
        contained || docker::inside(),
    );
    ui::table(&format!("doordie {VERSION}"), &setup);
    // Without a given agent, the evaluator builds a team that uses the default model.
    let first = options.agent.as_deref().unwrap_or("");
    let agents = [first, if options.no_eval { first } else { EVALUATOR }];
    preflight::check(&config, &api, &model, &agents)?;
    if let Some(agent) = options.agent.as_ref().filter(|_| resumed.is_none()) {
        state["lead"] = config.agent(agent)?.name.into();
        state["phase"] = "work".into();
        state["criteria"] = json!(["The task is fulfilled as stated."]);
    }
    let image = match contained {
        true => match docker::prepare(&config)? {
            docker::Ready::Yes(image) => Some(image),
            docker::Ready::Without => None,
            docker::Ready::Quit => return Ok(ExitCode::FAILURE),
        },
        false => None,
    };
    state["setup"] = json!(setup);
    state["options"] = options.stored();
    state["outcome"] = Value::Null;
    // Everything that can be wrong is checked before there is a run.
    let run = match resumed {
        Some(run) => {
            run::write_state(&run.dir, &state);
            if !options.task.is_empty() {
                run.send(&options.task)?;
            }
            run
        }
        None => runs::create(&root, &state)?,
    };
    if !docker::inside()
        && let Err(error) = hub::remember(&root)
    {
        ui::warn(&format!("The web client does not know this folder: {error}"));
    }
    let id = run.id;
    if let Some(image) = image {
        let args = options.arguments(id);
        let name = docker::start(&config, outside, &run, &image, &args, options.detach)?;
        ui::success(&format!("Run {id} works in Docker, in the background"));
        if !options.detach {
            attend(&root, id, options.web, "leaves and the run goes on");
            return docker::follow(&root, &run, &name);
        }
    } else if options.detach {
        let program = std::env::current_exe().map_err(ctx("doordie"))?;
        let output = run.output()?;
        let mut command = Command::new(program);
        command.arg("--no-docker").arg("--dir").arg(&root).args(options.arguments(id));
        command.env(docker::FOLDER, &root).stdin(Stdio::null());
        command.stdout(output.try_clone().map_err(ctx("output"))?).stderr(output);
        sys::detach(&mut command);
        command.spawn().map_err(ctx("doordie"))?;
        ui::success(&format!("Run {id} works in the background"));
    } else {
        ui::success(&format!("Run {id} works here"));
        attend(&root, id, options.web, "stops the run");
        return work(options, config, &run);
    }
    run.wait();
    println!("{id}");
    attend(&root, id, options.web, "");
    ui::background(id);
    Ok(ExitCode::SUCCESS)
}

/// Does the run in this process, from wherever its state says it is.
fn work(options: &Options, config: Config, run: &Run) -> Res<ExitCode> {
    let app = build(options, config, run.dir.clone(), run.state()?)?;
    events::open(&app.run)?;
    sys::catch_interrupts();
    web::start(&app, run)?;
    let ended = run::ended(&lock(&app.state));
    run::collect_messages(&app);
    if ended {
        // A run that never got past the intake starts there again.
        let next = if lock(&app.state)["lead"].is_string() { "work" } else { "intake" };
        lock(&app.state)["phase"] = next.into();
    }
    app.save();

    let end = run::run(&app, !options.no_eval);
    app.shut_down();
    let usage = app.usage_text();
    let resume = format!("Go on in the browser or with: doordie --resume --id {}", run.id);
    let (code, kind, message) = match end {
        Ok(End::Done(report)) => {
            ui::success(&format!("Done. {usage}"));
            let _ = writeln!(std::io::stdout(), "{report}");
            (0, "done", report)
        }
        Ok(End::Rejected(reason)) => {
            ui::error(&format!("Rejected. {usage}\n{reason}"));
            ui::hint(&format!("{resume} YOUR ANSWER"));
            (3, "rejected", reason)
        }
        Ok(End::Unfinished(reason)) => {
            ui::warn(&format!("{reason}. {usage}"));
            ui::hint(&resume);
            (4, "unfinished", reason)
        }
        Err(error) => {
            ui::error(&format!("{error}\n{usage}"));
            ui::hint(&resume);
            (1, "failed", error)
        }
    };
    lock(&app.state)["outcome"] = json!({"kind": kind, "text": message});
    app.save();
    run.retract();
    Ok(ExitCode::from(code))
}

fn main() -> ExitCode {
    let options = match parse(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("doordie: {error}");
            return ExitCode::from(2);
        }
    };
    ui::init(options.verbosity);
    start(options).unwrap_or_else(|error| {
        ui::error(&error);
        ExitCode::FAILURE
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Res<Options> {
        parse(line.split(' ').map(str::to_string))
    }

    #[test]
    fn task_needs_no_quotes() {
        let options = args("-q --max-cost=1.5 Get 20 USDC by any means --and show").unwrap();
        assert_eq!(options.task, "Get 20 USDC by any means --and show");
        assert_eq!(options.verbosity, 0);
        assert_eq!(options.limits, [("cost_usd", 1.5)]);
        assert_eq!(args("-- --help me").unwrap().task, "--help me");
        assert_eq!(args("-").unwrap().task, "-");
    }

    #[test]
    fn commands_are_not_tasks() {
        assert!(args("-C x mcp add a npx b").unwrap().mcp.is_some());
        assert!(args("mcp list").is_err());
        assert_eq!(args("-- mcp add a b").unwrap().task, "mcp add a b");
        assert_eq!(args("--send mcp add a b").unwrap().task, "mcp add a b");
        assert_eq!(args("mcp servers are slow").unwrap().task, "mcp servers are slow");
    }

    #[test]
    fn rejects_bad_options() {
        assert!(args("--nope").is_err());
        assert!(args("--model").is_err());
        assert!(args("--max-cost much x").is_err());
        assert!(args("--no-eval x").is_err());
        assert!(args("--no-eval --agent a x").is_ok());
    }
}
