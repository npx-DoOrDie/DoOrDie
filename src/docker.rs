//! Runs doordie in a container, so that agents reach one folder and nothing else of the disk.

use crate::config::Config;
use crate::crypto::random_token;
use crate::llm::VERSION;
use crate::runs::Run;
use crate::util::{Res, ctx, text};
use crate::{http, sys, ui};
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{IsTerminal, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

const LABEL: &str = "doordie.folder";
const RUN: &str = "doordie.run";
/// Set in the image. Tells that this process is the one inside.
const INSIDE: &str = "DOORDIE_CONTAINER";
/// Tells the container that someone watches its output and can answer.
pub const ATTENDED: &str = "DOORDIE_ATTENDED";
/// Port and token at which the run in the container answers. Set by the doordie outside.
pub const WEB: &str = "DOORDIE_WEB";
/// The folder as the user knows it; inside it is always the same.
pub const FOLDER: &str = "DOORDIE_FOLDER";

/// Whether the doordie outside has started this one, and has checked and shown everything.
pub fn started_by_us() -> bool {
    std::env::var_os(FOLDER).is_some()
}

/// The name of the working folder on the user's computer.
pub fn folder(root: &Path) -> String {
    std::env::var(FOLDER).unwrap_or_else(|_| root.display().to_string())
}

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

const NOT_INSTALLED: &str = "Docker is not installed";

/// Why Docker can't be used, if so.
pub fn trouble() -> Option<&'static str> {
    if !sys::on_path("docker") {
        return Some(NOT_INSTALLED);
    }
    let running = output(&["version", "--format", "{{.Server.Version}}"]);
    running.is_err().then_some("Docker is not running")
}

struct Container {
    name: String,
    run: u64,
    ended: bool,
}

fn containers(root: &Path) -> Vec<Container> {
    if inside() || !sys::on_path("docker") {
        return Vec::new();
    }
    let filter = format!("label={LABEL}={}", root.display());
    let format = format!("{{{{.Names}}}} {{{{.State}}}} {{{{.Label \"{RUN}\"}}}}");
    let found = output(&["ps", "-a", "--filter", &filter, "--format", &format]).unwrap_or_default();
    let parse = |line: &str| {
        let mut words = line.split(' ');
        let (name, state) = (words.next()?.to_string(), words.next()?);
        let run = words.next()?.parse().ok()?;
        Some(Container { name, run, ended: ["exited", "dead"].contains(&state) })
    };
    found.lines().filter_map(parse).collect()
}

/// The container of a run, whether or not it is at work.
pub fn container(root: &Path, run: u64) -> Option<String> {
    containers(root).into_iter().find(|found| found.run == run).map(|found| found.name)
}

/// Whether the container of a run has not ended yet.
pub fn working(root: &Path, run: u64) -> bool {
    containers(root).iter().any(|found| found.run == run && !found.ended)
}

/// One name for each run, so that Docker itself refuses to do it twice.
fn container_name(root: &Path, run: u64) -> String {
    let folder = root.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    let folder = folder.replace(|c: char| !c.is_ascii_alphanumeric(), "-");
    let folder: String = folder.trim_matches('-').chars().take(30).collect();
    let mut hasher = DefaultHasher::new();
    root.hash(&mut hasher);
    format!("doordie-{folder}-{:06x}-{run}", hasher.finish() & 0xff_ffff)
}

/// Whether someone sits at a terminal here.
pub fn terminal() -> bool {
    std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
}

/// Whether someone can sign in: here, in the web client, or where the container was started.
pub fn attended() -> bool {
    std::env::var_os(ATTENDED).is_some() || terminal()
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

/// Whether a run can work in a container.
pub enum Ready {
    /// With this image.
    Yes(String),
    /// The user prefers to go on without one.
    Without,
    Quit,
}

pub fn prepare(config: &Config) -> Res<Ready> {
    while let Some(trouble) = trouble() {
        match without(trouble)? {
            Choice::Again => {}
            Choice::Without => return Ok(Ready::Without),
            Choice::Quit => return Ok(Ready::Quit),
        }
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    if home.is_some_and(|home| Path::new(&home).starts_with(&config.root)) {
        ui::warn(
            "The agents can reach your whole home folder; better start in a folder of its own",
        );
    }
    let image = Some(text(config.get("docker_image"))).filter(|image| !image.is_empty());
    let image = image.unwrap_or_else(|| format!("richage/doordie:{VERSION}"));
    download(&image)?;
    Ok(Ready::Yes(image))
}

/// Starts a run in a container and returns the name of that. `outside` has the variables that do
/// not come from `.env`.
pub fn start(
    config: &Config,
    outside: &HashSet<String>,
    run: &Run,
    image: &str,
    args: &[String],
    detach: bool,
) -> Res<String> {
    let root = &config.root;
    for old in containers(root).iter().filter(|old| old.ended || old.run == run.id) {
        // Its conversations are in the folder; only the container goes. A second start of the
        // same run fails here, because Docker does not remove what is at work.
        let removed = output(&["rm", &old.name]);
        // Another start may have removed an old one first.
        if old.run == run.id {
            removed?;
        }
    }
    let name = container_name(root, run.id);
    let label = format!("{LABEL}={}", root.display());
    let number = format!("{RUN}={}", run.id);
    let volume = format!("{}:/work", root.display());
    let mut command = docker(&["run", "-d", "--name", &name]);
    command.args(["--label", &label, "--label", &number, "-v", &volume]);
    command.args(["-e", &format!("{FOLDER}={}", root.display())]);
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
    command.args(["-e", &format!("{}={}", ui::COLUMNS, ui::width())]);
    // The container has no terminal, but typed lines reach it through the folder of the run.
    // Whoever only starts it in the background from a terminal has left.
    if std::env::var_os(ATTENDED).is_some() || (!detach && terminal()) {
        command.args(["-e", &format!("{ATTENDED}=1")]);
    }
    // Published for this computer only. The number is the same on both sides, because it is a
    // part of the address at which a sign-in ends.
    let publish = |port: u16| ["-p".to_string(), format!("127.0.0.1:{port}:{port}")];
    let (port, token) = (http::free_port(root)?, random_token()?);
    command.args(publish(port)).args(["-e", WEB]);
    command.env(WEB, format!("{port}:{token}"));
    for port in config.callback_ports() {
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            command.args(publish(port));
        }
    }
    let started = command.arg(image).args(args).output().map_err(ctx("docker"))?;
    if !started.status.success() {
        let _ = output(&["rm", &name]);
        let error = String::from_utf8_lossy(&started.stderr);
        return Err(format!("Docker could not start the container: {}", error.trim()));
    }
    run.publish(&http::address(port, &token))?;
    Ok(name)
}

/// Gets the image unless it is there. Docker's own progress would bury everything else.
fn download(image: &str) -> Res<()> {
    if output(&["image", "inspect", "--format", "{{.Id}}", image]).is_ok() {
        return Ok(());
    }
    let step = ui::step(&format!("Downloading {image}; this is needed only once"));
    let done = output(&["pull", "--quiet", image]);
    drop(step);
    done.map_err(|error| format!("the image {image} can't be downloaded: {error}"))?;
    ui::success(&format!("Downloaded {image}"));
    Ok(())
}

enum Choice {
    Again,
    Without,
    Quit,
}

/// Lets the user decide. Nobody is moved out of the container without knowing.
fn without(trouble: &str) -> Res<Choice> {
    if !terminal() {
        return Err(format!("{trouble}; use --no-docker to run without it"));
    }
    ui::answer(trouble);
    let missing = trouble == NOT_INSTALLED;
    let advice = if missing {
        "Install Docker from https://docs.docker.com/get-docker/, start it and try again"
    } else {
        "Start Docker, wait until it is ready and try again"
    };
    eprintln!(
        "\n  Docker keeps the agents in this folder. Without it, they can read, change and delete\n  \
         everything that you can on this computer.\n\n  \
         1  {advice}\n  \
         2  Run without Docker this time\n  \
         3  Quit\n"
    );
    loop {
        eprint!("  Your choice [1]: ");
        let _ = std::io::stderr().flush();
        let mut answer = String::new();
        let read = std::io::stdin().read_line(&mut answer).map_err(ctx("standard input"))?;
        return Ok(match answer.trim() {
            _ if read == 0 => Choice::Quit,
            "" | "1" => Choice::Again,
            "2" => {
                ui::hint("To always do this, set \"docker\": false in .agents/doordie.json");
                Choice::Without
            }
            "3" | "q" => Choice::Quit,
            _ => continue,
        });
    }
}

/// Shows a container's output until it ends or the user leaves.
pub fn follow(root: &Path, run: &Run, name: &str) -> Res<ExitCode> {
    let terminal = terminal();
    sys::catch_interrupts();
    let mut logs = docker(&["logs", "-f", name]).spawn().map_err(ctx("docker"))?;
    while !sys::interrupted() && logs.try_wait().map_err(ctx("docker"))?.is_none() {
        std::thread::sleep(Duration::from_millis(100));
    }
    if sys::interrupted() {
        let _ = logs.kill();
        let _ = logs.wait();
        if working(root, run.id) {
            if terminal {
                ui::background(run.id);
            } else {
                // A script that is stopped does not expect to leave something behind.
                output(&["stop", name])?;
            }
        }
        return Ok(ExitCode::from(if terminal { 0 } else { 4 }));
    }
    let code = output(&["wait", name])?;
    Ok(ExitCode::from(code.parse::<u8>().unwrap_or(1)))
}

pub fn stop(root: &Path, run: u64) -> Res<()> {
    let mut all = containers(root).into_iter();
    let found = all.find(|found| found.run == run && !found.ended);
    let name = found.ok_or(format!("run {run} is not at work"))?.name;
    output(&["stop", &name]).map(drop)
}

/// Removes the container of a run that is not at work, if there is one.
pub fn remove(root: &Path, run: u64) -> Res<()> {
    match container(root, run) {
        Some(name) => output(&["rm", &name]).map(drop),
        None => Ok(()),
    }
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
        let name = container_name(Path::new("/a/My Shop!"), 2);
        assert!(name.starts_with("doordie-my-shop-"), "{name}");
        assert!(name.ends_with("-2"), "{name}");
        assert_ne!(name, container_name(Path::new("/b/My Shop!"), 2));
        assert!(container_name(Path::new("/"), 1).starts_with("doordie--"));
    }
}
