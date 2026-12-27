//! Runs doordie in a container, so that agents reach one folder and nothing else of the disk.

use crate::config::Config;
use crate::llm::VERSION;
use crate::util::{Res, ctx, text};
use crate::{sys, ui};
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

const LABEL: &str = "doordie.folder";
/// Set in the image. Tells that this process is the one inside.
const INSIDE: &str = "DOORDIE_CONTAINER";
/// Tells the container that someone watches its output and can answer.
pub const ATTENDED: &str = "DOORDIE_ATTENDED";

/// Whether this is a container already, ours or another one.
pub fn inside() -> bool {
    std::env::var_os(INSIDE).is_some()
        || ["/.dockerenv", "/run/.containerenv"].iter().any(|path| Path::new(path).exists())
}

fn docker(args: &[&str]) -> Command {
    let mut command = Command::new("docker");
    command.args(args).stdin(Stdio::null());
    command
}

/// The output of a docker command, or what it complained about.
fn output(args: &[&str]) -> Res<String> {
    let output = docker(args).output().map_err(ctx("docker"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Why Docker can't be used, if so.
fn trouble() -> Option<&'static str> {
    if !sys::on_path("docker") {
        return Some("Docker is not installed");
    }
    let running = output(&["version", "--format", "{{.Server.Version}}"]);
    running.is_err().then_some("Docker is not running")
}

/// The containers of a folder: name, and whether it is at work.
fn containers(root: &Path) -> Vec<(String, bool)> {
    if inside() || !sys::on_path("docker") {
        return Vec::new();
    }
    let filter = format!("label={LABEL}={}", root.display());
    let format = "{{.Names}} {{.State}}";
    let found = output(&["ps", "-a", "--filter", &filter, "--format", format]).unwrap_or_default();
    let split = |line: &str| {
        let (name, state) = line.split_once(' ')?;
        Some((name.to_string(), ["running", "paused", "restarting"].contains(&state)))
    };
    found.lines().filter_map(split).collect()
}

pub fn running(root: &Path) -> Option<String> {
    containers(root).into_iter().find(|(_, running)| *running).map(|(name, _)| name)
}

/// One name per folder, so that Docker itself refuses a second run.
fn container_name(root: &Path) -> String {
    let folder = root.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    let folder = folder.replace(|c: char| !c.is_ascii_alphanumeric(), "-");
    let folder: String = folder.trim_matches('-').chars().take(30).collect();
    let mut hasher = DefaultHasher::new();
    root.hash(&mut hasher);
    format!("doordie-{folder}-{:06x}", hasher.finish() & 0xff_ffff)
}

/// Whether someone can answer questions: here, or at the terminal that started the container.
pub fn attended() -> bool {
    std::env::var_os(ATTENDED).is_some()
        || (std::io::stdin().is_terminal() && std::io::stderr().is_terminal())
}

/// An address on this computer as the container sees it.
fn from_inside(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let end = rest.find('/').unwrap_or(rest.len());
    let (host, path) = rest.split_at(end);
    let (name, port) = match host.strip_prefix("[::1]") {
        Some(port) => ("localhost", port),
        None => host.split_at(host.find(':').unwrap_or(host.len())),
    };
    let local = ["localhost", "127.0.0.1", "0.0.0.0"].contains(&name);
    local.then(|| format!("{scheme}://host.docker.internal{port}{path}"))
}

/// What to do about a run that should work in a container.
pub enum Start {
    /// It has started there and this is how it ended, or that nobody waits for it.
    Done(ExitCode),
    /// The user prefers to go on without one.
    Without,
}

/// Starts the run in a container. `outside` has the variables that do not come from `.env`.
pub fn start(
    config: &Config,
    outside: &HashSet<String>,
    args: &[String],
    detach: bool,
) -> Res<Start> {
    if let Some(trouble) = trouble() {
        return without(trouble);
    }
    let root = &config.root;
    for (name, running) in containers(root) {
        if running {
            return Err(format!(
                "a run is at work in this folder already ({name}); see --logs, --send and --stop"
            ));
        }
        // Its conversations are in the folder; only the container goes.
        output(&["rm", &name])?;
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    if home.is_some_and(|home| Path::new(&home).starts_with(root)) {
        ui::warn(
            "The agents can reach your whole home folder; better start in a folder of its own",
        );
    }
    let image = Some(text(config.get("docker_image"))).filter(|image| !image.is_empty());
    let image = image.unwrap_or_else(|| format!("richage/doordie:{VERSION}"));
    let name = container_name(root);
    let label = format!("{LABEL}={}", root.display());
    let volume = format!("{}:/work", root.display());
    let mut command = docker(&["run", "-d", "--name", &name, "--label", &label, "-v", &volume]);
    // Only names: the values would be visible in the list of processes.
    for name in config.variables().iter().filter(|name| outside.contains(*name)) {
        command.args(["-e", name]);
    }
    if let Some(url) = std::env::var("OPENAI_BASE_URL").ok().and_then(|url| from_inside(&url)) {
        command.args(["-e", &format!("OPENAI_BASE_URL={url}")]);
        command.args(["--add-host", "host.docker.internal:host-gateway"]);
    }
    if ui::color() {
        command.args(["-e", "DOORDIE_COLOR=1"]);
    }
    // The container has no terminal, but typed lines reach it through `--send`.
    if !detach && attended() {
        command.args(["-e", &format!("{ATTENDED}=1")]);
    }
    // Docker reports a download on standard error; its output is the ID.
    let started = command.arg(&image).args(args).stdout(Stdio::null()).status();
    if !started.map_err(ctx("docker"))?.success() {
        let _ = output(&["rm", &name]);
        return without("Docker could not start the container");
    }
    ui::status(&format!("Works in Docker and reaches only {}", root.display()));
    if detach {
        ui::status(HINT);
        return Ok(Start::Done(ExitCode::SUCCESS));
    }
    follow(root, &name).map(Start::Done)
}

const HINT: &str = "The run goes on in the background. See --logs, --status, --send and --stop";

/// Lets the user decide. Nobody is moved out of the container without knowing.
fn without(trouble: &str) -> Res<Start> {
    if !attended() {
        return Err(format!("{trouble}; use --no-docker to run without it"));
    }
    eprint!(
        "{trouble}. In Docker, agents reach only this folder. Without it, they work with all your rights.\n\
         Run without Docker this time? [y/N] "
    );
    let _ = std::io::stderr().flush();
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer).map_err(ctx("standard input"))?;
    if ["y", "yes"].contains(&&*answer.trim().to_lowercase()) {
        ui::status("To always run without Docker, set \"docker\": false in .agents/doordie.json");
        return Ok(Start::Without);
    }
    ui::status("Nothing was started. Get Docker at https://docs.docker.com/get-docker/");
    Ok(Start::Done(ExitCode::from(1)))
}

/// Shows a container's output until it ends or the user leaves. Typed lines go to the lead.
fn follow(root: &Path, name: &str) -> Res<ExitCode> {
    let attended = attended();
    let works = running(root).as_deref() == Some(name);
    if attended && works {
        ui::status("Type a message to the lead, or press Ctrl+C to leave; the run goes on");
        let name = name.to_string();
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                if !line.trim().is_empty()
                    && let Err(error) = output(&["exec", &name, "doordie", "--send", "--", &line])
                {
                    ui::warn(&error);
                }
            }
        });
    }
    sys::catch_interrupts();
    let mut logs = docker(&["logs", "-f", name]).spawn().map_err(ctx("docker"))?;
    while !sys::interrupted() && logs.try_wait().map_err(ctx("docker"))?.is_none() {
        std::thread::sleep(Duration::from_millis(100));
    }
    if sys::interrupted() {
        let _ = logs.kill();
        let _ = logs.wait();
        if running(root).as_deref() == Some(name) {
            if attended {
                ui::status(HINT);
            } else {
                // A script that is stopped does not expect to leave something behind.
                output(&["stop", name])?;
            }
        }
        return Ok(ExitCode::from(if attended { 0 } else { 4 }));
    }
    let code = output(&["wait", name])?;
    Ok(ExitCode::from(code.parse::<u8>().unwrap_or(1)))
}

/// The output of the run in this folder, from its beginning.
pub fn logs(root: &Path) -> Res<ExitCode> {
    let all = containers(root);
    let latest = all.iter().find(|(_, running)| *running).or(all.first());
    let (name, _) = latest.ok_or(
        "no run in Docker belongs to this folder; --transcript shows the conversation of an agent",
    )?;
    follow(root, name)
}

pub fn stop(root: &Path) -> Res<ExitCode> {
    let name = running(root).ok_or("no run in Docker is at work in this folder")?;
    output(&["stop", &name])?;
    ui::status("Stopped. Go on with: doordie --resume");
    Ok(ExitCode::SUCCESS)
}

/// Lets the doordie in the container answer: on Linux its files belong to another user.
pub fn relay(name: &str, args: &[&str]) -> Res<ExitCode> {
    let status = docker(&["exec", name, "doordie"]).args(args).status().map_err(ctx("docker"))?;
    Ok(ExitCode::from(status.code().unwrap_or(1) as u8))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_local_servers_from_inside() {
        let inside = |url| from_inside(url).unwrap_or_default();
        assert_eq!(inside("http://localhost:11434/v1"), "http://host.docker.internal:11434/v1");
        assert_eq!(inside("http://127.0.0.1"), "http://host.docker.internal");
        assert_eq!(inside("http://[::1]:80/v1"), "http://host.docker.internal:80/v1");
        assert_eq!(inside("https://localhost.example.com/v1"), "");
        assert_eq!(inside("https://openrouter.ai/api/v1"), "");
    }

    #[test]
    fn names_containers_after_folders() {
        let name = container_name(Path::new("/a/My Shop!"));
        assert!(name.starts_with("doordie-my-shop-"), "{name}");
        assert_ne!(name, container_name(Path::new("/b/My Shop!")));
        assert!(container_name(Path::new("/")).starts_with("doordie--"));
    }
}
