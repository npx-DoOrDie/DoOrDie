//! `doordie mcp ...`: changes `.agents/mcp.json`, so that nobody has to edit it by hand.

use crate::config::Config;
use crate::util::{Res, ctx};
use serde_json::{Map, Value, json};
use std::path::PathBuf;

const USAGE: &str = "\
usage: doordie mcp add NAME --url URL [--header NAME=VALUE]...
       doordie mcp add NAME [--env NAME=VALUE]... COMMAND [ARGUMENTS...]
       doordie mcp remove NAME";

#[derive(Debug, PartialEq)]
pub enum Edit {
    Add(String, Value),
    Remove(String),
}

/// Whether `words` are a command and not a task that happens to begin with "mcp".
pub fn is_command(words: &[String]) -> bool {
    match words {
        [mcp] => mcp == "mcp",
        [mcp, verb, rest @ ..] => {
            mcp == "mcp" && (rest.is_empty() || ["add", "remove"].contains(&&**verb))
        }
        [] => false,
    }
}

/// Reads the words after `mcp`.
pub fn parse(words: &[String]) -> Res<Edit> {
    match words {
        [verb, rest @ ..] if verb == "add" => parse_add(rest),
        [verb, name] if verb == "remove" && !name.starts_with('-') => {
            Ok(Edit::Remove(name.clone()))
        }
        _ => Err(USAGE.into()),
    }
}

fn parse_add(words: &[String]) -> Res<Edit> {
    let mut words = words.iter();
    let (mut name, mut url) = (None, None);
    let (mut headers, mut env) = (Map::new(), Map::new());
    let mut command = Vec::new();
    while let Some(word) = words.next() {
        if word == "--" {
            command.extend(words.by_ref().cloned());
        } else if word.starts_with('-') {
            let (option, inline) = match word.split_once('=') {
                Some((option, value)) => (option, Some(value.to_string())),
                None => (&**word, None),
            };
            let mut value = || {
                let next = inline.clone().or_else(|| words.next().cloned());
                next.ok_or(format!("{option} needs a value"))
            };
            match option {
                "--url" => url = Some(value()?),
                // Neither character can be part of a header name, so both ways to write it work.
                "--header" => insert(&mut headers, option, &value()?, &['=', ':'])?,
                "--env" => insert(&mut env, option, &value()?, &['='])?,
                _ => return Err(format!("unknown option {option}\n{USAGE}")),
            }
        } else if name.is_none() {
            name = Some(word.clone());
        } else {
            // From here on everything belongs to the command, also what looks like an option.
            command.push(word.clone());
            command.extend(words.by_ref().cloned());
        }
    }
    let name = name.ok_or(USAGE)?;
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) {
        return Err(format!(
            "\"{name}\": a name consists of letters, digits, \"-\", \"_\" and \".\""
        ));
    }
    let mut server = match (url, command.split_first()) {
        (Some(url), None) if env.is_empty() && !url.trim().is_empty() => {
            json!({"url": url.trim()})
        }
        (None, Some((program, args))) if headers.is_empty() && !program.is_empty() => {
            json!({"command": program, "args": args})
        }
        _ => return Err(USAGE.into()),
    };
    for (key, map) in [("headers", headers), ("env", env)] {
        if !map.is_empty() {
            server[key] = map.into();
        }
    }
    Ok(Edit::Add(name, server))
}

fn insert(map: &mut Map<String, Value>, option: &str, pair: &str, separators: &[char]) -> Res<()> {
    let split = pair.split_once(separators).map(|(name, value)| (name.trim(), value.trim()));
    let (name, value) = split
        .filter(|(name, _)| !name.is_empty())
        .ok_or_else(|| format!("{option}: \"{pair}\" is not NAME=VALUE"))?;
    map.insert(name.into(), value.into());
    Ok(())
}

/// Changes the file and returns its path. Everything else in it stays as it is.
pub fn apply(config: &Config, edit: Edit) -> Res<PathBuf> {
    let path = config.dir("mcp.json");
    let mut file = config.mcp_file()?.unwrap_or_else(|| json!({"mcpServers": {}}));
    let servers = Config::mcp_servers(&mut file)
        .ok_or_else(|| format!("{}: \"mcpServers\" is missing", path.display()))?;
    match edit {
        Edit::Add(name, _) if servers.contains_key(&name) => {
            return Err(format!(
                "there is an MCP server \"{name}\" already; first run: doordie mcp remove {name}"
            ));
        }
        Edit::Add(name, server) => {
            servers.insert(name, server);
        }
        Edit::Remove(name) => {
            if servers.shift_remove(&name).is_none() {
                let known: Vec<_> = servers.keys().map(|name| &**name).collect();
                let known = known.join(", ");
                return Err(format!("there is no MCP server \"{name}\"; known: {known}"));
            }
        }
    }
    std::fs::create_dir_all(config.dir("")).map_err(ctx(path.display()))?;
    std::fs::write(&path, format!("{file:#}\n")).map_err(ctx(path.display()))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    fn add(items: &[&str]) -> Res<Value> {
        match parse_add(&words(items))? {
            Edit::Add(name, server) => Ok(json!([name, server])),
            Edit::Remove(_) => unreachable!(),
        }
    }

    #[test]
    fn tells_commands_from_tasks() {
        assert!(is_command(&words(&["mcp"])));
        assert!(is_command(&words(&["mcp", "list"])));
        assert!(is_command(&words(&["mcp", "add", "x", "npx", "y"])));
        assert!(!is_command(&words(&["mcp", "servers", "are", "slow"])));
        assert!(!is_command(&words(&["Fix", "it"])));
    }

    #[test]
    fn reads_remote_servers() {
        let expected = json!(["x", {"url": "example.com/mcp",
            "headers": {"Authorization": "Bearer {env:KEY}", "X-A": "b=c:d"}}]);
        let given = ["x", "--url", "example.com/mcp", "--header", "Authorization=Bearer {env:KEY}"];
        assert_eq!(add(&[&given[..], &["--header", "X-A: b=c:d"]].concat()).unwrap(), expected);
        let inline = ["--url=example.com/mcp", "--header=Authorization=Bearer {env:KEY}"];
        assert_eq!(add(&[&inline[..], &["--header=X-A=b=c:d", "x"]].concat()).unwrap(), expected);
    }

    #[test]
    fn reads_commands() {
        let expected = json!(["x", {"command": "npx", "args": ["-y", "pkg", "--url", "u"],
            "env": {"A": "1=2"}}]);
        let command = ["npx", "-y", "pkg", "--url", "u"];
        let given = ["x", "--env", "A=1=2"];
        assert_eq!(add(&[&given[..], &command].concat()).unwrap(), expected);
        assert_eq!(add(&[&given[..], &["--"], &command].concat()).unwrap(), expected);
        assert_eq!(add(&["x", "uvx"]).unwrap(), json!(["x", {"command": "uvx", "args": []}]));
    }

    #[test]
    fn rejects_incomplete_servers() {
        for bad in [
            &["x"][..],
            &["--url", "u"],
            &["x", "--url"],
            &["x", "--url", ""],
            &["x", "--url", "u", "npx"],
            &["x", "--url", "u", "--env", "A=1"],
            &["x", "--header", "A=1", "npx"],
            &["x", "--url", "u", "--header", "A"],
            &["x", "--url", "u", "--header", "=A"],
            &["x", "--nope", "npx"],
            &["a/b", "--url", "u"],
        ] {
            assert!(add(bad).is_err(), "{bad:?}");
        }
        assert!(parse(&words(&["remove"])).is_err());
        assert!(parse(&words(&["list"])).is_err());
    }
}
