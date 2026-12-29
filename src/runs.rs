//! The runs of a folder. Each has a number, and a folder `.agents/runs/NUMBER` for all it leaves.

use crate::config::DIR;
use crate::util::{Res, ctx, one_line, text};
use crate::{docker, http, run, sys, ui};
use serde_json::{Value, json};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// In the folder of a run: the address at which it can be asked as long as it works.
const ADDRESS: &str = "address";
/// What a run in the background without Docker prints.
const OUTPUT: &str = "output.log";

pub struct Run {
    pub id: u64,
    pub dir: PathBuf,
}

/// All runs of a folder, the oldest first.
pub fn all(root: &Path) -> Vec<Run> {
    let entries = std::fs::read_dir(root.join(DIR).join("runs")).into_iter().flatten().flatten();
    let mut runs: Vec<_> = entries
        .filter_map(|entry| {
            let id = entry.file_name().to_str()?.parse().ok()?;
            Some(Run { id, dir: entry.path() })
        })
        .filter(|run| run.dir.join("state.json").is_file())
        .collect();
    runs.sort_by_key(|run| run.id);
    runs
}

/// Starts a new run with this state. Only the user can read it: conversations may have secrets.
pub fn create(root: &Path, state: &Value) -> Res<Run> {
    let runs = root.join(DIR).join("runs");
    let error = |e| ctx(runs.display())(e);
    std::fs::create_dir_all(&runs).map_err(error)?;
    sys::make_private(&runs).map_err(error)?;
    std::fs::write(runs.join(".gitignore"), "*\n").map_err(error)?;
    // Counts folders that have no state yet as well: another run may be starting right now.
    let taken = std::fs::read_dir(&runs).map_err(error)?.flatten();
    let taken = taken.filter_map(|entry| entry.file_name().to_str()?.parse::<u64>().ok());
    let mut id = taken.max().unwrap_or(0) + 1;
    let dir = loop {
        let dir = runs.join(id.to_string());
        match std::fs::create_dir(&dir) {
            Ok(()) => break dir,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => id += 1,
            Err(e) => return Err(error(e)),
        }
    };
    // Made here and not in the container, whose files belong to another user on Linux.
    for name in ["agents", "out", "inbox"] {
        std::fs::create_dir(dir.join(name)).map_err(error)?;
    }
    run::write_state(&dir, state);
    Ok(Run { id, dir })
}

pub fn find(root: &Path, id: u64) -> Res<Run> {
    let run = all(root).into_iter().find(|run| run.id == id);
    run.ok_or_else(|| format!("there is no run {id} in this folder; see doordie --runs"))
}

/// The run that is meant: the given one, or else the only one at work, or else the latest.
pub fn pick(root: &Path, id: Option<u64>) -> Res<Run> {
    if let Some(id) = id {
        return find(root, id);
    }
    let mut all = all(root);
    let working: Vec<_> = all.iter().filter(|run| run.live()).map(|run| run.id).collect();
    match &*working {
        [] => all.pop().ok_or("there is no run in this folder".into()),
        [id] => find(root, *id),
        many => {
            let many: Vec<_> = many.iter().map(u64::to_string).collect();
            Err(format!("several runs are at work: {}; choose one with --id", many.join(", ")))
        }
    }
}

/// The run to go on with: the given one, or else the latest that is not at work.
pub fn pick_idle(root: &Path, id: Option<u64>) -> Res<Run> {
    let run = match id {
        Some(id) => find(root, id)?,
        None => {
            let idle = all(root).into_iter().rev().find(|run| !run.live());
            idle.ok_or("there is no run to resume in this folder")?
        }
    };
    if run.live() {
        let id = run.id;
        return Err(format!(
            "run {id} is at work already; see --web, --logs, --send and --stop with --id {id}"
        ));
    }
    Ok(run)
}

impl Run {
    pub fn state(&self) -> Res<Value> {
        let path = self.dir.join("state.json");
        let source = std::fs::read_to_string(&path).map_err(ctx(path.display()))?;
        serde_json::from_str(&source).map_err(ctx(path.display()))
    }

    /// Makes known where the run can be asked.
    pub fn publish(&self, address: &str) -> Res<()> {
        let file = self.dir.join(ADDRESS);
        std::fs::write(&file, address).map_err(ctx(file.display()))?;
        sys::make_private(&file).map_err(ctx(file.display()))
    }

    pub fn retract(&self) {
        let _ = std::fs::remove_file(self.dir.join(ADDRESS));
    }

    /// Asks the process that does the run. `None` means that it is not at work.
    pub fn ask(&self, path: &str, body: Option<&Value>) -> Option<Res<Value>> {
        // The file also stays behind when a run ends without warning.
        let address = std::fs::read_to_string(self.dir.join(ADDRESS)).ok()?;
        // Agents can write there, and must not send this process to other computers.
        let address = Some(address).filter(|address| address.starts_with("http://localhost:"))?;
        http::ask(&address, path, body)
    }

    pub fn live(&self) -> bool {
        matches!(self.ask("alive", None), Some(Ok(_)))
    }

    /// Waits until a new process answers.
    pub fn wait(&self) {
        let until = Instant::now() + Duration::from_secs(10);
        while !self.live() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Everything a page shows of a run that is not at work.
    pub fn record(&self) -> Res<Value> {
        let state = self.state()?;
        let agents = state["agents"].as_object().into_iter().flatten().map(|(id, agent)| {
            json!({"id": id, "parent": agent["parent"], "depth": agent["depth"], "status": ""})
        });
        let agents: Vec<_> = agents.collect();
        Ok(run::shown(&state, false, &agents, &state["usage"]))
    }

    /// A line for lists of runs.
    pub fn summary(&self) -> Res<Value> {
        let state = self.state()?;
        let now = self.ask("alive", None).and_then(Res::ok);
        let changed = self.dir.join("state.json").metadata().and_then(|file| file.modified());
        let changed = changed.ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok());
        Ok(json!({
            "id": self.id,
            "task": one_line(&text(&state["task"]), 200),
            "phase": state["phase"],
            "outcome": state["outcome"]["kind"],
            "live": now.is_some(),
            "asks": now.is_some_and(|now| !now["request"].is_null()),
            "changed": changed.unwrap_or_default().as_secs(),
        }))
    }

    /// Leaves a message. The run reads it while it works, or when it is resumed.
    pub fn send(&self, message: &str) -> Res<()> {
        let folder = self.dir.join("inbox");
        std::fs::create_dir_all(&folder).map_err(ctx(folder.display()))?;
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let name = format!("{:020}-{}", since.as_nanos(), std::process::id());
        // Renamed at the end, so that nobody reads half of it.
        let fresh = folder.join(format!("{name}.tmp"));
        std::fs::write(&fresh, message).map_err(ctx(fresh.display()))?;
        std::fs::rename(&fresh, folder.join(format!("{name}.txt"))).map_err(ctx(fresh.display()))
    }

    pub fn stop(&self, root: &Path) -> Res<()> {
        match self.ask("stop", Some(&json!({}))) {
            Some(answer) => answer.map(drop),
            None => docker::stop(root, self.id),
        }
    }

    pub fn delete(&self, root: &Path) -> Res<()> {
        if self.live() {
            return Err("stop the run first".into());
        }
        docker::remove(root, self.id)?;
        std::fs::remove_dir_all(&self.dir).map_err(ctx(self.dir.display()))
    }

    /// Where a run in the background without Docker writes to.
    pub fn output(&self) -> Res<std::fs::File> {
        let path = self.dir.join(OUTPUT);
        std::fs::File::create(&path).map_err(ctx(path.display()))
    }

    /// Prints what the run has printed, and goes on until it ends or the user leaves.
    pub fn logs(&self, root: &Path) -> Res<ExitCode> {
        if let Some(name) = docker::container(root, self.id) {
            return docker::follow(root, self, &name);
        }
        let mut file = std::fs::File::open(self.dir.join(OUTPUT)).map_err(
            |_| "this run has left no output; --transcript shows the conversation of an agent",
        )?;
        sys::catch_interrupts();
        let mut at = 0;
        loop {
            // Asked first, so that nothing written before the end is missed.
            let live = self.live();
            let mut part = Vec::new();
            file.seek(SeekFrom::Start(at)).map_err(ctx("output"))?;
            at += file.read_to_end(&mut part).map_err(ctx("output"))? as u64;
            let _ = std::io::stderr().write_all(&part);
            if !live || sys::interrupted() {
                return Ok(ExitCode::SUCCESS);
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    }
}

/// How a run is called where people choose one.
pub fn status_name(summary: &Value) -> &str {
    let phase = summary["phase"].as_str().unwrap_or("");
    match (summary["live"] == true, phase) {
        (true, _) if summary["asks"] == true => "needs you",
        (true, _) => "at work",
        (_, "done") => "accepted",
        (_, "rejected") => "rejected",
        _ => "stopped",
    }
}

pub fn print_all(root: &Path) -> Res<ExitCode> {
    let runs = all(root);
    if runs.is_empty() {
        return Err("there is no run in this folder".into());
    }
    println!("{:>4}  {:<10} TASK", "ID", "STATE");
    for run in runs {
        let Ok(summary) = run.summary() else { continue };
        let task = text(&summary["task"]);
        let room = ui::width().saturating_sub(18).max(20);
        println!("{:>4}  {:<10} {}", run.id, status_name(&summary), one_line(&task, room));
    }
    Ok(ExitCode::SUCCESS)
}
