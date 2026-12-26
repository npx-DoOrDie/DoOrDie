//! doordie: an autonomous agent that works until an independent evaluator accepts the result.

mod agent;
mod config;
mod crypto;
mod docker;
mod link;
mod llm;
mod mcp;
mod oauth;
mod run;
mod servers;
mod sys;
mod tools;
mod ui;
mod util;

use agent::{App, Handle, Toolset};
use config::{Config, EVALUATOR};
use llm::{Llm, VERSION};
use run::End;
use serde_json::{Value, json};
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use util::{Res, ctx, file_time, lock, now, one_line, text};

const HELP: &str = "\
Do or die: works on a task until an independent evaluator accepts the result.

Usage: doordie [OPTIONS] TASK...
       doordie [OPTIONS] URL
       doordie --resume [MORE INSTRUCTIONS...]
       doordie mcp add NAME --url URL [--header NAME=VALUE]...
       doordie mcp add NAME [--env NAME=VALUE]... COMMAND [ARGUMENTS...]
       doordie mcp remove NAME

Works in Docker, where agents reach only this folder. Ctrl+C or closing the
terminal does not stop it.

The task needs no quotes unless it contains shell characters such as ' $ & ? * ( ).
Options come before the task. Without a task it is read from standard input.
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
  -r, --resume           Continue the latest run in this folder
  -d, --detach           Start in the background and return at once
      --no-docker        Work directly on this computer, with all your rights
  -C, --dir DIR          Work in this folder

The run in this folder:
      --logs             Show what the agents do; Ctrl+C leaves it running
      --status           Show progress, criteria, agents and usage
      --transcript ID    Show the whole conversation of an agent
      --send MESSAGE...  Send a message to the lead agent
      --stop             Stop it; --resume goes on

Setup:
      --init             Write all default files into .agents, to edit them
      --list             Show agents, skills and tools, and test the MCP servers
      --login SERVER     Sign in to an MCP server in the browser
      --logout SERVER    Forget the sign-in
      --show NAME        Print exactly what an agent sends to the model
  -v, --verbose          Show tool output as well
  -q, --quiet            Print only the result
  -h, --help
  -V, --version

Environment, also read from .env:
  OPENAI_BASE_URL  OPENAI_API_KEY  OPENAI_MODEL

While you watch, type a line and press Enter to send a message to the lead agent.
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
    transcript: Option<String>,
    send: bool,
    stop: bool,
    disable: Vec<String>,
    limits: Vec<(&'static str, f64)>,
    resume: bool,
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
            "--transcript" => options.transcript = Some(value()?),
            "--send" => options.send = true,
            "--stop" => options.stop = true,
            "-r" | "--resume" => options.resume = true,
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

/// The arguments for the same run in a container. Folder and Docker options stay outside.
fn arguments(options: &Options) -> Vec<String> {
    let mut args = Vec::new();
    let mut add = |name: &str, value: Option<&str>| {
        args.push(name.to_string());
        args.extend(value.map(str::to_string));
    };
    if let Some(model) = &options.model {
        add("--model", Some(model));
    }
    if let Some(agent) = &options.agent {
        add("--agent", Some(agent));
    }
    for pattern in &options.disable {
        add("--disable", Some(pattern));
    }
    for (key, value) in &options.limits {
        let name = if *key == "cost_usd" { "cost" } else { key };
        add(&format!("--max-{name}"), Some(&value.to_string()));
    }
    let verbosity = ["--quiet", "", "--verbose"][usize::from(options.verbosity.min(2))];
    let switches = [
        (options.no_eval, "--no-eval"),
        (options.stop_on_error, "--stop-on-error"),
        (options.resume, "--resume"),
        (!verbosity.is_empty(), verbosity),
    ];
    for (_, name) in switches.iter().filter(|(on, _)| *on) {
        add(name, None);
    }
    if !options.task.is_empty() {
        add("--", Some(&options.task));
    }
    args
}

/// A run directory that only the user can read: conversations may contain secrets.
fn make_run_dir(runs: &Path) -> Res<PathBuf> {
    let error = |e| ctx(runs.display())(e);
    std::fs::create_dir_all(runs).map_err(error)?;
    sys::make_private(runs).map_err(error)?;
    std::fs::write(runs.join(".gitignore"), "*\n").map_err(error)?;
    let name = file_time(now());
    for number in 1.. {
        let run = runs.join(if number == 1 { name.clone() } else { format!("{name}-{number}") });
        match std::fs::create_dir(&run) {
            Ok(()) => {
                std::fs::create_dir(run.join("agents")).map_err(error)?;
                std::fs::create_dir(run.join("out")).map_err(error)?;
                return Ok(run);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(error(e)),
        }
    }
    unreachable!()
}

fn model_name(options: &Options, config: &Config) -> Res<String> {
    let set = options.model.clone().unwrap_or_default();
    let env = std::env::var("OPENAI_MODEL").unwrap_or_default();
    let model = [set, text(config.get("model")), env].into_iter().find(|model| !model.is_empty());
    let missing = "no model: set OPENAI_MODEL in the environment or in .env, or use --model";
    model.ok_or(missing.into())
}

fn build(options: &Options, config: Config, run: PathBuf, state: Value) -> Res<Arc<App>> {
    let env = |name: &str| std::env::var(name).unwrap_or_default();
    let model = model_name(options, &config)?;
    let base_url = Some(env("OPENAI_BASE_URL")).filter(|url| !url.is_empty());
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
        llm: Llm {
            http: llm::http(),
            base_url: base_url.unwrap_or("https://api.openai.com/v1".into()),
            key: env("OPENAI_API_KEY"),
            timeout: Duration::from_secs(config.limit("request_seconds").max(1)),
        },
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
    ui::status("Test it with: doordie --list");
    let plain = config.get("docker") != false && text(config.get("docker_image")).is_empty();
    if plain && !program.is_empty() {
        ui::status(&format!(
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
            ui::status(&format!("The task is the text at {url}"));
            text
        }
        None => {
            ui::status(&format!("{url} is no short plain text, so the agents open it themselves"));
            util::fill(&config.prompt("linked"), &[("url", &url)])
        }
    };
    Ok(())
}

/// Lines typed by the user become messages to the lead.
fn listen(app: &Arc<App>) {
    if !std::io::stdin().is_terminal() {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            if !line.trim().is_empty() && !oauth::offer(&line) {
                run::add_wish(&app, line.trim());
                ui::status("Message passed on");
            }
        }
    });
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
    let root = options.dir.clone().unwrap_or(".".into());
    let root = std::path::absolute(&root).map_err(ctx(root.display()))?;
    if !root.is_dir() {
        return Err(format!("{} is not a folder", root.display()));
    }
    // On the way into a container, these are missing in `.env`.
    let outside = std::env::vars_os().filter_map(|(name, _)| name.into_string().ok()).collect();
    config::load_env(&root.join(".env"));
    let mut config = Config::load(&root, &options.disable)?;
    config.stop_on_error = options.stop_on_error;
    for (key, value) in &options.limits {
        config.set_limit(key, *value);
    }
    if options.init {
        for path in config.init(true)? {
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
    if options.logs {
        return docker::logs(&root);
    }
    if options.stop {
        return docker::stop(&root);
    }
    if options.send && options.task.is_empty() {
        return Err("--send needs a message".into());
    }
    if options.send || options.status || options.transcript.is_some() {
        let name = docker::running(&root);
        return match (&options.transcript, name) {
            (Some(id), Some(name)) => docker::relay(&name, &["--transcript", id]),
            (Some(id), None) => run::print_transcript(&config.dir("runs"), id),
            (None, Some(name)) if options.send => {
                docker::relay(&name, &["--send", "--", &options.task])
            }
            (None, None) if options.send => run::send(&config.dir("runs"), &options.task),
            (None, Some(name)) => {
                println!("At work in the container {name}");
                docker::relay(&name, &["--status"])
            }
            (None, None) => run::print_status(&config.dir("runs")),
        };
    }
    oauth::set_attended(std::io::stdin().is_terminal() && std::io::stderr().is_terminal());
    if let Some(warning) = config.misnamed_mcp() {
        ui::warn(&warning);
    }
    let runs = config.dir("runs");
    if let Some(name) = &options.show {
        let run = std::env::temp_dir().join(format!("doordie-{}", std::process::id()));
        std::fs::create_dir_all(run.join("out")).map_err(ctx(run.display()))?;
        let app = build(&options, config, run.clone(), run::new_state(""))?;
        let shown = show(&app, name);
        app.shut_down();
        let _ = std::fs::remove_dir_all(run);
        return shown.map(|()| ExitCode::SUCCESS);
    }

    let mut stdin = std::io::stdin();
    if (options.task.is_empty() && !options.resume && !stdin.is_terminal()) || options.task == "-" {
        options.task.clear();
        stdin.read_to_string(&mut options.task).map_err(ctx("standard input"))?;
        options.task = options.task.trim().to_string();
    } else if !options.resume {
        follow_link(&config, &mut options.task)?;
    }
    if options.task.is_empty() && !options.resume {
        eprint!("{HELP}");
        return Ok(ExitCode::from(2));
    }

    model_name(&options, &config)?;
    let contained = config.get("docker") != false && !options.no_docker;
    if contained && !docker::inside() {
        let args = arguments(&options);
        if let docker::Start::Done(code) = docker::start(&config, &outside, &args, options.detach)?
        {
            return Ok(code);
        }
    } else if options.detach {
        return Err("--detach needs Docker".into());
    }

    for path in config.init(false)? {
        ui::status(&format!("Created {}; it is yours to edit", path.display()));
    }
    let (run, state) = if options.resume {
        run::latest(&runs)?
    } else {
        let mut state = run::new_state(&options.task);
        if let Some(agent) = &options.agent {
            state["lead"] = config.agent(agent)?.name.into();
            state["phase"] = "work".into();
            state["criteria"] = json!(["The task is fulfilled as stated."]);
        }
        // Everything that can be wrong is checked before the directory exists.
        (PathBuf::new(), state)
    };
    let ended = ["done", "rejected"].contains(&&*text(&state["phase"]));
    if options.resume && ended && options.task.is_empty() {
        return Err("the latest run has ended; add instructions after --resume to go on".into());
    }
    let mut app = build(&options, config, run, state)?;
    if !options.resume
        && let Some(app) = Arc::get_mut(&mut app)
    {
        app.run = make_run_dir(&runs)?;
    }
    if options.resume && !options.task.is_empty() {
        run::add_wish(&app, &options.task);
    }
    if options.resume && ended {
        // A run that never got past the intake starts there again.
        let next = if lock(&app.state)["lead"].is_string() { "work" } else { "intake" };
        lock(&app.state)["phase"] = next.into();
    }
    app.save();
    let limits = app.config.get("limits");
    let limited = |key: &str| limits[key].as_f64().unwrap_or(0.0) > 0.0;
    if !["rounds", "minutes", "cost_usd", "tokens"].into_iter().any(limited) {
        ui::status("No limit is set, so this can take long and cost a lot; see --max-cost");
    }
    sys::catch_interrupts();
    listen(&app);
    run::collect_messages(&app);

    let end = run::run(&app, !options.no_eval, options.resume);
    app.shut_down();
    let usage = app.usage_text();
    let code = match end {
        Ok(End::Done(report)) => {
            ui::status(&format!("Done. {usage}"));
            let _ = writeln!(std::io::stdout(), "{report}");
            0
        }
        Ok(End::Rejected(reason)) => {
            ui::warn(&format!(
                "Rejected. {usage}\n{reason}\nGo on with: doordie --resume YOUR ANSWER"
            ));
            3
        }
        Ok(End::Unfinished(reason)) => {
            ui::warn(&format!("{reason}. {usage}\nGo on with: doordie --resume"));
            4
        }
        Err(error) => {
            ui::warn(&format!("{error}\n{usage}\nGo on with: doordie --resume"));
            1
        }
    };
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
        eprintln!("doordie: {error}");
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
