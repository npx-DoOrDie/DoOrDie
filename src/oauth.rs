//! Browser sign-in for MCP servers, following the authorization part of revision 2026-07-28:
//! discovery, client registration, authorization code with PKCE, refresh and step-up.

use crate::crypto::{base64url, random_token, sha256};
use crate::util::{Res, base64, ctx, list, lock, now, one_line, text};
use crate::{sys, ui};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(30);
/// How long the user has for the sign-in page.
const PATIENCE: Duration = Duration::from_secs(300);
/// Tokens are renewed this many seconds before they expire.
const MARGIN: u64 = 60;

/// Whether someone is there to sign in.
static ATTENDED: AtomicBool = AtomicBool::new(false);
/// The sign-in that waits for an address pasted into the terminal.
static PASTE: Mutex<Option<Sender<String>>> = Mutex::new(None);

pub fn set_attended(attended: bool) {
    ATTENDED.store(attended, Ordering::Relaxed);
}

/// Takes a line typed by the user if it is the address a waiting sign-in needs.
pub fn offer(line: &str) -> bool {
    let answer = line.contains("state=") && (line.contains("code=") || line.contains("error="));
    let query = line.trim().split_once('?').map(|(_, query)| query.to_string());
    match (&*lock(&PASTE), query) {
        (Some(waiting), Some(query)) if answer => waiting.send(query).is_ok(),
        _ => false,
    }
}

/// Where a server's credentials are kept.
pub fn file(dir: &Path, server: &str) -> PathBuf {
    // Different names must not share a file, so everything unusual is spelled out.
    dir.join(format!("{}.json", encode(server)))
}

/// The credentials of one server.
pub struct Auth {
    server: String,
    url: String,
    config: Value,
    file: PathBuf,
    http: ureq::Agent,
    saved: Mutex<Value>,
}

/// An authorization server as its metadata describes it.
struct Provider {
    resource: String,
    scopes: Value,
    metadata: Value,
}

struct Client {
    id: String,
    secret: String,
    method: String,
}

impl Auth {
    pub fn new(server: &str, url: &str, config: &Value, dir: &Path, http: ureq::Agent) -> Self {
        let file = file(dir, server);
        let saved = load(&file, url);
        Self {
            server: server.to_string(),
            url: url.to_string(),
            config: config["oauth"].clone(),
            file,
            http,
            saved: Mutex::new(saved),
        }
    }

    pub fn signed_in(&self) -> bool {
        lock(&self.saved)["access_token"].is_string()
    }

    /// The access token to send, renewed if it is about to expire.
    pub fn token(&self) -> Option<String> {
        let mut saved = lock(&self.saved);
        let expired = saved["expires_at"].as_u64().is_some_and(|at| at < now() + MARGIN);
        if expired && saved["refresh_token"].is_string() {
            // If this fails, the server says 401 and `renew` decides what to do.
            let _ = self.refresh(&mut saved);
        }
        saved["access_token"].as_str().map(str::to_string)
    }

    /// Gets a new token after the server refused `used`; `challenge` is its WWW-Authenticate.
    pub fn renew(&self, challenge: &str, used: Option<&str>, more_scopes: bool) -> Res<()> {
        let mut saved = lock(&self.saved);
        if saved["access_token"].is_string() && saved["access_token"].as_str() != used {
            // Another agent was faster.
            return Ok(());
        }
        let stored = load(&self.file, &self.url);
        if stored["access_token"].is_string() && stored["access_token"].as_str() != used {
            // Someone has used `doordie --login` meanwhile.
            *saved = stored;
            return Ok(());
        }
        if !more_scopes && saved["refresh_token"].is_string() && self.refresh(&mut saved)? {
            return Ok(());
        }
        self.sign_in(&mut saved, challenge)
    }

    /// Signs in even though the server has not asked for it.
    pub fn login(&self) -> Res<()> {
        self.sign_in(&mut lock(&self.saved), "")
    }

    /// Uses the refresh token. `false` means that the user has to sign in again.
    fn refresh(&self, saved: &mut Value) -> Res<bool> {
        // Refresh tokens often work only once, and another process may have used this one.
        let stored = load(&self.file, &self.url);
        if stored["access_token"].is_string() && stored["access_token"] != saved["access_token"] {
            *saved = stored;
            return Ok(true);
        }
        let client = Client {
            id: text(&saved["client_id"]),
            secret: self.secret(saved),
            method: text(&saved["auth_method"]),
        };
        let form = [
            ("grant_type", "refresh_token"),
            ("refresh_token", &*text(&saved["refresh_token"])),
            ("resource", &*text(&saved["resource"])),
        ];
        let endpoint = text(&saved["token_endpoint"]);
        let (status, reply) = self.ask_token(&endpoint, &client, &form)?;
        if status >= 500 || status == 429 {
            return Err(format!("token refresh failed: HTTP {status}"));
        }
        if status >= 400 || !reply["access_token"].is_string() {
            if let Some(map) = saved.as_object_mut() {
                map.remove("refresh_token");
                map.remove("access_token");
            }
            self.store(saved)?;
            return Ok(false);
        }
        self.accept(saved, &reply)?;
        Ok(true)
    }

    /// A secret from mcp.json is never copied into the file.
    fn secret(&self, saved: &Value) -> String {
        Some(text(&self.config["clientSecret"]))
            .filter(|secret| !secret.is_empty())
            .unwrap_or_else(|| text(&saved["client_secret"]))
    }

    fn accept(&self, saved: &mut Value, reply: &Value) -> Res<()> {
        let kind = reply["token_type"].as_str().unwrap_or("Bearer");
        if !kind.eq_ignore_ascii_case("bearer") {
            return Err(format!("the token type \"{kind}\" is not supported"));
        }
        saved["access_token"] = reply["access_token"].clone();
        saved["expires_at"] = match &reply["expires_in"] {
            // Some servers send the number as text.
            Value::Null => Value::Null,
            seconds => json!(now() + text(seconds).parse::<f64>().unwrap_or(3600.0) as u64),
        };
        for key in ["refresh_token", "scope"] {
            // Left out means unchanged.
            if reply[key].is_string() {
                saved[key] = reply[key].clone();
            }
        }
        self.store(saved)
    }

    fn store(&self, saved: &Value) -> Res<()> {
        let error = |e| ctx(self.file.display())(e);
        let dir = self.file.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir).map_err(error)?;
        sys::make_private(dir).map_err(error)?;
        std::fs::write(dir.join(".gitignore"), "*\n").map_err(error)?;
        let fresh = self.file.with_extension("tmp");
        std::fs::write(&fresh, format!("{saved:#}\n")).map_err(error)?;
        sys::make_private(&fresh).map_err(error)?;
        std::fs::rename(&fresh, &self.file).map_err(error)
    }

    fn sign_in(&self, saved: &mut Value, challenge: &str) -> Res<()> {
        static FAILED: Mutex<Option<HashSet<String>>> = Mutex::new(None);
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        let hint = format!("sign in with: doordie --login {}", self.server);
        if !ATTENDED.load(Ordering::Relaxed) {
            return Err(format!("the server wants a sign-in; {hint}"));
        }
        let _guard = lock(&ONE_AT_A_TIME);
        // Asked once and not answered: the user has left, so do not hold up every agent.
        if lock(&FAILED).as_ref().is_some_and(|failed| failed.contains(&self.server)) {
            return Err(format!("the sign-in was not completed; {hint}"));
        }
        let result = self.authorize(saved, challenge);
        if result.is_err() {
            lock(&FAILED).get_or_insert_default().insert(self.server.clone());
        }
        result
    }

    fn authorize(&self, saved: &mut Value, challenge: &str) -> Res<()> {
        if !self.trusts(&self.url) {
            return Err("tokens are not sent over an unencrypted connection; use https".into());
        }
        let provider = self.discover(challenge)?;
        let metadata = &provider.metadata;
        let issuer = text(&metadata["issuer"]);
        let endpoint = |key: &str| {
            let url = text(&metadata[key]);
            if self.trusts(&url) { Ok(url) } else { Err(format!("{issuer}: no usable {key}")) }
        };
        let (authorize, token) = (endpoint("authorization_endpoint")?, endpoint("token_endpoint")?);
        if !list(&metadata["code_challenge_methods_supported"]).contains(&"S256".into()) {
            return Err(format!("{issuer} does not support PKCE with S256, which MCP requires"));
        }

        // Credentials belong to the server that issued them.
        let same = saved["issuer"] == *issuer && saved["client_id"].is_string();
        let old = if same { saved.clone() } else { json!({}) };
        let configured = text(&self.config["clientId"]);
        let fixed_port = self.config["callbackPort"].as_u64();
        let old_port = old["port"].as_u64().filter(|_| configured.is_empty());
        let (listeners, port, reused) = listen(fixed_port, old_port)?;
        let redirect = format!("http://localhost:{port}/callback");
        let client = if !configured.is_empty() {
            let secret = text(&self.config["clientSecret"]);
            let method = secret_method(metadata, &secret);
            Client { id: configured, secret, method }
        } else if reused {
            Client {
                id: text(&old["client_id"]),
                secret: text(&old["client_secret"]),
                method: text(&old["auth_method"]),
            }
        } else {
            self.register(metadata, &redirect)?
        };

        let scope = self.scope(&provider, challenge, &old);
        let (state, verifier) = (random_token()?, random_token()?);
        let mut query = vec![
            ("response_type", "code"),
            ("client_id", &*client.id),
            ("redirect_uri", &*redirect),
            ("state", &*state),
            ("code_challenge_method", "S256"),
            ("resource", &*provider.resource),
        ];
        let code_challenge = base64url(&sha256(verifier.as_bytes()));
        query.push(("code_challenge", &code_challenge));
        if !scope.is_empty() {
            query.push(("scope", &scope));
        }
        let separator = if authorize.contains('?') { '&' } else { '?' };
        let page = format!("{authorize}{separator}{}", form(&query));
        // Before the address is shown, so that no answer comes too early.
        let (sender, receiver) = channel();
        *lock(&PASTE) = Some(sender.clone());
        ui::warn(&format!(
            "{} wants you to sign in at {}. If no browser opens, open this address:\n{page}\nIf the browser runs on another computer and ends on a page that does not load, paste the address of that page here.",
            self.server,
            split_url(&authorize).0
        ));
        open_browser(&page);
        let answer = wait_for_answer(listeners, &state, (sender, receiver))?;

        // RFC 9207: an answer from another server must not even have its error shown.
        let iss = value_of(&answer, "iss");
        let promised = metadata["authorization_response_iss_parameter_supported"] == true;
        if iss.as_ref().is_some_and(|iss| *iss != issuer) || (promised && iss.is_none()) {
            return Err("the answer does not come from the expected authorization server".into());
        }
        if let Some(error) = value_of(&answer, "error") {
            let detail = value_of(&answer, "error_description").unwrap_or_default();
            return Err(format!(
                "sign-in refused: {}",
                one_line(&format!("{error} {detail}"), 300)
            ));
        }
        let code = value_of(&answer, "code").ok_or("the answer contains no code")?;
        let form = [
            ("grant_type", "authorization_code"),
            ("code", &*code),
            ("redirect_uri", &*redirect),
            ("code_verifier", &*verifier),
            ("resource", &*provider.resource),
        ];
        let (status, reply) = self.ask_token(&token, &client, &form)?;
        if status >= 400 || !reply["access_token"].is_string() {
            return Err(format!("no token: HTTP {status} {}", describe(&reply)));
        }
        let stored_secret =
            if self.config["clientSecret"].is_null() { &*client.secret } else { "" };
        *saved = json!({
            "url": self.url,
            "issuer": issuer,
            "token_endpoint": token,
            "resource": provider.resource,
            "client_id": client.id,
            "client_secret": stored_secret,
            "auth_method": client.method,
            "port": port,
            "scope": scope,
        });
        self.accept(saved, &reply)?;
        ui::warn(&format!("Signed in to {}", self.server));
        Ok(())
    }

    /// Only a server on this computer may name other addresses on it.
    fn trusts(&self, url: &str) -> bool {
        url.starts_with("https://") && is_secure(url) || (is_secure(url) && is_local(&self.url))
    }

    /// Finds the authorization server that is responsible for the MCP server.
    fn discover(&self, challenge: &str) -> Res<Provider> {
        let (origin, path) = split_url(&self.url);
        let path = path.trim_end_matches('/');
        let well_known = format!("{origin}/.well-known/oauth-protected-resource");
        let mut places = vec![format!("{well_known}{path}"), well_known];
        places.dedup();
        if let Some(place) = parameter(challenge, "resource_metadata") {
            places = vec![place];
        }
        let resource = places.iter().find_map(|place| {
            self.get(place).filter(|found| !list(&found["authorization_servers"]).is_empty())
        });
        // Servers before revision 2025-06-18 are their own authorization server.
        let resource = resource.unwrap_or_else(|| json!({"authorization_servers": [origin]}));
        let name = match text(&resource["resource"]) {
            name if name.is_empty() => self.url.clone(),
            name if covers(&name, &self.url) => name,
            name => return Err(format!("the server describes itself as {name}, not {}", self.url)),
        };
        let scopes = resource["scopes_supported"].clone();
        let found = |metadata| Ok(Provider { resource: name.clone(), scopes, metadata });
        if let Some(place) = self.config["authServerMetadataUrl"].as_str() {
            let metadata = self.get(place).ok_or(format!("{place} is not usable"))?;
            return found(metadata);
        }
        let issuers = list(&resource["authorization_servers"]);
        for issuer in &issuers {
            let (origin, path) = split_url(issuer);
            let path = path.trim_end_matches('/');
            let mut places = vec![
                format!("{origin}/.well-known/oauth-authorization-server{path}"),
                format!("{origin}/.well-known/openid-configuration{path}"),
                format!("{origin}{path}/.well-known/openid-configuration"),
            ];
            places.dedup();
            let metadata = places.iter().filter_map(|place| self.get(place));
            if let Some(metadata) = metadata.into_iter().find(|m| m["issuer"] == **issuer) {
                return found(metadata);
            }
        }
        Err(format!("no authorization server metadata found for {}", issuers.join(", ")))
    }

    /// Configured scopes, else the ones asked for, else all that the server names.
    fn scope(&self, provider: &Provider, challenge: &str, old: &Value) -> String {
        let words = |value: &Value| -> Vec<String> {
            list(value).iter().flat_map(|s| s.split(' ')).map(str::to_string).collect()
        };
        let mut scopes = words(&self.config["scopes"]);
        if scopes.is_empty() {
            scopes = parameter(challenge, "scope").map(|s| words(&json!(s))).unwrap_or_default();
        }
        if scopes.is_empty() {
            scopes = words(&provider.scopes);
        }
        if scopes.is_empty() {
            return String::new();
        }
        // Keep what was granted before, or the next tool would ask again.
        scopes.extend(words(&old["scope"]));
        let offline = "offline_access".to_string();
        if words(&provider.metadata["scopes_supported"]).contains(&offline) {
            scopes.push(offline);
        }
        let mut seen = HashSet::new();
        scopes.retain(|scope| !scope.is_empty() && seen.insert(scope.clone()));
        scopes.join(" ")
    }

    fn register(&self, metadata: &Value, redirect: &str) -> Res<Client> {
        let endpoint = text(&metadata["registration_endpoint"]);
        let hint = format!("set \"oauth\": {{\"clientId\": ...}} for {} in mcp.json", self.server);
        if !self.trusts(&endpoint) {
            return Err(format!("the server does not register clients by itself; {hint}"));
        }
        let body = json!({
            "client_name": "doordie",
            "application_type": "native",
            "redirect_uris": [redirect],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
        });
        let request = self.http.post(&endpoint).config().timeout_global(Some(TIMEOUT)).build();
        let request = request.header("Accept", "application/json");
        let request = request.header("Content-Type", "application/json");
        let (status, reply) = read(request.send(body.to_string()), &endpoint)?;
        let Some(id) = reply["client_id"].as_str() else {
            return Err(format!("registration failed: HTTP {status} {}; {hint}", describe(&reply)));
        };
        let secret = text(&reply["client_secret"]);
        let method = match text(&reply["token_endpoint_auth_method"]) {
            method if method.is_empty() => secret_method(metadata, &secret),
            method => method,
        };
        Ok(Client { id: id.to_string(), secret, method })
    }

    fn ask_token(&self, url: &str, client: &Client, form: &[(&str, &str)]) -> Res<(u16, Value)> {
        let mut form = form.to_vec();
        let mut request = self
            .http
            .post(url)
            .config()
            .timeout_global(Some(TIMEOUT))
            .build()
            .header("Accept", "application/json")
            .header("Content-Type", "application/x-www-form-urlencoded");
        if !client.secret.is_empty() && client.method == "client_secret_basic" {
            let pair = format!("{}:{}", encode(&client.id), encode(&client.secret));
            request = request.header("Authorization", format!("Basic {}", base64(pair.as_bytes())));
        } else {
            form.push(("client_id", &client.id));
            if !client.secret.is_empty() {
                form.push(("client_secret", &client.secret));
            }
        }
        read(request.send(self::form(&form)), url)
    }

    /// Fetches a metadata document.
    fn get(&self, url: &str) -> Option<Value> {
        if !self.trusts(url) {
            return None;
        }
        let request = self.http.get(url).config().timeout_global(Some(TIMEOUT)).build();
        let (status, reply) =
            read(request.header("Accept", "application/json").call(), url).ok()?;
        (status == 200 && reply.is_object()).then_some(reply)
    }
}

/// Credentials are used only for the address they were issued for.
fn load(file: &Path, url: &str) -> Value {
    let saved = std::fs::read_to_string(file).unwrap_or_default();
    serde_json::from_str::<Value>(&saved)
        .ok()
        .filter(|saved| saved["url"] == *url)
        .unwrap_or_else(|| json!({}))
}

type Response = Result<ureq::http::Response<ureq::Body>, ureq::Error>;

fn read(response: Response, url: &str) -> Res<(u16, Value)> {
    let mut response = response.map_err(ctx(url))?;
    let body = response.body_mut().with_config().limit(1 << 20);
    let body = body.lossy_utf8(true).read_to_string().map_err(ctx(url))?;
    let reply = serde_json::from_str(&body).unwrap_or(Value::Null);
    Ok((response.status().as_u16(), reply))
}

fn describe(reply: &Value) -> String {
    let error = format!("{} {}", text(&reply["error"]), text(&reply["error_description"]));
    one_line(&error, 300)
}

fn secret_method(metadata: &Value, secret: &str) -> String {
    let supported = list(&metadata["token_endpoint_auth_methods_supported"]);
    let has = |name: &str| supported.iter().any(|method| method == name);
    let method = match () {
        () if secret.is_empty() => "none",
        () if has("client_secret_post") && !has("client_secret_basic") => "client_secret_post",
        () => "client_secret_basic",
    };
    method.to_string()
}

/// Opens the callback port: the configured one, the registered one, or any.
fn listen(fixed: Option<u64>, old: Option<u64>) -> Res<(Vec<TcpListener>, u16, bool)> {
    let bind = |port: u64| {
        let port = u16::try_from(port).map_err(|_| "callbackPort is not a port".to_string())?;
        let first = TcpListener::bind(("127.0.0.1", port))
            .map_err(ctx(format!("port {port} for the sign-in")))?;
        let port = first.local_addr().map_err(ctx("callback port"))?.port();
        let mut listeners = vec![first];
        // Browsers may resolve localhost to either address.
        listeners.extend(TcpListener::bind(("::1", port)));
        for listener in &listeners {
            listener.set_nonblocking(true).map_err(ctx("callback port"))?;
        }
        Ok::<_, String>((listeners, port))
    };
    if let Some(port) = old.filter(|port| fixed.is_none_or(|fixed| fixed == *port))
        && let Ok((listeners, port)) = bind(port)
    {
        return Ok((listeners, port, true));
    }
    let (listeners, port) = bind(fixed.unwrap_or(0))?;
    Ok((listeners, port, false))
}

/// Waits until the browser comes back or the user pastes the address.
fn wait_for_answer(
    listeners: Vec<TcpListener>,
    state: &str,
    (sender, receiver): (Sender<String>, Receiver<String>),
) -> Res<String> {
    let until = Instant::now() + PATIENCE;
    let answer = loop {
        for listener in &listeners {
            while let Ok((stream, _)) = listener.accept() {
                let (sender, state) = (sender.clone(), state.to_string());
                std::thread::spawn(move || answer_browser(stream, &state, &sender));
            }
        }
        match receiver.recv_timeout(Duration::from_millis(50)) {
            Ok(query) if value_of(&query, "state").as_deref() == Some(state) => break Ok(query),
            Ok(_) => ui::warn("That address belongs to another sign-in"),
            Err(_) if sys::interrupted() => break Err("interrupted".into()),
            Err(_) if Instant::now() >= until => break Err("nobody signed in".into()),
            Err(_) => {}
        }
    };
    *lock(&PASTE) = None;
    // Lets the browser get its page before the process may end.
    std::thread::sleep(Duration::from_millis(100));
    answer
}

fn answer_browser(mut stream: TcpStream, state: &str, sender: &Sender<String>) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut head = BufReader::new((&stream).take(32 << 10));
    let (mut first, mut line) = (String::new(), String::new());
    let _ = head.read_line(&mut first);
    // Everything is read, or closing the connection could discard our answer.
    while matches!(head.read_line(&mut line), Ok(n) if n > 0) && !line.trim().is_empty() {
        line.clear();
    }
    let target = first.strip_prefix("GET ").and_then(|rest| rest.split(' ').next());
    let query = target.and_then(|target| target.strip_prefix("/callback?"));
    let query = query.filter(|query| value_of(query, "state").as_deref() == Some(state));
    let (status, text) = match query {
        None => ("404 Not Found", "Nothing here."),
        Some(query) if value_of(query, "code").is_some() => {
            ("200 OK", "doordie has your answer. You can close this page.")
        }
        Some(_) => ("200 OK", "The sign-in was refused. You can close this page."),
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nReferrer-Policy: no-referrer\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{text}",
        text.len()
    );
    let _ = stream.flush();
    if let Some(query) = query {
        let _ = sender.send(query.to_string());
    }
}

/// Opens the page with `$BROWSER` or the system's default.
fn open_browser(url: &str) {
    let custom = std::env::var("BROWSER").unwrap_or_default();
    let (program, args): (&str, &[&str]) = if !custom.is_empty() {
        (&custom, &[])
    } else if cfg!(windows) {
        // Not `cmd /c start`, which would interpret the `&` in the address.
        ("rundll32", &["url.dll,FileProtocolHandler"])
    } else if cfg!(target_vendor = "apple") {
        ("open", &[])
    } else {
        ("xdg-open", &[])
    };
    let mut command = sys::command(program);
    command.args(args).arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if let Ok(mut child) = command.spawn() {
        std::thread::spawn(move || child.wait());
    }
}

/// Encrypted, or on this computer.
fn is_secure(url: &str) -> bool {
    let (origin, _) = split_url(url);
    origin.strip_prefix("https://").is_some_and(|host| !host.is_empty()) || is_local(url)
}

fn is_local(url: &str) -> bool {
    let (origin, _) = split_url(url);
    let host = origin.split_once("://").map_or("", |(_, host)| host);
    let name = match host.strip_prefix('[') {
        Some(_) => host.split_inclusive(']').next(),
        None => host.split(':').next(),
    };
    origin.starts_with("http") && matches!(name, Some("localhost" | "127.0.0.1" | "[::1]"))
}

/// Splits an address into its lowercase origin and its path, without query and fragment.
fn split_url(url: &str) -> (String, &str) {
    let url = url.split(['?', '#']).next().unwrap_or("");
    let start = url.find("://").map_or(0, |at| at + 3);
    let end = url[start..].find('/').map_or(url.len(), |at| start + at);
    (url[..end].to_ascii_lowercase(), &url[end..])
}

/// Whether the protected resource `resource` includes `url`.
fn covers(resource: &str, url: &str) -> bool {
    let ((a, outer), (b, inner)) = (split_url(resource), split_url(url));
    let outer = outer.trim_end_matches('/');
    let rest = inner.strip_prefix(outer);
    a == b && rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// A parameter of a WWW-Authenticate header.
pub fn parameter(header: &str, name: &str) -> Option<String> {
    let mut rest = header;
    while let Some((before, after)) = rest.split_once('=') {
        let key = before.rsplit([' ', ',']).next().unwrap_or("");
        let after = after.trim_start();
        let (value, tail) = if let Some(quoted) = after.strip_prefix('"') {
            let mut value = String::new();
            let mut chars = quoted.char_indices();
            let mut end = quoted.len();
            while let Some((at, c)) = chars.next() {
                match c {
                    '"' => {
                        end = at + 1;
                        break;
                    }
                    '\\' => value.extend(chars.next().map(|(_, c)| c)),
                    c => value.push(c),
                }
            }
            (value, &quoted[end..])
        } else {
            let end = after.find([',', ' ']).unwrap_or(after.len());
            (after[..end].to_string(), &after[end..])
        };
        if key.eq_ignore_ascii_case(name) {
            return Some(value);
        }
        rest = tail;
    }
    None
}

fn encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte as char);
        } else {
            out += &format!("%{byte:02X}");
        }
    }
    out
}

fn decode(value: &str) -> String {
    let mut out = Vec::new();
    let mut bytes = value.bytes();
    while let Some(byte) = bytes.next() {
        match byte {
            b'+' => out.push(b' '),
            b'%' => {
                let hex: String = bytes.by_ref().take(2).map(char::from).collect();
                out.extend(u8::from_str_radix(&hex, 16));
            }
            byte => out.push(byte),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn form(values: &[(&str, &str)]) -> String {
    let pairs = values.iter().map(|(key, value)| format!("{key}={}", encode(value)));
    pairs.collect::<Vec<_>>().join("&")
}

fn value_of(query: &str, name: &str) -> Option<String> {
    let query = query.split('#').next().unwrap_or("");
    let mut pairs = query.split('&').filter_map(|pair| pair.split_once('='));
    pairs.find(|(key, _)| *key == name).map(|(_, value)| decode(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_challenges() {
        let header = r#"Bearer realm="a, scope=\"x\"", error=invalid_token, resource_metadata="https://a/b?c=d", scope="r w""#;
        let get = |name| parameter(header, name);
        assert_eq!(get("resource_metadata").unwrap(), "https://a/b?c=d");
        assert_eq!(get("scope").unwrap(), "r w");
        assert_eq!(get("error").unwrap(), "invalid_token");
        assert_eq!(get("realm").unwrap(), "a, scope=\"x\"");
        assert!(get("nope").is_none() && parameter("Bearer", "scope").is_none());
    }

    #[test]
    fn checks_addresses() {
        assert!(is_secure("https://a.example/x") && is_secure("http://localhost:1/x"));
        assert!(is_secure("http://127.0.0.1") && is_secure("http://[::1]:80/"));
        for bad in
            ["", "https://", "http://a.example", "http://localhost.evil.example", "file:///x"]
        {
            assert!(!is_secure(bad), "{bad}");
        }
        assert!(covers("https://A.example/mcp", "https://a.example/mcp/"));
        assert!(covers("https://a.example/", "https://a.example/mcp?x=1"));
        assert!(!covers("https://a.example/mc", "https://a.example/mcp"));
        assert!(!covers("https://b.example", "https://a.example"));
    }

    #[test]
    fn encodes_forms() {
        let encoded = form(&[("a", "x y&ü"), ("b", "1")]);
        assert_eq!(encoded, "a=x%20y%26%C3%BC&b=1");
        assert_eq!(value_of(&encoded, "a").unwrap(), "x y&ü");
        assert_eq!(value_of("a=1+2%", "a").unwrap(), "1 2");
    }

    #[test]
    fn chooses_how_to_send_the_secret() {
        let metadata = json!({"token_endpoint_auth_methods_supported": ["client_secret_post"]});
        assert_eq!(secret_method(&metadata, "s"), "client_secret_post");
        assert_eq!(secret_method(&json!({}), "s"), "client_secret_basic");
        assert_eq!(secret_method(&metadata, ""), "none");
    }
}
