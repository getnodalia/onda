// SPDX-License-Identifier: MIT OR Apache-2.0
//! The editor without a window: an open project, its audio, undo and every command.
//!
//! The app and `onda-cli` change projects only through [`Session::execute`], so whatever one can
//! do the other can too. A command that fails changes nothing.
#![forbid(unsafe_code)]

mod commands;
mod demo;
mod files;
mod lanes;
mod notation;
mod params;
mod process;
mod script;

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use onda_engine::{Engine, Externals, MediaPool, RenderOptions, render_with};
use onda_media::AudioData;
use onda_project::{Id, MediaRef, Project};
use serde_json::Value;

pub use commands::{COMMANDS, CommandInfo, target_text};
pub use files::{autosave_path, newer_autosave};
pub use lanes::{LaneInfo, Owner, lane, lanes};
pub use notation::{score, score_key};
pub use script::{MAX_STEPS, ScriptStep, parse_script, read_script, scriptable};

/// Undo steps kept.
const HISTORY: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandError(pub String);

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CommandError {}

pub(crate) fn err<T>(message: impl Into<String>) -> Result<T, CommandError> {
    Err(CommandError(message.into()))
}

macro_rules! from_error {
    ($($t:ty),*) => {$(
        impl From<$t> for CommandError {
            fn from(e: $t) -> Self {
                Self(e.to_string())
            }
        }
    )*};
}
from_error!(
    std::io::Error,
    onda_media::MediaError,
    onda_project::Invalid,
    onda_engine::EngineError
);

#[derive(Debug)]
struct Step {
    label: &'static str,
    project: Project,
}

/// An open project.
#[derive(Debug)]
pub struct Session {
    project: Project,
    media: MediaPool,
    path: Option<PathBuf>,
    /// Where each media file already is on disk, so it is written only once.
    on_disk: HashMap<Id, PathBuf>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// Counts every change, so a view knows when to rebuild.
    revision: u64,
    saved: u64,
    /// The autosave written or recovered by this session.
    autosaved: Option<PathBuf>,
    /// While a gesture is open, its edits share one undo step.
    gesture: Option<bool>,
    /// Steps made and not undone, counting the ones the history no longer keeps.
    depth: usize,
    /// Where third-party plug-ins come from, for checking their settings and for rendering.
    plugins: Plugins,
}

#[derive(Default)]
struct Plugins(Option<Box<dyn Externals + Send>>);

impl fmt::Debug for Plugins {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Plugins").field(&self.0.is_some()).finish()
    }
}

impl Default for Session {
    fn default() -> Self {
        Self::new(Project::new("Untitled", Project::DEFAULT_SAMPLE_RATE))
    }
}

impl Session {
    pub fn new(project: Project) -> Self {
        Self {
            project,
            media: MediaPool::new(),
            path: None,
            on_disk: HashMap::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            revision: 0,
            saved: 0,
            autosaved: None,
            gesture: None,
            depth: 0,
            plugins: Plugins::default(),
        }
    }

    /// Give the session the plug-ins of this computer. Rendering waits for them, so this is a
    /// rack for offline use; playing needs one of its own.
    pub fn set_plugins(&mut self, plugins: Box<dyn Externals + Send>) {
        self.plugins = Plugins(Some(plugins));
    }

    pub fn plugins(&self) -> Option<&dyn Externals> {
        self.plugins.0.as_deref().map(|p| p as &dyn Externals)
    }

    /// Put another project in this session's place; the plug-ins stay.
    pub(crate) fn replace(&mut self, mut other: Self) {
        std::mem::swap(&mut other.plugins, &mut self.plugins);
        *self = other;
    }

    /// Render `project`, which plays this session's media.
    pub(crate) fn mix(
        &mut self,
        project: &Project,
        options: RenderOptions,
    ) -> Result<AudioData, CommandError> {
        let plugins = self
            .plugins
            .0
            .as_mut()
            .map(|p| &mut **p as &mut dyn Externals);
        Ok(render_with(project, &self.media, options, plugins)?)
    }

    pub fn project(&self) -> &Project {
        &self.project
    }

    pub fn media(&self) -> &MediaPool {
        &self.media
    }

    pub fn audio(&self, media: Id) -> Option<&Arc<AudioData>> {
        self.media.get(&media)
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Forget which file the project came from, so saving asks for a new one.
    pub(crate) fn detach(&mut self) {
        self.path = None;
    }

    /// Whether there are changes not yet saved.
    pub fn dirty(&self) -> bool {
        self.revision != self.saved
    }

    pub fn can_undo(&self) -> Option<&'static str> {
        self.undo.last().map(|s| s.label)
    }

    pub fn can_redo(&self) -> Option<&'static str> {
        self.redo.last().map(|s| s.label)
    }

    /// Compile the current project for playing.
    pub fn engine(&self) -> Result<Engine, CommandError> {
        Ok(Engine::new(&self.project, &self.media)?)
    }

    /// How many changes can be told apart in the history, so a caller can tell how many it
    /// has made since. The history keeps only the last 200 of them.
    pub fn undo_depth(&self) -> usize {
        self.depth
    }

    /// Whether a drag is open, whose edits share one undo step.
    pub fn gesturing(&self) -> bool {
        self.gesture.is_some()
    }

    pub fn begin_gesture(&mut self) {
        self.gesture = Some(false);
    }

    pub fn end_gesture(&mut self) {
        self.gesture = None;
    }

    /// Run a command by id. `params` is a JSON object; see [`COMMANDS`].
    pub fn execute(&mut self, id: &str, params: &Value) -> Result<Value, CommandError> {
        commands::execute(self, id, params)
    }

    /// Change the project as one undo step. Nothing changes if `change` or validation fails.
    pub(crate) fn edit<T>(
        &mut self,
        label: &'static str,
        change: impl FnOnce(&mut Project) -> Result<T, CommandError>,
    ) -> Result<T, CommandError> {
        let mut next = self.project.clone();
        let out = change(&mut next)?;
        next.validate()?;
        if next == self.project {
            return Ok(out);
        }
        let merged = self.gesture == Some(true);
        let previous = core::mem::replace(&mut self.project, next);
        if !merged {
            self.push_step(Step {
                label,
                project: previous,
            });
        }
        if self.gesture.is_some() {
            self.gesture = Some(true);
        }
        self.redo.clear();
        self.revision += 1;
        Ok(out)
    }

    fn push_step(&mut self, step: Step) {
        if self.undo.len() >= HISTORY {
            self.undo.remove(0);
        }
        self.undo.push(step);
        self.depth = self.depth.saturating_add(1);
    }

    pub(crate) fn step_back(&mut self) -> Result<&'static str, CommandError> {
        let Some(step) = self.undo.pop() else {
            return err("nothing to undo");
        };
        let current = self.restore(step.project);
        self.redo.push(Step {
            label: step.label,
            project: current,
        });
        self.depth = self.depth.saturating_sub(1);
        self.revision += 1;
        Ok(step.label)
    }

    pub(crate) fn step_forward(&mut self) -> Result<&'static str, CommandError> {
        let Some(step) = self.redo.pop() else {
            return err("nothing to redo");
        };
        let current = self.restore(step.project);
        self.push_step(Step {
            label: step.label,
            project: current,
        });
        self.revision += 1;
        Ok(step.label)
    }

    /// Swap in an earlier or later state, returning the current one. Ids are never reused, so
    /// audio kept for an undone item can not be mistaken for new audio.
    fn restore(&mut self, mut project: Project) -> Project {
        project.next_id = project.next_id.max(self.project.next_id);
        core::mem::replace(&mut self.project, project)
    }

    /// Add audio already at the project's rate, returning its media id. It is part of the next
    /// edit: ids come from the project, so call inside [`Session::edit`] via this pair.
    pub(crate) fn hold_audio(&mut self, id: Id, audio: AudioData) {
        self.media.insert(id, Arc::new(audio));
    }

    /// Describe audio for the project's media list.
    pub(crate) fn media_ref(id: Id, name: &str, audio: &AudioData) -> MediaRef {
        MediaRef {
            id,
            name: name.chars().take(64).collect(),
            path: String::new(),
            frames: audio.frames() as u64,
            channels: audio.channels.len() as u16,
        }
    }
}
