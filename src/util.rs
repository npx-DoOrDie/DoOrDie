//! Small helpers that would otherwise each cost a dependency.

use serde_json::{Map, Value};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

pub type Res<T> = Result<T, String>;

/// Adds what was being attempted to an error.
pub fn ctx<E: std::fmt::Display>(what: impl std::fmt::Display) -> impl FnOnce(E) -> String {
    move |error| format!("{what}: {error}")
}

/// Locks a mutex; a panic elsewhere ends the process anyway, so poisoning carries no information.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// UTC time as (year, month, day, hour, minute, second).
fn civil(secs: u64) -> (u64, u64, u64, u64, u64, u64) {
    // Days to date: Howard Hinnant's `civil_from_days` for years after 1970.
    let z = secs / 86400 + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year, month, day, secs / 3600 % 24, secs / 60 % 60, secs % 60)
}

pub fn iso_time(secs: u64) -> String {
    let (y, mo, d, h, mi, s) = civil(secs);
    format!("{y}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

pub fn file_time(secs: u64) -> String {
    let (y, mo, d, h, mi, s) = civil(secs);
    format!("{y}{mo:02}{d:02}-{h:02}{mi:02}{s:02}")
}

pub fn base64(data: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let byte = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let bits = byte(0) << 16 | byte(1) << 8 | byte(2);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[(bits >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

pub fn unbase64(text: &str) -> Vec<u8> {
    let (mut out, mut bits, mut count) = (Vec::with_capacity(text.len() / 4 * 3), 0u32, 0);
    for c in text.bytes() {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => continue,
        };
        bits = bits << 6 | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    out
}

/// Matches `text` against a pattern where `*` stands for any characters. Ignores ASCII case.
pub fn glob(pattern: &str, text: &str) -> bool {
    fn go(p: &[u8], t: &[u8]) -> bool {
        match p.split_first() {
            None => t.is_empty(),
            Some((b'*', rest)) => (0..=t.len()).any(|i| go(rest, &t[i..])),
            Some((c, rest)) => {
                t.split_first().is_some_and(|(d, tail)| c.eq_ignore_ascii_case(d) && go(rest, tail))
            }
        }
    }
    go(pattern.as_bytes(), text.as_bytes())
}

/// Replaces every `{{key}}` in one pass, so inserted text is never expanded again.
pub fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let known = after.find("}}").and_then(|end| {
            let key = after[..end].trim();
            let (_, value) = values.iter().find(|(name, _)| *name == key)?;
            Some((*value, &after[end + 2..]))
        });
        match known {
            Some((value, tail)) => {
                out.push_str(value);
                rest = tail;
            }
            None => {
                out.push_str("{{");
                rest = after;
            }
        }
    }
    out + rest
}

fn floor(text: &str, mut index: usize) -> usize {
    index = index.min(text.len());
    while !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

/// Keeps the beginning and the end of a long text. `note` tells where the rest is.
pub fn clip(text: &str, max: usize, note: &str) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let head = floor(text, max * 3 / 5);
    let tail = floor(text, text.len() - max * 2 / 5);
    let cut = tail - head;
    format!("{}\n[... {cut} bytes omitted{note} ...]\n{}", &text[..head], &text[tail..])
}

/// The first line of a text, shortened for display.
pub fn one_line(text: &str, max: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.len() <= max {
        return line;
    }
    format!("{}…", &line[..floor(&line, max)])
}

/// Overlays `over` on `base`; objects are merged, everything else is replaced.
pub fn merge(base: &mut Value, over: &Value) {
    match (base, over) {
        (Value::Object(base), Value::Object(over)) => {
            for (key, value) in over {
                merge(base.entry(key).or_insert(Value::Null), value);
            }
        }
        (base, over) => *base = over.clone(),
    }
}

/// Text given as a string or as an array of lines.
pub fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(lines) => lines.iter().map(text).collect::<Vec<_>>().join("\n"),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// A list given as an array or as comma-separated text.
pub fn list(value: &Value) -> Vec<String> {
    let items: Vec<String> = match value {
        Value::Array(items) => items.iter().map(text).collect(),
        other => text(other).split(',').map(str::to_string).collect(),
    };
    items.iter().map(|item| item.trim().to_string()).filter(|item| !item.is_empty()).collect()
}

fn scalar(raw: &str) -> Value {
    let raw = raw.trim();
    if raw.starts_with(['{', '[', '"']) {
        if let Ok(value) = serde_json::from_str(raw) {
            return value;
        }
        if let Some(inner) = raw.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
            return Value::Array(
                inner.split(',').filter(|item| !item.trim().is_empty()).map(scalar).collect(),
            );
        }
    }
    if let Some(inner) = raw.strip_prefix('\'').and_then(|r| r.strip_suffix('\'')) {
        return inner.replace("''", "'").into();
    }
    let raw = raw.split(" #").next().unwrap_or("").trim_end();
    match raw {
        "true" => true.into(),
        "false" => false.into(),
        "" | "null" | "~" => Value::Null,
        _ => raw.parse::<u64>().map_or_else(|_| raw.into(), Value::from),
    }
}

/// Splits a Markdown file into its front matter and body. Supports the YAML that agent and skill
/// files use: scalars, quoted text, `|` and `>` blocks, and lists. Deeper maps are skipped.
pub fn front_matter(source: &str) -> (Map<String, Value>, String) {
    let source = source.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let mut map = Map::new();
    let split = source.strip_prefix("---\n").and_then(|rest| rest.split_once("\n---"));
    let Some((head, body)) = split else {
        return (map, source.trim().to_string());
    };
    let body = body.split_once('\n').map_or("", |(_, body)| body);
    let mut lines = head.lines().peekable();
    while let Some(line) = lines.next() {
        if line.starts_with([' ', '\t', '#', '-']) {
            continue;
        }
        let Some((key, raw)) = line.split_once(':') else {
            continue;
        };
        let raw = raw.trim();
        let mut block = Vec::new();
        while let Some(next) = lines.next_if(|next| {
            next.trim().is_empty() || next.starts_with([' ', '\t']) || next.starts_with("- ")
        }) {
            block.push(next.trim());
        }
        let value = if raw.starts_with('|') {
            block.join("\n").trim().into()
        } else if raw.starts_with('>') {
            block.join(" ").trim().into()
        } else if raw.is_empty() && block.iter().any(|item| item.starts_with("- ")) {
            let items = block.iter().filter_map(|item| item.strip_prefix("- "));
            Value::Array(items.map(scalar).collect())
        } else if raw.is_empty() {
            Value::Null
        } else {
            scalar(&[&[raw], block.as_slice()].concat().join(" "))
        };
        map.insert(key.trim().to_string(), value);
    }
    (map, body.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn formats_time() {
        assert_eq!(iso_time(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_time(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(file_time(1_798_089_389), "20261224-051629");
    }

    #[test]
    fn base64_round_trip() {
        for (plain, code) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v")] {
            assert_eq!(base64(plain.as_bytes()), code);
            assert_eq!(unbase64(code), plain.as_bytes());
        }
    }

    #[test]
    fn glob_matches() {
        assert!(glob("mcp:git*/list_*", "mcp:github/list_issues"));
        assert!(glob("Shell", "shell"));
        assert!(!glob("shell", "shells"));
    }

    #[test]
    fn fill_does_not_expand_inserted_text() {
        let out = fill("{{a}} {{ b }} {{c}} {{", &[("a", "{{b}}"), ("b", "2")]);
        assert_eq!(out, "{{b}} 2 {{c}} {{");
    }

    #[test]
    fn clip_respects_characters() {
        let text = "é".repeat(100);
        let short = clip(&text, 51, "");
        assert!(short.contains("bytes omitted") && short.len() < 100);
    }

    #[test]
    fn reads_front_matter() {
        let (map, body) = front_matter(
            "---\nname: a # note\ndescription: >\n  two\n  lines\ntools: [shell, \"edit\"]\nskills:\n  - x\n  - y: z\nmcp: []\nrequest: {\"top_p\": 1}\nmax_steps: 7\nurl: http://x/#a\nmetadata:\n  k: v\n---\n\n# Body\n---\nmore\n",
        );
        assert_eq!(map["name"], "a");
        assert_eq!(map["description"], "two lines");
        assert_eq!(map["tools"], json!(["shell", "edit"]));
        assert_eq!(map["skills"], json!(["x", "y: z"]));
        assert_eq!(map["mcp"], json!([]));
        assert_eq!(map["request"], json!({"top_p": 1}));
        assert_eq!(map["max_steps"], 7);
        assert_eq!(map["url"], "http://x/#a");
        assert_eq!(map["metadata"], Value::Null);
        assert_eq!(body, "# Body\n---\nmore");
        assert_eq!(front_matter("plain").1, "plain");
    }

    #[test]
    fn merges_objects() {
        let mut base = json!({"a": {"b": 1, "c": 2}, "d": [1]});
        merge(&mut base, &json!({"a": {"b": 3}, "d": []}));
        assert_eq!(base, json!({"a": {"b": 3, "c": 2}, "d": []}));
    }
}
