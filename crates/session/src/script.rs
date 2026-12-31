// SPDX-License-Identifier: MIT OR Apache-2.0
//! Scripts: many commands run as one change.
//!
//! A script is `{"steps": [{"command": "track.add", "params": {…}}, …]}` (or just the list).
//! It is all or nothing: when a step fails the project, its history and its redo list are as they
//! were, and the error names the step. A parameter can use what an earlier step returned:
//! `{"$ref": "1.track"}` is the `track` that step 1 answered. The app, `onda-cli script` and the
//! assistant share it.

use std::io::Read;
use std::path::Path;

use serde_json::{Map, Value};

use crate::{COMMANDS, CommandError, Session, Step, err};

/// Most steps one script takes.
pub const MAX_STEPS: usize = 2_000;
/// The largest script file read, in bytes.
const MAX_BYTES: u64 = 4 << 20;
/// How deep parameters are searched for references.
const MAX_DEPTH: usize = 32;

/// One command of a script.
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptStep {
    pub command: String,
    pub params: Value,
}

/// Whether a script or the assistant may run `id`. What reads or writes a file, replaces the
/// project or walks the history stays with the person.
pub fn scriptable(id: &str) -> bool {
    COMMANDS.iter().any(|c| c.id == id)
        && !id.starts_with("file.")
        && !id.starts_with("edit.")
        && !matches!(
            id,
            "media.import" | "midi.import" | "midi.export" | "notation.export"
        )
}

/// Read a script file, refusing one too large to be a script.
pub fn read_script(path: &Path) -> Result<Vec<ScriptStep>, CommandError> {
    let name = path.display();
    let file = std::fs::File::open(path).map_err(|e| CommandError(format!("{name}: {e}")))?;
    let mut source = String::new();
    file.take(MAX_BYTES + 1)
        .read_to_string(&mut source)
        .map_err(|e| CommandError(format!("{name}: {e}")))?;
    if source.len() as u64 > MAX_BYTES {
        return err(format!("{name}: the script is too large"));
    }
    let value = serde_json::from_str(&source).map_err(|e| CommandError(format!("{name}: {e}")))?;
    parse_script(&value).map_err(|e| CommandError(format!("{name}: {e}")))
}

/// Read a script from its JSON.
pub fn parse_script(value: &Value) -> Result<Vec<ScriptStep>, CommandError> {
    let Some(steps) = value.as_array().or_else(|| value.get("steps")?.as_array()) else {
        return err("a script is a list of {\"command\", \"params\"} steps, or {\"steps\": [...]}");
    };
    if steps.is_empty() {
        return err("the script has no steps");
    }
    if steps.len() > MAX_STEPS {
        return err(format!(
            "{} steps are too many; the most is {MAX_STEPS}",
            steps.len()
        ));
    }
    steps
        .iter()
        .enumerate()
        .map(|(i, step)| {
            let number = i + 1;
            let Some(command) = step.get("command").and_then(Value::as_str) else {
                return err(format!("step {number}: \"command\" must be a command's id"));
            };
            let params = match step.get("params") {
                None | Some(Value::Null) => Value::Object(Map::new()),
                Some(p @ Value::Object(_)) => p.clone(),
                Some(_) => return err(format!("step {number}: \"params\" must be an object")),
            };
            Ok(ScriptStep {
                command: command.into(),
                params,
            })
        })
        .collect()
}

impl Session {
    /// Run `steps` as one undo step named `label`, returning what each answered.
    pub fn run_script(
        &mut self,
        label: &'static str,
        steps: &[ScriptStep],
    ) -> Result<Vec<Value>, CommandError> {
        if steps.len() > MAX_STEPS {
            return err(format!("the most steps one script takes is {MAX_STEPS}"));
        }
        // Refuse what can be refused before anything changes.
        for (i, step) in steps.iter().enumerate() {
            if !scriptable(&step.command) {
                let why = if COMMANDS.iter().any(|c| c.id == step.command) {
                    "is for the person to run"
                } else {
                    "is not a command"
                };
                return err(format!("step {}: `{}` {why}", i + 1, step.command));
            }
        }
        let undo = std::mem::take(&mut self.undo);
        let redo = std::mem::take(&mut self.redo);
        let gesture = self.gesture.replace(false);
        let (revision, depth) = (self.revision, self.depth);
        let outcome = self.run_steps(steps);
        self.gesture = gesture;
        let made = std::mem::replace(&mut self.undo, undo).into_iter().next();
        self.depth = depth;
        match outcome {
            Ok(results) => {
                match made {
                    Some(step) => self.push_step(Step {
                        label,
                        project: step.project,
                    }),
                    None => self.redo = redo,
                }
                Ok(results)
            }
            Err(e) => {
                if let Some(step) = made {
                    self.restore(step.project);
                }
                self.redo = redo;
                self.revision = revision;
                Err(e)
            }
        }
    }

    fn run_steps(&mut self, steps: &[ScriptStep]) -> Result<Vec<Value>, CommandError> {
        let mut results: Vec<Value> = Vec::with_capacity(steps.len());
        for (i, step) in steps.iter().enumerate() {
            let done = resolve(&step.params, &results, 0)
                .and_then(|params| self.execute(&step.command, &params));
            match done {
                Ok(value) => results.push(value),
                Err(e) => return err(format!("step {} (`{}`): {e}", i + 1, step.command)),
            }
        }
        Ok(results)
    }
}

/// `value` with each `{"$ref": "step.path"}` replaced by what that step returned.
fn resolve(value: &Value, results: &[Value], depth: usize) -> Result<Value, CommandError> {
    if depth > MAX_DEPTH {
        return err("the parameters are nested too deeply");
    }
    match value {
        Value::Object(o) => {
            if let (1, Some(path)) = (o.len(), o.get("$ref")) {
                let Some(path) = path.as_str() else {
                    return err("\"$ref\" must be text such as \"1.track\"");
                };
                return reference(path, results);
            }
            let mut out = Map::new();
            for (k, v) in o {
                out.insert(k.clone(), resolve(v, results, depth + 1)?);
            }
            Ok(Value::Object(out))
        }
        Value::Array(a) => a
            .iter()
            .map(|v| resolve(v, results, depth + 1))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array),
        other => Ok(other.clone()),
    }
}

fn reference(path: &str, results: &[Value]) -> Result<Value, CommandError> {
    let mut parts = path.split('.');
    let mut at = parts
        .next()
        .and_then(|n| n.parse::<usize>().ok())
        .and_then(|n| n.checked_sub(1))
        .and_then(|n| results.get(n));
    for key in parts {
        at = match at {
            Some(Value::Object(o)) => o.get(key),
            Some(Value::Array(a)) => key.parse::<usize>().ok().and_then(|i| a.get(i)),
            _ => None,
        };
    }
    at.cloned().map_or_else(
        || {
            err(format!(
                "\"$ref\": \"{path}\" names nothing an earlier step returned (steps count from 1)"
            ))
        },
        Ok,
    )
}
