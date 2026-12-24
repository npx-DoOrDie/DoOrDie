//! The evaluation loop: intake, work, review, until the evaluator accepts.

use crate::agent::{App, FROM_USER, Handle, Status, list_all};
use crate::config::{Agent, EVALUATOR};
use crate::util::{Res, clip, ctx, fill, list, lock, one_line, text};
use crate::{sys, ui};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;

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
    ui::status(&format!("Accepted. It is done when:\n{}", bullets(&criteria)));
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

fn work(app: &Arc<App>, resumed: bool) -> Res<()> {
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
    if resumed && !fresh {
        message = format!("{}\n\n{message}", app.config.prompt("resumed"));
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
            ("history", &bullets(&state["history"])),
            ("lead", &text(&state["lead"])),
            ("report", &report),
            ("usage", &app.usage_text()),
            ("transcripts", &app.run.join("agents").display().to_string()),
            ("catalog", &catalog),
        ],
    );
    let decision = evaluate(app, message)?;
    let (kind, message) = (text(&decision["decision"]), text(&decision["message"]));
    ui::status(&format!("Round {round}: {kind}. {message}"));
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

/// Drives the run from wherever its state says it is.
pub fn run(app: &Arc<App>, evaluate: bool, mut resumed: bool) -> Res<End> {
    let first = lock(&app.state)["round"].as_u64().unwrap_or(0);
    loop {
        let step = match &*get(app, "phase") {
            "intake" => intake(app),
            "work" => work(app, std::mem::take(&mut resumed)).map(|()| None),
            "review" if !evaluate => {
                set(app, json!({"phase": "done"}));
                return Ok(End::Done(get(app, "report")));
            }
            "review" => review(app).inspect(|_| resumed = false),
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
        step?;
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
