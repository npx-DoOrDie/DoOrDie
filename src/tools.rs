//! Built-in tools that touch the machine: shell with background jobs, exact edits, media.

use crate::agent::{App, Handle};
use crate::util::{Res, base64, ctx, lock, text};
use crate::{sys, ui};
use serde_json::{Value, json};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::process::{Child, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub struct Job {
    pub id: usize,
    pub owner: String,
    pub command: String,
    pub log: String,
    pub detached: bool,
    pid: u32,
    state: Mutex<JobState>,
    ended: Condvar,
}

#[derive(Default)]
struct JobState {
    /// How the command ended, once it has.
    exit: Option<String>,
    /// Report the end as a message, because nobody waits for it any more.
    notify: bool,
}

impl Job {
    pub fn status(&self) -> String {
        lock(&self.state).exit.clone().unwrap_or("running".into())
    }

    pub fn kill(&self) {
        let mut state = lock(&self.state);
        state.notify = false;
        if state.exit.is_none() {
            sys::kill_group(self.pid);
        }
    }

    fn output(&self, max: usize) -> String {
        let note = format!("; everything is in {}", self.log);
        read_ends(&self.log, max, &note).unwrap_or_default()
    }

    /// Waits for the process. One that floods its log is killed before it fills the disk.
    fn watch(&self, child: &mut Child, max_bytes: u64) -> String {
        let mut pause = Duration::from_millis(2);
        loop {
            match child.try_wait() {
                Ok(None) => {}
                Ok(Some(status)) => {
                    return match status.code() {
                        Some(code) => format!("exit code {code}"),
                        None => status.to_string(),
                    };
                }
                Err(error) => return error.to_string(),
            }
            if std::fs::metadata(&self.log).is_ok_and(|log| log.len() > max_bytes) {
                sys::kill_group(self.pid);
                let _ = child.wait();
                return format!("killed: more than {} MB of output", max_bytes >> 20);
            }
            std::thread::sleep(pause);
            pause = (pause * 2).min(Duration::from_millis(100));
        }
    }
}

/// The beginning and the end of a file that may be huge.
fn read_ends(path: &str, max: usize, note: &str) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut bytes = Vec::new();
    if size <= max as u64 {
        file.read_to_end(&mut bytes)?;
        return Ok(String::from_utf8_lossy(&bytes).trim_end().to_string());
    }
    let (head, tail) = (max as u64 * 3 / 5, max as u64 * 2 / 5);
    file.by_ref().take(head).read_to_end(&mut bytes)?;
    let start = String::from_utf8_lossy(&bytes).into_owned();
    bytes.clear();
    file.seek(SeekFrom::Start(size - tail))?;
    file.take(tail).read_to_end(&mut bytes)?;
    let end = String::from_utf8_lossy(&bytes);
    let cut = size - head - tail;
    Ok(format!("{start}\n[... {cut} bytes omitted{note} ...]\n{}", end.trim_end()))
}

/// The shell as program and leading arguments.
pub fn shell_command(setting: &Value) -> Vec<String> {
    let custom: Vec<String> = setting.as_array().into_iter().flatten().map(text).collect();
    if !custom.is_empty() {
        return custom;
    }
    let default: &[&str] = if cfg!(windows) {
        let program = if sys::on_path("pwsh") { "pwsh" } else { "powershell" };
        &[program, "-NoProfile", "-NonInteractive", "-Command"]
    } else if sys::on_path("bash") {
        &["bash", "-c"]
    } else {
        &["sh", "-c"]
    };
    default.iter().map(|part| part.to_string()).collect()
}

pub fn shell(app: &Arc<App>, me: &Arc<Handle>, args: &Value) -> Res<String> {
    let source = args["command"].as_str().ok_or("`command` is required")?;
    let mode = args["mode"].as_str().unwrap_or("wait");
    let detached = mode == "detached";
    let default = app.config.limit("shell_seconds");
    let seconds = args["seconds"].as_u64().unwrap_or(default);
    let seconds = seconds.min(app.config.limit("shell_seconds_max"));

    let id = app.next_number();
    let log = app.run.join("out").join(format!("job-{id}.log"));
    let file = File::create(&log).map_err(ctx(log.display()))?;
    let shell = shell_command(app.config.get("shell"));
    let mut command = sys::command(&shell[0]);
    command.args(&shell[1..]);
    if cfg!(windows) && shell[0].ends_with("powershell") || shell[0] == "pwsh" {
        // Readable output encoding, and the exit code of the last program instead of 0 or 1.
        command.arg(format!(
            "[Console]::OutputEncoding=[Text.Encoding]::UTF8;$ProgressPreference='SilentlyContinue';{source}\nif($LASTEXITCODE){{exit $LASTEXITCODE}}"
        ));
    } else {
        command.arg(source);
    }
    // Output goes to a file, so a forgotten child process can never block the agent.
    command
        .current_dir(&app.config.root)
        .stdin(Stdio::null())
        .stdout(file.try_clone().map_err(ctx("output"))?)
        .stderr(file);
    sys::new_group(&mut command);
    let mut child = command.spawn().map_err(ctx(&shell[0]))?;
    let job = Arc::new(Job {
        id,
        owner: me.id.clone(),
        command: source.to_string(),
        log: log.display().to_string(),
        detached,
        pid: child.id(),
        state: Mutex::new(JobState { exit: None, notify: mode == "background" }),
        ended: Condvar::new(),
    });
    lock(&app.jobs).push(job.clone());

    let max_bytes = app.config.limit("shell_output_mb").max(1) << 20;
    let (watcher, shared) = (job.clone(), app.clone());
    std::thread::spawn(move || {
        let exit = watcher.watch(&mut child, max_bytes);
        let mut state = lock(&watcher.state);
        state.exit = Some(exit.clone());
        watcher.ended.notify_all();
        let notify = state.notify;
        drop(state);
        if notify {
            let output = watcher.output(4000);
            let (id, command) = (watcher.id, crate::util::one_line(&watcher.command, 200));
            let message = format!("Background job {id} ended with {exit}: {command}\n{output}");
            shared.notify(&watcher.owner, message);
        }
    });

    if mode == "background" || detached {
        // Long enough to catch commands that fail at once.
        std::thread::sleep(Duration::from_millis(700));
        let kind = if detached { "detached" } else { "background" };
        return Ok(format!(
            "Started as {kind} job {id}, PID {}, now: {}. Output: {}\n{}",
            job.pid,
            job.status(),
            job.log,
            job.output(4000)
        ));
    }

    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut state = lock(&job.state);
    while state.exit.is_none() {
        if me.stopping(app) {
            drop(state);
            job.kill();
            return Err("stopped".into());
        }
        if Instant::now() >= deadline {
            state.notify = true;
            drop(state);
            return Ok(format!(
                "Still running after {seconds} s, moved to the background as job {id} (PID {}). You will get a message when it ends; go on with other work. Output so far, also in {}:\n{}",
                job.pid,
                job.log,
                job.output(4000)
            ));
        }
        state = job
            .ended
            .wait_timeout(state, Duration::from_millis(100))
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .0;
    }
    let exit = state.exit.clone().unwrap_or_default();
    drop(state);
    lock(&app.jobs).retain(|other| other.id != id);
    let output = job.output(app.config.limit("output_chars") as usize);
    ui::detail(&me.id, &output);
    Ok(match (&*exit, &*output) {
        ("exit code 0", "") => "(no output)".into(),
        ("exit code 0", _) => output,
        _ => format!("{output}\n[{exit}]"),
    })
}

pub fn edit(app: &App, args: &Value) -> Res<String> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _guard = lock(&ONE_AT_A_TIME);
    let path = args["path"].as_str().ok_or("`path` is required")?;
    let new = args["new"].as_str().ok_or("`new` is required")?;
    let old = args["old"].as_str().unwrap_or("");
    let path = app.config.root.join(path);
    let name = path.display();
    if old.is_empty() {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(ctx(parent.display()))?;
        }
        std::fs::write(&path, new).map_err(ctx(&name))?;
        return Ok(format!("Wrote {} bytes to {name}", new.len()));
    }
    let content = std::fs::read_to_string(&path).map_err(ctx(&name))?;
    let (content, count) = replace(&content, old, new, args["all"] == true)?;
    std::fs::write(&path, content).map_err(ctx(&name))?;
    Ok(format!("Replaced {count} occurrence(s) in {name}"))
}

fn replace(content: &str, old: &str, new: &str, all: bool) -> Res<(String, usize)> {
    let (mut old, mut new) = (old.to_string(), new.to_string());
    if !content.contains(&old) && content.contains("\r\n") {
        // Models write \n; keep the line endings the file has.
        old = old.replace("\r\n", "\n").replace('\n', "\r\n");
        new = new.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    match content.matches(&old).count() {
        0 => {
            Err("`old` was not found; read the file again, whitespace has to match exactly".into())
        }
        1 => Ok((content.replacen(&old, &new, 1), 1)),
        count if all => Ok((content.replace(&old, &new), count)),
        count => Err(format!("`old` occurs {count} times; add surrounding lines or set `all`")),
    }
}

/// The message part that carries a media file.
fn media(app: &App, path: &str) -> Res<Value> {
    let lower = path.to_lowercase();
    let extension = lower.rsplit('.').next().unwrap_or("");
    if lower.starts_with("https://") || lower.starts_with("http://") {
        return Ok(json!({"type": "image_url", "image_url": {"url": path}}));
    }
    let file = app.config.root.join(path);
    let bytes = std::fs::read(&file).map_err(ctx(file.display()))?;
    if bytes.len() > 40 << 20 {
        return Err("the file is larger than 40 MB; shrink it first".into());
    }
    let data = base64(&bytes);
    Ok(match extension {
        "png" | "jpg" | "jpeg" | "webp" | "gif" => {
            let kind = if extension == "jpg" { "jpeg" } else { extension };
            json!({"type": "image_url", "image_url": {"url": format!("data:image/{kind};base64,{data}")}})
        }
        "mp3" | "wav" | "ogg" | "flac" | "m4a" | "aac" | "aiff" => {
            json!({"type": "input_audio", "input_audio": {"data": data, "format": extension}})
        }
        "mp4" | "webm" | "mov" | "mpeg" => {
            json!({"type": "video_url", "video_url": {"url": format!("data:video/{extension};base64,{data}")}})
        }
        _ => return Err(format!("unsupported media type \"{extension}\"")),
    })
}

pub fn view(app: &Arc<App>, me: &Arc<Handle>, args: &Value) -> Res<String> {
    let path = args["path"].as_str().ok_or("`path` is required")?;
    let question = args["question"].as_str().unwrap_or("Describe this in detail.");
    let body = json!({
        "model": app.vision_model(),
        "messages": [{"role": "user", "content": [
            {"type": "text", "text": question},
            media(app, path)?,
        ]}],
    });
    let reply = app.chat(me, body).map_err(|failure| failure.to_string())?;
    match reply.message["content"].as_str() {
        Some(answer) if !answer.trim().is_empty() => Ok(answer.to_string()),
        _ => Err("the model gave no answer".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_exactly_once() {
        assert_eq!(replace("a b a", "b", "c", false).unwrap(), ("a c a".into(), 1));
        assert!(replace("a b a", "a", "c", false).unwrap_err().contains("2 times"));
        assert_eq!(replace("a b a", "a", "$1", true).unwrap(), ("$1 b $1".into(), 2));
        assert!(replace("a", "x", "y", false).is_err());
    }

    #[test]
    fn reads_both_ends_of_a_file() {
        let path = std::env::temp_dir().join(format!("doordie-ends-{}", std::process::id()));
        std::fs::write(&path, "a".repeat(100) + &"b".repeat(100)).unwrap();
        let text = read_ends(path.to_str().unwrap(), 10, "").unwrap();
        assert_eq!(text, "aaaaaa\n[... 190 bytes omitted ...]\nbbbb");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn keeps_windows_line_endings() {
        let (out, _) = replace("a\r\nb\r\nc", "a\nb", "x\ny", false).unwrap();
        assert_eq!(out, "x\r\ny\r\nc");
    }
}
