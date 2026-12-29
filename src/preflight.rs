//! What a run starts with, and whether its models answer, before anything is downloaded or begun.

use crate::config::{Agent, Config};
use crate::llm::{self, Failure, Llm};
use crate::util::{Res, merge, one_line, text};
use crate::{docker, ui};
use serde_json::{Value, json};
use std::time::Duration;

/// Long enough for a model that thinks first or that has to be loaded.
const PATIENCE: Duration = Duration::from_secs(60);

/// The server of an address, which is what people know a provider by.
fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    host.rsplit('@').next().unwrap_or(host)
}

fn limits(config: &Config) -> String {
    let limits = config.get("limits");
    let known = [
        ("rounds", "", " rounds"),
        ("minutes", "", " minutes"),
        ("cost_usd", "$", ""),
        ("tokens", "", " tokens"),
    ];
    let set = known.iter().filter_map(|(key, before, after)| {
        let value = limits[key].as_f64().filter(|value| *value > 0.0)?;
        Some(format!("{before}{value}{after}"))
    });
    let set: Vec<_> = set.collect();
    if set.is_empty() {
        return "none, so this can take long and cost a lot; see --max-cost".into();
    }
    set.join(", ")
}

/// The agents that ask another model than the others.
fn special(config: &Config, model: &str) -> Vec<(String, Agent)> {
    let agents = config.agents().into_iter().filter_map(|(name, agent)| Some((name, agent.ok()?)));
    agents.filter(|(_, agent)| !agent.model.is_empty() && agent.model != model).collect()
}

/// The settings of a run as the user sees them.
pub fn rows(
    config: &Config,
    llm: &Llm,
    model: &str,
    task: &str,
    contained: bool,
) -> Vec<(&'static str, String)> {
    let default = |used: bool| if used { " (default)" } else { "" };
    let mut models = format!("{model}{}", default(model == llm::DEFAULT_MODEL));
    for (name, agent) in special(config, model) {
        models += &format!("\n{} for {name}", agent.model);
    }
    let url = &llm.base_url;
    let key = if llm.key.is_empty() { "OPENAI_API_KEY is not set" } else { "from OPENAI_API_KEY" };
    let sandbox = if contained {
        "Docker, agents reach only this folder"
    } else {
        "none, agents have all your rights on this computer"
    };
    let mut rows = vec![
        ("Task", one_line(task, 200)),
        ("Folder", docker::folder(&config.root)),
        ("Provider", format!("{url}{}", default(url == llm::DEFAULT_URL))),
        ("Model", models),
        ("Key", key.to_string()),
        ("Sandbox", sandbox.to_string()),
        ("Limits", limits(config)),
    ];
    let servers = config.mcp().unwrap_or_default();
    let servers: Vec<_> =
        servers.into_iter().filter(|(_, s)| s.is_ok()).map(|(name, _)| name).collect();
    if !servers.is_empty() {
        rows.push(("MCP", servers.join(", ")));
    }
    rows
}

/// Asks every model that is certain to be used for a word. An error means that the run can't work.
pub fn check(config: &Config, llm: &Llm, model: &str, agents: &[&str]) -> Res<()> {
    let llm = Llm { timeout: llm.timeout.min(PATIENCE), ..llm.clone() };
    let host = host(&llm.base_url);
    let mut checked: Vec<Value> = Vec::new();
    for name in agents {
        // A missing evaluator is created with the default model; other mistakes show up later.
        let agent = config.agent(name).unwrap_or_default();
        let model = if agent.model.is_empty() { model } else { &agent.model };
        let mut body = json!({
            "model": model,
            "messages": [{"role": "user", "content": "This is a connection test. Answer with OK."}],
            // Models without tools can do nothing here, and the API says so.
            "tools": [{"type": "function", "function": {
                "name": "noop",
                "description": "Does nothing. Do not call it.",
                "parameters": {"type": "object", "properties": {}},
            }}],
        });
        for extra in [config.get("request"), &agent.request] {
            if extra.is_object() {
                merge(&mut body, extra);
            }
        }
        if checked.contains(&body) {
            continue;
        }
        let model = text(&body["model"]);
        let step = ui::step(&format!("Checking {model} at {host}"));
        let answer = llm.chat(&body);
        drop(step);
        match answer {
            Ok(_) => ui::success(&format!("{model} answers at {host}")),
            Err(Failure::Refused(status, error)) => {
                return Err(format!("{error}\n{}", advice(config, &llm, status, &model)));
            }
            Err(Failure::Offline(error) | Failure::Fatal(error)) => {
                return Err(format!(
                    "{host} can't be reached: {error}\nCheck the network and OPENAI_BASE_URL"
                ));
            }
            // Too busy or too slow for a moment, which a run has to live with anyway.
            Err(Failure::Retry(error, _) | Failure::TooLong(error)) => ui::warn(&format!(
                "{model} gives no answer now: {error}\nThe run starts anyway and tries again"
            )),
        }
        checked.push(body);
    }
    Ok(())
}

/// What the user can do about a refused request.
fn advice(config: &Config, llm: &Llm, status: u16, model: &str) -> String {
    let host = host(&llm.base_url);
    let keys = if llm.base_url == llm::DEFAULT_URL {
        format!("Get a key at {}\n", llm::DEFAULT_KEYS)
    } else {
        String::new()
    };
    match status {
        401 | 403 if llm.key.is_empty() => {
            let folder = docker::folder(&config.root);
            let file = std::path::Path::new(&folder).join(".env");
            format!(
                "{host} needs a key, and OPENAI_API_KEY is not set\n\
                 {keys}Then write it into {}:\nOPENAI_API_KEY=your key",
                file.display()
            )
        }
        401 | 403 => format!(
            "{host} does not accept your OPENAI_API_KEY for {model}\n\
             {keys}A key works only at the provider that issued it, see OPENAI_BASE_URL"
        ),
        402 => format!("Your account at {host} has no credit left"),
        _ => format!(
            "Check that {host} has the model {model} and that it supports tools; \
             choose another one with OPENAI_MODEL or --model"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_providers() {
        assert_eq!(host("https://openrouter.ai/api/v1"), "openrouter.ai");
        assert_eq!(host("http://user:secret@localhost:11434"), "localhost:11434");
        assert_eq!(host("nonsense"), "nonsense");
    }
}
