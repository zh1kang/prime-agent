//! The machine-directory half of `prime-agent factory`: `validate`,
//! `compile`, `convert`, and the directories `list` shows.
//!
//! A machine directory (`machine.toml` plus Markdown and Python files) is
//! loaded by `radiata-factory`, the same loader a session's `factory.compile`
//! host request uses, so the CLI and a running session accept exactly the
//! same machines. MACHINE.md files stay with the kernel's parser.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{json, Map, Value};

use radiata_factory::types::Type;

/// Merge valid `machine.toml` directories from `result["levels"]` into a `cli_dispatch`
/// `list` response in the exact resolution order the runtime uses (earlier level wins;
/// within a level, a `machine.toml` directory wins over a `MACHINE.md` file).
pub(crate) fn merge_machine_directories(result: &mut Value) {
    if !result.get("ok").and_then(Value::as_bool).unwrap_or(false) {
        return;
    }
    let Some(levels) = result.get("levels").and_then(Value::as_array).cloned() else {
        return;
    };
    let mut rank: BTreeMap<String, usize> = BTreeMap::new();
    for (idx, level) in levels.iter().enumerate() {
        if let Some(source) = level.get("source").and_then(Value::as_str) {
            rank.entry(source.to_string()).or_insert(idx);
        }
    }
    let mut chosen: BTreeMap<String, ((usize, usize), Value)> = BTreeMap::new();
    let mut offer = |order: (usize, usize), row: Value| {
        let Some(name) = row.get("name").and_then(Value::as_str).map(str::to_string) else {
            return;
        };
        if chosen.get(&name).is_none_or(|(held, _)| order < *held) {
            chosen.insert(name, (order, row));
        }
    };

    if let Some(existing) = result.get("machines").and_then(Value::as_array) {
        for entry in existing {
            let source = entry
                .get("source")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let level_idx = rank.get(source).copied().unwrap_or(levels.len());
            let mut row = entry.clone();
            if let Some(obj) = row.as_object_mut() {
                obj.entry("kind".to_string())
                    .or_insert_with(|| Value::String("file".to_string()));
            }
            offer((level_idx, 1), row);
        }
    }

    let mut extra_warnings: Vec<Value> = Vec::new();
    for (index, level) in levels.iter().enumerate() {
        let Some(source) = level.get("source").and_then(Value::as_str) else {
            continue;
        };
        let Some(dir_str) = level.get("path").and_then(Value::as_str) else {
            continue;
        };
        let dir = Path::new(dir_str);
        if !dir.is_dir() {
            continue;
        }
        let Ok(read_dir) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut subdirs: Vec<std::path::PathBuf> = read_dir
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.join("machine.toml").is_file())
            .collect();
        subdirs.sort();
        for machine_dir in subdirs {
            let dir_name = machine_dir
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            match radiata_factory::load_machine_dir(&machine_dir) {
                Ok(machine) => {
                    if machine.name != dir_name {
                        extra_warnings.push(Value::String(format!(
                            "{}: declares the name {:?}; rename the directory or the machine so they match",
                            machine_dir.display(),
                            machine.name
                        )));
                        continue;
                    }
                    offer(
                        (index, 0),
                        json!({
                            "name": machine.name,
                            "description": machine.description,
                            "version": machine.version.to_string(),
                            "author": machine.author.unwrap_or_default(),
                            "source": source,
                            "path": machine_dir.join("machine.toml").display().to_string(),
                            "kind": "directory",
                        }),
                    );
                }
                Err(problems) => {
                    for problem in problems {
                        extra_warnings.push(Value::String(format!(
                            "{}: {problem}",
                            machine_dir.display()
                        )));
                    }
                }
            }
        }
    }

    if let Some(obj) = result.as_object_mut() {
        let merged: Vec<Value> = chosen.into_values().map(|(_, row)| row).collect();
        obj.insert("machines".to_string(), Value::Array(merged));
        if !extra_warnings.is_empty() {
            let warnings = obj
                .entry("warnings".to_string())
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Some(arr) = warnings.as_array_mut() {
                arr.extend(extra_warnings);
            }
        }
    }
}

/// `factory validate <dir>`: load and check one machine directory.
pub(crate) fn run_validate(path: &str, json: bool) -> i32 {
    let dir = crate::config::expand_tilde_path(path);
    match radiata_factory::load_machine_dir(&dir) {
        Ok(machine) => {
            if json {
                let summary = json!({
                    "ok": true,
                    "name": machine.name,
                    "version": machine.version,
                    "states": machine.states.len(),
                    "path": dir.display().to_string(),
                });
                println!(
                    "{}",
                    serde_json::to_string_pretty(&summary).unwrap_or_default()
                );
            } else {
                println!(
                    "{} v{} is valid: {} states.",
                    machine.name,
                    machine.version,
                    machine.states.len()
                );
            }
            0
        }
        Err(problems) => print_problems(&dir, &problems, json),
    }
}

/// `factory compile <dir> [--param k=v]...`: print the canonical spec the
/// executor would run, for debugging a machine or storing it as a factory
/// entry.
pub(crate) fn run_compile(path: &str, params: &[String]) -> i32 {
    let dir = crate::config::expand_tilde_path(path);
    let machine = match radiata_factory::load_machine_dir(&dir) {
        Ok(machine) => machine,
        Err(problems) => return print_problems(&dir, &problems, false),
    };
    let given = match parse_params(&machine, params) {
        Ok(given) => given,
        Err(error) => {
            eprintln!("Error: {error}");
            return 1;
        }
    };
    match radiata_factory::compile(&machine, &given) {
        Ok(spec) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&spec).unwrap_or_default()
            );
            0
        }
        Err(problems) => print_problems(&dir, &problems, false),
    }
}

/// `--param name=value` (or `name=@file` to read the value from a file).
/// Text and file params take the value as written; every other type
/// parses it as JSON, falling back to the bare word (an enum value).
fn parse_params(
    machine: &radiata_factory::Machine,
    params: &[String],
) -> Result<Map<String, Value>, String> {
    let mut given = Map::new();
    for param in params {
        let Some((name, raw)) = param.split_once('=') else {
            return Err(format!("--param {param:?} must be name=value"));
        };
        let raw = match raw.strip_prefix('@') {
            Some(file) => std::fs::read_to_string(crate::config::expand_tilde_path(file))
                .map_err(|error| format!("--param {name}: cannot read {file}: {error}"))?,
            None => raw.to_string(),
        };
        let as_text = machine
            .param(name)
            .is_none_or(|declared| matches!(declared.ty, Type::Text | Type::File));
        let value = if as_text {
            Value::String(raw)
        } else {
            serde_json::from_str(&raw).unwrap_or(Value::String(raw))
        };
        if given.insert(name.to_string(), value).is_some() {
            return Err(format!("--param {name} is given twice"));
        }
    }
    Ok(given)
}

/// `factory convert`: write a stored v1 machine (the kernel's `read`
/// result) as a machine directory at `out`, then load it back.
pub(crate) fn run_convert(read: &Value, out: &Path, json: bool) -> i32 {
    let text = |key: &str| {
        read.get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let meta = radiata_factory::MachineMeta {
        name: text("name"),
        description: text("description"),
        version: text("version")
            .parse()
            .ok()
            .filter(|version| *version >= 1)
            .unwrap_or(1),
        author: Some(text("author")).filter(|author| !author.is_empty()),
    };
    let spec = read.get("spec").cloned().unwrap_or(Value::Null);
    let files = match radiata_factory::convert_spec(&spec, &meta) {
        Ok(files) => files,
        Err(problems) => {
            for problem in &problems {
                eprintln!("Error: {}: {problem}", meta.name);
            }
            return 1;
        }
    };
    if out.exists() {
        eprintln!(
            "Error: {} already exists; choose a new directory",
            out.display()
        );
        return 1;
    }
    for file in &files {
        let path = out.join(&file.path);
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&path, &file.content));
        if let Err(error) = written {
            eprintln!("Error: cannot write {}: {error}", path.display());
            return 1;
        }
    }
    if let Err(problems) = radiata_factory::load_machine_dir(out) {
        eprintln!(
            "Converted {} to {}, but the result does not load:",
            meta.name,
            out.display()
        );
        return print_problems(out, &problems, false);
    }
    if json {
        let paths: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();
        let summary = json!({"ok": true, "name": meta.name, "path": out.display().to_string(), "files": paths});
        println!(
            "{}",
            serde_json::to_string_pretty(&summary).unwrap_or_default()
        );
    } else {
        println!(
            "Converted {} to {} ({} files).",
            meta.name,
            out.display(),
            files.len()
        );
        println!(
            "Its prompts keep their hand-written output instructions; the generated Outputs section now asks for rlm.factory.emit, so delete those lines."
        );
    }
    0
}

fn print_problems(dir: &Path, problems: &[radiata_factory::Diagnostic], json: bool) -> i32 {
    if json {
        let lines: Vec<String> = problems.iter().map(ToString::to_string).collect();
        let result = json!({"ok": false, "path": dir.display().to_string(), "errors": lines});
        println!(
            "{}",
            serde_json::to_string_pretty(&result).unwrap_or_default()
        );
    } else {
        for problem in problems {
            eprintln!("Error: {}: {problem}", dir.display());
        }
    }
    1
}
