//! Everything that happens in a run, one JSON object per line, for the browser.
//!
//! Conversations are no source for this: a summary replaces their beginning.

use crate::util::{Res, ctx, lock, now};
use serde_json::{Value, json};
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Mutex;

static LOG: Mutex<Option<File>> = Mutex::new(None);
const NAME: &str = "events.jsonl";

/// From now on, everything is recorded in the folder of this run.
pub fn open(run: &Path) -> Res<()> {
    let path = run.join(NAME);
    let file = File::options().create(true).append(true).open(&path);
    *lock(&LOG) = Some(file.map_err(ctx(path.display()))?);
    Ok(())
}

pub fn record(kind: &str, who: &str, mut event: Value) {
    if let Some(file) = &mut *lock(&LOG) {
        event["time"] = json!(now());
        event["kind"] = json!(kind);
        event["who"] = json!(who);
        // One write per line, so that readers rarely meet half of one. A full disk is reported
        // by the conversations, which the run can't do without.
        let _ = file.write_all(format!("{event}\n").as_bytes());
    }
}

/// Which part of the record to read, in bytes.
pub enum Part {
    After(u64),
    Before(u64),
    Latest,
}

/// About `size` bytes of whole lines, with the positions where they begin and end.
pub fn read(run: &Path, part: &Part, size: u64) -> std::io::Result<Value> {
    let file = match File::open(run.join(NAME)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(json!({"from": 0, "next": 0, "events": []}));
        }
        other => other?,
    };
    let length = file.metadata()?.len();
    let mut file = BufReader::new(file);
    let (mut from, end) = match *part {
        Part::After(from) => (from.min(length), length),
        Part::Before(end) => (end.min(length).saturating_sub(size), end.min(length)),
        Part::Latest => (length.saturating_sub(size), length),
    };
    let forward = matches!(part, Part::After(_));
    if !forward {
        from = line_start(&mut file, from, end, size)?;
    }
    file.seek(SeekFrom::Start(from))?;
    let (mut next, mut events, mut line) = (from, Vec::new(), Vec::new());
    while next < end && !(forward && next - from >= size) {
        line.clear();
        let read = file.read_until(b'\n', &mut line)? as u64;
        if line.last() != Some(&b'\n') {
            // Still being written.
            break;
        }
        next += read;
        events.extend(serde_json::from_slice::<Value>(&line));
    }
    Ok(json!({"from": from, "next": next, "events": events}))
}

/// The beginning of the first line after `from`; goes back if there is none before `end`.
fn line_start(
    file: &mut BufReader<File>,
    mut from: u64,
    end: u64,
    size: u64,
) -> std::io::Result<u64> {
    while from > 0 {
        file.seek(SeekFrom::Start(from - 1))?;
        let start = from - 1 + file.read_until(b'\n', &mut Vec::new())? as u64;
        if start < end {
            return Ok(start);
        }
        from = from.saturating_sub(size);
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_whole_lines_in_both_directions() {
        let dir = std::env::temp_dir().join(format!("doordie-events-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // The third line is longer than what is read at once, and the last one is not complete.
        let long = "x".repeat(50);
        let lines = format!("{{\"n\":1}}\n{{\"n\":2}}\n{{\"n\":\"{long}\"}}\n{{\"n\":4}}\n{{\"n");
        std::fs::write(dir.join(NAME), lines).unwrap();
        let get = |part| {
            let found = read(&dir, &part, 10).unwrap();
            let at = |key: &str| found[key].as_u64().unwrap();
            (at("from"), at("next"), found["events"].as_array().unwrap().len())
        };
        assert_eq!(get(Part::After(0)), (0, 16, 2));
        assert_eq!(get(Part::After(16)), (16, 75, 1));
        assert_eq!(get(Part::After(83)), (83, 83, 0));
        assert_eq!(get(Part::Latest), (83, 83, 0), "waits for the end of the last line");
        assert_eq!(get(Part::Before(75)), (16, 75, 1));
        assert_eq!(get(Part::Before(16)), (8, 16, 1));
        assert_eq!(get(Part::Before(8)), (0, 8, 1));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(get_missing(&dir), 0);
    }

    fn get_missing(dir: &Path) -> usize {
        read(dir, &Part::Latest, 10).unwrap()["events"].as_array().unwrap().len()
    }
}
