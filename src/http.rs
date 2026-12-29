//! The small server behind the web client and behind every run, and the client that asks them.
//!
//! Everything but the page itself needs the token from its address, so other web pages and other
//! users of this computer can neither read nor steer anything.

use crate::crypto::sha256;
use crate::llm;
use crate::oauth;
use crate::util::{Res, ctx};
use serde_json::{Value, json};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

const MAX_BODY: usize = 1 << 20;

pub fn address(port: impl std::fmt::Display, token: &str) -> String {
    format!("http://localhost:{port}/#{token}")
}

/// A free port, the same one for the same `owner` if possible: servers remember where a sign-in
/// ends, and browsers where a page was.
pub fn free_port(owner: impl Hash) -> Res<u16> {
    let mut hasher = DefaultHasher::new();
    owner.hash(&mut hasher);
    // Below the ports that systems give to outgoing connections.
    let wanted = 20_000 + (hasher.finish() % 12_000) as u16;
    let listener = TcpListener::bind(("127.0.0.1", wanted));
    let listener = listener.or_else(|_| TcpListener::bind(("127.0.0.1", 0)));
    let port = listener.and_then(|listener| listener.local_addr()).map_err(ctx("a free port"))?;
    Ok(port.port())
}

/// Answers every connection to this port in a thread of its own.
pub fn listen(host: &str, port: u16, serve: fn(TcpStream)) -> Res<()> {
    let mut listeners = vec![TcpListener::bind((host, port)).map_err(ctx("the local server"))?];
    // Browsers may resolve localhost to either address.
    listeners.extend(TcpListener::bind(("::1", port)));
    for listener in listeners {
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                std::thread::spawn(move || serve(stream));
            }
        });
    }
    Ok(())
}

pub struct Request {
    pub method: String,
    pub path: String,
    pub query: String,
    host: String,
    token: String,
    body: Vec<u8>,
}

impl Request {
    pub fn read(stream: &TcpStream) -> Option<Self> {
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
    pub fn local(&self) -> bool {
        let name = match self.host.strip_prefix('[') {
            Some(rest) => rest.split(']').next(),
            None => self.host.split(':').next(),
        };
        matches!(name, Some("localhost" | "127.0.0.1" | "::1"))
    }

    /// Compared as hashes, so that the time it takes tells nothing about the token.
    pub fn knows(&self, token: &str) -> bool {
        sha256(self.token.as_bytes()) == sha256(token.as_bytes())
    }

    pub fn post(&self) -> bool {
        self.method == "POST"
    }

    /// The JSON that a POST request brings.
    pub fn json(&self) -> Res<Value> {
        if self.post() {
            serde_json::from_slice(&self.body).map_err(ctx("request"))
        } else {
            Ok(Value::Null)
        }
    }

    pub fn value(&self, key: &str) -> Option<String> {
        oauth::value_of(&self.query, key)
    }

    pub fn need(&self, key: &str) -> Res<String> {
        self.value(key).ok_or(format!("\"{key}\" is missing"))
    }
}

pub fn respond(mut stream: TcpStream, status: &str, kind: &str, body: &str) {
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

/// Answers a request under `/api/`, if it knows the token.
pub fn respond_api(
    stream: TcpStream,
    request: &Request,
    token: &str,
    answer: impl FnOnce() -> Res<Value>,
) {
    let (status, answer) = if request.knows(token) {
        match answer() {
            Ok(answer) => ("200 OK", answer),
            Err(error) => ("400 Bad Request", json!({"error": error})),
        }
    } else {
        let error = "Open the whole address that doordie has printed";
        ("401 Unauthorized", json!({"error": error}))
    };
    respond(stream, status, "application/json", &answer.to_string());
}

/// Asks the server behind `address`. `None` means that nobody is there.
pub fn ask(address: &str, path: &str, body: Option<&Value>) -> Option<Res<Value>> {
    // Signing in to an MCP server lasts as long as the user needs.
    let patience = Duration::from_secs(if body.is_some() { 600 } else { 3 });
    let (page, token) = address.split_once('#')?;
    let (http, url) = (llm::http(), format!("{page}api/{path}"));
    let bearer = format!("Bearer {token}");
    let answer = match body {
        Some(body) => {
            let request = http.post(url).config().timeout_global(Some(patience)).build();
            request.header("Authorization", bearer).send(body.to_string())
        }
        None => {
            let request = http.get(url).config().timeout_global(Some(patience)).build();
            request.header("Authorization", bearer).call()
        }
    };
    let mut answer = answer.ok()?;
    let good = answer.status().is_success();
    // Another program may have taken the port, and does not answer in JSON.
    let answer = answer.body_mut().read_to_string().ok()?;
    let answer: Value = serde_json::from_str(&answer).ok()?;
    match answer["error"].as_str().filter(|_| !good) {
        Some(error) => Some(Err(error.to_string())),
        None => good.then_some(Ok(answer)),
    }
}
