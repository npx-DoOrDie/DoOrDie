//! The page of a run: a small server on this computer that shows everything and takes messages.
//!
//! Everything but the page itself needs the token from its address, so other web pages and other
//! users of this computer can neither read nor steer the run.

use crate::agent::{App, FROM_USER, Handle};
use crate::config::Config;
use crate::crypto::{random_token, sha256};
use crate::events::{self, Part};
use crate::llm::{self, VERSION};
use crate::util::{Res, ctx, lock, now, text};
use crate::{docker, oauth, run, sys, ui};
use serde_json::{Value, json};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const HTML: &str = include_str!("web/index.html");
const CSS: &str = include_str!("web/app.css");
const JS: &str = include_str!("web/app.js");
const ICON: &str = include_str!("web/icon.svg");
/// Bytes of the record that one answer contains.
const PART: u64 = 512 << 10;
const MAX_BODY: usize = 1 << 20;
/// A page that has not asked for this many seconds is closed. Browsers slow down hidden pages.
const GONE: u64 = 90;
/// In the folder of a run: the address of its page as long as it works.
const ADDRESS: &str = "web";

static PAGE: OnceLock<Page> = OnceLock::new();

struct Page {
    port: u16,
    token: String,
    app: Arc<App>,
    /// Whether this process does the run, or only shows what it has left.
    live: bool,
    /// When a browser asked last.
    seen: AtomicU64,
    outcome: Mutex<Value>,
    /// Whether a browser has got the outcome, and then the last events.
    told: AtomicBool,
    done: AtomicBool,
}

pub fn address(port: impl std::fmt::Display, token: &str) -> String {
    format!("http://localhost:{port}/#{token}")
}

/// A free port, the same one for a folder if possible: servers remember where a sign-in ends.
pub fn free_port(root: &Path) -> Res<u16> {
    let mut hasher = DefaultHasher::new();
    root.hash(&mut hasher);
    // Below the ports that systems give to outgoing connections.
    let wanted = 20_000 + (hasher.finish() % 12_000) as u16;
    let listener = TcpListener::bind(("127.0.0.1", wanted));
    let listener = listener.or_else(|_| TcpListener::bind(("127.0.0.1", 0)));
    let port = listener.and_then(|listener| listener.local_addr()).map_err(ctx("the web page"))?;
    Ok(port.port())
}

/// Starts the server, and returns the address of the page.
pub fn start(app: &Arc<App>, live: bool) -> Res<String> {
    let (host, port, token) = match std::env::var(docker::WEB) {
        // Docker passes the port on to the outer address of the container.
        Ok(given) => {
            let (port, token) = given.split_once(':').ok_or("unusable port for the web page")?;
            let port = port.parse().map_err(ctx("port for the web page"))?;
            ("0.0.0.0", port, token.to_string())
        }
        Err(_) => ("127.0.0.1", free_port(&app.config.root)?, random_token()?),
    };
    let error = |e| ctx("the web page")(e);
    let mut listeners = vec![TcpListener::bind((host, port)).map_err(error)?];
    // Browsers may resolve localhost to either address.
    listeners.extend(TcpListener::bind(("::1", port)));
    let url = address(port, &token);
    let page = Page {
        port,
        token,
        app: app.clone(),
        live,
        seen: AtomicU64::new(0),
        outcome: Mutex::default(),
        told: AtomicBool::new(false),
        done: AtomicBool::new(false),
    };
    PAGE.set(page).map_err(|_| "the web page is there already")?;
    if live && host != "0.0.0.0" {
        let file = app.run.join(ADDRESS);
        std::fs::write(&file, &url).map_err(ctx(file.display()))?;
        sys::make_private(&file).map_err(ctx(file.display()))?;
    }
    for listener in listeners {
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                std::thread::spawn(move || serve(stream));
            }
        });
    }
    Ok(url)
}

/// The page of a run that works in another terminal, without Docker.
pub fn elsewhere(run: &Path) -> Option<String> {
    let url = std::fs::read_to_string(run.join(ADDRESS)).ok()?;
    let (page, token) = url.split_once("#")?;
    // The file also stays behind when a run ends without warning.
    let answer = ask(page, token)?;
    (answer["live"] == true).then_some(url)
}

/// What the page at `address` knows about the run.
fn ask(page: &str, token: &str) -> Option<Value> {
    let request = llm::http().get(format!("{page}api/state")).config();
    let request = request.timeout_global(Some(Duration::from_secs(3))).build();
    let mut answer = request.header("Authorization", format!("Bearer {token}")).call().ok()?;
    let body = answer.body_mut().read_to_string().ok()?;
    serde_json::from_str(&body).ok()
}

/// Waits until the page of a new container is there; a browser would show an error and stay there.
pub fn wait_for(url: &str) {
    let until = Instant::now() + Duration::from_secs(10);
    while let Some((page, token)) = url.split_once('#')
        && ask(page, token).is_none()
        && Instant::now() < until
    {
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Opens what the user is asked for in the run at `url`, or else its page.
pub fn open(url: &str) {
    let asked = match PAGE.get() {
        Some(_) => ui::request(),
        None => url
            .split_once('#')
            .and_then(|(page, token)| ask(page, token))
            .map_or(Value::Null, |state| state["request"].clone()),
    };
    sys::open_browser(asked["url"].as_str().unwrap_or(url));
}

/// The port that a browser on the user's computer reaches.
pub fn port() -> Option<u16> {
    PAGE.get().map(|page| page.port)
}

/// Whether someone has the page open.
pub fn watched() -> bool {
    PAGE.get().is_some_and(|page| now().saturating_sub(page.seen.load(Ordering::Relaxed)) < GONE)
}

/// Tells an open page how the run has ended, before the process does.
pub fn finish(kind: &str, message: &str) {
    let Some(page) = PAGE.get() else { return };
    *lock(&page.outcome) = json!({"kind": kind, "text": message});
    let until = Instant::now() + Duration::from_secs(5);
    while watched() && !page.done.load(Ordering::Relaxed) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = std::fs::remove_file(page.app.run.join(ADDRESS));
}

struct Request {
    method: String,
    path: String,
    query: String,
    host: String,
    token: String,
    body: Vec<u8>,
}

impl Request {
    fn read(stream: &TcpStream) -> Option<Self> {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
        let mut input = BufReader::new(stream.take((MAX_BODY + (32 << 10)) as u64));
        let mut line = String::new();
        input.read_line(&mut line).ok()?;
        let mut first = line.split_whitespace();
        let (method, target) = (first.next()?.to_string(), first.next()?.to_string());
        let (path, query) = target.split_once('?').unwrap_or((&target, ""));
        let (mut host, mut token, mut length) = (String::new(), String::new(), 0);
        loop {
            let mut line = String::new();
            if input.read_line(&mut line).ok()? == 0 || line.trim().is_empty() {
                break;
            }
            let Some((name, value)) = line.split_once(':') else { continue };
            let value = value.trim();
            match &*name.to_ascii_lowercase() {
                "host" => host = value.to_string(),
                "authorization" => {
                    token = value.strip_prefix("Bearer ").unwrap_or("").to_string();
                }
                "content-length" => length = value.parse().ok()?,
                _ => {}
            }
        }
        if length > MAX_BODY {
            return None;
        }
        let mut body = vec![0; length];
        input.read_exact(&mut body).ok()?;
        Some(Self { method, path: path.into(), query: query.into(), host, token, body })
    }

    /// Whether the address in the browser is this computer. Otherwise another site is behind it.
    fn local(&self) -> bool {
        let name = match self.host.strip_prefix('[') {
            Some(rest) => rest.split(']').next(),
            None => self.host.split(':').next(),
        };
        matches!(name, Some("localhost" | "127.0.0.1" | "::1"))
    }

    fn callback(&self) -> Option<&'static str> {
        let expected = self.method == "GET" && self.path == "/callback";
        expected.then(|| oauth::callback(&self.query)).flatten()
    }
}

fn respond(mut stream: TcpStream, status: &str, kind: &str, body: &str) {
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}; charset=utf-8\r\nContent-Length: {}\r\n\
         Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; \
         img-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; \
         frame-ancestors 'none'\r\n\
         X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.flush();
}

/// Answers the browser that comes back from a sign-in, on a port that serves nothing else.
pub fn serve_callback(stream: TcpStream) {
    let _ = stream.set_nonblocking(false);
    let answer = Request::read(&stream).and_then(|request| request.callback());
    match answer {
        Some(answer) => respond(stream, "200 OK", "text/plain", answer),
        None => respond(stream, "404 Not Found", "text/plain", "Nothing here."),
    }
}

fn serve(stream: TcpStream) {
    let Some(request) = Request::read(&stream) else {
        return respond(stream, "400 Bad Request", "text/plain", "Bad request.");
    };
    if !request.local() {
        return respond(stream, "403 Forbidden", "text/plain", "Open this page as localhost.");
    }
    if let Some(answer) = request.callback() {
        return respond(stream, "200 OK", "text/plain", answer);
    }
    let file = match &*request.path {
        "/" => Some(("text/html", HTML)),
        "/app.css" => Some(("text/css", CSS)),
        "/app.js" => Some(("text/javascript", JS)),
        "/icon.svg" => Some(("image/svg+xml", ICON)),
        _ => None,
    };
    if let Some((kind, content)) = file {
        return respond(stream, "200 OK", kind, content);
    }
    let Some(page) = PAGE.get().filter(|_| request.path.starts_with("/api/")) else {
        return respond(stream, "404 Not Found", "text/plain", "Nothing here.");
    };
    // Compared as hashes, so that the time it takes tells nothing about the token.
    if sha256(request.token.as_bytes()) != sha256(page.token.as_bytes()) {
        let error = json!({"error": "Open the whole address that doordie has printed"});
        return respond(stream, "401 Unauthorized", "application/json", &error.to_string());
    }
    let ended = !lock(&page.outcome).is_null();
    match page.answer(&request) {
        Ok(answer) => {
            respond(stream, "200 OK", "application/json", &answer.to_string());
            match &*request.path {
                "/api/state" if ended => page.told.store(true, Ordering::Relaxed),
                "/api/events" if page.told.load(Ordering::Relaxed) => {
                    page.done.store(true, Ordering::Relaxed);
                }
                _ => {}
            }
        }
        Err(error) => {
            let error = json!({"error": error});
            respond(stream, "400 Bad Request", "application/json", &error.to_string());
        }
    }
}

impl Page {
    fn answer(&self, request: &Request) -> Res<Value> {
        let post = request.method == "POST";
        let body: Value = if post {
            serde_json::from_slice(&request.body).map_err(ctx("request"))?
        } else {
            Value::Null
        };
        let field = |key: &str| body[key].as_str().ok_or(format!("\"{key}\" is missing"));
        let query = |key: &str| oauth::value_of(&request.query, key);
        match (post, &*request.path) {
            (false, "/api/state") => {
                self.seen.store(now(), Ordering::Relaxed);
                Ok(self.state())
            }
            (false, "/api/events") => {
                let number = |key: &str| query(key).and_then(|value| value.parse().ok());
                let part = match (number("after"), number("before")) {
                    (Some(after), _) => Part::After(after),
                    (None, Some(before)) => Part::Before(before),
                    (None, None) => Part::Latest,
                };
                events::read(&self.app.run, &part, PART).map_err(ctx("events"))
            }
            (false, "/api/files") => Ok(json!(files(&self.app.config))),
            (false, "/api/file") => {
                let path = editable(&self.app.config, &query("name").unwrap_or_default())?;
                match std::fs::read_to_string(&path) {
                    Ok(text) => Ok(json!({"text": text})),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({"text": ""})),
                    Err(e) => Err(ctx(path.display())(e)),
                }
            }
            (true, "/api/file") => {
                let (name, text) = (field("name")?, field("text")?);
                let path = editable(&self.app.config, name)?;
                if name.ends_with(".json") {
                    let parsed: Value = serde_json::from_str(text).map_err(ctx(name))?;
                    if !parsed.is_object() {
                        return Err(format!("{name}: expected an object"));
                    }
                }
                std::fs::write(&path, text).map_err(ctx(path.display()))?;
                Ok(json!({}))
            }
            (true, "/api/message") => self.message(field("to")?, field("text")?.trim()),
            (true, "/api/stop") => {
                self.working()?;
                ui::status("Stopped in the browser");
                sys::interrupt();
                Ok(json!({}))
            }
            (true, "/api/stop_agent") => {
                self.working()?;
                let agent = self.agent(field("id")?)?;
                if agent.parent.is_none() {
                    return Err("only the whole run can be stopped here".into());
                }
                ui::status(&format!("{} is stopped by the user", agent.id));
                self.app.stop(&agent);
                Ok(json!({}))
            }
            (true, "/api/sign_in") => {
                self.working()?;
                self.app.sign_in(field("server")?).map(|()| json!({}))
            }
            _ => Err("there is no such request".into()),
        }
    }

    fn working(&self) -> Res<()> {
        if self.live && lock(&self.outcome).is_null() {
            return Ok(());
        }
        Err("the run is not at work; go on with: doordie --resume".into())
    }

    fn agent(&self, id: &str) -> Res<Arc<Handle>> {
        let agent = lock(&self.app.agents).get(id).cloned();
        agent.ok_or_else(|| format!("there is no agent \"{id}\""))
    }

    /// Without `to`, or to the lead, a message is a wish that the evaluator knows as well.
    fn message(&self, to: &str, message: &str) -> Res<Value> {
        if message.is_empty() {
            return Err("the message is empty".into());
        }
        if !self.live {
            run::leave_message(&self.app.run, message)?;
            return Ok(json!({"note": "The lead reads this after doordie --resume"}));
        }
        self.working()?;
        if to.is_empty() || to == text(&lock(&self.app.state)["lead_id"]) {
            events::record("message", "", json!({"text": message, "to": to}));
            run::add_wish(&self.app, message);
            return Ok(json!({}));
        }
        let agent = self.agent(to)?;
        if !agent.working() {
            return Err(format!("{to} has finished; write to the lead instead"));
        }
        events::record("message", "", json!({"text": message, "to": to}));
        agent.tell(format!("{FROM_USER}{message}"));
        Ok(json!({}))
    }

    fn state(&self) -> Value {
        let app = &self.app;
        let agents: Vec<_> = lock(&app.agents).values().cloned().collect();
        let agents: Vec<_> = agents
            .iter()
            .map(|agent| {
                let status = format!("{:?}", lock(&agent.inbox).status).to_lowercase();
                let status = if self.live { &*status } else { "" };
                json!({"id": agent.id, "parent": agent.parent, "depth": agent.depth, "status": status})
            })
            .collect();
        let (input, output, cost, seconds) = app.usage();
        let state = lock(&app.state).clone();
        let seconds =
            if self.live { seconds } else { state["usage"]["seconds"].as_u64().unwrap_or(0) };
        let shown = ["task", "phase", "round", "criteria", "history", "lead_id", "report", "setup"];
        let shown = shown.into_iter().map(|key| (key.to_string(), state[key].clone()));
        json!({
            "version": VERSION,
            "live": self.live,
            "outcome": *lock(&self.outcome),
            "run": Value::Object(shown.collect()),
            "agents": agents,
            "usage": {"input": input, "output": output, "cost": cost, "seconds": seconds},
            "request": ui::request(),
            "servers": app.known_servers(),
        })
    }
}

/// The files of the user that the page may change, relative to `.agents`.
fn files(config: &Config) -> Vec<String> {
    let names = |folder: &str| {
        let entries = std::fs::read_dir(config.dir(folder)).into_iter().flatten().flatten();
        let names = entries.filter_map(|entry| entry.file_name().into_string().ok());
        let mut names: Vec<_> = names.filter(|name| !name.starts_with('.')).collect();
        names.sort();
        names
    };
    let agents = names("agents").into_iter().filter(|name| name.ends_with(".md"));
    let mut all: Vec<_> = agents.map(|name| format!("agents/{name}")).collect();
    all.extend(names("skills").into_iter().map(|name| format!("skills/{name}/SKILL.md")));
    all.retain(|name| config.dir(name).is_file());
    all.extend(["mcp.json", "doordie.json"].map(str::to_string));
    // An agent may have left a link that leads out of the folder.
    all.retain(|name| is_inside(config, name));
    all
}

fn is_inside(config: &Config, name: &str) -> bool {
    let path = config.dir(name);
    if path.symlink_metadata().is_err() {
        return true;
    }
    match (path.canonicalize(), config.dir("").canonicalize()) {
        (Ok(path), Ok(folder)) => path.starts_with(folder),
        _ => false,
    }
}

fn editable(config: &Config, name: &str) -> Res<PathBuf> {
    let known = files(config).iter().any(|file| file == name);
    known.then(|| config.dir(name)).ok_or_else(|| format!("\"{name}\" can't be edited here"))
}
