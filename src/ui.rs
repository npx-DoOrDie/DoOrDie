//! Progress on standard error; standard output carries only the result.

use crate::util::{clip, lock, one_line};
use crate::{events, sys};
use serde_json::{Value, json};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const DIM: &str = "2";
const BOLD: &str = "1";
const GOOD: &str = "32";
const BAD: &str = "31";
const CALL: &str = "1;33";
const LINK: &str = "4;36";
/// Colors of the agents' names. Red and yellow are left for what needs attention.
const NAMES: [&str; 6] = ["36", "35", "34", "96", "95", "94"];

static VERBOSITY: OnceLock<u8> = OnceLock::new();
static COLOR: OnceLock<bool> = OnceLock::new();
/// What the user is asked for, with the lines that have to wait until it is settled.
static REQUEST: Mutex<Option<Request>> = Mutex::new(None);

struct Request {
    title: String,
    url: String,
    held: Vec<String>,
}

pub fn init(verbosity: u8) {
    let _ = VERBOSITY.set(verbosity);
    let wanted = std::io::stderr().is_terminal() || std::env::var_os("DOORDIE_COLOR").is_some();
    let color = wanted && std::env::var_os("NO_COLOR").is_none();
    let _ = COLOR.set(color);
}

/// Tells the width of the terminal to a run in a container, which has none.
pub const COLUMNS: &str = "DOORDIE_COLUMNS";

/// Characters that fit into a line.
pub fn width() -> usize {
    let given = std::env::var(COLUMNS).ok().and_then(|columns| columns.parse().ok());
    given.or_else(sys::columns).unwrap_or(160).max(40)
}

pub fn color() -> bool {
    COLOR.get().copied().unwrap_or(false)
}

fn level() -> u8 {
    VERBOSITY.get().copied().unwrap_or(1)
}

fn paint(style: &str, text: &str) -> String {
    if color() && !text.is_empty() {
        format!("\x1b[{style}m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

/// Text from agents and servers must not be able to control the terminal.
fn plain(text: &str) -> String {
    text.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect()
}

fn write(text: &str) {
    // A closed terminal must not end the run, so write errors are ignored.
    let mut err = std::io::stderr().lock();
    let _ = writeln!(err, "{text}");
    let _ = err.flush();
}

/// Prints a line, or keeps it while the user is asked for something and could miss that.
fn line(text: String) {
    match &mut *lock(&REQUEST) {
        Some(request) => request.held.push(text),
        None => write(&text),
    }
}

/// A mark with a text; further lines of the text are indented below it.
fn marked(style: &str, mark: &str, text: &str) -> String {
    format!("{} {}", paint(style, mark), plain(text.trim_end()).replace('\n', "\n  "))
}

fn agent(who: &str, style: &str, text: &str) {
    let mut hasher = DefaultHasher::new();
    who.hash(&mut hasher);
    let name = paint(NAMES[(hasher.finish() % NAMES.len() as u64) as usize], who);
    let mut lines = plain(text).lines().map(|text| paint(style, text)).collect::<Vec<_>>();
    if lines.is_empty() {
        lines.push(String::new());
    }
    line(format!("{name}  {}", lines.join("\n  ")));
}

/// Something an agent does.
pub fn action(who: &str, text: &str) {
    if level() >= 1 {
        // One line for each action, whatever the width of the window.
        let room = width().saturating_sub(who.chars().count() + 3).max(20);
        let max = if level() >= 2 { 4000 } else { room };
        agent(who, DIM, &one_line(text, max));
    }
}

/// Something an agent says.
pub fn speech(who: &str, text: &str) {
    if text.trim().is_empty() {
        return;
    }
    events::record("say", who, json!({"text": text.trim()}));
    if level() >= 1 {
        let max = if level() >= 2 { 100_000 } else { 600 };
        agent(who, "", &clip(text.trim(), max, ""));
    }
}

/// Tool output, shown only with `--verbose`.
pub fn detail(who: &str, text: &str) {
    if level() >= 2 {
        agent(who, DIM, &clip(text, 4000, ""));
    }
}

/// Progress of the run itself.
pub fn status(text: &str) {
    events::record("status", "", json!({"text": text}));
    if level() >= 1 {
        line(marked(BOLD, "•", text));
    }
}

/// The address of the web client. It is not recorded, because it is the key to all runs.
pub fn page(url: &str) {
    if level() >= 1 {
        line(format!("{} {}", paint(BOLD, "•"), paint(LINK, &plain(url))));
    }
}

/// How to get back to a run that goes on without the terminal.
pub fn background(id: u64) {
    status(&format!("Run {id} goes on in the background"));
    hint(&format!("See --web, --logs, --status and --stop, with --id {id} if there are several"));
}

/// Something that went as it should.
pub fn success(text: &str) {
    events::record("status", "", json!({"text": text}));
    if level() >= 1 {
        line(marked(GOOD, "✓", text));
    }
}

/// Advice that matters only in the terminal.
pub fn hint(text: &str) {
    if level() >= 1 {
        line(paint(DIM, &format!("  {}", plain(text).replace('\n', "\n  "))));
    }
}

pub fn warn(text: &str) {
    events::record("warn", "", json!({"text": text}));
    line(marked(CALL, "!", text));
}

pub fn error(text: &str) {
    events::record("warn", "", json!({"text": text}));
    line(marked(BAD, "✗", text));
}

/// Names with values, for example what a run starts with.
pub fn table(title: &str, rows: &[(&str, String)]) {
    if level() == 0 {
        return;
    }
    let names = rows.iter().map(|(name, _)| name.len()).max().unwrap_or(0);
    let room = width().saturating_sub(names + 5).max(20);
    let mut out = format!("\n  {}\n", paint(BOLD, title));
    for (name, value) in rows {
        // The web client shows all of a long value.
        for (number, value) in value.lines().enumerate() {
            let name = if number == 0 { name } else { "" };
            let name = paint(DIM, &format!("{name:names$}"));
            out += &format!("  {name}  {}\n", plain(&one_line(value, room)));
        }
    }
    line(out);
}

/// Work that the user waits for. The line disappears when the work is over.
pub struct Step {
    over: Arc<AtomicBool>,
    spinner: Option<JoinHandle<()>>,
}

pub fn step(text: &str) -> Step {
    let over = Arc::new(AtomicBool::new(false));
    let shown = level() >= 1 && color() && std::io::stderr().is_terminal();
    let spinner = shown.then(|| {
        let (over, text) = (over.clone(), plain(text));
        std::thread::spawn(move || {
            let started = Instant::now();
            for frame in "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏".chars().cycle() {
                let seconds = started.elapsed().as_secs();
                let time = if seconds > 2 { format!(" {seconds} s") } else { String::new() };
                let mut err = std::io::stderr().lock();
                let _ = write!(err, "\r\x1b[2K\x1b[36m{frame}\x1b[0m {text}\x1b[2m{time}\x1b[0m");
                let _ = err.flush();
                drop(err);
                if over.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(80));
            }
            let mut err = std::io::stderr().lock();
            let _ = write!(err, "\r\x1b[2K");
            let _ = err.flush();
        })
    });
    Step { over, spinner }
}

impl Drop for Step {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Relaxed);
        if let Some(spinner) = self.spinner.take() {
            let _ = spinner.join();
        }
    }
}

/// As long as it lives, the user is asked to open a page and nothing else is printed.
pub struct Ask;

pub fn ask(title: &str, url: &str, help: &str) -> Ask {
    let bell = if color() { "\x07" } else { "" };
    let title = plain(title);
    let mut request = lock(&REQUEST);
    write(&format!(
        "{bell}\n{} {}\n\n  {url}\n\n{}\n",
        paint(CALL, "▲"),
        paint(CALL, &title),
        paint(DIM, &format!("  {}", help.replace('\n', "\n  "))),
    ));
    *request = Some(Request { title, url: url.to_string(), held: Vec::new() });
    Ask
}

impl Drop for Ask {
    fn drop(&mut self) {
        let mut request = lock(&REQUEST);
        for text in request.take().into_iter().flat_map(|request| request.held) {
            write(&text);
        }
    }
}

/// An answer to what the user has just typed; it does not wait for the request to be settled.
pub fn answer(text: &str) {
    write(&marked(CALL, "!", text));
}

/// What the user is asked for at the moment, or null.
pub fn request() -> Value {
    lock(&REQUEST).as_ref().map_or(Value::Null, |r| json!({"title": r.title, "url": r.url}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_can_not_control_the_terminal() {
        assert_eq!(plain("a\x1b[2Jb\r\n\tc\x07"), "a[2Jb\n\tc");
        assert_eq!(marked(BAD, "✗", "one\ntwo\n"), "✗ one\n  two");
    }
}
