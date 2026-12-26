//! Model Context Protocol client: stdio and Streamable HTTP, for the stateless revision 2026-07-28
//! and, as a fallback, the older ones that start with `initialize`.

use crate::config::DIR;
use crate::llm::VERSION;
use crate::oauth::{self, Auth};
use crate::sys;
use crate::util::{Res, base64, ctx, list, lock, one_line, text};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MODERN: &str = "2026-07-28";
const LEGACY: &str = "2025-11-25";
/// Errors only a server of the stateless protocol answers with.
const MODERN_ERRORS: [i64; 3] = [-32020, -32021, -32022];
const START: Duration = Duration::from_secs(90);
/// How long an old server may ignore the first request before it gets `initialize` as well.
const PROBE: Duration = Duration::from_secs(8);

#[derive(Clone, Debug)]
pub struct Tool {
    pub name: String,
    pub description: String,
    pub schema: Value,
    /// Arguments that are repeated as HTTP headers: path in the arguments, header name.
    headers: Vec<(Vec<String>, String)>,
}

enum Link {
    Stdio(Arc<Pipe>),
    Http,
}

#[derive(Clone, Default)]
struct Era {
    /// The negotiated version of an old server; `None` means the stateless protocol.
    legacy: Option<String>,
    session: Option<String>,
}

pub struct Server {
    pub name: String,
    pub config: Value,
    pub tools: Vec<Tool>,
    http: ureq::Agent,
    /// Browser sign-in, unless mcp.json contains the credentials.
    auth: Option<Auth>,
    log: PathBuf,
    root: PathBuf,
    state: Mutex<Option<(Arc<Link>, Era)>>,
    next: AtomicU64,
}

struct Pipe {
    pid: u32,
    stdin: Mutex<ChildStdin>,
    waiting: Mutex<HashMap<u64, Sender<Value>>>,
    dead: AtomicBool,
}

fn meta() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": MODERN,
        "io.modelcontextprotocol/clientCapabilities": {},
        "io.modelcontextprotocol/clientInfo": {"name": "doordie", "version": VERSION},
    })
}

fn initialize() -> Value {
    json!({
        "protocolVersion": LEGACY,
        "capabilities": {},
        "clientInfo": {"name": "doordie", "version": VERSION},
    })
}

fn message(id: u64, method: &str, mut params: Value, modern: bool) -> Value {
    if modern {
        params["_meta"] = meta();
    }
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

fn outcome(reply: &Value) -> Res<Value> {
    match reply.get("error") {
        Some(error) => Err(format!(
            "{} (code {}) {}",
            error["message"].as_str().unwrap_or("error"),
            error["code"],
            error.get("data").map(|d| one_line(&d.to_string(), 500)).unwrap_or_default()
        )),
        None => Ok(reply["result"].clone()),
    }
}

impl Pipe {
    fn start(config: &Value, root: &Path, log: &Path) -> Res<Arc<Self>> {
        let program = text(&config["command"]);
        let mut command = sys::command(&program);
        command
            .args(config["args"].as_array().into_iter().flatten().map(text))
            .current_dir(root.join(text(&config["cwd"])))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(std::fs::File::create(log).map_or_else(|_| Stdio::null(), Stdio::from));
        for (key, value) in config["env"].as_object().into_iter().flatten() {
            command.env(key, text(value));
        }
        sys::new_group(&mut command);
        let mut child = command.spawn().map_err(ctx(&program))?;
        let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
        let (Some(stdin), Some(stdout)) = (stdin, stdout) else {
            return Err(format!("{program}: no pipes"));
        };
        let pipe = Arc::new(Self {
            pid: child.id(),
            stdin: Mutex::new(stdin),
            waiting: Mutex::default(),
            dead: AtomicBool::new(false),
        });
        let reader = pipe.clone();
        std::thread::spawn(move || {
            let mut lines = BufReader::new(stdout);
            let mut line = Vec::new();
            while matches!(lines.read_until(b'\n', &mut line), Ok(n) if n > 0) {
                if let Ok(message) = serde_json::from_slice::<Value>(&line) {
                    reader.receive(message);
                }
                line.clear();
            }
            reader.dead.store(true, Ordering::Relaxed);
            let _ = child.wait();
        });
        Ok(pipe)
    }

    fn receive(&self, message: Value) {
        if message.get("method").is_some() {
            // Only servers of the old protocol ask the client something.
            if let Some(id) = message.get("id") {
                let reply = if message["method"] == "ping" {
                    json!({"jsonrpc": "2.0", "id": id, "result": {}})
                } else {
                    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "Method not found"}})
                };
                let _ = self.send(&reply);
            }
        } else if let Some(sender) =
            message["id"].as_u64().and_then(|id| lock(&self.waiting).remove(&id))
        {
            let _ = sender.send(message);
        }
    }

    fn send(&self, message: &Value) -> Res<()> {
        let mut stdin = lock(&self.stdin);
        stdin
            .write_all(format!("{message}\n").as_bytes())
            .and_then(|()| stdin.flush())
            .map_err(ctx("the MCP server has exited"))
    }

    fn post(&self, message: &Value, sender: Sender<Value>) -> Res<()> {
        let id = message["id"].as_u64().unwrap_or(0);
        lock(&self.waiting).insert(id, sender);
        self.send(message)
    }

    fn receive_within(&self, receiver: &Receiver<Value>, timeout: Duration) -> Res<Option<Value>> {
        let until = Instant::now() + timeout;
        loop {
            // Read before looking for a reply, so that the last words of a server still count.
            let dead = self.dead.load(Ordering::Relaxed);
            let tick = until.saturating_duration_since(Instant::now());
            match receiver.recv_timeout(tick.min(Duration::from_millis(100))) {
                Ok(reply) => return Ok(Some(reply)),
                Err(_) if dead => return Err("the MCP server has exited".into()),
                Err(_) if Instant::now() >= until => return Ok(None),
                Err(_) => {}
            }
        }
    }

    fn request(&self, message: &Value, timeout: Duration) -> Res<Value> {
        let (sender, receiver) = channel();
        self.post(message, sender)?;
        if let Some(reply) = self.receive_within(&receiver, timeout)? {
            return Ok(reply);
        }
        let id = &message["id"];
        lock(&self.waiting).remove(&id.as_u64().unwrap_or(0));
        let _ = self.send(&json!({
            "jsonrpc": "2.0", "method": "notifications/cancelled",
            "params": {"requestId": id, "reason": "timeout"},
        }));
        Err(format!("no reply within {} s", timeout.as_secs()))
    }
}

impl Server {
    /// Connects and lists the tools.
    pub fn connect(
        name: &str,
        config: Value,
        http: ureq::Agent,
        root: &Path,
        log: PathBuf,
    ) -> Res<Self> {
        let url = url(&config);
        let own = config["headers"].as_object().into_iter().flatten();
        let own = own.into_iter().any(|(name, _)| name.eq_ignore_ascii_case("authorization"));
        let auth = url
            .filter(|_| !own && config["oauth"] != false)
            .map(|url| Auth::new(name, &url, &config, &root.join(DIR).join("auth"), http.clone()));
        let mut server = Self {
            name: name.to_string(),
            config,
            auth,
            tools: Vec::new(),
            http,
            log,
            root: root.to_path_buf(),
            state: Mutex::default(),
            next: AtomicU64::new(1),
        };
        let listed = server.list_tools();
        if listed.is_err() {
            server.close();
        }
        server.tools = listed?;
        Ok(server)
    }

    pub fn close(&self) {
        if let Some((link, _)) = lock(&self.state).take()
            && let Link::Stdio(pipe) = &*link
        {
            sys::kill_group(pipe.pid);
        }
    }

    fn id(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed)
    }

    fn timeout(&self) -> Duration {
        // Milliseconds are what most other clients use; no one waits an hour in seconds.
        let value = self.config["timeout"].as_u64().unwrap_or(600);
        if value >= 3600 { Duration::from_millis(value) } else { Duration::from_secs(value) }
    }

    fn url(&self) -> Option<String> {
        url(&self.config)
    }

    /// Signs in if connecting has not led to it. Returns whether there is a token.
    pub fn login(&self) -> Res<bool> {
        let Some(auth) = &self.auth else {
            return Err("this server does not use a browser sign-in".into());
        };
        if !auth.signed_in() {
            auth.login()?;
        }
        Ok(auth.signed_in())
    }

    /// The live connection, made on demand.
    fn link(&self) -> Res<(Arc<Link>, Era)> {
        let mut state = lock(&self.state);
        if let Some((link, era)) = &*state {
            let alive = match &**link {
                Link::Stdio(pipe) => !pipe.dead.load(Ordering::Relaxed),
                Link::Http => true,
            };
            if alive {
                return Ok((link.clone(), era.clone()));
            }
        }
        let fresh = if self.url().is_some() {
            (Arc::new(Link::Http), self.greet_http()?)
        } else if self.config["command"].is_string() {
            let (pipe, era) = match self.greet_stdio(false) {
                // Some old servers end when the first request is not `initialize`.
                Err((true, _)) => self.greet_stdio(true).map_err(|(_, error)| error)?,
                other => other.map_err(|(_, error)| error)?,
            };
            (Arc::new(Link::Stdio(pipe)), era)
        } else {
            return Err("\"command\" or \"url\" is required".into());
        };
        *state = Some(fresh.clone());
        Ok(fresh)
    }

    /// Finds out which protocol a new process speaks. The error tells whether it had started.
    fn greet_stdio(&self, legacy: bool) -> Result<(Arc<Pipe>, Era), (bool, String)> {
        let pipe = Pipe::start(&self.config, &self.root, &self.log).map_err(|e| (false, e))?;
        let greeted = self.negotiate(&pipe, legacy);
        greeted.map(|era| (pipe.clone(), era)).map_err(|error| {
            sys::kill_group(pipe.pid);
            let log = std::fs::read_to_string(&self.log).unwrap_or_default();
            let tail: Vec<_> = log.lines().rev().take(5).collect();
            let tail: Vec<_> = tail.into_iter().rev().collect();
            (true, format!("{error}. {}", one_line(&tail.join(" "), 500)))
        })
    }

    fn negotiate(&self, pipe: &Pipe, legacy: bool) -> Res<Era> {
        let deadline = Instant::now() + START;
        let (sender, receiver) = channel();
        let mut asked = legacy;
        let mut reply = None;
        if !legacy {
            pipe.post(&message(self.id(), "server/discover", json!({}), true), sender.clone())?;
            reply = pipe.receive_within(&receiver, PROBE)?;
            asked = false;
        }
        loop {
            if let Some(reply) = &reply {
                if speaks_modern(reply) {
                    return Ok(Era::default());
                }
                if let Some(version) = reply["result"]["protocolVersion"].as_str() {
                    pipe.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
                    return Ok(Era { legacy: Some(version.to_string()), session: None });
                }
                if asked && !legacy || (legacy && reply.get("error").is_some()) {
                    return Err(outcome(reply).err().unwrap_or("unexpected reply".into()));
                }
            }
            if !asked || (legacy && reply.is_none()) {
                pipe.post(&message(self.id(), "initialize", initialize(), false), sender.clone())?;
                asked = true;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            reply = pipe.receive_within(&receiver, left)?;
            if reply.is_none() {
                return Err(format!("no reply within {} s", START.as_secs()));
            }
        }
    }

    fn greet_http(&self) -> Res<Era> {
        let modern = Era::default();
        let probe = message(self.id(), "server/discover", json!({}), true);
        let (status, reply, _) = self.post(&probe, &modern, &[], START)?;
        if speaks_modern(&reply) {
            return Ok(modern);
        }
        if status == 401 || status == 403 {
            let reason = [&reply["error_description"], &reply["error"]["message"], &reply["error"]];
            let reason = reason.into_iter().find_map(Value::as_str);
            let reason = reason.map(|r| format!(": {}", one_line(r, 300))).unwrap_or_default();
            return Err(format!(
                "HTTP {status}: the server does not accept the credentials{reason}"
            ));
        }
        let first = Era { legacy: Some(LEGACY.into()), session: None };
        let hello = message(self.id(), "initialize", initialize(), false);
        let (status, reply, session) = self.post(&hello, &first, &[], START)?;
        let Some(version) = reply["result"]["protocolVersion"].as_str() else {
            return Err(match outcome(&reply) {
                Err(error) => error,
                Ok(_) => format!("HTTP {status}: this is not an MCP endpoint"),
            });
        };
        let era = Era { legacy: Some(version.to_string()), session };
        let ready = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        self.post(&ready, &era, &[], START)?;
        Ok(era)
    }

    /// Sends one message; returns the HTTP status, the reply and the session ID. Signs in when
    /// the server asks for it.
    fn post(
        &self,
        message: &Value,
        era: &Era,
        extra: &[(String, String)],
        timeout: Duration,
    ) -> Res<(u16, Value, Option<String>)> {
        let mut tries = 0;
        loop {
            let token = self.auth.as_ref().and_then(Auth::token);
            let (status, reply, session, challenge) =
                self.post_once(message, era, extra, timeout, token.as_deref())?;
            let more = status == 403
                && oauth::parameter(&challenge, "error").as_deref() == Some("insufficient_scope");
            match &self.auth {
                // The second time covers a refreshed token that is refused as well.
                Some(auth) if tries < 2 && (status == 401 || more) => {
                    auth.renew(&challenge, token.as_deref(), more)?;
                    tries += 1;
                }
                _ => return Ok((status, reply, session)),
            }
        }
    }

    fn post_once(
        &self,
        message: &Value,
        era: &Era,
        extra: &[(String, String)],
        timeout: Duration,
        token: Option<&str>,
    ) -> Res<(u16, Value, Option<String>, String)> {
        let url = self.url().unwrap_or_default();
        let method = message["method"].as_str().unwrap_or("");
        let mut request = self
            .http
            .post(&url)
            .config()
            .timeout_global(Some(timeout))
            .build()
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream");
        if method != "initialize" {
            let version = era.legacy.as_deref().unwrap_or(MODERN);
            request = request.header("MCP-Protocol-Version", version);
        }
        if era.legacy.is_none() {
            request = request.header("Mcp-Method", method);
            if let Some(name) = message["params"]["name"].as_str() {
                request = request.header("Mcp-Name", header_value(name));
            }
        }
        if let Some(session) = &era.session {
            request = request.header("Mcp-Session-Id", session);
        }
        if let Some(token) = token {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        for (name, value) in extra {
            request = request.header(name, value);
        }
        for (name, value) in self.config["headers"].as_object().into_iter().flatten() {
            request = request.header(name, text(value));
        }
        let mut response = request.send(message.to_string()).map_err(ctx(&url))?;
        let header = |name: &str| Some(response.headers().get(name)?.to_str().ok()?.to_string());
        let status = response.status().as_u16();
        let session = header("mcp-session-id");
        let challenges = response.headers().get_all("www-authenticate").iter();
        let challenges: Vec<_> = challenges.filter_map(|value| value.to_str().ok()).collect();
        let challenge = challenges.join(", ");
        let stream = header("content-type").is_some_and(|kind| kind.contains("event-stream"));
        let body = response.body_mut();
        let reply = if message.get("id").is_none() || status == 401 {
            Value::Null
        } else if stream {
            read_events(BufReader::new(body.as_reader()), &message["id"])?
        } else {
            let mut raw = Vec::new();
            let mut reader = body.as_reader().take(64 << 20);
            reader.read_to_end(&mut raw).map_err(ctx(&url))?;
            serde_json::from_slice(&raw).unwrap_or(Value::Null)
        };
        Ok((status, reply, session, challenge))
    }

    fn request(&self, method: &str, params: &Value, extra: &[(String, String)]) -> Res<Value> {
        let mut again = true;
        loop {
            let (link, era) = self.link()?;
            let message = message(self.id(), method, params.clone(), era.legacy.is_none());
            match &*link {
                Link::Stdio(pipe) => return outcome(&pipe.request(&message, self.timeout())?),
                Link::Http => {
                    let extra = if era.legacy.is_none() { extra } else { &[] };
                    let (status, reply, _) = self.post(&message, &era, extra, self.timeout())?;
                    if status == 404 && era.session.is_some() && again {
                        // The session has expired.
                        *lock(&self.state) = None;
                        again = false;
                        continue;
                    }
                    if reply.is_null() {
                        return Err(format!("HTTP {status} without a JSON-RPC reply"));
                    }
                    return outcome(&reply);
                }
            }
        }
    }

    fn list_tools(&self) -> Res<Vec<Tool>> {
        let (mut tools, mut cursor) = (Vec::new(), Value::Null);
        loop {
            let params = if cursor.is_null() { json!({}) } else { json!({"cursor": cursor}) };
            let page = self.request("tools/list", &params, &[])?;
            for tool in page["tools"].as_array().into_iter().flatten() {
                let schema = match &tool["inputSchema"] {
                    Value::Object(_) => tool["inputSchema"].clone(),
                    _ => json!({"type": "object", "properties": {}}),
                };
                // The specification wants tools with invalid header annotations left out.
                let headers = match param_headers(&schema) {
                    Ok(headers) => headers,
                    Err(_) if self.url().is_some() => continue,
                    Err(_) => Vec::new(),
                };
                tools.push(Tool {
                    name: text(&tool["name"]),
                    description: text(&tool["description"]),
                    schema,
                    headers,
                });
            }
            let next = page["nextCursor"].clone();
            if next.is_null() || next == cursor {
                return Ok(tools);
            }
            cursor = next;
        }
    }

    pub fn call(&self, name: &str, arguments: &Value) -> Res<Value> {
        let tool = self.tools.iter().find(|tool| tool.name == name);
        let extra: Vec<_> = tool
            .iter()
            .flat_map(|tool| &tool.headers)
            .filter_map(|(path, header)| {
                let value = path.iter().try_fold(arguments, |at, key| at.get(key))?;
                (!value.is_null())
                    .then(|| (format!("Mcp-Param-{header}"), header_value(&text(value))))
            })
            .collect();
        let mut params = json!({"name": name, "arguments": arguments});
        for _ in 0..60 {
            let result = self.request("tools/call", &params, &extra)?;
            if result["resultType"] != "input_required" {
                return Ok(result);
            }
            let wanted = result["inputRequests"].as_object();
            if wanted.is_some_and(|requests| !requests.is_empty()) {
                return Err("the server wants interactive input, which is not supported".into());
            }
            // Without questions this means "not finished yet, ask again".
            params["requestState"] = result["requestState"].clone();
            std::thread::sleep(Duration::from_secs(1));
        }
        Err("the server keeps asking to retry".into())
    }
}

fn speaks_modern(reply: &Value) -> bool {
    let supported =
        |list: &Value| list.as_array().is_some_and(|versions| versions.iter().any(|v| v == MODERN));
    let error = &reply["error"];
    supported(&reply["result"]["supportedVersions"])
        || supported(&error["data"]["supported"])
        || (error["code"].as_i64().is_some_and(|code| MODERN_ERRORS.contains(&code))
            && error["data"]["supported"].is_null())
}

/// Reads server-sent events until the reply to `id`.
fn read_events(reader: impl BufRead, id: &Value) -> Res<Value> {
    let mut data = String::new();
    for line in reader.lines() {
        let line = line.map_err(ctx("event stream"))?;
        if let Some(part) = line.strip_prefix("data:") {
            data += part.strip_prefix(' ').unwrap_or(part);
            data.push('\n');
        } else if line.is_empty() && !data.is_empty() {
            if let Ok(event) = serde_json::from_str::<Value>(&data)
                && event.get("method").is_none()
                && (&event["id"] == id || (event["id"].is_null() && event.get("error").is_some()))
            {
                return Ok(event);
            }
            data.clear();
        }
    }
    Err("the event stream ended without a reply".into())
}

fn header_value(value: &str) -> String {
    let safe = value.bytes().all(|b| (0x20..0x7f).contains(&b))
        && value.trim() == value
        && !(value.starts_with("=?base64?") && value.ends_with("?="));
    if safe { value.to_string() } else { format!("=?base64?{}?=", base64(value.as_bytes())) }
}

/// Collects the `x-mcp-header` annotations of a tool's input schema.
fn param_headers(schema: &Value) -> Res<Vec<(Vec<String>, String)>> {
    fn count(value: &Value) -> usize {
        match value {
            Value::Object(map) => {
                usize::from(map.get("x-mcp-header").is_some_and(|v| !v.is_object()))
                    + map.values().map(count).sum::<usize>()
            }
            Value::Array(items) => items.iter().map(count).sum(),
            _ => 0,
        }
    }
    fn walk(schema: &Value, path: &[String], found: &mut Vec<(Vec<String>, String)>) -> Res<()> {
        for (key, property) in schema["properties"].as_object().into_iter().flatten() {
            let path = [path, std::slice::from_ref(key)].concat();
            if let Some(header) = property.get("x-mcp-header") {
                let name = header.as_str().unwrap_or("");
                let token = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b);
                let kind = property["type"].as_str().unwrap_or("");
                if name.is_empty()
                    || !name.bytes().all(token)
                    || !["string", "integer", "boolean"].contains(&kind)
                    || found.iter().any(|(_, other)| other.eq_ignore_ascii_case(name))
                {
                    return Err(format!("invalid x-mcp-header on {}", path.join(".")));
                }
                found.push((path.clone(), name.to_string()));
            }
            walk(property, &path, found)?;
        }
        Ok(())
    }
    let mut found = Vec::new();
    walk(schema, &[], &mut found)?;
    if found.len() != count(schema) {
        return Err("x-mcp-header outside of properties".into());
    }
    Ok(found)
}

/// The text of a tool result. `save` stores binary parts and returns where.
pub fn result_text(result: &Value, save: &dyn Fn(&str, &str) -> String) -> Res<String> {
    let mut parts = Vec::new();
    for item in result["content"].as_array().into_iter().flatten() {
        let resource = &item["resource"];
        if let Some(text) = item["text"].as_str().or(resource["text"].as_str()) {
            parts.push(text.to_string());
        } else if let Some(data) = item["data"].as_str().or(resource["blob"].as_str()) {
            let mime = item["mimeType"].as_str().or(resource["mimeType"].as_str());
            parts.push(save(mime.unwrap_or(""), data));
        } else {
            parts.push(item.to_string());
        }
    }
    if parts.is_empty() && !result["structuredContent"].is_null() {
        parts.push(result["structuredContent"].to_string());
    }
    let text = parts.join("\n");
    if result["isError"] == true { Err(text) } else { Ok(text) }
}

/// The address of a remote server. `https://` may be missing.
fn url(config: &Value) -> Option<String> {
    let mut keys = ["url", "httpUrl", "serverUrl"].iter();
    let url = keys.find_map(|key| config[key].as_str())?;
    Some(if url.contains("://") { url.to_string() } else { format!("https://{url}") })
}

/// Shown by `--list`.
pub fn describe(config: &Value) -> String {
    match url(config) {
        Some(url) => url,
        None => [vec![text(&config["command"])], list(&config["args"])].concat().join(" "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_headers() {
        assert_eq!(header_value("get_x"), "get_x");
        assert_eq!(header_value(" a"), "=?base64?IGE=?=");
        assert_eq!(header_value("=?base64?x?="), "=?base64?PT9iYXNlNjQ/eD89?=");
    }

    #[test]
    fn finds_param_headers() {
        let nested = json!({"properties": {"a": {"type": "object", "properties": {
            "b": {"type": "string", "x-mcp-header": "Region"}}}}});
        let found = param_headers(&nested).unwrap();
        assert_eq!(found, [(vec!["a".into(), "b".into()], "Region".into())]);
        let number = json!({"properties": {"a": {"type": "number", "x-mcp-header": "N"}}});
        assert!(param_headers(&number).is_err());
        let items = json!({"properties": {"a": {"type": "array",
            "items": {"type": "string", "x-mcp-header": "N"}}}});
        assert!(param_headers(&items).is_err());
    }

    #[test]
    fn reads_event_streams() {
        let stream = ": ping\n\ndata: {\"method\":\"notifications/progress\"}\n\nevent: message\ndata: {\"id\":7,\ndata: \"result\":{}}\n\n";
        let reply = read_events(stream.as_bytes(), &json!(7)).unwrap();
        assert_eq!(reply["result"], json!({}));
        assert!(read_events("data: {}\n\n".as_bytes(), &json!(7)).is_err());
    }

    #[test]
    fn detects_the_protocol() {
        assert!(speaks_modern(&json!({"result": {"supportedVersions": [MODERN]}})));
        assert!(speaks_modern(&json!({"error": {"code": -32020}})));
        assert!(!speaks_modern(
            &json!({"error": {"code": -32022, "data": {"supported": [LEGACY]}}})
        ));
        assert!(!speaks_modern(&json!({"error": {"code": -32601}})));
    }

    #[test]
    fn renders_results() {
        let save = |mime: &str, _: &str| format!("[{mime}]");
        let result = json!({"content": [{"type": "text", "text": "a"},
            {"type": "image", "mimeType": "image/png", "data": "AA=="}]});
        assert_eq!(result_text(&result, &save).unwrap(), "a\n[image/png]");
        let result = json!({"content": [], "structuredContent": {"x": 1}});
        assert_eq!(result_text(&result, &save).unwrap(), "{\"x\":1}");
        assert!(result_text(&json!({"isError": true}), &save).is_err());
    }
}
