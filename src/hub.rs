//! The server of the web client: one for each user, for the runs of all folders.
//!
//! It works in the background and outlives the terminal, so that runs can be started and resumed
//! in the browser and in the desktop app. It starts them with the same command line that people
//! use, and it leaves when nobody needs it.

use crate::config::{self, Config};
use crate::http::{self, Request, respond, respond_api};
use crate::llm::{self, VERSION};
use crate::runs::{self, Run};
use crate::util::{Res, ctx, lock, now, text};
use crate::{crypto, docker, events, files, oauth, sys};
use serde_json::{Value, json};
use std::fs::File;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const HTML: &str = include_str!("web/index.html");
const CSS: &str = include_str!("web/app.css");
const JS: &str = include_str!("web/app.js");
const ICON: &str = include_str!("web/icon.svg");
/// Bytes of the record of a run that one answer contains.
const PART: u64 = 512 << 10;
/// Seconds without any request after which the server leaves if no run is at work.
const IDLE: u64 = 900;
/// Another place for what belongs to the user and not to a folder.
const HOME: &str = "DOORDIE_HOME";
/// What the settings of the web client contain.
const SETTINGS: [&str; 3] = ["OPENAI_API_KEY", "OPENAI_BASE_URL", "OPENAI_MODEL"];

static TOKEN: OnceLock<String> = OnceLock::new();
static SEEN: AtomicU64 = AtomicU64::new(0);
static LEAVE: AtomicBool = AtomicBool::new(false);

fn user_folder() -> Res<PathBuf> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    home.map(PathBuf::from).ok_or("there is no home folder".into())
}

/// `~/.doordie`, which only the user can read.
fn home() -> Res<PathBuf> {
    let dir = match std::env::var_os(HOME) {
        Some(dir) => PathBuf::from(dir),
        None => user_folder()?.join(".doordie"),
    };
    std::fs::create_dir_all(&dir).map_err(ctx(dir.display()))?;
    sys::make_private(&dir).map_err(ctx(dir.display()))?;
    Ok(dir)
}

/// The key, address and model for folders that have no `.env` of their own.
pub fn settings() -> Res<PathBuf> {
    Ok(home()?.join(".env"))
}

/// Shows the runs of this folder in the web client from now on.
pub fn remember(root: &Path) -> Res<()> {
    let folders = home()?.join("folders");
    std::fs::create_dir_all(&folders).map_err(ctx(folders.display()))?;
    let mut hasher = DefaultHasher::new();
    root.hash(&mut hasher);
    // One file for each, so that processes do not overwrite what others add.
    let file = folders.join(format!("{:016x}", hasher.finish()));
    std::fs::write(&file, root.display().to_string()).map_err(ctx(file.display()))
}

fn folders() -> Vec<PathBuf> {
    let Ok(home) = home() else { return Vec::new() };
    let files = std::fs::read_dir(home.join("folders")).into_iter().flatten().flatten();
    let read = files.filter_map(|file| std::fs::read_to_string(file.path()).ok());
    let mut folders: Vec<_> = read.map(PathBuf::from).filter(|path| path.is_dir()).collect();
    folders.sort();
    folders
}

fn version_of(name: &str) -> Vec<u64> {
    name.split(['.', '-']).filter_map(|part| part.parse().ok()).collect()
}

/// The address of the server, which is started unless it is there.
pub fn ensure() -> Res<String> {
    if docker::inside() {
        return Err("the web client works outside of containers only".into());
    }
    let home = home()?;
    let find = || {
        let address = std::fs::read_to_string(home.join("address")).ok()?;
        let answer = http::ask(&address, "alive", None)?.ok()?;
        Some((address, version_of(&text(&answer["version"]))))
    };
    if let Some((address, version)) = find() {
        // A newer one also serves this version, as they share nothing but files.
        if version >= version_of(VERSION) {
            return Ok(address);
        }
        http::ask(&address, "quit", Some(&json!({})));
    }
    let program = std::env::current_exe().map_err(ctx("doordie"))?;
    let mut command = Command::new(program);
    command.arg("--hub").current_dir(&home);
    // They belong to one folder, and the server is there for all.
    for name in config::loaded() {
        command.env_remove(name);
    }
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    sys::detach(&mut command);
    command.spawn().map_err(ctx("the server of the web client"))?;
    let until = Instant::now() + Duration::from_secs(15);
    while Instant::now() < until {
        if let Some((address, version)) = find()
            && version >= version_of(VERSION)
        {
            return Ok(address);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err("the server of the web client does not start".into())
}

/// Stops the runs of all folders, and returns when they have saved their state and ended.
pub fn stop_all() -> Res<usize> {
    let stop = |root: &Path, run: &Run| {
        run.stop(root)?;
        let until = Instant::now() + Duration::from_secs(20);
        // The container ends a moment after the run in it has saved its state.
        while run.live() || docker::working(root, run.id) {
            if Instant::now() > until {
                // A container can be ended from outside if the run in it does not react.
                return docker::stop(root, run.id);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    };
    let folders = folders();
    let all =
        folders.iter().flat_map(|root| runs::all(root).into_iter().map(move |run| (root, run)));
    let stopped: Vec<Res<()>> = std::thread::scope(|scope| {
        let threads: Vec<_> = all
            .filter(|(_, run)| run.live())
            .map(|(root, run)| {
                scope.spawn(move || {
                    let folder = root.display();
                    stop(root, &run).map_err(ctx(format!("run {} in {folder}", run.id)))
                })
            })
            .collect();
        threads.into_iter().filter_map(|thread| thread.join().ok()).collect()
    });
    let count = stopped.len();
    stopped.into_iter().collect::<Res<()>>().map(|()| count)
}

/// Stops everything that works in the background: all runs, and then the server.
pub fn quit() -> Res<usize> {
    let count = stop_all()?;
    if let Ok(address) = std::fs::read_to_string(home()?.join("address")) {
        http::ask(&address, "quit", Some(&json!({})));
    }
    Ok(count)
}

/// The address of the web client, opened at a folder or at one of its runs.
pub fn page(root: &Path, id: Option<u64>) -> Res<String> {
    let folder = oauth::encode(&root.display().to_string());
    let id = id.map(|id| format!("&id={id}")).unwrap_or_default();
    Ok(format!("{}&folder={folder}{id}", ensure()?))
}

/// Does the work of the server until nobody needs it.
pub fn serve() -> Res<ExitCode> {
    let home = home()?;
    let lock_file = File::create(home.join("lock")).map_err(ctx("lock"))?;
    let until = Instant::now() + Duration::from_secs(5);
    while lock_file.try_lock().is_err() {
        // An older one may be about to leave. Otherwise there is one already.
        if Instant::now() > until {
            return Ok(ExitCode::SUCCESS);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // The same address as before, so that open pages go on.
    let file = home.join("address");
    let before = std::fs::read_to_string(&file).unwrap_or_default();
    let token = match before.split_once('#') {
        Some((_, token)) if token.len() > 20 => token.to_string(),
        _ => crypto::random_token()?,
    };
    let port = http::free_port(&home)?;
    let address = http::address(port, &token);
    let _ = TOKEN.set(token);
    SEEN.store(now(), Ordering::Relaxed);
    http::listen("127.0.0.1", port, answer)?;
    std::fs::write(&file, address).map_err(ctx(file.display()))?;
    sys::make_private(&file).map_err(ctx(file.display()))?;
    while !LEAVE.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(100));
        if now().saturating_sub(SEEN.load(Ordering::Relaxed)) > IDLE {
            if !folders().iter().flat_map(|root| runs::all(root)).any(|run| run.live()) {
                break;
            }
            SEEN.store(now(), Ordering::Relaxed);
        }
    }
    // Lets the last answer get out.
    std::thread::sleep(Duration::from_millis(100));
    Ok(ExitCode::SUCCESS)
}

fn answer(stream: TcpStream) {
    let Some(request) = Request::read(&stream) else {
        return respond(stream, "400 Bad Request", "text/plain", "Bad request.");
    };
    if !request.local() {
        return respond(stream, "403 Forbidden", "text/plain", "Open this page as localhost.");
    }
    let (kind, content) = match &*request.path {
        "/" => ("text/html", HTML),
        "/app.css" => ("text/css", CSS),
        "/app.js" => ("text/javascript", JS),
        "/icon.svg" => ("image/svg+xml", ICON),
        path if path.starts_with("/api/") => {
            let token = TOKEN.get().map_or("", String::as_str);
            return respond_api(stream, &request, token, || {
                SEEN.store(now(), Ordering::Relaxed);
                handle(&request)
            });
        }
        _ => return respond(stream, "404 Not Found", "text/plain", "Nothing here."),
    };
    respond(stream, "200 OK", kind, content);
}

fn handle(request: &Request) -> Res<Value> {
    let body = request.json()?;
    match (request.post(), &request.path["/api/".len()..]) {
        (false, "alive") => Ok(json!({"version": VERSION})),
        (true, "quit") => {
            LEAVE.store(true, Ordering::Relaxed);
            Ok(json!({}))
        }
        (true, "stop_all") => stop_all().map(|count| json!({"stopped": count})),
        (false, "hub") => Ok(overview()),
        (false, "setup") => setup(&folder(&text(&json!(request.value("folder"))))?),
        (true, "setup") => save_settings(&body),
        (false, "folders") => browse(request.value("path")),
        (true, "folders") => {
            let name = text(&body["name"]);
            if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\', ':']) {
                return Err("choose a name without / \\ : and without a dot at the start".into());
            }
            let path = Path::new(&text(&body["path"])).join(name);
            std::fs::create_dir(&path).map_err(ctx(path.display()))?;
            browse(Some(path.display().to_string()))
        }
        (true, "start") => {
            if text(&body["task"]).trim().is_empty() {
                return Err("the task is empty".into());
            }
            let root = folder(&text(&body["folder"]))?;
            // Only the default one can be missing.
            std::fs::create_dir_all(&root).map_err(ctx(root.display()))?;
            launch(&root, &[], &body)
        }
        (_, path) => {
            let root = folder(&request.need("folder")?)?;
            let id = request.need("id")?.parse().map_err(|_| "\"id\" is not a number")?;
            handle_run(&root, &runs::find(&root, id)?, path, request, &body)
        }
    }
}

/// Requests about one run. The run answers itself as long as it is at work.
fn handle_run(root: &Path, run: &Run, path: &str, request: &Request, body: &Value) -> Res<Value> {
    match (request.post(), path) {
        (false, "events") => {
            let number = |key: &str| request.value(key).and_then(|value| value.parse().ok());
            let part = match (number("after"), number("before")) {
                (Some(after), _) => events::Part::After(after),
                (None, Some(before)) => events::Part::Before(before),
                (None, None) => events::Part::Latest,
            };
            return events::read(&run.dir, &part, PART).map_err(ctx("events"));
        }
        (true, "resume") => {
            let id = run.id.to_string();
            return launch(root, &["--resume", "--id", &id], body);
        }
        (true, "delete") => return run.delete(root).map(|()| json!({})),
        (true, "stop") => return run.stop(root).map(|()| json!({})),
        _ => {}
    }
    let asked = format!("{path}?{}", request.query);
    if let Some(answer) = run.ask(&asked, request.post().then_some(body)) {
        return answer;
    }
    match path {
        "state" => run.record(),
        "files" | "file" => files::answer(&Config::load(root, &[])?, request, body),
        _ => Err("the run is not at work; resume it first".into()),
    }
}

/// Where tasks work if the user has not chosen a folder.
fn default_folder() -> Res<PathBuf> {
    Ok(user_folder()?.join("doordie"))
}

/// The folder that is meant by a request; none means the default.
fn folder(path: &str) -> Res<PathBuf> {
    let default = default_folder()?;
    let path = if path.is_empty() { default.clone() } else { PathBuf::from(path) };
    if path.is_absolute() && path.is_dir() {
        return sys::folder(&path).map_err(ctx(path.display()));
    }
    if path == default {
        return Ok(path);
    }
    Err(format!("{} is not a folder", path.display()))
}

fn overview() -> Value {
    let folders = folders();
    let summaries = std::thread::scope(|scope| {
        let threads: Vec<_> = folders
            .iter()
            .flat_map(|root| runs::all(root).into_iter().map(move |run| (root, run)))
            .map(|(root, run)| {
                // Only a run that has left an address is worth the wait.
                scope.spawn(move || {
                    let mut summary = run.summary().ok()?;
                    summary["folder"] = json!(root.display().to_string());
                    Some(summary)
                })
            })
            .collect();
        let done = threads.into_iter().filter_map(|thread| thread.join().ok().flatten());
        done.collect::<Vec<_>>()
    });
    let folders: Vec<_> = folders.iter().map(|root| root.display().to_string()).collect();
    json!({"version": VERSION, "folders": folders, "runs": summaries})
}

/// What a run in this folder would start with.
fn setup(root: &Path) -> Res<Value> {
    let config = Config::load(root, &[])?;
    let (own, users) = (config::read_env(&root.join(".env")), config::read_env(&settings()?));
    let find = |name: &str| {
        let among = |all: &[(String, String)]| {
            all.iter().find(|(key, value)| key == name && !value.is_empty()).map(|(_, v)| v.clone())
        };
        let environment = std::env::var(name).ok().filter(|value| !value.is_empty());
        environment
            .map(|value| (value, "environment"))
            .or_else(|| among(&own).map(|value| (value, "folder")))
            .or_else(|| among(&users).map(|value| (value, "settings")))
    };
    let mut settings = json!({});
    for name in SETTINGS {
        settings[name] = match find(name) {
            // The key stays here; the page only has to know that there is one.
            Some((_, from)) if name == "OPENAI_API_KEY" => json!({"from": from}),
            Some((value, from)) => json!({"value": value, "from": from}),
            None => Value::Null,
        };
    }
    let model = Some(text(config.get("model"))).filter(|model| !model.is_empty());
    let url = text(&settings["OPENAI_BASE_URL"]["value"]);
    let own_model = settings["OPENAI_MODEL"]["value"].as_str().map(str::to_string);
    let default = [String::new(), llm::DEFAULT_URL.into()].contains(&url);
    let default = default.then(|| llm::DEFAULT_MODEL.to_string());
    Ok(json!({
        "folder": root.display().to_string(),
        "settings": settings,
        "model": model.or(own_model).or(default),
        "url": llm::DEFAULT_URL,
        "keys": llm::DEFAULT_KEYS,
        "contained": config.get("docker") != false,
        "docker": docker::trouble(),
    }))
}

/// Writes the user's settings; an empty value removes one, and what is not given stays.
fn save_settings(body: &Value) -> Res<Value> {
    let file = settings()?;
    let mut lines = config::read_env(&file);
    for name in SETTINGS {
        let Some(value) = body[name].as_str().map(str::trim) else { continue };
        if value.contains(['"', '\n', '\r', '\0']) {
            return Err(format!("{name} contains a character that is not possible there"));
        }
        lines.retain(|(key, _)| key != name);
        if !value.is_empty() {
            lines.push((name.into(), value.into()));
        }
    }
    let content: String = lines.iter().map(|(key, value)| format!("{key}=\"{value}\"\n")).collect();
    let fresh = file.with_extension("tmp");
    std::fs::write(&fresh, "").map_err(ctx(fresh.display()))?;
    sys::make_private(&fresh).map_err(ctx(fresh.display()))?;
    std::fs::write(&fresh, content).map_err(ctx(fresh.display()))?;
    std::fs::rename(&fresh, &file).map_err(ctx(file.display()))?;
    Ok(json!({}))
}

/// The folders in a folder, for choosing one.
fn browse(path: Option<String>) -> Res<Value> {
    let path = match path.filter(|path| !path.is_empty()) {
        Some(path) => PathBuf::from(path),
        None => user_folder()?,
    };
    let entries = std::fs::read_dir(&path).map_err(ctx(path.display()))?.flatten();
    let folders = entries.filter(|entry| entry.path().is_dir());
    let folders = folders.filter_map(|entry| entry.file_name().into_string().ok());
    let mut folders: Vec<_> = folders.filter(|name| !name.starts_with('.')).collect();
    folders.sort_by_key(|name| name.to_lowercase());
    Ok(json!({
        "path": path.display().to_string(),
        "parent": path.parent().map(|parent| parent.display().to_string()),
        "folders": folders,
    }))
}

/// Starts or resumes a run in the background, as the user would do it in a terminal.
fn launch(root: &Path, args: &[&str], body: &Value) -> Res<Value> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let program = std::env::current_exe().map_err(ctx("doordie"))?;
    let mut command = Command::new(program);
    command.args(["--quiet", "--detach", "--dir"]).arg(root).args(args);
    if body["docker"] == false {
        command.arg("--no-docker");
    }
    let given = |key: &str| Some(text(&body[key])).filter(|value| !value.trim().is_empty());
    for (key, name) in
        [("model", "--model"), ("max_cost", "--max-cost"), ("max_minutes", "--max-minutes")]
    {
        if let Some(value) = given(key) {
            command.arg(format!("{name}={}", value.trim()));
        }
    }
    command.arg("-").env(docker::ATTENDED, "1").stdin(Stdio::piped());
    // Not through pipes: on Windows the run would inherit them, and they would never end.
    let number = COUNT.fetch_add(1, Ordering::Relaxed);
    let output = home()?.join(format!("start-{number}.out"));
    let errors = home()?.join(format!("start-{number}.err"));
    let create = |path: &Path| File::create(path).map_err(ctx(path.display()));
    command.stdout(create(&output)?).stderr(create(&errors)?);
    // Two at once would look for free ports at the same time.
    let guard = lock(&ONE_AT_A_TIME);
    let status = command.spawn().and_then(|mut child| {
        if let Some(mut input) = child.stdin.take() {
            let _ = input.write_all(text(&body["task"]).as_bytes());
        }
        child.wait()
    });
    drop(guard);
    let read = |path: &Path| {
        let text = std::fs::read(path).unwrap_or_default();
        let _ = std::fs::remove_file(path);
        String::from_utf8_lossy(&text).trim().to_string()
    };
    let (output, errors) = (read(&output), read(&errors));
    if !status.map_err(ctx("doordie"))?.success() {
        let error = errors.trim_start_matches(['✗', '!', ' ']).replace("\n  ", "\n");
        return Err(if error.is_empty() { "the run does not start".into() } else { error });
    }
    let id: u64 = output.lines().last().unwrap_or("").parse().map_err(ctx("run"))?;
    Ok(json!({"id": id, "folder": root.display().to_string()}))
}
