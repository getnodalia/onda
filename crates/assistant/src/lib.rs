// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the assistant and the person's own agents can do in Onda.
//!
//! [`Desk`] is Onda's side of `nodalia-assistant`: the tools over an open [`Session`]. The chat
//! panel and the MCP server in the app use it, and so does `onda-cli mcp` over a project file
//! ([`FileDesk`]). The tools change projects only through commands, never read or write a file of
//! the person's, and a change of many steps is one undo step.
#![forbid(unsafe_code)]

mod file;

use nodalia_assistant::{Host, Lang, ToolSpec, commands};
use onda_session::{COMMANDS, Session, parse_script, scriptable};
use serde_json::{Value, json};

pub use file::FileDesk;

/// The name of the one undo step a batch of the assistant's makes.
const STEP: &str = "Assistant";
/// Commands named in the line on an approval card.
const NAMED: usize = 5;

/// The read-only tools: name, what it does, the command it runs and its one parameter.
const READS: [(&str, &str, &str, Option<&str>); 5] = [
    (
        "describe_project",
        "The project: tempo, tracks with their clips, effects, sends and ids, and the output layout.",
        "project.info",
        None,
    ),
    (
        "list_notes",
        "The notes of a MIDI clip.",
        "clip.notes",
        Some("clip"),
    ),
    (
        "list_sounds",
        "Every effect and instrument, with its settings and their ranges, and the installed plug-ins. \
         Name a plug-in in `plugin` to read its settings. Read it before setting one.",
        "project.catalog",
        None,
    ),
    (
        "list_automatable",
        "What can be automated on a track, with each control's range.",
        "automation.targets",
        Some("track"),
    ),
    (
        "measure_loudness",
        "Loudness and true peak of the whole mix (rendering it takes a moment).",
        "analyze.loudness",
        None,
    ),
];

/// A batch that teaches the model how to use a result of an earlier step.
const EXAMPLE: &str = r#"[{"command":"track.add","params":{"kind":"instrument","name":"Bass"}},{"command":"clip.add_midi","params":{"track":{"$ref":"1.track"},"at":0,"length":4}},{"command":"note.add","params":{"clip":{"$ref":"2.clip"},"at":0,"length":1,"pitch":36}}]"#;

const GUIDE: &str = "\
Onda is Nodalia's audio workstation. A project has tracks (audio, instrument, bus) and a master. \
Tracks hold clips (audio or MIDI), effects (devices) and sends to buses; an instrument track plays \
its MIDI clips with a synth, an FM synth, a drum machine or a sampler.

Times are in beats (quarter notes) from the start of the project; a note's time is from the start of \
its clip. Pitches are MIDI numbers (60 is middle C), velocities 1 to 127. Volumes are in dB (0 is \
unity), pan is -1 (left) to 1 (right). Values out of range are clamped.

Drum machine pitches: 36 kick, 37 side stick, 38 snare, 39 clap, 42 closed hat, 46 open hat, \
43 45 48 toms, 49 crash, 51 ride.

Read describe_project for ids before changing anything, and list_sounds before setting an effect or \
instrument. Build with run_commands: one batch is one undo step, and if a step fails nothing \
changes. You cannot open, save, import or export files, or undo: the person does those.";

/// Onda's tools over an open project.
#[derive(Debug)]
pub struct Desk<'a> {
    pub session: &'a mut Session,
    /// What the person has selected, so "this track" means something.
    pub track: Option<u64>,
    pub clip: Option<u64>,
    /// The playhead, in seconds.
    pub playhead: f64,
    /// The language of the lines the person reads.
    pub lang: Lang,
}

impl<'a> Desk<'a> {
    pub fn new(session: &'a mut Session) -> Self {
        Self {
            session,
            track: None,
            clip: None,
            playhead: 0.0,
            lang: Lang::English,
        }
    }

    fn execute(&mut self, id: &str, params: &Value) -> Result<Value, String> {
        self.session.execute(id, params).map_err(|e| e.0)
    }

    fn run(&mut self, input: &Value) -> Result<Value, String> {
        let steps = parse_script(&json!({ "steps": [input] })).map_err(|e| e.0)?;
        let Some(step) = steps.into_iter().next() else {
            return Err("there is no command".into());
        };
        if !scriptable(&step.command) {
            return Err(format!("`{}` is not one you can run", step.command));
        }
        self.execute(&step.command, &step.params)
    }

    fn run_batch(&mut self, input: &Value) -> Result<Value, String> {
        let steps = parse_script(input).map_err(|e| e.0)?;
        let results = self
            .session
            .run_script(STEP, &steps)
            .map_err(|e| format!("{e}. Nothing was changed."))?;
        Ok(json!({ "done": results.len(), "results": results }))
    }

    fn listed(&self) -> Vec<commands::Command> {
        COMMANDS
            .iter()
            .filter(|c| scriptable(c.id))
            .map(|c| commands::Command {
                id: c.id.into(),
                label: c.label.into(),
                params: c.params.into(),
                ..commands::Command::default()
            })
            .collect()
    }
}

fn label_of(id: &str) -> &str {
    COMMANDS.iter().find(|c| c.id == id).map_or(id, |c| c.label)
}

fn short(value: &Value) -> String {
    let text = value.to_string();
    if text.chars().count() <= 80 {
        return text;
    }
    let cut: String = text.chars().take(77).collect();
    format!("{cut}...")
}

impl Host for Desk<'_> {
    fn app_name(&self) -> &str {
        "Onda"
    }

    fn guide(&self) -> String {
        GUIDE.into()
    }

    fn context(&mut self) -> Result<Value, String> {
        let project = self.execute("project.info", &json!({}))?;
        Ok(json!({
            "project": project,
            "selected_track": self.track,
            "selected_clip": self.clip,
            "playhead_seconds": self.playhead,
        }))
    }

    fn tools(&self) -> Vec<ToolSpec> {
        let mut tools = commands::tools("Onda", EXAMPLE);
        for (name, description, _, param) in READS {
            let schema = match param {
                Some(key) => json!({
                    "type": "object",
                    "properties": { key: { "type": "integer" } },
                    "required": [key],
                }),
                None if name == "list_sounds" => json!({
                    "type": "object",
                    "properties": { "plugin": { "type": "string" } },
                }),
                None => json!({ "type": "object", "properties": {} }),
            };
            tools.push(ToolSpec {
                name: name.into(),
                description: description.into(),
                schema,
                read_only: true,
                visual: false,
            });
        }
        tools
    }

    /// Nothing is changed while the person is dragging something.
    fn ready(&mut self, _tool: &str, _input: &Value) -> bool {
        !self.session.gesturing()
    }

    fn call(&mut self, tool: &str, input: &Value) -> Result<Value, String> {
        match tool {
            "list_commands" => {
                let query = input.get("query").and_then(Value::as_str).unwrap_or("");
                Ok(commands::list(&self.listed(), query))
            }
            "run_command" => self.run(input),
            "run_commands" => self.run_batch(input),
            _ => match READS.iter().find(|r| r.0 == tool) {
                Some((_, _, command, _)) => self.execute(command, input),
                None => Err(format!("there is no tool called `{tool}`")),
            },
        }
    }

    fn describe(&self, tool: &str, input: &Value) -> Option<String> {
        match tool {
            "run_command" => {
                let id = input.get("command")?.as_str()?;
                let none = json!({});
                let params = input.get("params").unwrap_or(&none);
                Some(format!("{}: {}", label_of(id), short(params)))
            }
            "run_commands" => {
                let steps = input.get("steps")?.as_array()?;
                let mut named: Vec<&str> = steps
                    .iter()
                    .take(NAMED)
                    .filter_map(|s| s.get("command")?.as_str())
                    .map(label_of)
                    .collect();
                if steps.len() > NAMED {
                    named.push("…");
                }
                let count = steps.len();
                let word = match (self.lang, count) {
                    (Lang::Spanish, 1) => "cambio",
                    (Lang::Spanish, _) => "cambios",
                    (Lang::English, 1) => "change",
                    (Lang::English, _) => "changes",
                };
                Some(format!("{count} {word}: {}", named.join(", ")))
            }
            _ => None,
        }
    }

    fn suggestions(&self, lang: Lang) -> Vec<String> {
        let three: [&str; 3] = match lang {
            Lang::English => [
                "Add a four-bar drum beat",
                "Put a reverb bus and send the lead to it",
                "Fade the master out over the last two bars",
            ],
            Lang::Spanish => [
                "Añade una base de batería de cuatro compases",
                "Crea un bus de reverberación y envía el solista a él",
                "Haz un fundido de salida en los dos últimos compases",
            ],
        };
        three.map(String::from).into()
    }

    fn undo_depth(&mut self) -> usize {
        self.session.undo_depth()
    }

    fn undo(&mut self, steps: usize) -> Result<(), String> {
        for _ in 0..steps {
            self.execute("edit.undo", &json!({}))?;
        }
        Ok(())
    }
}
