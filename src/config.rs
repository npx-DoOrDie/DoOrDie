//! Everything the user controls: settings, agents, skills and MCP servers in `.agents`.

use crate::util::{Res, ctx, front_matter, glob, list, lock, merge, text};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const DIR: &str = ".agents";
pub const EVALUATOR: &str = "evaluator";
const SETTINGS: &str = include_str!("../defaults/doordie.json");
pub const EVALUATOR_MD: &str = include_str!("../defaults/evaluator.md");

/// Tool names other clients use, so that their agent files work unchanged.
const ALIASES: [(&str, &str); 6] = [
    ("bash", "shell"),
    ("write", "edit"),
    ("patch", "edit"),
    ("read", "shell"),
    ("glob", "shell"),
    ("grep", "shell"),
];

pub struct Config {
    pub root: PathBuf,
    /// End the run when the lead or the evaluator fails, instead of trying again.
    pub stop_on_error: bool,
    settings: Value,
}

#[derive(Clone, Debug, Default)]
pub struct Agent {
    pub name: String,
    pub description: String,
    pub prompt: String,
    pub model: String,
    pub request: Value,
    pub max_steps: Option<u64>,
    /// `None` allows everything that is not disabled.
    pub tools: Option<Vec<String>>,
    pub skills: Option<Vec<String>>,
    pub mcp: Option<Vec<String>>,
    pub agents: Option<Vec<String>>,
}

#[derive(Clone, Debug)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub body: String,
    pub dir: PathBuf,
}

/// Whether an allow list lets `names` through; `!pattern` entries exclude.
pub fn allowed(patterns: Option<&Vec<String>>, names: &[&str]) -> bool {
    let Some(patterns) = patterns else {
        return true;
    };
    let hit = |pattern: &str| names.iter().any(|name| glob(pattern, name));
    let (deny, allow): (Vec<_>, Vec<_>) = patterns.iter().partition(|p| p.starts_with('!'));
    let listed = allow.iter().any(|p| hit(p)) || (allow.is_empty() && !deny.is_empty());
    listed && !deny.iter().any(|p| hit(&p[1..]))
}

/// The variables in a file such as `.env`.
pub fn read_env(path: &Path) -> Vec<(String, String)> {
    parse_env(&std::fs::read_to_string(path).unwrap_or_default())
}

/// The variables that come from files and not from the environment.
static LOADED: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn loaded() -> Vec<String> {
    lock(&LOADED).clone()
}

/// Loads `.env` and returns the names it has set; variables that are already set win.
pub fn load_env(path: &Path) -> Vec<String> {
    let mut names = Vec::new();
    for (key, value) in read_env(path) {
        if std::env::var_os(&key).is_none() {
            // Runs first thing in `main`, before any other thread exists.
            unsafe { std::env::set_var(&key, value) };
            names.push(key);
        }
    }
    lock(&LOADED).extend_from_slice(&names);
    names
}

fn parse_env(source: &str) -> Vec<(String, String)> {
    source
        .lines()
        .filter_map(|line| {
            let line = line.trim().trim_start_matches("export ");
            let (key, value) = line.split_once('=')?;
            let (key, value) = (key.trim(), value.trim());
            if key.is_empty() || key.starts_with('#') || key.contains([' ', '\0']) {
                return None;
            }
            let quoted = ['"', '\''].into_iter().find_map(|quote| {
                let (inner, _) = value.strip_prefix(quote)?.split_once(quote)?;
                Some(inner.to_string())
            });
            let plain = || value.split(" #").next().unwrap_or("").trim().to_string();
            Some((key.to_string(), quoted.unwrap_or_else(plain)))
        })
        .collect()
}

/// A variable in a text of `mcp.json`: `{env:NAME}` or `${NAME}`, both also with `:-default`.
struct Reference<'a> {
    before: &'a str,
    name: &'a str,
    default: Option<&'a str>,
    after: &'a str,
}

impl<'a> Reference<'a> {
    /// The first one in `text`.
    fn find(text: &'a str) -> Option<Self> {
        let openings = ["${", "{env:"].into_iter();
        let (start, open) = openings.filter_map(|open| Some((text.find(open)?, open))).min()?;
        let (inner, after) = text[start + open.len()..].split_once('}')?;
        let (name, default) = match inner.split_once(":-") {
            Some((name, default)) => (name, Some(default)),
            None => (inner, None),
        };
        // `${env:NAME}` is how VS Code writes it.
        let name = name.strip_prefix("env:").unwrap_or(name);
        Some(Self { before: &text[..start], name, default, after })
    }
}

/// Names of all variables that `text` refers to.
fn references(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(found) = Reference::find(rest) {
        names.push(found.name.to_string());
        rest = found.after;
    }
    names
}

/// Names of the variables in `.env`, so that agents know which credentials exist.
pub fn env_names(path: &Path) -> Vec<String> {
    read_env(path).into_iter().map(|(key, _)| key).collect()
}

/// Replaces every [`Reference`] by the value of its variable.
pub fn expand(text: &str, var: &dyn Fn(&str) -> Option<String>) -> Res<String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(Reference { before, name, default, after }) = Reference::find(rest) {
        out.push_str(before);
        let value = var(name).filter(|value| !value.is_empty());
        let value = value.or_else(|| default.map(str::to_string));
        out.push_str(&value.ok_or_else(|| format!("environment variable {name} is not set"))?);
        rest = after;
    }
    Ok(out + rest)
}

fn optional_list(map: &Map<String, Value>, key: &str) -> Option<Vec<String>> {
    let value = map.get(key)?;
    let items = list(value);
    // `tools: all` reads naturally, so accept it.
    (items != ["all"]).then_some(items)
}

impl Config {
    pub fn load(root: &Path, disable: &[String]) -> Res<Self> {
        let mut settings: Value =
            serde_json::from_str(SETTINGS).map_err(ctx("built-in settings"))?;
        let path = root.join(DIR).join("doordie.json");
        if path.exists() {
            let source = std::fs::read_to_string(&path).map_err(ctx(path.display()))?;
            let user: Value = serde_json::from_str(&source).map_err(ctx(path.display()))?;
            if !user.is_object() {
                return Err(format!("{}: expected an object", path.display()));
            }
            merge(&mut settings, &user);
        }
        let mut off = list(&settings["disable"]);
        off.extend_from_slice(disable);
        settings["disable"] = json!(off);
        Ok(Self { root: root.to_path_buf(), stop_on_error: false, settings })
    }

    pub fn get(&self, key: &str) -> &Value {
        &self.settings[key]
    }

    pub fn limit(&self, key: &str) -> u64 {
        self.settings["limits"][key].as_f64().unwrap_or(0.0) as u64
    }

    /// Fractions of a minute count: rounded down to 0 they would mean no limit.
    pub fn seconds_limit(&self) -> u64 {
        (self.settings["limits"]["minutes"].as_f64().unwrap_or(0.0) * 60.0).ceil() as u64
    }

    pub fn cost_limit(&self) -> f64 {
        self.settings["limits"]["cost_usd"].as_f64().unwrap_or(0.0)
    }

    pub fn set_limit(&mut self, key: &str, value: f64) {
        self.settings["limits"][key] = json!(value);
    }

    pub fn prompt(&self, key: &str) -> String {
        text(&self.settings["prompts"][key])
    }

    /// Whether the user switched off `name`, e.g. `tool:shell` or `mcp:github/delete_*`.
    pub fn off(&self, kind: &str, name: &str) -> bool {
        let id = format!("{kind}:{name}");
        list(&self.settings["disable"]).iter().any(|p| glob(p, &id))
    }

    pub fn dir(&self, name: &str) -> PathBuf {
        self.root.join(DIR).join(name)
    }

    /// Writes the built-in files, to edit them.
    pub fn init(&self) -> Res<Vec<PathBuf>> {
        let mut files = vec![
            (self.dir("agents").join("evaluator.md"), EVALUATOR_MD),
            (self.dir("doordie.json"), SETTINGS),
            (self.dir("mcp.json"), "{\n  \"mcpServers\": {}\n}\n"),
        ];
        std::fs::create_dir_all(self.dir("skills")).map_err(ctx("skills"))?;
        files.retain(|(path, _)| !path.exists());
        for (path, content) in &files {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(ctx(parent.display()))?;
            }
            std::fs::write(path, content).map_err(ctx(path.display()))?;
        }
        Ok(files.into_iter().map(|(path, _)| path).collect())
    }

    /// Every agent file, or why it can't be used. The evaluator is built in unless there is a file.
    pub fn agents(&self) -> Vec<(String, Res<Agent>)> {
        let mut found: Vec<_> = read_dir(&self.dir("agents"))
            .into_iter()
            .filter(|path| path.extension().is_some_and(|ext| ext == "md"))
            .map(|path| {
                let stem = path.file_stem().unwrap_or_default().to_string_lossy();
                let agent = std::fs::read_to_string(&path)
                    .map_err(|e| e.to_string())
                    .and_then(|source| self.parse_agent(&stem, &source));
                let name = agent.as_ref().map_or(stem.to_string(), |a| a.name.clone());
                (name, agent)
            })
            .collect();
        if !found.iter().any(|(name, _)| name.eq_ignore_ascii_case(EVALUATOR)) {
            found.push((EVALUATOR.into(), self.parse_agent(EVALUATOR, EVALUATOR_MD)));
        }
        found.sort_by(|a, b| a.0.cmp(&b.0));
        found
    }

    fn parse_agent(&self, stem: &str, source: &str) -> Res<Agent> {
        let (map, prompt) = front_matter(source);
        let get = |key: &str| map.get(key).map(text).unwrap_or_default();
        let name = match get("name") {
            name if name.is_empty() => stem.to_string(),
            name => name,
        };
        if map.get("disabled") == Some(&json!(true))
            || map.get("enabled") == Some(&json!(false))
            || self.off("agent", &name)
        {
            return Err("disabled".into());
        }
        if prompt.is_empty() {
            return Err("the system prompt below the front matter is empty".into());
        }
        let known = self.settings["tools"].as_object();
        let known: Vec<&str> = known.iter().flat_map(|t| t.keys()).map(|k| &**k).collect();
        let mut tools = optional_list(&map, "tools");
        for tool in tools.iter_mut().flatten() {
            if let Some((_, own)) = ALIASES.iter().find(|(a, _)| a.eq_ignore_ascii_case(tool)) {
                *tool = own.to_string();
            }
            let pattern = tool.trim_start_matches('!');
            if !known.iter().any(|name| glob(pattern, name)) {
                return Err(format!(
                    "unknown tool \"{tool}\"; tools are {}, MCP tools belong in \"mcp\"",
                    known.join(", ")
                ));
            }
        }
        let request = map.get("request").cloned().unwrap_or(Value::Null);
        if !request.is_object() && !request.is_null() {
            return Err("\"request\" must be a one-line JSON object".into());
        }
        Ok(Agent {
            name,
            description: get("description"),
            prompt,
            model: Some(get("model")).filter(|model| model != "inherit").unwrap_or_default(),
            request,
            max_steps: map.get("max_steps").and_then(Value::as_u64),
            tools,
            skills: optional_list(&map, "skills"),
            mcp: optional_list(&map, "mcp"),
            agents: optional_list(&map, "agents"),
        })
    }

    pub fn agent(&self, name: &str) -> Res<Agent> {
        let agents = self.agents();
        let names: Vec<&str> =
            agents.iter().filter(|(_, agent)| agent.is_ok()).map(|(name, _)| &**name).collect();
        match agents.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
            Some((_, Ok(agent))) => Ok(agent.clone()),
            Some((name, Err(error))) => Err(format!("agent \"{name}\" can't be used: {error}")),
            None => Err(format!("there is no agent \"{name}\"; available: {}", names.join(", "))),
        }
    }

    pub fn skills(&self) -> Vec<(String, Res<Skill>)> {
        let mut found: Vec<_> = read_dir(&self.dir("skills"))
            .into_iter()
            .filter(|dir| dir.join("SKILL.md").is_file())
            .map(|dir| {
                let folder = dir.file_name().unwrap_or_default().to_string_lossy();
                let source = std::fs::read_to_string(dir.join("SKILL.md")).unwrap_or_default();
                let (map, body) = front_matter(&source);
                let get = |key: &str| map.get(key).map(text).unwrap_or_default();
                let name = Some(get("name")).filter(|name| !name.is_empty());
                let name = name.unwrap_or_else(|| folder.to_string());
                let off = map.get("disabled") == Some(&json!(true)) || self.off("skill", &name);
                let skill = Skill {
                    name: name.clone(),
                    description: get("description"),
                    body,
                    dir: dir.clone(),
                };
                (name, if off { Err("disabled".into()) } else { Ok(skill) })
            })
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        found
    }

    /// Skills `agent` may load.
    pub fn skills_for(&self, agent: &Agent) -> Vec<Skill> {
        self.skills()
            .into_iter()
            .filter_map(|(_, skill)| skill.ok())
            .filter(|skill| allowed(agent.skills.as_ref(), &[&skill.name]))
            .collect()
    }

    /// Every environment variable that a run reads.
    pub fn variables(&self) -> Vec<String> {
        let own = [
            "OPENAI_BASE_URL",
            "OPENAI_API_KEY",
            "OPENAI_MODEL",
            "OPENAI_MODEL_MODALITIES_TEXT_IMAGE_AUDIO_VIDEO",
        ];
        let servers = std::fs::read_to_string(self.dir("mcp.json")).unwrap_or_default();
        let mut names = references(&servers);
        names.extend(own.map(str::to_string));
        names.sort();
        names.dedup();
        names
    }

    /// The content of `mcp.json`, if there is one.
    pub fn mcp_file(&self) -> Res<Option<Value>> {
        let path = self.dir("mcp.json");
        if !path.exists() {
            return Ok(None);
        }
        let source = std::fs::read_to_string(&path).map_err(ctx(path.display()))?;
        serde_json::from_str(&source).map(Some).map_err(ctx(path.display()))
    }

    /// The part of `mcp.json` that lists the servers.
    pub fn mcp_servers(file: &mut Value) -> Option<&mut Map<String, Value>> {
        let key = if file.get("mcpServers").is_some() { "mcpServers" } else { "servers" };
        file.get_mut(key)?.as_object_mut()
    }

    /// The ports at which registered apps expect the browser to come back from a sign-in.
    pub fn callback_ports(&self) -> Vec<u16> {
        let mut file = self.mcp_file().ok().flatten().unwrap_or_default();
        let servers = Self::mcp_servers(&mut file).into_iter().flat_map(|all| all.values());
        let port = |server: &Value| server["oauth"]["callbackPort"].as_u64()?.try_into().ok();
        let mut ports: Vec<u16> = servers.filter_map(port).collect();
        ports.sort_unstable();
        ports.dedup();
        ports
    }

    /// The servers of `mcp.json` with their configuration, or why they can't be used.
    pub fn mcp(&self) -> Res<Vec<(String, Res<Value>)>> {
        let Some(mut file) = self.mcp_file()? else {
            return Ok(Vec::new());
        };
        let servers = Self::mcp_servers(&mut file).ok_or_else(|| {
            format!("{}: \"mcpServers\" is missing", self.dir("mcp.json").display())
        })?;
        Ok(servers
            .iter()
            .map(|(name, server)| {
                let off = server["disabled"] == true
                    || server["enabled"] == false
                    || self.off("mcp", name);
                let server = if off { Err("disabled".to_string()) } else { expand_all(server) };
                (name.clone(), server)
            })
            .collect())
    }

    /// A warning about a file like `mpc.json` that was meant to be `mcp.json`.
    pub fn misnamed_mcp(&self) -> Option<String> {
        let path = self.dir("mcp.json");
        if path.exists() {
            return None;
        }
        let found = read_dir(&self.dir("")).into_iter().find(|file| {
            file.is_file()
                && std::fs::read_to_string(file).is_ok_and(|text| text.contains("\"mcpServers\""))
        })?;
        Some(format!("{} is not used; MCP servers belong in {}", found.display(), path.display()))
    }

    /// Whether `agent` may use a tool of an MCP server.
    pub fn mcp_allowed(&self, agent: &Agent, server: &str, tool: &str, config: &Value) -> bool {
        let full = format!("{server}/{tool}");
        let listed = |keys: [&str; 3]| {
            let value = keys.iter().find_map(|key| config.get(key))?;
            Some(list(value))
        };
        let only = listed(["tools", "enabledTools", "includeTools"]);
        let except = listed(["disabledTools", "excludeTools", "disabled_tools"]);
        allowed(agent.mcp.as_ref(), &[server, &full])
            && !self.off("mcp", &full)
            && allowed(only.as_ref(), &[tool])
            && !except.is_some_and(|list| list.iter().any(|p| glob(p, tool)))
    }
}

/// Whether any tool of `server` can pass the allow list, so that it is worth connecting.
pub fn wants_server(agent: &Agent, server: &str) -> bool {
    agent.mcp.as_ref().is_none_or(|patterns| {
        let server_part = |p: &String| p.split('/').next().unwrap_or_default().to_string();
        let denied = patterns.iter().filter_map(|p| p.strip_prefix('!')).any(|p| glob(p, server));
        let allow: Vec<_> = patterns.iter().filter(|p| !p.starts_with('!')).collect();
        !denied
            && (allow.iter().any(|p| glob(&server_part(p), server))
                || (allow.is_empty() && !patterns.is_empty()))
    })
}

fn expand_all(value: &Value) -> Res<Value> {
    Ok(match value {
        Value::String(s) => expand(s, &|name| std::env::var(name).ok())?.into(),
        Value::Array(items) => Value::Array(items.iter().map(expand_all).collect::<Res<_>>()?),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| Ok((key.clone(), expand_all(value)?)))
                .collect::<Res<_>>()?,
        ),
        other => other.clone(),
    })
}

fn read_dir(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patterns(items: &[&str]) -> Option<Vec<String>> {
        Some(items.iter().map(|item| item.to_string()).collect())
    }

    #[test]
    fn allow_lists() {
        assert!(allowed(None, &["x"]));
        assert!(!allowed(patterns(&[]).as_ref(), &["x"]));
        assert!(allowed(patterns(&["!y"]).as_ref(), &["x"]));
        assert!(!allowed(patterns(&["*", "!x"]).as_ref(), &["x"]));
        assert!(allowed(patterns(&["git/list*"]).as_ref(), &["git", "git/list_a"]));
    }

    #[test]
    fn servers_wanted() {
        let agent = |mcp| Agent { mcp, ..Agent::default() };
        assert!(wants_server(&agent(None), "git"));
        assert!(wants_server(&agent(patterns(&["git/list"])), "git"));
        assert!(!wants_server(&agent(patterns(&[])), "git"));
        assert!(!wants_server(&agent(patterns(&["*", "!git"])), "git"));
    }

    #[test]
    fn parses_env_files() {
        let parsed = parse_env("# c\nexport A=1 # one\nB=\"x # y\"\nC='z'\nD=\nbad line\n");
        let pairs: Vec<_> = parsed.iter().map(|(k, v)| (&**k, &**v)).collect();
        assert_eq!(pairs, [("A", "1"), ("B", "x # y"), ("C", "z"), ("D", "")]);
    }

    #[test]
    fn expands_variables() {
        let var = |name: &str| (name == "A").then(|| "1".to_string());
        assert_eq!(expand("x${A}y${B:-2}", &var).unwrap(), "x1y2");
        assert!(expand("${B}", &var).is_err());
        assert_eq!(expand("$A ${", &var).unwrap(), "$A ${");
        assert_eq!(expand("{env:A}{env:B:-2}${env:A} {A}", &var).unwrap(), "121 {A}");
        assert!(expand("{env:B}", &var).is_err());
        assert_eq!(references("a ${A} {env:C} ${B:-2} ${D"), ["A", "C", "B"]);
    }

    #[test]
    fn built_in_files_are_valid() {
        let dir = std::env::temp_dir().join(format!("doordie-config-{}", std::process::id()));
        let config = Config::load(&dir, &["tool:view".into()]).unwrap();
        assert_eq!(config.init().unwrap().len(), 3);
        assert!(config.init().unwrap().is_empty());
        let config = Config::load(&dir, &["tool:view".into()]).unwrap();
        assert!(config.off("tool", "view") && !config.off("tool", "shell"));
        assert_eq!(config.agent("Evaluator").unwrap().name, EVALUATOR);
        assert!(config.agent("nobody").unwrap_err().contains("evaluator"));
        assert!(config.mcp().unwrap().is_empty());
        let agent = config.parse_agent("a", "---\ntools: Bash, Read\n---\nHi");
        assert_eq!(agent.unwrap().tools, patterns(&["shell", "shell"]));
        assert!(config.parse_agent("a", "---\ntools: magic\n---\nHi").is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
