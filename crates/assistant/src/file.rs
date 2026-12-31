// SPDX-License-Identifier: MIT OR Apache-2.0
//! The tools over a project file, for an agent with no window open (`onda-cli mcp`). Every
//! change is saved as soon as it is made.

use std::path::Path;

use nodalia_assistant::{Host, ToolSpec};
use onda_session::Session;
use serde_json::{Value, json};

use crate::Desk;

/// A project file an agent works on.
#[derive(Debug)]
pub struct FileDesk {
    session: Session,
}

impl FileDesk {
    /// Open the project at `path`. Returns what could not be read, as warnings.
    pub fn open(path: &Path) -> Result<(Self, Vec<String>), String> {
        let mut session = Session::default();
        let out = session
            .execute("file.open", &json!({ "path": path }))
            .map_err(|e| e.0)?;
        let warnings = out
            .get("warnings")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        Ok((Self { session }, warnings))
    }

    /// The session being worked on, for giving it what only the program knows.
    pub fn session_mut(&mut self) -> &mut Session {
        &mut self.session
    }

    fn save(&mut self) -> Result<(), String> {
        if self.session.dirty() {
            self.session
                .execute("file.save", &json!({}))
                .map_err(|e| format!("the change was made but not saved: {e}"))?;
        }
        Ok(())
    }
}

impl Host for FileDesk {
    fn app_name(&self) -> &str {
        "Onda"
    }

    fn guide(&self) -> String {
        Desk::new(&mut Session::default()).guide()
    }

    fn context(&mut self) -> Result<Value, String> {
        Desk::new(&mut self.session).context()
    }

    fn tools(&self) -> Vec<ToolSpec> {
        Desk::new(&mut Session::default()).tools()
    }

    fn call(&mut self, tool: &str, input: &Value) -> Result<Value, String> {
        let out = Desk::new(&mut self.session).call(tool, input)?;
        self.save()?;
        Ok(out)
    }

    fn undo_depth(&mut self) -> usize {
        self.session.undo_depth()
    }

    fn undo(&mut self, steps: usize) -> Result<(), String> {
        Desk::new(&mut self.session).undo(steps)?;
        self.save()
    }
}
