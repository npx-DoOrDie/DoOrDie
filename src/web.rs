//! What a run at work answers to the server of the web client and to other processes.

use crate::agent::{App, FROM_USER, Handle};
use crate::http::{self, Request, respond, respond_api};
use crate::runs::Run;
use crate::util::{Res, lock, now, text};
use crate::{docker, events, files, oauth, run, sys, ui};
use serde_json::{Value, json};
use std::net::TcpStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

/// Someone who has not asked for this many seconds has left. Browsers slow down hidden pages.
const GONE: u64 = 90;

static PAGE: OnceLock<Page> = OnceLock::new();

struct Page {
    port: u16,
    token: String,
    app: Arc<App>,
    /// When a browser asked last.
    seen: AtomicU64,
}

/// Starts to answer. The address is in the folder of the run.
pub fn start(app: &Arc<App>, run: &Run) -> Res<()> {
    let (host, port, token) = match std::env::var(docker::WEB) {
        // Docker passes the port on to the outer address of the container.
        Ok(given) => {
            let (port, token) = given.split_once(':').ok_or("unusable port for the run")?;
            let port = port.parse().map_err(|_| "unusable port for the run")?;
            ("0.0.0.0", port, token.to_string())
        }
        Err(_) => {
            let token = crate::crypto::random_token()?;
            ("127.0.0.1", http::free_port(&app.config.root)?, token)
        }
    };
    let address = http::address(port, &token);
    let page = Page { port, token, app: app.clone(), seen: AtomicU64::new(0) };
    PAGE.set(page).map_err(|_| "the run answers already")?;
    http::listen(host, port, serve)?;
    run.publish(&address)
}

/// The port that a browser on the user's computer reaches.
pub fn port() -> Option<u16> {
    PAGE.get().map(|page| page.port)
}

/// Whether someone has the run open in a browser.
pub fn watched() -> bool {
    PAGE.get().is_some_and(|page| now().saturating_sub(page.seen.load(Ordering::Relaxed)) < GONE)
}

fn callback(request: &Request) -> Option<&'static str> {
    let expected = request.method == "GET" && request.path == "/callback";
    expected.then(|| oauth::callback(&request.query)).flatten()
}

/// Answers the browser that comes back from a sign-in, on a port that serves nothing else.
pub fn serve_callback(stream: TcpStream) {
    let _ = stream.set_nonblocking(false);
    let answer = Request::read(&stream).as_ref().and_then(callback);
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
    if let Some(answer) = callback(&request) {
        return respond(stream, "200 OK", "text/plain", answer);
    }
    match PAGE.get().filter(|_| request.path.starts_with("/api/")) {
        Some(page) => {
            respond_api(stream, &request, &page.token, || page.answer(&request));
        }
        None => respond(stream, "404 Not Found", "text/plain", "Nothing here."),
    }
}

impl Page {
    fn answer(&self, request: &Request) -> Res<Value> {
        let body = request.json()?;
        let field = |key: &str| body[key].as_str().ok_or(format!("\"{key}\" is missing"));
        match (request.post(), &request.path["/api/".len()..]) {
            (false, "alive") => Ok(json!({"request": ui::request()})),
            (false, "state") => {
                self.seen.store(now(), Ordering::Relaxed);
                Ok(self.state())
            }
            (true, "message") => self.message(field("to")?, field("text")?.trim()),
            (true, "stop") => {
                ui::status("Stopped by the user");
                sys::interrupt();
                Ok(json!({}))
            }
            (true, "stop_agent") => {
                let agent = self.agent(field("id")?)?;
                if agent.parent.is_none() {
                    return Err("only the whole run can be stopped here".into());
                }
                ui::status(&format!("{} is stopped by the user", agent.id));
                self.app.stop(&agent);
                Ok(json!({}))
            }
            (true, "sign_in") => self.app.sign_in(field("server")?).map(|()| json!({})),
            _ => files::answer(&self.app.config, request, &body),
        }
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
                json!({"id": agent.id, "parent": agent.parent, "depth": agent.depth, "status": status})
            })
            .collect();
        let (input, output, cost, seconds) = app.usage();
        let usage = json!({"input": input, "output": output, "cost": cost, "seconds": seconds});
        let mut shown = run::shown(&lock(&app.state), true, &agents, &usage);
        shown["request"] = ui::request();
        shown["servers"] = app.known_servers();
        shown
    }
}
