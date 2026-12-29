//! The files of the user that the web client may change, relative to `.agents`.

use crate::config::{Config, EVALUATOR_MD};
use crate::http::Request;
use crate::util::{Res, ctx};
use serde_json::{Value, json};
use std::path::PathBuf;

/// Built in as long as there is no such file.
const EVALUATOR: &str = "agents/evaluator.md";

pub fn answer(config: &Config, request: &Request, body: &Value) -> Res<Value> {
    match (request.post(), &*request.path) {
        (false, "/api/files") => Ok(json!(names(config))),
        (false, "/api/file") => {
            let name = request.need("name")?;
            let path = editable(config, &name)?;
            match std::fs::read_to_string(&path) {
                Ok(text) => Ok(json!({"text": text})),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    Ok(json!({"text": if name == EVALUATOR { EVALUATOR_MD } else { "" }}))
                }
                Err(e) => Err(ctx(path.display())(e)),
            }
        }
        (true, "/api/file") => {
            let field = |key: &str| body[key].as_str().ok_or(format!("\"{key}\" is missing"));
            let (name, text) = (field("name")?, field("text")?);
            let path = editable(config, name)?;
            if name.ends_with(".json") {
                let parsed: Value = serde_json::from_str(text).map_err(ctx(name))?;
                if !parsed.is_object() {
                    return Err(format!("{name}: expected an object"));
                }
            }
            if let Some(folder) = path.parent() {
                std::fs::create_dir_all(folder).map_err(ctx(folder.display()))?;
            }
            std::fs::write(&path, text).map_err(ctx(path.display()))?;
            Ok(json!({}))
        }
        _ => Err("there is no such request".into()),
    }
}

fn names(config: &Config) -> Vec<String> {
    let names = |folder: &str| {
        let entries = std::fs::read_dir(config.dir(folder)).into_iter().flatten().flatten();
        let names = entries.filter_map(|entry| entry.file_name().into_string().ok());
        names.filter(|name| !name.starts_with('.')).collect::<Vec<_>>()
    };
    let agents = names("agents").into_iter().filter(|name| name.ends_with(".md"));
    let mut all: Vec<_> = agents.map(|name| format!("agents/{name}")).collect();
    all.extend(names("skills").into_iter().map(|name| format!("skills/{name}/SKILL.md")));
    all.retain(|name| config.dir(name).is_file() && name != EVALUATOR);
    all.push(EVALUATOR.into());
    all.sort();
    all.extend(["mcp.json", "doordie.json"].map(str::to_string));
    // An agent may have left a link that leads out of the folder.
    all.retain(|name| is_inside(config, name));
    all
}

fn is_inside(config: &Config, name: &str) -> bool {
    let path = config.dir(name);
    if path.symlink_metadata().is_err() {
        return true;
    }
    match (path.canonicalize(), config.dir("").canonicalize()) {
        (Ok(path), Ok(folder)) => path.starts_with(folder),
        _ => false,
    }
}

fn editable(config: &Config, name: &str) -> Res<PathBuf> {
    let known = names(config).iter().any(|file| file == name);
    known.then(|| config.dir(name)).ok_or_else(|| format!("\"{name}\" can't be edited here"))
}
