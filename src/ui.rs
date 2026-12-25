//! Progress on standard error; standard output carries only the result.

use crate::util::{clip, one_line};
use std::io::{IsTerminal, Write};
use std::sync::OnceLock;

static VERBOSITY: OnceLock<u8> = OnceLock::new();
static COLOR: OnceLock<bool> = OnceLock::new();

pub fn init(verbosity: u8) {
    let _ = VERBOSITY.set(verbosity);
    let wanted = std::io::stderr().is_terminal() || std::env::var_os("DOORDIE_COLOR").is_some();
    let color = wanted && std::env::var_os("NO_COLOR").is_none();
    let _ = COLOR.set(color);
}

pub fn color() -> bool {
    COLOR.get().copied().unwrap_or(false)
}

fn level() -> u8 {
    VERBOSITY.get().copied().unwrap_or(1)
}

fn line(who: &str, style: &str, text: &str) {
    // A closed terminal must not end the run, so write errors are ignored.
    let mut err = std::io::stderr().lock();
    let _ = if COLOR.get() == Some(&true) {
        writeln!(err, "\x1b[2m[{who}]\x1b[0m {style}{text}\x1b[0m")
    } else {
        writeln!(err, "[{who}] {text}")
    };
}

/// Something an agent does.
pub fn action(who: &str, text: &str) {
    if level() >= 1 {
        let max = if level() >= 2 { 4000 } else { 200 };
        line(who, "\x1b[36m", &one_line(text, max));
    }
}

/// Something an agent says.
pub fn speech(who: &str, text: &str) {
    if level() >= 1 && !text.trim().is_empty() {
        let max = if level() >= 2 { 100_000 } else { 1500 };
        line(who, "", &clip(text.trim(), max, ""));
    }
}

/// Tool output, shown only with `--verbose`.
pub fn detail(who: &str, text: &str) {
    if level() >= 2 {
        line(who, "\x1b[2m", &clip(text, 4000, ""));
    }
}

/// Progress of the run itself.
pub fn status(text: &str) {
    if level() >= 1 {
        line("doordie", "\x1b[1;33m", text);
    }
}

pub fn warn(text: &str) {
    line("doordie", "\x1b[31m", text);
}
