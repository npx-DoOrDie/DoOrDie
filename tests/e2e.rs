//! Runs the real binary against a scripted model API and an old-style MCP server.

use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};

type Script = Arc<Mutex<HashMap<String, VecDeque<(u16, Value)>>>>;

struct World {
    dir: PathBuf,
    url: String,
    script: Script,
    requests: Arc<Mutex<Vec<Value>>>,
}

fn reply(message: Value) -> (u16, Value) {
    let finish = if message.get("tool_calls").is_some() { "tool_calls" } else { "stop" };
    (
        200,
        json!({"choices": [{"message": message, "finish_reason": finish}],
               "usage": {"prompt_tokens": 100, "completion_tokens": 10, "cost": 0.01}}),
    )
}

fn say(text: &str) -> (u16, Value) {
    reply(json!({"role": "assistant", "content": text}))
}

fn call(calls: &[(&str, Value)]) -> (u16, Value) {
    let calls: Vec<_> = calls
        .iter()
        .enumerate()
        .map(|(i, (name, args))| {
            json!({"id": format!("c{i}"), "type": "function",
                   "function": {"name": name, "arguments": args.to_string()}})
        })
        .collect();
    reply(json!({"role": "assistant", "content": null, "tool_calls": calls}))
}

fn decide(decision: &str, message: &str, lead: &str) -> (u16, Value) {
    call(&[(
        "decide",
        json!({"decision": decision, "message": message, "lead": lead, "criteria": ["it works"]}),
    )])
}

fn write_agent(name: &str) -> (&'static str, Value) {
    let file = format!("---\nname: {name}\ndescription: d\n---\nYou are {name}.");
    ("edit", json!({"path": format!(".agents/agents/{name}.md"), "new": file}))
}

fn serve(mut stream: TcpStream, script: &Script, requests: &Mutex<Vec<Value>>) {
    let url = format!("http://{}", stream.local_addr().unwrap());
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    loop {
        let (mut first, mut length, mut session) = (String::new(), 0, false);
        let mut token = String::new();
        if reader.read_line(&mut first).unwrap_or(0) == 0 {
            return;
        }
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let line = line.trim().to_lowercase();
            if let Some(value) = line.strip_prefix("content-length:") {
                length = value.trim().parse().unwrap();
            }
            if let Some(value) = line.strip_prefix("authorization: bearer ") {
                token = value.to_string();
            }
            session |= line == "mcp-session-id: s1";
            if line.is_empty() {
                break;
            }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        if let Some(answer) = oauth(&first, &token, &body, &url, requests) {
            stream.write_all(answer.as_bytes()).unwrap();
            return;
        }
        if let Some(answer) = file(&first) {
            stream.write_all(answer.as_bytes()).unwrap();
            return;
        }
        let body: Value = serde_json::from_slice(&body).unwrap();
        let (status, answer) = if first.contains("/mcp") {
            mcp(&body, session)
        } else if first.contains("/denied") {
            let error =
                json!({"error": "insufficient_scope", "error_description": "Token lacks a scope"});
            (403, error)
        } else if body["messages"][0]["content"].as_str().unwrap().contains("connection test") {
            match token.as_str() {
                "bad" => (401, json!({"error": {"message": "No such key"}})),
                "busy" => (429, json!({"error": {"message": "Too many requests"}})),
                _ => say("OK"),
            }
        } else {
            requests.lock().unwrap().push(body.clone());
            let system = body["messages"][0]["content"].as_str().unwrap();
            let mut script = script.lock().unwrap();
            let who = script.keys().find(|who| system.starts_with(&format!("You are {who}")));
            let who = who.unwrap_or_else(|| panic!("no script for {system}")).clone();
            let next = script.get_mut(&who).unwrap().pop_front();
            next.unwrap_or((400, json!({"error": {"message": "script is over"}})))
        };
        let answer = answer.to_string();
        write!(
            stream,
            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nMcp-Session-Id: s1\r\nContent-Length: {}\r\n\r\n{answer}",
            answer.len()
        )
        .unwrap();
    }
}

/// What a task can link to.
fn file(first: &str) -> Option<String> {
    let (status, kind, content) = match first.split(' ').nth(1).unwrap() {
        "/prompt" => ("200 X", "text/plain; charset=utf-8", "Count the\nsheep\n".to_string()),
        "/page" => ("200 X", "Text/HTML", "<p>Count the goats</p>".to_string()),
        "/long" => ("200 X", "text/plain", "goat ".repeat(50_000)),
        "/missing" => ("404 X", "text/plain", "Not here".to_string()),
        _ => return None,
    };
    Some(format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{content}",
        content.len()
    ))
}

/// The MCP server at /safe/mcp wants a token from the authorization server at /auth. The first
/// token expires at once, the second one lacks a scope, the third one is good.
fn oauth(
    first: &str,
    token: &str,
    body: &[u8],
    url: &str,
    log: &Mutex<Vec<Value>>,
) -> Option<String> {
    let path = first.split(' ').nth(1).unwrap();
    let body = String::from_utf8_lossy(body);
    let (mut status, mut extra) = ("200 X", String::new());
    let metadata = format!("resource_metadata=\"{url}/safe-metadata\"");
    let answer = match path.split('?').next().unwrap() {
        "/safe/mcp" if !["t2", "t3"].contains(&token) => {
            status = "401 X";
            extra = format!("WWW-Authenticate: Bearer {metadata}, scope=\"read\"\r\n");
            Value::Null
        }
        "/safe/mcp" if body.contains("tools/call") && token != "t3" => {
            status = "403 X";
            extra = format!(
                "WWW-Authenticate: Bearer error=\"insufficient_scope\", scope=\"write\", {metadata}\r\n"
            );
            Value::Null
        }
        "/safe/mcp" => {
            mcp(&serde_json::from_str(&body).unwrap(), !body.contains("server/discover")).1
        }
        "/safe-metadata" => json!({"resource": format!("{url}/safe/mcp"),
            "authorization_servers": [format!("{url}/auth")]}),
        "/.well-known/oauth-authorization-server/auth" => json!({
            "issuer": format!("{url}/auth"),
            "authorization_endpoint": format!("{url}/auth/authorize"),
            "token_endpoint": format!("{url}/auth/token"),
            "registration_endpoint": format!("{url}/auth/register"),
            "code_challenge_methods_supported": ["S256"],
            "scopes_supported": ["read", "write", "offline_access"],
            "authorization_response_iss_parameter_supported": true}),
        "/auth/register" => {
            log.lock().unwrap().push(json!({"messages": [{"register": body}]}));
            json!({"client_id": "client 1"})
        }
        "/auth/token" => {
            log.lock().unwrap().push(json!({"messages": [{"token": body}]}));
            if body.contains("code=c1") {
                json!({"access_token": "t1", "token_type": "Bearer", "expires_in": 0, "refresh_token": "r1"})
            } else if body.contains("refresh_token=r1") {
                json!({"access_token": "t2", "token_type": "bearer", "expires_in": 3600})
            } else {
                assert!(body.contains("code=c2"), "{body}");
                json!({"access_token": "t3", "token_type": "Bearer"})
            }
        }
        _ => {
            if path.contains("/.well-known/") {
                status = "404 X";
                Value::Null
            } else {
                return None;
            }
        }
    };
    let answer = answer.to_string();
    Some(format!(
        "HTTP/1.1 {status}\r\n{extra}Content-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{answer}",
        answer.len()
    ))
}

fn sign_in_page(output: &mut impl BufRead) -> String {
    let (mut line, mut before) = (String::new(), String::new());
    while !line.contains("/auth/authorize?") {
        before.push_str(&std::mem::take(&mut line));
        assert!(output.read_line(&mut line).unwrap() > 0, "no sign-in page: {before}");
    }
    line.trim().to_string()
}

fn parameter(page: &str, name: &str) -> String {
    let start = page.find(&format!("{name}=")).unwrap() + name.len() + 1;
    page[start..].split('&').next().unwrap().to_string()
}

/// Plays the browser: reads the address from `output` and answers it with `code`.
fn browse(output: &mut impl BufRead, code: &str) -> String {
    let page = sign_in_page(output);
    let get = |name: &str| parameter(&page, name);
    let port =
        get("redirect_uri").split("%3A").last().unwrap().split("%2F").next().unwrap().to_string();
    let issuer = page.split("/authorize").next().unwrap().to_string();
    let visit = |query: &str| {
        let mut stream = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
        write!(stream, "GET /callback?{query} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        answer
    };
    assert!(visit("code=evil&state=wrong").starts_with("HTTP/1.1 404"));
    let answer = visit(&format!("code={code}&state={}&iss={issuer}", get("state")));
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    page
}

/// A server of revision 2025-11-25: no request without a session.
fn mcp(body: &Value, session: bool) -> (u16, Value) {
    let result = match body["method"].as_str().unwrap() {
        "initialize" => json!({"protocolVersion": "2025-11-25", "capabilities": {}}),
        _ if !session => return (400, json!({"error": "no session"})),
        "notifications/initialized" => return (202, Value::Null),
        "tools/list" if body["params"]["cursor"].is_null() => {
            json!({"tools": [{"name": "first", "inputSchema": {"type": "object"}}], "nextCursor": "2"})
        }
        "tools/list" => json!({"tools": [{"name": "add.up", "inputSchema": {"type": "object"}}]}),
        "tools/call" => {
            assert_eq!(body["params"]["name"], "add.up");
            json!({"content": [{"type": "text", "text": "sum is 42"}]})
        }
        other => panic!("unexpected {other}"),
    };
    (200, json!({"jsonrpc": "2.0", "id": body["id"], "result": result}))
}

impl World {
    fn new(name: &str, script: Vec<(&str, Vec<(u16, Value)>)>) -> Self {
        let dir = std::env::temp_dir().join(format!("doordie-e2e-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let script = script.into_iter().map(|(who, replies)| (who.to_string(), replies.into()));
        let script: Script = Arc::new(Mutex::new(script.collect()));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let shared = (script.clone(), requests.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (script, requests) = shared.clone();
                std::thread::spawn(move || serve(stream, &script, &requests));
            }
        });
        Self { dir, url, script, requests }
    }

    fn then(&self, who: &str, replies: Vec<(u16, Value)>) {
        self.script.lock().unwrap().insert(who.into(), replies.into());
    }

    fn command(&self, args: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_doordie"));
        command
            .arg("--no-docker")
            .args(args.split(' '))
            .current_dir(&self.dir)
            .env("OPENAI_BASE_URL", format!("{}/v1/", self.url))
            .env("OPENAI_API_KEY", "k")
            .env("OPENAI_MODEL", "m")
            .env("DOORDIE_HOME", self.dir.join("home"))
            .env("BROWSER", "true")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn run(&self, args: &str) -> Output {
        self.command(args).output().unwrap()
    }

    fn write(&self, path: &str, content: &str) {
        let path = self.dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn state(&self) -> Value {
        let mut runs: Vec<_> = std::fs::read_dir(self.dir.join(".agents/runs"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_dir())
            .collect();
        runs.sort_by_key(|path| {
            path.file_name().unwrap().to_str().unwrap().parse::<u64>().unwrap()
        });
        let file = std::fs::read(runs.pop().unwrap().join("state.json")).unwrap();
        serde_json::from_slice(&file).unwrap()
    }

    /// All requests in which `text` occurs in the last message.
    fn asked(&self, text: &str) -> usize {
        let requests = self.requests.lock().unwrap();
        let last = |r: &&Value| r["messages"].as_array().unwrap().last().unwrap().to_string();
        requests.iter().filter(|r| last(r).contains(text)).count()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[track_caller]
fn check(output: &Output, code: i32, stdout: &str) {
    let errors = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(code), "{errors}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), stdout, "{errors}");
}

#[test]
fn works_until_the_evaluator_accepts() {
    let world = World::new(
        "loop",
        vec![
            (
                "the evaluator",
                vec![
                    (503, json!({"error": {"message": "busy"}})),
                    decide("start", "go", "alpha"), // does not exist yet
                    call(&[write_agent("alpha"), write_agent("helper")]),
                    decide("start", "go", "alpha"),
                    say("I am not sure"), // has to be asked for a decision
                    decide("continue", "too short", ""),
                    call(&[write_agent("beta")]),
                    decide("replan", "another way", "beta"),
                    decide("accept", "seen it", ""),
                ],
            ),
            (
                "alpha",
                vec![
                    call(&[
                        ("agent_start", json!({"agent": "helper", "task": "one"})),
                        (
                            "agent_start",
                            json!({"agent": "helper", "task": "two", "background": true}),
                        ),
                    ]),
                    say("first try"),
                    say("first try, helped"),
                    say("second try"),
                ],
            ),
            (
                "helper",
                vec![say("help"), call(&[("shell", json!({"command": "echo hi"}))]), say("help")],
            ),
            ("beta", vec![say("the result")]),
        ],
    );
    let output = world.run("Get 20 USDC by any means");
    check(&output, 0, "the result\n");
    let state = world.state();
    assert_eq!(state["phase"], "done");
    assert_eq!(state["round"], 3);
    assert_eq!(state["history"].as_array().unwrap().len(), 3);
    assert_eq!(world.asked("there is no agent"), 1);
    assert_eq!(world.asked("Get 20 USDC by any means"), 7);
    assert_eq!(world.asked("too short"), 3);
    // The built-in evaluator is used, so that it improves with every version.
    assert!(!world.dir.join(".agents/agents/evaluator.md").exists());
}

#[test]
fn a_rejected_task_can_be_clarified() {
    let world =
        World::new("reject", vec![("the evaluator", vec![decide("reject", "too vague", "")])]);
    let output = world.run("Do something");
    check(&output, 3, "");
    assert!(String::from_utf8_lossy(&output.stderr).contains("too vague"));
    assert_eq!(world.run("--resume").status.code(), Some(1));

    world.then(
        "the evaluator",
        vec![
            call(&[write_agent("alpha")]),
            decide("start", "go", "alpha"),
            decide("accept", "ok", ""),
        ],
    );
    world.then("alpha", vec![say("fine")]);
    check(&world.run("--resume Write a poem"), 0, "fine\n");
    assert_eq!(world.asked("Added later by the user: Write a poem"), 3);
}

#[test]
fn limits_leave_a_run_that_can_be_resumed() {
    let world = World::new(
        "limits",
        vec![
            ("the evaluator", vec![decide("continue", "more", "")]),
            ("alpha", vec![say("one"), say("two")]),
        ],
    );
    world.write(".agents/agents/alpha.md", "You are alpha.");
    check(&world.run("--agent alpha --max-rounds 1 Work"), 4, "");
    world.then("the evaluator", vec![decide("accept", "ok", "")]);
    check(&world.run("--resume"), 0, "two\n");
    assert_eq!(world.asked("The run was interrupted"), 1);

    world.then("alpha", vec![call(&[("shell", json!({"command": "echo x"}))]), say("three")]);
    let output = world.run("--agent alpha --max-cost 0.005 Work");
    check(&output, 4, "");
    assert!(String::from_utf8_lossy(&output.stderr).contains("cost limit"));
}

#[test]
fn a_full_context_is_summarized() {
    let too_long = json!({"error": {"message": "maximum context length exceeded: 9 tokens"}});
    let world = World::new(
        "compact",
        vec![(
            "alpha",
            vec![
                call(&[("shell", json!({"command": "echo LONG-OUTPUT"}))]),
                (400, too_long),
                say("SUMMARY"),
                say("end"),
            ],
        )],
    );
    world.write(".agents/agents/alpha.md", "You are alpha.");
    check(&world.run("--agent alpha --no-eval Work"), 0, "end\n");
    let requests = world.requests.lock().unwrap();
    let last = requests.last().unwrap()["messages"].to_string();
    assert!(last.contains("SUMMARY") && !last.contains("LONG-OUTPUT"));
    assert!(last.contains("Work"));
}

#[test]
fn a_summary_keeps_the_latest_messages() {
    let shell = |command: &str| call(&[("shell", json!({"command": command}))]);
    let refuse = |message: &str| (400, json!({"error": {"message": message}}));
    let world = World::new(
        "tail",
        vec![(
            "alpha",
            vec![
                shell("echo FIRST; head -c 9000 /dev/zero | tr '\\0' x"),
                shell("echo SECOND"),
                refuse("maximum context length exceeded: 9 tokens"),
                // The model can't summarize either; the work goes on all the same.
                refuse("no"),
                say("end"),
            ],
        )],
    );
    world.write(".agents/agents/alpha.md", "You are alpha.");
    check(&world.run("--agent alpha --no-eval Work"), 0, "end\n");
    let requests = world.requests.lock().unwrap();
    let summarized = requests[3]["messages"].to_string();
    assert!(summarized.contains("FIRST") && !summarized.contains("SECOND"));
    let messages = requests.last().unwrap()["messages"].as_array().unwrap();
    let roles: Vec<_> = messages.iter().map(|m| m["role"].as_str().unwrap()).collect();
    assert_eq!(roles, ["system", "user", "assistant", "user", "assistant", "tool"]);
    assert!(messages[2]["content"].as_str().unwrap().contains("alpha-1.full-"));
    assert!(messages[5]["content"].as_str().unwrap().contains("SECOND"));
}

#[test]
fn a_run_survives_errors() {
    let broken = || (400, json!({"error": {"message": "no"}}));
    let echo = || call(&[("shell", json!({"command": "echo x"}))]);
    let world = World::new("errors", vec![("alpha", vec![broken()])]);
    world.write(".agents/agents/alpha.md", "You are alpha.");
    world.write(".agents/agents/beta.md", "You are beta.");
    // The model has never answered: a wrong key or name must not wait for ever.
    assert_eq!(world.run("--agent alpha Work").status.code(), Some(1));
    world.then("alpha", vec![echo(), broken()]);
    assert_eq!(world.run("--stop-on-error --agent alpha Work").status.code(), Some(1));

    world.then("alpha", vec![echo(), broken(), broken(), broken()]);
    world.then("beta", vec![say("the result")]);
    world.then(
        "the evaluator",
        vec![
            (401, json!({"error": {"message": "no key"}})),
            decide("replan", "take beta", "beta"),
            decide("accept", "ok", ""),
        ],
    );
    check(&world.run("--agent alpha Work"), 0, "the result\n");
    assert_eq!(world.asked("An error interrupted your work"), 2);
    assert_eq!(world.asked("ended with an error several times"), 2);
    assert_eq!(world.state()["round"], 2);

    // A limit still ends it.
    world.then("alpha", vec![echo()]);
    check(&world.run("--max-minutes 0.05 --agent alpha Work"), 4, "");
}

#[test]
fn a_run_can_be_watched_and_told_from_outside() {
    let wait = if cfg!(windows) {
        "while (!(Test-Path go)) { Start-Sleep -Milliseconds 100 }"
    } else {
        "while ! test -f go; do sleep 0.1; done"
    };
    let world = World::new(
        "outside",
        vec![(
            "alpha",
            vec![call(&[("shell", json!({"command": wait}))]), say("one"), say("two"), say("two")],
        )],
    );
    world.write(".agents/agents/alpha.md", "You are alpha.");
    assert_eq!(world.run("--status").status.code(), Some(1));
    let child = world.command("--agent alpha --no-eval Work").spawn().unwrap();
    while world.requests.lock().unwrap().is_empty() {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let status = world.run("--status");
    let status = String::from_utf8_lossy(&status.stdout).to_string();
    assert!(status.contains("round 1, alpha works") && status.contains("alpha-1"), "{status}");
    check(
        &world.run("--send -- Use --blue"),
        0,
        "Sent. The lead reads it at its next step, or after --resume\n",
    );
    std::thread::sleep(std::time::Duration::from_millis(1500));
    world.write("go", "");
    check(&child.wait_with_output().unwrap(), 0, "one\n");
    assert_eq!(world.asked("Message from the user: Use --blue"), 1);
    let output = world.run("--transcript alpha-1");
    let shown = String::from_utf8_lossy(&output.stdout).to_string();
    assert!(shown.contains("-> shell {") && shown.contains("## assistant\none"), "{shown}");
    assert_eq!(world.run("--transcript nobody").status.code(), Some(1));
}

/// A program that takes the place of Docker and writes down how it is called.
#[cfg(unix)]
#[test]
fn works_in_docker_unless_told_otherwise() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new("docker", vec![("alpha", vec![say("end")])]);
    world.write(".agents/agents/alpha.md", "You are alpha.");
    world.write(
        ".agents/mcp.json",
        r#"{"mcpServers": {"x": {"url": "${MCP_URL}", "disabled": true}}}"#,
    );
    world.write(".env", "FROM_FILE=1");
    world.write(
        "bin/docker",
        "#!/bin/sh\necho \"$@\" >> calls\ncase $1 in\nversion) test ! -f down ;;\nps) cat ps 2>/dev/null ;;\nlogs) echo result ;;\nwait) echo 4 ;;\nesac\n",
    );
    let program = world.dir.join("bin/docker");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", world.dir.join("bin").display(), std::env::var("PATH").unwrap());
    let run = |args: &[&str]| {
        let mut command = world.command("--");
        let mut fresh = Command::new(command.get_program());
        for (name, value) in command.get_envs() {
            fresh.env(name, value.unwrap());
        }
        command = fresh;
        command.args(args).current_dir(&world.dir).env("PATH", &path).env("MCP_URL", "u");
        command.stdin(Stdio::null()).output().unwrap()
    };
    let calls = || std::fs::read_to_string(world.dir.join("calls")).unwrap();

    // In a container, for example in CI, there is nothing to put into another one.
    if std::path::Path::new("/.dockerenv").exists() {
        return;
    }
    let output = run(&["--max-cost", "2", "--agent", "alpha", "Do", "-- it"]);
    check(&output, 4, "result\n");
    let calls_now = calls();
    let start = calls_now.lines().find(|line| line.starts_with("run ")).unwrap();
    assert!(start.contains(":/work ") && start.contains("-e OPENAI_API_KEY "), "{start}");
    assert!(start.contains("-e MCP_URL ") && !start.contains("FROM_FILE"), "{start}");
    assert!(start.contains("OPENAI_BASE_URL=http://host.docker.internal:"), "{start}");
    assert!(start.contains("-p 127.0.0.1:") && start.contains("-e DOORDIE_WEB "), "{start}");
    let image = format!("richage/doordie:{}", env!("CARGO_PKG_VERSION"));
    assert!(start.ends_with(&format!("{image} --resume --id 1")), "{start}");
    let state = world.state();
    assert_eq!((&state["task"], &state["lead"]), (&json!("Do -- it"), &json!("alpha")));
    assert_eq!(state["options"]["limits"]["cost_usd"], 2.0);

    // A second run gets a number and a container of its own.
    world.write("ps", "doordie-x running 1\ndoordie-old exited 7\n");
    check(&run(&["--detach", "--agent", "alpha", "Work"]), 0, "2\n");
    assert!(calls().contains("rm doordie-old") && !calls().contains("rm doordie-x"));
    assert!(calls().contains("--resume --id 2"));
    check(&run(&["--stop", "--id", "1"]), 0, "");
    assert!(calls().contains("stop doordie-x"));
    assert_eq!(run(&["--stop", "--id", "2"]).status.code(), Some(1), "it is not at work");

    // Nobody can be asked, so nothing starts without protection.
    std::fs::remove_file(world.dir.join("ps")).unwrap();
    world.write("down", "");
    let output = run(&["--agent", "alpha", "--no-eval", "Work"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--no-docker"));
    world.write(".agents/doordie.json", r#"{"docker": false}"#);
    check(&run(&["--agent", "alpha", "--no-eval", "Work"]), 0, "end\n");
}

#[test]
fn checks_the_provider_before_anything_starts() {
    let world = World::new("check", vec![("alpha", vec![say("end")])]);
    world.write(".agents/agents/alpha.md", "You are alpha.");
    let run = |key: &str, url: &str| {
        let mut command = world.command("--agent alpha --no-eval Work");
        let output = command.env("OPENAI_API_KEY", key).env("OPENAI_BASE_URL", url).output();
        let output = output.unwrap();
        (output.status.code(), String::from_utf8_lossy(&output.stderr).to_string())
    };
    let url = format!("{}/v1", world.url);
    let (code, errors) = run("bad", &url);
    assert_eq!(code, Some(1), "{errors}");
    assert!(errors.contains("No such key") && errors.contains("OPENAI_API_KEY"), "{errors}");
    assert!(errors.contains(&url) && errors.contains("Model"), "{errors}");
    let nobody = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let (code, errors) = run("k", &format!("http://{nobody}/v1"));
    assert_eq!(code, Some(1), "{errors}");
    assert!(errors.contains("can't be reached"), "{errors}");
    assert!(!world.dir.join(".agents/runs").exists());
    // A provider that is only busy does not keep a long run from starting.
    let (code, errors) = run("busy", &url);
    assert_eq!(code, Some(0), "{errors}");
    assert!(errors.contains("Too many requests"), "{errors}");
}

/// Sends a request to the web client's server, and returns the status and the body.
fn page(port: &str, token: &str, request: &str, body: &str) -> (String, String) {
    let mut stream = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
    write!(
        stream,
        "{request} HTTP/1.1\r\nHost: localhost:{port}\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    (head.split(' ').nth(1).unwrap().to_string(), body.to_string())
}

/// The server of the web client, which ends with the test.
struct Hub {
    port: String,
    token: String,
}

impl Hub {
    fn new(world: &World) -> Self {
        let address = String::from_utf8(world.run("--serve").stdout).unwrap();
        let (port, token) =
            address.trim().split_once("localhost:").unwrap().1.split_once("/#").unwrap();
        Self { port: port.into(), token: token.into() }
    }

    fn get(&self, path: &str) -> (String, Value) {
        let (status, body) = page(&self.port, &self.token, &format!("GET /api/{path}"), "");
        (status, serde_json::from_str(&body).unwrap())
    }

    fn post(&self, path: &str, body: Value) -> (String, Value) {
        let request = format!("POST /api/{path}");
        let (status, body) = page(&self.port, &self.token, &request, &body.to_string());
        (status, serde_json::from_str(&body).unwrap())
    }

    /// Asks until the answer is as wanted.
    fn until(&self, path: &str, good: impl Fn(&Value) -> bool) -> Value {
        for _ in 0..400 {
            let answer = self.get(path).1;
            if good(&answer) {
                return answer;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("{path}: {}", self.get(path).1);
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        if TcpStream::connect(format!("127.0.0.1:{}", self.port)).is_ok() {
            let _ = self.post("quit", json!({}));
        }
    }
}

#[test]
fn runs_can_be_started_steered_and_resumed_in_the_browser() {
    let wait = || call(&[("agent_wait", json!({"seconds": 60}))]);
    let world = World::new(
        "page",
        vec![
            ("alpha", vec![wait(), say("end")]),
            ("the evaluator", vec![decide("reject", "Which color?", "")]),
        ],
    );
    world.write(".agents/agents/alpha.md", "You are alpha.");
    let hub = Hub::new(&world);
    let port = &*hub.port;
    let address = format!("http://localhost:{port}/#{}\n", hub.token);
    check(&world.run("--serve"), 0, &address); // there is only one
    assert_eq!(page(port, "", "GET /", "").0, "200");
    assert_eq!(page(port, "wrong", "GET /api/hub", "").0, "401");
    let mut other = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
    write!(other, "GET / HTTP/1.1\r\nHost: evil.example\r\n\r\n").unwrap();
    let mut answer = String::new();
    other.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 403"), "{answer}");

    // The key can be set, but never be read.
    let folder = world.dir.display().to_string();
    assert_eq!(hub.post("setup", json!({"OPENAI_API_KEY": "secret"})).0, "200");
    let (_, setup) = hub.get(&format!("setup?folder={folder}"));
    assert_eq!(setup["settings"]["OPENAI_MODEL"], json!({"value": "m", "from": "environment"}));
    assert!(!setup.to_string().contains("secret"), "{setup}");

    // One run comes from the terminal, and the other one from the browser at the same time.
    let id = String::from_utf8(world.run("--detach --agent alpha --no-eval Work").stdout).unwrap();
    assert_eq!(id, "1\n");
    let task = json!({"folder": folder, "docker": false, "task": "Paint it", "max_cost": "3"});
    let (status, started) = hub.post("start", task);
    assert_eq!((&*status, &started["id"]), ("200", &json!(2)), "{started}");
    let (first, second) = (format!("folder={folder}&id=1"), format!("folder={folder}&id=2"));
    hub.until(&format!("events?{first}"), |events| events.to_string().contains("agent_wait"));
    let (_, state) = hub.get(&format!("state?{first}"));
    assert_eq!((&state["live"], &state["run"]["task"]), (&json!(true), &json!("Work")));
    assert_eq!(state["agents"][0]["status"], "working");

    // Only the user's own files can be changed, and only to something usable.
    let file = |name: &str, text: &str| {
        hub.post(&format!("file?{first}"), json!({"name": name, "text": text})).0
    };
    assert_eq!(file("agents/alpha.md", "You are alpha, again."), "200");
    assert_eq!(file("doordie.json", "{"), "400");
    assert_eq!(file("../.env", "A=1"), "400");
    assert_eq!(file("agents/../../x.md", "A"), "400");
    let read = |name: &str| hub.get(&format!("file?{first}&name={name}"));
    assert!(read("agents%2Falpha.md").1.to_string().contains("again"));
    assert!(read("agents/evaluator.md").1.to_string().contains("You are the evaluator"));
    #[cfg(unix)]
    {
        world.write("outside.md", "secret");
        let link = world.dir.join(".agents/agents/link.md");
        std::os::unix::fs::symlink(world.dir.join("outside.md"), &link).unwrap();
        assert_eq!(read("agents/link.md").0, "400");
        std::fs::remove_file(link).unwrap();
    }

    let post = |path: &str, run: &str, body: Value| hub.post(&format!("{path}?{run}"), body);
    let refused = post("stop_agent", &first, json!({"id": "alpha-1"})).0;
    assert_eq!(refused, "400", "the lead goes on");
    assert_eq!(post("delete", &first, json!({})).0, "400", "it is at work");
    assert_eq!(post("message", &first, json!({"to": "alpha-1", "text": "Use blue"})).0, "200");
    let ended = hub.until(&format!("state?{first}"), |state| state["live"] == false);
    assert_eq!(ended["outcome"], json!({"kind": "done", "text": "end"}));
    assert_eq!(world.asked("Message from the user: Use blue"), 1);

    // An answer to a rejected task is given where the question was read.
    let ended = hub.until(&format!("state?{second}"), |state| state["live"] == false);
    assert_eq!(ended["outcome"], json!({"kind": "rejected", "text": "Which color?"}));
    let error = post("resume", &second, json!({"docker": false, "task": ""}));
    assert!(error.0 == "400" && error.1["error"].as_str().unwrap().contains("ended"), "{error:?}");
    world.then("the evaluator", vec![decide("start", "go", "alpha"), decide("accept", "ok", "")]);
    world.then("alpha", vec![wait(), say("painted")]);
    let (status, resumed) = post("resume", &second, json!({"docker": false, "task": "Blue"}));
    assert_eq!((&*status, &resumed["id"]), ("200", &json!(2)), "{resumed}");
    hub.until(&format!("events?{second}"), |events| events.to_string().contains("agent_wait"));
    // By the evaluator and by the lead.
    assert_eq!(world.asked("Added later by the user: Blue"), 2);
    assert_eq!(world.state()["options"]["limits"]["cost_usd"], 3.0, "kept from the start");
    assert_eq!(world.run("--resume --id 2").status.code(), Some(1), "it is at work");
    assert_eq!(post("stop", &second, json!({})).0, "200");
    let stopped = hub.until(&format!("state?{second}"), |state| state["live"] == false);
    assert_eq!(stopped["outcome"]["kind"], "unfinished");

    // Everything can be ended at once, and goes on later.
    world.then("alpha", vec![wait()]);
    assert_eq!(post("resume", &second, json!({"docker": false, "task": ""})).0, "200");
    assert_eq!(hub.post("stop_all", json!({})).1["stopped"], 1);
    assert_eq!(hub.get(&format!("state?{second}")).1["live"], false);

    let runs = String::from_utf8(world.run("--runs").stdout).unwrap();
    assert!(runs.contains("1  accepted   Work") && runs.contains("2  stopped    Paint"), "{runs}");
    assert_eq!(post("delete", &first, json!({})).0, "200");
    assert_eq!(hub.get("hub").1["runs"].as_array().unwrap().len(), 1);
    check(&world.run("--quit"), 0, "");
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(TcpStream::connect(format!("127.0.0.1:{port}")).is_err(), "the server has left");
}

#[test]
fn speaks_to_old_mcp_servers_and_obeys_switches() {
    let world = World::new(
        "mcp",
        vec![("alpha", vec![call(&[("mcp__calc__add_up", json!({"a": 1}))]), say("end")])],
    );
    world.write(".agents/agents/alpha.md", "---\ntools: [edit, view]\n---\nYou are alpha.");
    let servers = json!({"mcpServers": {"calc": {"url": "${MCP_BASE}/mcp"}}});
    world.write(".agents/mcp.json", &servers.to_string());
    let args = "--agent alpha --no-eval --disable tool:view --disable mcp:calc/first Work";
    let output = world.command(args).env("MCP_BASE", &world.url).output().unwrap();
    check(&output, 0, "end\n");
    assert_eq!(world.asked("sum is 42"), 1);
    let requests = world.requests.lock().unwrap();
    let names: Vec<_> =
        requests[0]["tools"].as_array().unwrap().iter().map(|t| &t["function"]["name"]).collect();
    assert_eq!(names, ["edit", "mcp__calc__add_up"]);
}

#[test]
fn lists_whether_mcp_servers_work() {
    let world = World::new("list", vec![("alpha", vec![say("end")])]);
    world.write(".agents/agents/alpha.md", "You are alpha.");
    let servers = json!({"mcpServers": {
        "calc": {"url": format!("{}/mcp", world.url)},
        "denied": {"url": format!("{}/denied", world.url), "headers": {"Authorization": "Bearer x"}},
        "idle": {"url": format!("{}/mcp", world.url), "disabled": true},
    }});
    world.write(".agents/mpc.json", &servers.to_string());
    let output = world.run("--agent alpha --no-eval Work");
    check(&output, 0, "end\n");
    assert!(String::from_utf8_lossy(&output.stderr).contains("mpc.json is not used"));
    let output = world.run("--list");
    assert!(String::from_utf8_lossy(&output.stderr).contains("mpc.json is not used"));

    std::fs::rename(world.dir.join(".agents/mpc.json"), world.dir.join(".agents/mcp.json"))
        .unwrap();
    let output = world.run("--list");
    assert!(!String::from_utf8_lossy(&output.stderr).contains("is not used"));
    let list = String::from_utf8_lossy(&output.stdout).to_string();
    let line = |name: &str| {
        let line = list.lines().find(|line| line.split_whitespace().nth(1) == Some(name));
        line.unwrap_or_else(|| panic!("{name} is not in {list}"))
    };
    assert!(line("calc").contains("on") && line("calc").contains("2 tools"));
    assert!(line("denied").contains("bad") && line("denied").contains("HTTP 403"));
    assert!(line("denied").contains("Token lacks a scope"));
    assert!(line("idle").contains("off"));
}

#[test]
fn adds_and_removes_mcp_servers() {
    let world = World::new("edit", vec![]);
    let file = || std::fs::read_to_string(world.dir.join(".agents/mcp.json")).unwrap();
    let add = |args: &[&str]| {
        let mut command = world.command("mcp add");
        command.args(args).env("MCP_TOKEN", "secret").output().unwrap()
    };
    let url = format!("{}/mcp", world.url);
    let token = "Authorization=Bearer {env:MCP_TOKEN}";
    let output = add(&["calc", "--url", &url, "--header", token]);
    check(&output, 0, &String::from_utf8_lossy(&output.stdout));
    assert!(file().contains("Bearer {env:MCP_TOKEN}"), "{}", file());
    let list = world.command("--list").env("MCP_TOKEN", "secret").output().unwrap();
    assert!(String::from_utf8_lossy(&list.stdout).contains("2 tools"));
    let list = world.run("--list");
    assert!(String::from_utf8_lossy(&list.stdout).contains("MCP_TOKEN is not set"));

    // What people have written themselves stays, in its order.
    world.write(".agents/mcp.json", r#"{"z": 1, "mcpServers": {"b": {"url": "u", "a": 0}}}"#);
    let output = add(&["a", "npx", "-y", "pkg"]);
    assert_eq!(output.status.code(), Some(0));
    let expected =
        r#"{"z":1,"mcpServers":{"b":{"url":"u","a":0},"a":{"command":"npx","args":["-y","pkg"]}}}"#;
    let compact = |text: String| serde_json::from_str::<Value>(&text).unwrap();
    assert_eq!(compact(file()), compact(expected.into()));
    assert!(file().find("\"z\"") < file().find("\"mcpServers\""));
    assert!(file().find("\"b\"") < file().find("\"command\""));

    let output = add(&["b", "--url", "v"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("mcp remove b"));
    world.write(".agents/auth/b.json", "{}");
    assert_eq!(world.run("mcp remove b").status.code(), Some(0));
    assert!(!file().contains("\"b\"") && !world.dir.join(".agents/auth/b.json").exists());
    assert_eq!(world.run("mcp remove b").status.code(), Some(1));
    assert_eq!(add(&["c"]).status.code(), Some(2));
}

#[test]
fn reads_the_task_from_a_link() {
    let world = World::new("link", vec![("alpha", vec![say("end"), say("end"), say("end")])]);
    world.write(".agents/agents/alpha.md", "You are alpha.");
    let run = |path: &str| world.run(&format!("--agent alpha --no-eval {}/{path}", world.url));
    check(&run("prompt"), 0, "end\n");
    assert_eq!(world.state()["task"], "Count the\nsheep");
    // Agents open by themselves what is not a prompt.
    for path in ["page", "long"] {
        check(&run(path), 0, "end\n");
        assert_eq!(world.asked(&format!("The task is described at {}/{path}.", world.url)), 1);
    }
    let output = run("missing");
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("/missing: HTTP 404"));
}

#[test]
fn signs_in_to_mcp_servers_in_the_browser() {
    let world = World::new(
        "oauth",
        vec![("alpha", vec![call(&[("mcp__safe__add_up", json!({}))]), say("end")])],
    );
    world.write(".agents/agents/alpha.md", "You are alpha.");
    let servers = json!({"mcpServers": {"safe": {"url": format!("{}/safe/mcp", world.url)}}});
    world.write(".agents/mcp.json", &servers.to_string());

    // Nobody is there to sign in.
    let output = world.run("--show alpha");
    assert!(String::from_utf8_lossy(&output.stderr).contains("doordie --login safe"));
    assert!(!String::from_utf8_lossy(&output.stdout).contains("mcp__safe"));

    // A program that does not exist, so that the test opens no window.
    let mut child = world.command("--login safe").env("BROWSER", "no-browser").spawn().unwrap();
    let mut errors = BufReader::new(child.stderr.take().unwrap());
    let page = browse(&mut errors, "c1");
    for part in [
        "code_challenge_method=S256",
        "scope=read%20offline_access&",
        "client_id=client%201&",
        "%2Fsafe%2Fmcp",
    ] {
        assert!(format!("{page}&").contains(part), "{part} is not in {page}");
    }
    check(&child.wait_with_output().unwrap(), 0, "safe is ready, 2 tools\n");
    assert_eq!(world.asked("grant_type=refresh_token"), 1);
    assert_eq!(world.asked("native"), 1);

    let file = world.dir.join(".agents/auth/safe.json");
    let saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!((&saved["access_token"], &saved["refresh_token"]), (&json!("t2"), &json!("r1")));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    }

    // The token is used without a question, but the tool needs one more scope.
    check(&world.run("--agent alpha --no-eval Work"), 0, "end\n");
    assert_eq!(world.asked("the server wants a sign-in"), 1);

    // A run in a container has no terminal: the address comes from the one that started it.
    check(&world.run("--logout safe"), 0, "Signed out\n");
    world.then("alpha", vec![say("again")]);
    let mut run = world.command("--agent alpha --no-eval Work");
    let mut child = run.env("DOORDIE_ATTENDED", "1").env("BROWSER", "no-browser").spawn().unwrap();
    let mut errors = BufReader::new(child.stderr.take().unwrap());
    let page = sign_in_page(&mut errors);
    let issuer = page.split("/authorize").next().unwrap();
    let address = format!(
        "http://localhost/callback?code=c1&state={}&iss={issuer}",
        parameter(&page, "state")
    );
    assert_eq!(world.run(&format!("--send {address}")).status.code(), Some(0));
    check(&child.wait_with_output().unwrap(), 0, "again\n");
    assert!(file.exists());
    assert_eq!(world.asked("/callback?code="), 0, "the address is no message");

    // The token must not go to another address under the same name.
    let moved = json!({"mcpServers": {"safe": {"url": format!("{}/safe/mcp?x", world.url)}}});
    world.write(".agents/mcp.json", &moved.to_string());
    let output = world.run("--show alpha");
    assert!(String::from_utf8_lossy(&output.stderr).contains("doordie --login safe"));

    check(&world.run("--logout safe"), 0, "Signed out\n");
    assert!(!file.exists());
}

#[cfg(unix)]
#[test]
fn a_command_can_not_fill_the_disk() {
    let endless = "cat .agents/runs/*/out/*.log /dev/zero";
    let world = World::new(
        "flood",
        vec![("alpha", vec![call(&[("shell", json!({"command": endless}))]), say("end")])],
    );
    world.write(".agents/agents/alpha.md", "You are alpha.");
    world.write(".agents/doordie.json", r#"{"limits": {"shell_output_mb": 1}}"#);
    check(&world.run("--agent alpha --no-eval Work"), 0, "end\n");
    assert_eq!(world.asked("killed: more than 1 MB of output"), 1);
}

#[cfg(unix)]
#[test]
fn an_interrupt_stops_commands_and_keeps_the_run() {
    let world = World::new(
        "interrupt",
        vec![("alpha", vec![call(&[("shell", json!({"command": "echo $$ > pid; sleep 60"}))])])],
    );
    world.write(".agents/agents/alpha.md", "You are alpha.");
    let child = world.command("--agent alpha --no-eval Work").spawn().unwrap();
    let pid = world.dir.join("pid");
    let read = || std::fs::read_to_string(&pid).unwrap_or_default().trim().to_string();
    while read().is_empty() {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let signal = |args: &[&str]| Command::new("kill").args(args).output().unwrap().status.success();
    assert!(signal(&["-INT", &child.id().to_string()]));
    check(&child.wait_with_output().unwrap(), 4, "");
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(!signal(&["-0", &read()]), "the command is still running");

    world.then("alpha", vec![say("end")]);
    check(&world.run("--resume --no-eval"), 0, "end\n");
}
