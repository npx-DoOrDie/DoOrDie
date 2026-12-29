//! Runs doordie in a container, so that agents reach one folder and nothing else of the disk.

use crate::config::Config;
use crate::crypto::random_token;
use crate::llm::VERSION;
use crate::util::{Res, ctx, text};
use crate::{sys, ui, web};
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, IsTerminal, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

const LABEL: &str = "doordie.folder";
/// Set in the image. Tells that this process is the one inside.
const INSIDE: &str = "DOORDIE_CONTAINER";
/// Tells the container that someone watches its output and can answer.
pub const ATTENDED: &str = "DOORDIE_ATTENDED";
/// Port and token of the page that the container serves. Set by the doordie outside.
pub const WEB: &str = "DOORDIE_WEB";
/// The folder as the user knows it; inside it is always the same.
const FOLDER: &str = "DOORDIE_FOLDER";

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
fn trouble() -> Option<&'static str> {
    if !sys::on_path("docker") {
        return Some(NOT_INSTALLED);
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

/// Two runs in one folder would get in each other's way.
pub fn refuse_second(root: &Path) -> Res<()> {
    match running(root) {
        None => Ok(()),
        Some(name) => Err(format!(
            "a run is at work in this folder already ({name}); see --web, --logs, --send and --stop"
        )),
    }
}

/// Starts the run in a container. `outside` has the variables that do not come from `.env`.
pub fn start(
    config: &Config,
    outside: &HashSet<String>,
    args: &[String],
    detach: bool,
    open: bool,
) -> Res<Start> {
    while let Some(trouble) = trouble() {
        match without(trouble)? {
            Choice::Again => {}
            Choice::Without => return Ok(Start::Without),
            Choice::Quit => return Ok(Start::Done(ExitCode::from(1))),
        }
    }
    let root = &config.root;
    refuse_second(root)?;
    for (name, _) in containers(root) {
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
    download(&image)?;

    let name = container_name(root);
    let label = format!("{LABEL}={}", root.display());
    let volume = format!("{}:/work", root.display());
    let mut command = docker(&["run", "-d", "--name", &name, "--label", &label, "-v", &volume]);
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
    // The container has no terminal, but typed lines reach it through `--send`.
    if !detach && attended() {
        command.args(["-e", &format!("{ATTENDED}=1")]);
    }
    // Published for this computer only. The number is the same on both sides, because it is a
    // part of the address at which a sign-in ends.
    let publish = |port: u16| ["-p".to_string(), format!("127.0.0.1:{port}:{port}")];
    if config.get("web") != false {
        let port = web::free_port(root)?;
        command.args(publish(port)).args(["-e", WEB]);
        command.env(WEB, format!("{port}:{}", random_token()?));
    }
    for port in config.callback_ports() {
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            command.args(publish(port));
        }
    }
    let started = command.arg(&image).args(args).output().map_err(ctx("docker"))?;
    if !started.status.success() {
        let _ = output(&["rm", &name]);
        let error = String::from_utf8_lossy(&started.stderr);
        return Err(format!("Docker could not start the container: {}", error.trim()));
    }
    ui::success("Works in Docker, in the background");
    if open && let Some(page) = page(&name) {
        web::wait_for(&page);
        web::open(&page);
    }
    if detach {
        show_page(&name);
        ui::hint(HINT);
        return Ok(Start::Done(ExitCode::SUCCESS));
    }
    follow(root, &name).map(Start::Done)
}

const HINT: &str = "The run goes on in the background. See --web, --logs, --status and --stop";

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

/// The address of the page that a container serves.
pub fn page(name: &str) -> Option<String> {
    let format = "{{range .Config.Env}}{{println .}}{{end}}";
    let variables = output(&["inspect", "--format", format, name]).ok()?;
    let given = variables.lines().find_map(|line| line.strip_prefix(WEB)?.strip_prefix('='))?;
    let (port, token) = given.split_once(':')?;
    Some(web::address(port, token))
}

fn show_page(name: &str) -> Option<String> {
    let page = page(name)?;
    ui::page(&page);
    Some(page)
}

enum Choice {
    Again,
    Without,
    Quit,
}

/// Lets the user decide. Nobody is moved out of the container without knowing.
fn without(trouble: &str) -> Res<Choice> {
    if !attended() {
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

const TYPE: &str = "Press Enter to open it, or type a message for the lead and press Enter.\n\
                    Ctrl+C leaves; the run goes on.\n";

/// Shows a container's output until it ends or the user leaves. Typed lines go to the lead.
fn follow(root: &Path, name: &str) -> Res<ExitCode> {
    let attended = attended();
    let works = running(root).as_deref() == Some(name);
    if attended && works {
        let page = show_page(name);
        ui::hint(TYPE);
        let name = name.to_string();
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                if line.trim().is_empty() {
                    if let Some(page) = &page {
                        web::open(page);
                    }
                } else if let Err(error) =
                    output(&["exec", &name, "doordie", "--send", "--", &line])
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
