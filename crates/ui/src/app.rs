// SPDX-License-Identifier: MIT OR Apache-2.0
//! The window: it owns the session and the audio devices, turns widgets' actions into commands
//! and keeps the engine in step with the project.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use egui::{Context, Key, Modifiers, ViewportCommand};
use nodalia_theme::creator::{self, Look};
use nodalia_theme::for_egui::{self, Appearance};
use nodalia_theme::{Accent, Mode};
use nodui_kit_egui::Host;
use onda_engine::{Controller, Engine, Externals, live};
use onda_io::{Output, Recorder, leftover_takes};
use onda_media::AudioData;
use onda_plugins::Rack;
use onda_project::{Content, EXTENSION, Id, Project, TrackKind};
use onda_session::{Session, newer_autosave, read_script};
use onda_time::Tick;
use serde_json::{Value, json};

use crate::arrange::Arrange;
use crate::commands::{ALL, Cmd};
use crate::i18n::Lang;
use crate::mixer::Mixer;
use crate::plugins::{Found, Plugins};
use crate::prefs::{Prefs, Theme, state_dir};
use crate::roll::{ROW, Roll};
use crate::score::ScoreView;
use crate::shared::{Action, Level, Model, Peaks, Shared, Snap, Tool, beats};
use crate::theme::Colors;

const AUTOSAVE: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Arrange,
    Mixer,
}

/// What the editor under the timeline shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Dock {
    #[default]
    Notes,
    Devices,
    Score,
}

/// A copied clip: the track it came from, how long after the first one it started and the clip.
struct Copied {
    track: Id,
    offset: Tick,
    clip: Value,
}

/// How the window starts.
#[derive(Debug, Default)]
pub struct Options {
    pub demo: bool,
    pub open: Option<PathBuf>,
    pub tab: Tab,
    /// Open the piano roll on the first clip with notes.
    pub roll: bool,
    /// Show the first clip's track in the device rack.
    pub devices: bool,
    /// Show the score of the first pitched part.
    pub score: bool,
    /// Open the assistant.
    pub assistant: bool,
    /// Overrides the preference for this run.
    pub dark: Option<bool>,
    pub lang: Option<Lang>,
}

/// Where work with no project file is autosaved (plus `.autosave`).
fn untitled_path() -> PathBuf {
    state_dir().join("untitled.ond")
}

/// Where takes are written while they are recorded, until a project holds them.
fn takes_dir() -> PathBuf {
    state_dir().join("takes")
}

/// Something that would lose unsaved changes and waits for an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Pending {
    Quit,
    New(u32),
    Demo,
    Open(PathBuf),
}

#[derive(Debug, Default)]
pub(crate) enum Overlay {
    #[default]
    None,
    Preferences,
    Shortcuts,
    About,
    Unsaved(Pending),
    /// Takes that were cut short and reached no project.
    Takes(Vec<PathBuf>),
    /// An autosave holds work that the project file does not.
    Recover {
        path: PathBuf,
        untitled: bool,
    },
}

struct Audio {
    controller: Controller,
    output: Output,
    rate: u32,
    /// Channels asked of the device.
    wanted: u16,
}

struct Take {
    recorder: Recorder,
    track: Id,
    start: Tick,
}

pub struct App {
    pub(crate) at_home: bool,
    pub(crate) home_start: nodalia_theme::creator_start::State,
    pub(crate) from_editor: bool,
    pub(crate) history: crate::history::History,
    pub(crate) preferences_page: usize,
    pub(crate) session: Session,
    pub(crate) shared: Shared,
    arrange: Host,
    mixer: Host,
    roll: Host,
    score: Host,
    pub(crate) tab: Tab,
    audio: Option<Audio>,
    plugins: Plugins,
    pub(crate) audio_error: Option<String>,
    /// The project revision the model and the engine were last built from.
    built: Option<u64>,
    peaks: HashMap<Id, (Arc<AudioData>, Rc<Peaks>)>,
    pub(crate) status: Option<(String, bool)>,
    pub(crate) overlay: Overlay,
    take: Option<Take>,
    last_autosave: Instant,
    /// Takes cut short in an earlier run, until the person is asked about them.
    leftovers: Vec<PathBuf>,
    /// The icon the person chose, for About.
    pub(crate) icon_style: nodalia_app_icon::Style,
    /// The playhead while there is no audio device, in samples.
    parked: u64,
    meters: Vec<Level>,
    pub(crate) dock: Dock,
    pub(crate) editor_open: bool,
    pub(crate) browser_open: bool,
    pub(crate) inspector_open: bool,
    /// The inspector is open but hidden, for lack of room beside the assistant.
    pub(crate) inspector_crowded: bool,
    /// What is typed in the browser's search box.
    pub(crate) search: String,
    clipboard: Vec<Copied>,
    pub(crate) metronome: bool,
    pub(crate) prefs: Prefs,
    lang_override: Option<Lang>,
    dark_override: Option<bool>,
    mode: Mode,
    appearance_applied: Option<(Theme, Option<bool>)>,
    pub(crate) name_edit: Option<(Id, String)>,
    pub(crate) quitting: bool,
    pub(crate) arrange_width: f32,
    title: String,
    /// Made on the first frame, once there is a window for it to wake.
    pub(crate) assistant: Option<nodalia_assistant::Assistant>,
    open_assistant: bool,
    #[cfg(target_os = "linux")]
    global_menu: Option<nodalia_global_menu::GlobalMenu>,
    #[cfg(target_os = "linux")]
    global_menu_tried: bool,
}

impl std::fmt::Debug for App {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("App").finish_non_exhaustive()
    }
}

fn model(project: Project, lang: Lang) -> Model {
    Model {
        plugins: None,
        project,
        revision: 0,
        peaks: HashMap::new(),
        colors: Colors::new(Mode::Light),
        lang,
        track: None,
        clip: None,
        selected: Vec::new(),
        tool: Tool::Pointer,
        snap: Snap::Auto,
        automation: HashMap::new(),
        roll: None,
        note: None,
        zoom: 28.0,
        scroll_x: 0.0,
        scroll_y: 0.0,
        roll_zoom: 80.0,
        roll_x: 0.0,
        roll_y: 60.0 * ROW,
        mixer_x: 0.0,
        score_y: 0.0,
    }
}

impl App {
    pub fn new(options: Options) -> Self {
        let prefs = Prefs::load();
        let lang = options.lang.or(prefs.language).unwrap_or_else(Lang::system);
        let shared = Shared::new(model(Project::new("", Project::DEFAULT_SAMPLE_RATE), lang));
        let mut app = Self {
            at_home: crate::home::starts_at_home(&options),
            home_start: Default::default(),
            from_editor: false,
            history: crate::history::History::load(Some(&crate::prefs::config_dir())),
            preferences_page: 0,
            session: Session::default(),
            arrange: Host::new(Arrange::view(shared.clone())),
            mixer: Host::new(Mixer::view(shared.clone())),
            roll: Host::new(Roll::view(shared.clone())),
            score: Host::new(ScoreView::view(shared.clone())),
            shared,
            tab: options.tab,
            audio: None,
            plugins: Plugins::search(),
            audio_error: None,
            built: None,
            peaks: HashMap::new(),
            status: None,
            overlay: Overlay::None,
            take: None,
            last_autosave: Instant::now(),
            leftovers: Vec::new(),
            icon_style: crate::app_icon().style(),
            parked: 0,
            meters: Vec::new(),
            dock: Dock::Notes,
            editor_open: false,
            browser_open: true,
            inspector_open: true,
            inspector_crowded: false,
            search: String::new(),
            clipboard: Vec::new(),
            metronome: false,
            prefs,
            lang_override: options.lang,
            dark_override: options.dark,
            mode: Mode::Light,
            appearance_applied: None,
            name_edit: None,
            quitting: false,
            arrange_width: 800.0,
            title: String::new(),
            assistant: None,
            open_assistant: false,
            #[cfg(target_os = "linux")]
            global_menu: None,
            #[cfg(target_os = "linux")]
            global_menu_tried: false,
        };
        if options.demo {
            app.execute("file.demo", &json!({}));
        }
        if let Some(path) = &options.open {
            app.open(path.clone());
        }
        // Work autosaved before it was ever saved to a file.
        let untitled = untitled_path();
        if matches!(app.overlay, Overlay::None) && newer_autosave(&untitled) {
            app.overlay = Overlay::Recover {
                path: untitled,
                untitled: true,
            };
        }
        app.leftovers = leftover_takes(&takes_dir());
        app.sync();
        app.open_assistant = options.assistant;
        if options.roll || options.devices || options.score {
            let first = app
                .session
                .project()
                .tracks
                .iter()
                .flat_map(|t| t.clips.iter().map(move |c| (t.id, c)))
                .find(|&(t, c)| {
                    let drums = app
                        .session
                        .project()
                        .track(t)
                        .and_then(|t| t.instrument.as_ref())
                        .is_some_and(|i| i.kind == onda_project::InstrumentKind::Drums);
                    !(options.score && drums)
                        && matches!(&c.content, Content::Midi(m) if !m.notes.is_empty())
                })
                .map(|(t, c)| (t, c.id));
            if let Some((track, clip)) = first {
                app.select(Some(track), Some(clip));
                app.open_roll(clip);
                if options.devices {
                    app.dock = Dock::Devices;
                }
                if options.score {
                    app.dock = Dock::Score;
                }
            }
        }
        app
    }

    pub(crate) fn lang(&self) -> Lang {
        self.shared.model.borrow().lang
    }

    /// Use the preferences' language, unless the command line chose one.
    pub(crate) fn apply_language(&mut self) {
        let lang = self
            .lang_override
            .or(self.prefs.language)
            .unwrap_or_else(Lang::system);
        #[cfg(target_os = "linux")]
        if let Some(menu) = &self.global_menu {
            menu.update(&Self::desktop_menus(lang));
        }
        self.shared.model.borrow_mut().lang = lang;
        self.shared.changed();
    }

    pub(crate) fn save_prefs(&mut self) {
        self.lang_override = None;
        self.dark_override = None;
        if let Err(e) = self.prefs.save() {
            self.fail(e.to_string());
        }
        self.apply_language();
    }

    pub(crate) fn info(&mut self, text: impl Into<String>) {
        self.status = Some((text.into(), false));
    }

    pub(crate) fn fail(&mut self, text: impl Into<String>) {
        self.status = Some((text.into(), true));
    }

    /// Run a session command, reporting an error to the status bar.
    pub(crate) fn execute(&mut self, id: &str, params: &Value) -> Option<Value> {
        if id.starts_with("file.") && id != "file.save" && id != "file.export" {
            self.stop_recording();
        }
        match self.session.execute(id, params) {
            Ok(value) => {
                match id {
                    "file.new" | "file.demo" | "media.import" | "midi.import" => {
                        self.at_home = false;
                    }
                    "file.save" | "file.open" => {
                        self.at_home = false;
                        if let Some(path) = self.session.path() {
                            self.history.remember(path);
                        }
                    }
                    _ => {}
                }
                Some(value)
            }
            Err(e) => {
                self.fail(e.0);
                None
            }
        }
    }

    /// The project changed: rebuild what draws and plays it.
    fn sync(&mut self) {
        let revision = self.session.revision();
        if self.built == Some(revision) {
            return;
        }
        self.built = Some(revision);
        let project = self.session.project().clone();
        let media = self.session.media();
        self.peaks
            .retain(|id, (audio, _)| media.get(id).is_some_and(|a| Arc::ptr_eq(a, audio)));
        for (id, audio) in media {
            self.peaks
                .entry(*id)
                .or_insert_with(|| (audio.clone(), Rc::new(Peaks::new(audio))));
        }
        {
            let mut m = self.shared.model.borrow_mut();
            m.peaks = self
                .peaks
                .iter()
                .map(|(id, p)| (*id, p.1.clone()))
                .collect();
            if m.track
                .is_some_and(|id| id != project.master.id && project.track(id).is_none())
            {
                m.track = None;
            }
            m.selected.retain(|&id| project.clip(id).is_some());
            m.automation
                .retain(|&id, _| id == project.master.id || project.track(id).is_some());
            if m.clip.is_some_and(|id| project.clip(id).is_none()) {
                m.clip = m.selected.first().copied();
            }
            if m.roll.is_some_and(|id| project.clip(id).is_none()) {
                m.roll = None;
            }
            m.project = project;
            m.revision = revision;
        }
        self.shared.changed();
        self.load_engine();
    }

    fn load_engine(&mut self) {
        let rate = self.session.project().sample_rate;
        let wanted = self.wanted_channels();
        let reopen = self
            .audio
            .as_ref()
            .filter(|a| a.rate != rate || wanted > a.wanted)
            .map(|a| (a.controller.playing(), a.controller.position()));
        if let Some((playing, position)) = reopen {
            self.parked = position;
            self.audio = None;
            if playing
                && self.start_audio()
                && let Some(audio) = &self.audio
            {
                audio.controller.play();
                return;
            }
        }
        // With nothing to play through, plug-ins are not started just to check the project.
        if self.audio.is_none() {
            if let Err(e) = self.session.engine() {
                self.fail(e.0);
            }
            return;
        }
        let Some(engine) = self.build_engine() else {
            return;
        };
        if let Some(audio) = &self.audio {
            audio.controller.load(engine);
            audio.controller.set_loop(self.loop_samples());
        }
    }

    /// The project compiled to be heard, with its plug-ins running.
    fn build_engine(&mut self) -> Option<Engine> {
        let live = self.plugins.live.as_mut().map(|r| r as &mut dyn Externals);
        let built = Engine::with_externals(self.session.project(), self.session.media(), live);
        match built {
            Ok(engine) => {
                // While the plug-ins are still being looked for, none can be called missing.
                if !self.plugins.searching()
                    && let Some(why) = self.plugins.news(engine.missing())
                {
                    let left = self.lang().tr("A plug-in is left out");
                    self.fail(format!("{left}: {why}"));
                }
                Some(engine)
            }
            Err(e) => {
                self.fail(e.0);
                None
            }
        }
    }

    /// Use what the search for plug-ins found.
    fn plugins_found(&mut self, (host, scan): Found) {
        // One rack renders exports, one only names and lists, and one is heard.
        self.session
            .set_plugins(Box::new(Rack::offline(host.clone(), &scan)));
        self.shared.model.borrow_mut().plugins = Some(Rc::new(Rack::offline(host.clone(), &scan)));
        self.plugins.live = Some(Rack::live(host, &scan));
        self.built = None;
        self.shared.changed();
    }

    fn loop_samples(&self) -> Option<(u64, u64)> {
        let p = self.session.project();
        p.loop_region.filter(|r| r.enabled).map(|r| {
            (
                p.tempo.sample_at(r.start, p.sample_rate),
                p.tempo.sample_at(r.end, p.sample_rate),
            )
        })
    }

    fn wanted_channels(&self) -> u16 {
        u16::try_from(self.session.project().layout.channels()).unwrap_or(2)
    }

    /// Open the audio output, once something needs to be heard.
    fn start_audio(&mut self) -> bool {
        if self.audio.as_ref().is_some_and(|a| !a.output.failed()) {
            return true;
        }
        self.audio = None;
        let rate = self.session.project().sample_rate;
        let wanted = self.wanted_channels();
        let (controller, processor) = live();
        match Output::start(processor, rate, wanted) {
            Ok(output) => {
                if let Some(engine) = self.build_engine() {
                    controller.load(engine);
                }
                controller.set_loop(self.loop_samples());
                controller.set_metronome(self.metronome);
                controller.seek(self.parked);
                self.audio = Some(Audio {
                    controller,
                    output,
                    rate,
                    wanted,
                });
                self.audio_error = None;
                true
            }
            Err(e) => {
                let message = format!("{}: {}", self.lang().tr("Could not start audio"), e.0);
                self.audio_error = Some(e.0);
                self.fail(message);
                false
            }
        }
    }

    /// Ask for a file and write the mix there, folded down to stereo when `downmix`.
    fn export_mix(&mut self, downmix: bool) {
        let lang = self.lang();
        let mut dialog = rfd::FileDialog::new()
            .set_title(lang.tr("Export mix"))
            .add_filter("WAV", &["wav"]);
        // AIFF and FLAC are written in stereo only.
        if downmix || !self.session.project().layout.is_surround() {
            dialog = dialog
                .add_filter("AIFF", &["aiff"])
                .add_filter("FLAC", &["flac"]);
        }
        let Some(path) = dialog
            .set_file_name(format!("{}.wav", self.project_name()))
            .save_file()
        else {
            return;
        };
        let params = json!({ "path": path.to_string_lossy(), "downmix": downmix });
        let Some(out) = self.execute("file.export", &params) else {
            return;
        };
        let peak = out
            .get("sample_peak_dbfs")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let clipped = out.get("clipped").and_then(Value::as_bool).unwrap_or(false);
        let text = format!("{} ({peak:.1} dBFS)", lang.tr("Exported."));
        if clipped {
            self.fail(format!("{text} {}", lang.tr("The mix clips.")));
        } else {
            self.info(text);
        }
    }

    pub(crate) fn device(&self) -> Option<&str> {
        self.audio.as_ref().map(|a| a.output.device.as_str())
    }

    pub(crate) fn playing(&self) -> bool {
        self.audio.as_ref().is_some_and(|a| a.controller.playing())
    }

    pub(crate) fn recording(&self) -> bool {
        self.take.is_some()
    }

    /// The playhead in samples.
    pub(crate) fn position(&self) -> u64 {
        self.audio
            .as_ref()
            .map_or(self.parked, |a| a.controller.position())
    }

    pub(crate) fn position_tick(&self) -> Tick {
        let p = self.session.project();
        p.tempo.tick_at(self.position(), p.sample_rate)
    }

    fn seek(&mut self, tick: Tick) {
        let p = self.session.project();
        let sample = p.tempo.sample_at(tick, p.sample_rate);
        self.parked = sample;
        if let Some(audio) = &self.audio {
            audio.controller.seek(sample);
        }
    }

    fn play_pause(&mut self) {
        if self.playing() {
            if let Some(audio) = &self.audio {
                audio.controller.stop();
                self.parked = audio.controller.position();
            }
            self.stop_recording();
        } else if self.start_audio()
            && let Some(audio) = &self.audio
        {
            audio.controller.play();
        }
    }

    fn stop(&mut self) {
        if self.playing() {
            self.play_pause();
        } else {
            self.stop_recording();
            self.seek(0);
        }
    }

    fn record(&mut self) {
        if self.take.is_some() {
            self.play_pause();
            self.stop_recording();
            return;
        }
        let lang = self.lang();
        let project = self.session.project();
        let selected = self.shared.model.borrow().track;
        let armed = project
            .tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Audio && t.arm)
            .min_by_key(|t| Some(t.id) != selected)
            .map(|t| t.id);
        let Some(track) = armed else {
            self.fail(lang.tr("Arm an audio track before recording."));
            return;
        };
        let rate = project.sample_rate;
        let start = self.position_tick();
        let folder = takes_dir();
        if let Err(e) = std::fs::create_dir_all(&folder) {
            self.fail(e.to_string());
            return;
        }
        // The start tick is in the name, so that a take cut short comes back where it was.
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let recorder = match Recorder::start(rate, &folder.join(format!("take-{start}-{now}.wav")))
        {
            Ok(recorder) => recorder,
            Err(e) => {
                self.fail(e.0);
                return;
            }
        };
        self.take = Some(Take {
            recorder,
            track,
            start,
        });
        if !self.playing()
            && self.start_audio()
            && let Some(audio) = &self.audio
        {
            audio.controller.play();
        }
        self.info(lang.tr("Recording…"));
    }

    fn stop_recording(&mut self) {
        let Some(take) = self.take.take() else {
            return;
        };
        let lost = take.recorder.lost();
        let (path, cut) = take.recorder.finish();
        let lang = self.lang();
        let number = self.session.project().media.len() + 1;
        let name = format!("{} {number}", lang.tr("Take"));
        // The armed track may have been deleted while it was recording.
        let track = Some(take.track).filter(|&t| self.session.project().track(t).is_some());
        if !self.keep_take(&name, &path, track, take.start) {
            return;
        }
        if let Some(why) = cut {
            self.fail(format!("{} {why}", lang.tr("The recording stopped:")));
        } else if lost > 0 {
            self.fail(format!(
                "{} ({lost})",
                lang.tr("The take has gaps: the computer could not keep up.")
            ));
        } else {
            self.info(name);
        }
    }

    /// Put a take's file into the project. The file is removed only once the autosave holds
    /// the audio, or when it never had any.
    fn keep_take(&mut self, name: &str, path: &Path, track: Option<Id>, at: Tick) -> bool {
        if onda_media::read_file(path).is_ok_and(|(audio, _)| audio.frames() == 0) {
            let _ = std::fs::remove_file(path);
            return false;
        }
        if let Err(e) = self.session.add_recording(name, path, track, at) {
            self.fail(e.0);
            return false;
        }
        if self.autosave()
            && let Err(e) = std::fs::remove_file(path)
        {
            self.fail(e.to_string());
        }
        true
    }

    /// Bring takes that were cut short into new tracks, where they were recorded.
    pub(crate) fn recover_takes(&mut self, paths: &[PathBuf]) {
        self.at_home = false;
        let name = self.lang().tr("Recovered take");
        for path in paths {
            let at = path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| s.split('-').nth(1))
                .and_then(|s| s.parse::<Tick>().ok())
                .map_or(0, |t| t.min(onda_time::MAX_TICK / 2));
            self.keep_take(name, path, None, at);
        }
    }

    pub(crate) fn select(&mut self, track: Option<Id>, clip: Option<Id>) {
        let mut m = self.shared.model.borrow_mut();
        m.track = track;
        m.clip = clip;
        m.selected = clip.into_iter().collect();
        drop(m);
        self.shared.changed();
    }

    fn open_roll(&mut self, clip: Id) {
        let mut m = self.shared.model.borrow_mut();
        let Some(c) = m.project.clip(clip) else {
            return;
        };
        let Content::Midi(midi) = &c.content else {
            return;
        };
        // Show the notes in the middle of the view.
        let (low, high) = midi
            .notes
            .iter()
            .fold((127u8, 0u8), |(l, h), n| (l.min(n.pitch), h.max(n.pitch)));
        let middle = if low > high {
            60.0
        } else {
            f32::from(low) * 0.5 + f32::from(high) * 0.5
        };
        self.dock = Dock::Notes;
        self.editor_open = true;
        m.roll = Some(clip);
        m.note = None;
        m.roll_x = 0.0;
        m.roll_y = ((127.0 - middle) * ROW - 100.0).max(0.0);
        drop(m);
        self.shared.changed();
    }

    /// Carry out what the widgets asked for.
    fn apply(&mut self) {
        let actions = std::mem::take(&mut *self.shared.actions.borrow_mut());
        for action in actions {
            match action {
                Action::Run(id, params) => {
                    let Some(out) = self.execute(id, &params) else {
                        continue;
                    };
                    let track = out.get("track").and_then(Value::as_u64);
                    let clip = out.get("clip").and_then(Value::as_u64);
                    self.sync();
                    match id {
                        "track.add" => self.select(track, None),
                        "clip.add_midi" => {
                            if let Some(clip) = clip {
                                let owner = self.session.project().clip_owner(clip);
                                self.select(owner, Some(clip));
                                self.open_roll(clip);
                            }
                        }
                        _ => {}
                    }
                }
                Action::BeginGesture => self.session.begin_gesture(),
                Action::EndGesture => self.session.end_gesture(),
                Action::Select { track, clip } => self.select(track, clip),
                Action::SelectClips { clips, primary } => self.select_clips(clips, primary),
                Action::OpenDevices(track) => {
                    self.select(Some(track), None);
                    self.dock = Dock::Devices;
                    self.editor_open = true;
                }
                Action::Seek(tick) => self.seek(tick),
                Action::OpenRoll(clip) => self.open_roll(clip),
                Action::Audition {
                    track,
                    pitch,
                    velocity,
                } => {
                    if velocity > 0 {
                        self.sync();
                        self.start_audio();
                    }
                    if let Some(audio) = &self.audio {
                        audio.controller.note(track, pitch, velocity);
                    }
                }
            }
        }
    }

    /// The person chose not to keep unsaved changes.
    pub(crate) fn discard_autosave(&mut self) {
        if let Err(e) = self.session.discard_autosave() {
            self.fail(e.0);
        }
    }

    fn has_changes(&self) -> bool {
        self.session.dirty()
    }

    /// Do `what`, first asking about unsaved changes.
    pub(crate) fn guarded(&mut self, ctx: &Context, what: Pending) {
        // A running take is a change too.
        self.stop_recording();
        if self.has_changes() {
            self.overlay = Overlay::Unsaved(what);
        } else {
            self.proceed(ctx, what);
        }
    }

    pub(crate) fn proceed(&mut self, ctx: &Context, what: Pending) {
        match what {
            Pending::Quit => {
                self.quitting = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            Pending::New(rate) => self.replace("file.new", &json!({ "sample_rate": rate })),
            Pending::Demo => self.replace("file.demo", &json!({})),
            Pending::Open(path) => self.open(path),
        }
    }

    /// Put another project in the window.
    fn replace(&mut self, id: &str, params: &Value) {
        if self.playing() {
            self.play_pause();
        }
        if self.execute(id, params).is_none() {
            return;
        }
        {
            let mut m = self.shared.model.borrow_mut();
            m.track = None;
            m.clip = None;
            m.selected.clear();
            m.automation.clear();
            m.roll = None;
            m.scroll_x = 0.0;
            m.scroll_y = 0.0;
            m.mixer_x = 0.0;
        }
        self.parked = 0;
        self.built = None;
        self.audio = None;
        self.peaks.clear();
        self.name_edit = None;
        self.sync();
    }

    fn open(&mut self, path: PathBuf) {
        let params = json!({ "path": path.to_string_lossy() });
        if self.load(&params) && newer_autosave(&path) {
            self.overlay = Overlay::Recover {
                path,
                untitled: false,
            };
        }
    }

    /// Bring back what the autosave of `path` holds.
    pub(crate) fn recover(&mut self, path: &Path, untitled: bool) {
        let params =
            json!({ "path": path.to_string_lossy(), "recover": true, "untitled": untitled });
        self.load(&params);
    }

    /// Run `file.open` and show what it opened.
    fn load(&mut self, params: &Value) -> bool {
        let mut warnings = Vec::new();
        let before = self.built;
        self.status = None;
        if self.playing() {
            self.play_pause();
        }
        let Some(out) = self.execute("file.open", params) else {
            self.built = before;
            return false;
        };
        if let Some(list) = out.get("warnings").and_then(Value::as_array) {
            warnings.extend(list.iter().filter_map(Value::as_str).map(str::to_owned));
        }
        self.parked = 0;
        self.built = None;
        self.audio = None;
        self.peaks.clear();
        self.name_edit = None;
        {
            let mut m = self.shared.model.borrow_mut();
            m.track = None;
            m.clip = None;
            m.selected.clear();
            m.automation.clear();
            m.roll = None;
            m.scroll_x = 0.0;
            m.scroll_y = 0.0;
        }
        self.sync();
        // The newer autosave is offered in its own dialog.
        warnings.retain(|w| !w.starts_with("there is a newer autosave"));
        if !warnings.is_empty() {
            self.fail(warnings.join(" · "));
        }
        true
    }

    pub(crate) fn save(&mut self, ask: bool) -> bool {
        let path = if ask || self.session.path().is_none() {
            let lang = self.lang();
            let name = format!("{}.ond", self.project_name());
            let Some(path) = rfd::FileDialog::new()
                .set_title(lang.tr("Save project"))
                .add_filter("Onda", &[EXTENSION])
                .set_file_name(name)
                .save_file()
            else {
                return false;
            };
            Some(path)
        } else {
            None
        };
        let params = path.map_or_else(|| json!({}), |p| json!({ "path": p.to_string_lossy() }));
        let saved = self.execute("file.save", &params).is_some();
        if saved {
            let text = self.lang().tr("Saved.");
            self.info(text);
        }
        saved
    }

    pub(crate) fn run_cmd(&mut self, ctx: &Context, cmd: Cmd) {
        let lang = self.lang();
        if self.at_home && !crate::home::available(cmd) {
            return;
        }
        let playhead = beats(self.position_tick());
        let (track, clip, note, roll, selected) = {
            let m = self.shared.model.borrow();
            (m.track, m.clip, m.note, m.roll, m.selected.clone())
        };
        match cmd {
            Cmd::New => self.guarded(ctx, Pending::New(Project::DEFAULT_SAMPLE_RATE)),
            Cmd::Demo => self.guarded(ctx, Pending::Demo),
            Cmd::Open => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title(lang.tr("Open project"))
                    .add_filter("Onda", &[EXTENSION])
                    .pick_file()
                {
                    self.guarded(ctx, Pending::Open(path));
                }
            }
            Cmd::Save => {
                self.save(false);
            }
            Cmd::SaveAs => {
                self.save(true);
            }
            Cmd::ImportAudio => {
                if let Some(paths) = rfd::FileDialog::new()
                    .set_title(lang.tr("Import audio"))
                    .add_filter(lang.tr("Audio files"), &["wav", "aif", "aiff", "flac"])
                    .pick_files()
                {
                    let mut at = playhead;
                    for path in paths {
                        let params = json!({ "path": path.to_string_lossy(), "at": at });
                        if self.execute("media.import", &params).is_none() {
                            break;
                        }
                        at = playhead;
                    }
                }
            }
            Cmd::ImportMidi => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title(lang.tr("Import MIDI"))
                    .add_filter("MIDI", &["mid", "midi"])
                    .pick_file()
                {
                    let params = json!({ "path": path.to_string_lossy(), "at": playhead });
                    self.execute("midi.import", &params);
                }
            }
            Cmd::Export => self.export_mix(false),
            Cmd::ExportDownmix => self.export_mix(true),
            Cmd::ExportMidi => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title(lang.tr("Export MIDI"))
                    .add_filter("MIDI", &["mid"])
                    .set_file_name(format!("{}.mid", self.project_name()))
                    .save_file()
                {
                    let params = json!({ "path": path.to_string_lossy() });
                    if self.execute("midi.export", &params).is_some() {
                        self.info(lang.tr("Exported."));
                    }
                }
            }
            Cmd::ExportScore => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title(lang.tr("Export score"))
                    .add_filter("MusicXML", &["musicxml", "xml"])
                    .set_file_name(format!("{}.musicxml", self.project_name()))
                    .save_file()
                {
                    let params = json!({ "path": path.to_string_lossy() });
                    if self.execute("notation.export", &params).is_some() {
                        self.info(lang.tr("Exported."));
                    }
                }
            }
            Cmd::RunScript => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title(lang.tr("Run script"))
                    .add_filter("JSON", &["json"])
                    .pick_file()
                {
                    self.run_script(&path);
                }
            }
            Cmd::Loudness => {
                if let Some(out) = self.execute("analyze.loudness", &json!({})) {
                    let value = |k: &str| {
                        out.get(k)
                            .and_then(Value::as_f64)
                            .map_or_else(|| "-".to_owned(), |v| format!("{v:.1}"))
                    };
                    self.info(format!(
                        "{}: {} LUFS · LRA {} LU · {} {} dBTP",
                        lang.tr("Loudness"),
                        value("integrated_lufs"),
                        value("range_lu"),
                        lang.tr("true peak"),
                        value("true_peak_dbtp"),
                    ));
                }
            }
            Cmd::Preferences => self.overlay = Overlay::Preferences,
            Cmd::Assistant => self.toggle_assistant(),
            Cmd::Shortcuts => self.overlay = Overlay::Shortcuts,
            Cmd::About => self.overlay = Overlay::About,
            Cmd::Quit => self.guarded(ctx, Pending::Quit),
            Cmd::Undo => {
                self.execute("edit.undo", &json!({}));
            }
            Cmd::Redo => {
                self.execute("edit.redo", &json!({}));
            }
            Cmd::PlayPause => self.play_pause(),
            Cmd::Stop => self.stop(),
            Cmd::Record => self.record(),
            Cmd::ToStart => self.seek(0),
            Cmd::Loop => {
                let project = self.session.project();
                let region = project.loop_region.map_or_else(
                    || {
                        (
                            0.0,
                            beats(project.tempo.signature.ticks_per_bar()) * 4.0,
                            true,
                        )
                    },
                    |r| (beats(r.start), beats(r.end), !r.enabled),
                );
                self.execute(
                    "loop.set",
                    &json!({ "start": region.0, "end": region.1, "enabled": region.2 }),
                );
            }
            Cmd::AddAudio => self.add_track("audio"),
            Cmd::AddInstrument => self.add_track("instrument"),
            Cmd::AddBus => self.add_track("bus"),
            Cmd::ExportStems => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title(lang.tr("Export stems"))
                    .pick_folder()
                    && self
                        .execute("file.stems", &json!({ "path": path.to_string_lossy() }))
                        .is_some()
                {
                    self.info(lang.tr("Exported."));
                }
            }
            Cmd::Copy => {
                self.copy(ctx, &selected);
            }
            Cmd::Cut => {
                if self.copy(ctx, &selected) {
                    self.delete_clips(&selected);
                }
            }
            Cmd::Paste => self.paste(),
            Cmd::SelectAll => {
                let all: Vec<Id> = self
                    .session
                    .project()
                    .tracks
                    .iter()
                    .flat_map(|t| t.clips.iter().map(|c| c.id))
                    .collect();
                let primary = all.first().copied();
                self.select_clips(all, primary);
            }
            Cmd::Split => {
                self.session.begin_gesture();
                for &id in &selected {
                    let inside = self.session.project().clip(id).is_some_and(|c| {
                        let start = beats(c.start);
                        let end = beats(self.session.project().clip_end_tick(c));
                        playhead > start && playhead < end
                    });
                    if inside {
                        self.execute("clip.split", &json!({ "clip": id, "at": playhead }));
                    }
                }
                self.session.end_gesture();
            }
            Cmd::Duplicate => self.duplicate(&selected),
            Cmd::MuteClip => {
                let muted = clip
                    .and_then(|id| self.session.project().clip(id))
                    .is_some_and(|c| c.muted);
                self.session.begin_gesture();
                for &id in &selected {
                    self.execute("clip.set", &json!({ "clip": id, "muted": !muted }));
                }
                self.session.end_gesture();
            }
            Cmd::Normalize => {
                if let Some(clip) = clip {
                    self.execute("clip.normalize", &json!({ "clip": clip }));
                }
            }
            Cmd::DuplicateTrack => {
                if let Some(track) = track
                    && track != self.session.project().master.id
                    && let Some(out) = self.execute("track.duplicate", &json!({ "track": track }))
                {
                    self.sync();
                    self.select(out.get("track").and_then(Value::as_u64), None);
                }
            }
            Cmd::AddMarker => {
                let number = self.session.project().markers.len() + 1;
                let name = format!("{} {number}", lang.tr("Marker"));
                self.execute("marker.add", &json!({ "at": playhead, "name": name }));
            }
            Cmd::Metronome => {
                self.metronome = !self.metronome;
                if let Some(audio) = &self.audio {
                    audio.controller.set_metronome(self.metronome);
                }
                self.shared.changed();
            }
            Cmd::Browser => self.browser_open = !self.browser_open,
            Cmd::Editor => self.editor_open = !self.editor_open,
            Cmd::Inspector => {
                if self.inspector_crowded {
                    self.toggle_assistant();
                    self.inspector_open = true;
                } else {
                    self.inspector_open = !self.inspector_open;
                }
            }
            Cmd::Tool(tool) => {
                self.shared.model.borrow_mut().tool = tool;
                self.shared.changed();
            }
            Cmd::Delete => {
                if let (Some(roll), Some((at, pitch))) = (roll, note) {
                    self.execute(
                        "note.remove",
                        &json!({ "clip": roll, "at": beats(at), "pitch": pitch }),
                    );
                    self.shared.model.borrow_mut().note = None;
                } else if !selected.is_empty() {
                    self.delete_clips(&selected);
                } else if let Some(track) = track
                    && track != self.session.project().master.id
                {
                    self.execute("track.remove", &json!({ "track": track }));
                }
            }
            Cmd::ArrangeTab => {
                self.tab = Tab::Arrange;
                self.shared.changed();
            }
            Cmd::MixerTab => {
                self.tab = if self.tab == Tab::Mixer {
                    Tab::Arrange
                } else {
                    Tab::Mixer
                };
                self.shared.changed();
            }
            Cmd::ZoomIn => self.zoom(1.25),
            Cmd::ZoomOut => self.zoom(0.8),
        }
        self.sync();
    }

    /// Run a script file as one change.
    fn run_script(&mut self, path: &Path) {
        let lang = self.lang();
        let done =
            read_script(path).and_then(|steps| self.session.run_script("Run script", &steps));
        match done {
            Ok(results) => self.info(format!("{} ({})", lang.tr("Script run."), results.len())),
            Err(e) => self.fail(e.0),
        }
    }

    pub(crate) fn select_clips(&mut self, clips: Vec<Id>, primary: Option<Id>) {
        let primary = primary.or_else(|| clips.first().copied());
        let owner = primary.and_then(|c| self.session.project().clip_owner(c));
        let mut m = self.shared.model.borrow_mut();
        if let Some(owner) = owner {
            m.track = Some(owner);
        }
        m.clip = primary;
        m.selected = clips;
        drop(m);
        self.shared.changed();
    }

    /// The selected clips, with their track and start.
    fn found(&self, ids: &[Id]) -> Vec<(Id, Id, Tick)> {
        let project = self.session.project();
        ids.iter()
            .filter_map(|&id| Some((id, project.clip_owner(id)?, project.clip(id)?.start)))
            .collect()
    }

    fn copy(&mut self, ctx: &Context, ids: &[Id]) -> bool {
        let found = self.found(ids);
        let Some(first) = found.iter().map(|f| f.2).min() else {
            return false;
        };
        let project = self.session.project();
        self.clipboard = found
            .iter()
            .filter_map(|&(id, track, start)| {
                let clip = serde_json::to_value(project.clip(id)?).ok()?;
                Some(Copied {
                    track,
                    offset: start - first,
                    clip,
                })
            })
            .collect();
        // The system clipboard, so that the desktop offers Paste.
        let text: Vec<&Value> = self.clipboard.iter().map(|c| &c.clip).collect();
        ctx.copy_text(json!(text).to_string());
        true
    }

    /// Paste at the playhead: on the selected track when every clip came from one track like it,
    /// on their own tracks otherwise.
    fn paste(&mut self) {
        if self.clipboard.is_empty() {
            return;
        }
        let project = self.session.project();
        let selected = self.shared.model.borrow().track;
        let single = self
            .clipboard
            .iter()
            .all(|c| c.track == self.clipboard.first().map_or(0, |f| f.track));
        let kind = |id: Id| project.track(id).map(|t| t.kind);
        let playhead = self.position_tick();
        let items: Vec<(Id, f64, Value)> = self
            .clipboard
            .iter()
            .filter_map(|c| {
                let to = selected
                    .filter(|&t| single && kind(t).is_some() && kind(t) == kind(c.track))
                    .unwrap_or(c.track);
                kind(to)?;
                Some((to, beats(playhead.saturating_add(c.offset)), c.clip.clone()))
            })
            .collect();
        let mut new = Vec::new();
        self.session.begin_gesture();
        for (track, at, clip) in items {
            let params = json!({ "track": track, "at": at, "clip": clip });
            if let Some(out) = self.execute("clip.insert", &params) {
                new.extend(out.get("clip").and_then(Value::as_u64));
            }
        }
        self.session.end_gesture();
        self.sync();
        self.select_clips(new, None);
    }

    fn delete_clips(&mut self, ids: &[Id]) {
        self.session.begin_gesture();
        for &id in ids {
            self.execute("clip.delete", &json!({ "clip": id }));
        }
        self.session.end_gesture();
    }

    /// Repeat the selection right after itself.
    fn duplicate(&mut self, ids: &[Id]) {
        let project = self.session.project();
        let found = self.found(ids);
        let first = found.iter().map(|f| f.2).min();
        let last = found
            .iter()
            .filter_map(|f| Some(project.clip_end_tick(project.clip(f.0)?)))
            .max();
        let (Some(first), Some(last)) = (first, last) else {
            return;
        };
        let shift = last.saturating_sub(first);
        let mut new = Vec::new();
        self.session.begin_gesture();
        for (id, _, start) in found {
            let at = beats(start.saturating_add(shift));
            if let Some(out) = self.execute("clip.duplicate", &json!({ "clip": id, "at": at })) {
                new.extend(out.get("clip").and_then(Value::as_u64));
            }
        }
        self.session.end_gesture();
        self.sync();
        self.select_clips(new, None);
    }

    fn add_track(&mut self, kind: &str) {
        if let Some(out) = self.execute("track.add", &json!({ "kind": kind })) {
            self.sync();
            self.select(out.get("track").and_then(Value::as_u64), None);
        }
    }

    pub(crate) fn zoom(&mut self, factor: f32) {
        let mut m = self.shared.model.borrow_mut();
        m.zoom = (m.zoom * factor).clamp(4.0, 400.0);
        drop(m);
        self.shared.changed();
    }

    fn shortcuts(&mut self, ctx: &Context) {
        if ctx.text_edit_focused() || !matches!(self.overlay, Overlay::None) {
            return;
        }
        // Commands with more modifiers first, so Ctrl+Shift+Z is not read as Ctrl+Z.
        let mut list: Vec<Cmd> = ALL.to_vec();
        list.sort_by_key(|c| {
            std::cmp::Reverse(c.shortcut().map_or(0, |s| {
                u8::from(s.modifiers.shift) + u8::from(s.modifiers.command)
            }))
        });
        // The window system turns Ctrl+C, X and V into their own events.
        let edits: Vec<Cmd> = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Copy => Some(Cmd::Copy),
                    egui::Event::Cut => Some(Cmd::Cut),
                    egui::Event::Paste(_) => Some(Cmd::Paste),
                    _ => None,
                })
                .collect()
        });
        for cmd in edits {
            self.run_cmd(ctx, cmd);
        }
        for cmd in list {
            let Some(shortcut) = cmd.shortcut() else {
                continue;
            };
            if ctx.input_mut(|i| i.consume_shortcut(&shortcut)) {
                self.run_cmd(ctx, cmd);
            }
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Backspace)) {
            self.run_cmd(ctx, Cmd::Delete);
        }
    }

    fn theme(&mut self, ctx: &Context) {
        let wanted = (self.prefs.theme, self.dark_override);
        if self.appearance_applied != Some(wanted) {
            self.appearance_applied = Some(wanted);
            let fixed = self
                .dark_override
                .map(|d| if d { Mode::Dark } else { Mode::Light });
            let fixed = fixed.or(match self.prefs.theme {
                Theme::System => None,
                Theme::Light => Some(Mode::Light),
                Theme::Dark => Some(Mode::Dark),
            });
            match fixed {
                Some(mode) => for_egui::apply(
                    ctx,
                    &Appearance {
                        mode,
                        accent: Accent::Onda,
                        ..Appearance::default()
                    },
                ),
                None => for_egui::apply_system(
                    ctx,
                    &Appearance {
                        accent: Accent::Onda,
                        ..Appearance::default()
                    },
                ),
            }
        }
        let mode = if ctx.theme() == egui::Theme::Dark {
            Mode::Dark
        } else {
            Mode::Light
        };
        let changed = mode != self.mode || self.built.is_none();
        self.mode = mode;
        if changed {
            self.shared.model.borrow_mut().colors = Colors::new(mode);
            self.shared.changed();
        }
    }

    pub(crate) fn palette(&self) -> nodalia_theme::Palette {
        crate::theme::palette(self.mode)
    }

    pub(crate) fn dark_mode(&self) -> Mode {
        self.mode
    }

    /// How many plug-ins there are, and a way to look for them again from scratch.
    pub(crate) fn plugin_preferences(&mut self, ui: &mut egui::Ui, look: &Look) {
        let lang = self.lang();
        let found = self
            .shared
            .model
            .borrow()
            .plugins
            .as_ref()
            .map_or(0, |p| p.kinds().len());
        let searching = self.plugins.searching();
        ui.horizontal(|ui| {
            ui.label(if searching {
                lang.tr("Looking for plug-ins…").to_owned()
            } else {
                format!("{} {found}", lang.tr("Plug-ins found:"))
            });
            if creator::secondary_button(ui, look, lang.tr("Scan again"), !searching).clicked() {
                self.plugins.search_afresh();
            }
        });
    }

    pub(crate) fn icon_changed(&mut self) {
        self.icon_style = crate::app_icon().style();
    }

    /// Playhead, meters, recording and autosave.
    fn tick(&mut self, ctx: &Context) {
        if let Some(found) = self.plugins.take() {
            self.plugins_found(found);
            ctx.request_repaint();
        } else if self.plugins.searching() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        let failures = self
            .plugins
            .live
            .as_mut()
            .map_or_else(Vec::new, Externals::failures);
        if let Some(why) = failures.into_iter().next() {
            self.fail(why);
        }
        if self
            .take
            .as_ref()
            .is_some_and(|t| t.recorder.error().is_some())
        {
            self.stop_recording();
        }
        if let Some(audio) = &self.audio {
            audio.controller.collect();
        }
        if self.audio.as_ref().is_some_and(|a| a.output.failed()) {
            let lang = self.lang();
            self.stop_recording();
            self.audio = None;
            self.fail(lang.tr("The audio device stopped."));
        }
        let p = self.session.project();
        let position = beats(p.tempo.tick_at(self.position(), p.sample_rate));
        if (position - self.shared.playhead.get()).abs() > 1e-9 {
            self.shared.playhead.set(position);
        }
        let mut meters = Vec::new();
        let mut moving = false;
        if let Some(audio) = &self.audio {
            let quiet = |v: f32| if v < 1e-4 { 0.0 } else { v };
            for track in p.tracks.iter().chain(std::iter::once(&p.master)) {
                let level = audio.controller.level(track.id);
                let old = self.meters.iter().find(|m| m.track == track.id);
                // Peaks fall back over a few frames; the highest one stays longer.
                let left = quiet(level.left.max(old.map_or(0.0, |m| m.left) * 0.85));
                let right = quiet(level.right.max(old.map_or(0.0, |m| m.right) * 0.85));
                let mut channels = level.channels;
                for (i, value) in channels.iter_mut().enumerate() {
                    let old = old.and_then(|m| m.channels.get(i)).map_or(0.0, |x| *x);
                    *value = quiet(value.max(old * 0.85));
                }
                let peak = channels.iter().fold(left.max(right), |a, &x| a.max(x));
                let hold = quiet(peak.max(old.map_or(0.0, |m| m.hold) * 0.985));
                moving |= hold > 0.0;
                meters.push(Level {
                    track: track.id,
                    left,
                    right,
                    hold,
                    channels,
                });
            }
        }
        if meters != self.meters {
            self.meters.clone_from(&meters);
            self.shared.levels.set(Rc::new(meters));
        }
        if self.playing() {
            self.follow(position);
        }
        if self.playing() || moving || self.take.is_some() {
            ctx.request_repaint();
        }
        if self.session.dirty() && self.last_autosave.elapsed() >= AUTOSAVE {
            self.last_autosave = Instant::now();
            self.autosave();
        }
        if self.session.dirty() {
            ctx.request_repaint_after(AUTOSAVE);
        }
    }

    pub(crate) fn autosave(&mut self) -> bool {
        if let Err(e) = std::fs::create_dir_all(state_dir()) {
            self.fail(e.to_string());
            return false;
        }
        let fallback = untitled_path();
        match self.session.autosave(&fallback) {
            Ok(_) => true,
            Err(e) => {
                self.fail(e.0);
                false
            }
        }
    }

    /// Keep the playhead in view while playing.
    fn follow(&mut self, position: f64) {
        let mut m = self.shared.model.borrow_mut();
        let visible = f64::from((self.arrange_width - crate::arrange::HEADER).max(100.0) / m.zoom);
        if position > m.scroll_x + visible * 0.95 || position < m.scroll_x {
            m.scroll_x = (position - visible * 0.05).max(0.0);
            drop(m);
            self.shared.changed();
        }
    }

    pub(crate) fn score_host(&mut self) -> &mut Host {
        &mut self.score
    }

    pub(crate) fn hosts(&mut self) -> (&mut Host, &mut Host, &mut Host) {
        (&mut self.arrange, &mut self.mixer, &mut self.roll)
    }

    /// The project's name, translated while it has none of its own.
    pub(crate) fn project_name(&self) -> String {
        let name = &self.session.project().name;
        if name == "Untitled" && self.session.path().is_none() {
            self.lang().tr("Untitled").to_owned()
        } else {
            name.clone()
        }
    }

    fn window_title(&mut self, ctx: &Context) {
        let mark = if self.session.dirty() { "• " } else { "" };
        let title = format!("{mark}{} — Onda", self.project_name());
        if title != self.title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    #[cfg(target_os = "linux")]
    fn desktop_menus(lang: Lang) -> Vec<nodalia_global_menu::Menu> {
        use nodalia_global_menu::{Entry, Menu};
        crate::commands::MENUS
            .iter()
            .map(|(title, entries)| {
                Menu::new(
                    crate::commands::menu_title(title, lang),
                    entries
                        .iter()
                        .map(|e| match e {
                            Some(c) => Entry::action(c.id(), c.label(lang)),
                            None => Entry::Separator,
                        })
                        .collect(),
                )
            })
            .collect()
    }

    #[cfg(target_os = "linux")]
    fn global_menu(&mut self, ctx: &Context) {
        use nodalia_global_menu::GlobalMenu;
        if !self.global_menu_tried {
            self.global_menu_tried = true;
            let menus = Self::desktop_menus(self.lang());
            let repaint = ctx.clone();
            self.global_menu = GlobalMenu::start(&menus, move || repaint.request_repaint());
        }
        let picked = self.global_menu.as_ref().map(GlobalMenu::take);
        for id in picked.into_iter().flatten() {
            if !matches!(self.overlay, Overlay::None) {
                break;
            }
            if let Some(cmd) = Cmd::from_id(&id) {
                self.run_cmd(ctx, cmd);
            }
        }
    }

    /// Vertical span of the visible top bar, in window points.
    pub fn title_row(&self) -> egui::Rangef {
        crate::layout::title_row(self)
    }

    /// One frame.
    pub fn show(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if self.appearance_applied.is_none() {
            ctx.set_fonts(nodalia_theme::engineering::font_definitions());
        }
        self.theme(&ctx);
        if self.assistant.is_none() {
            let mut a = crate::assistant::new(&ctx);
            a.open |= self.open_assistant;
            self.assistant = Some(a);
        }
        self.assistant_tick(&ctx);
        self.sync();
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            self.stop_recording();
            if self.has_changes() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.overlay = Overlay::Unsaved(Pending::Quit);
            }
        }
        // Asked once anything about the last project has been answered.
        if matches!(self.overlay, Overlay::None) && !self.leftovers.is_empty() {
            self.overlay = Overlay::Takes(std::mem::take(&mut self.leftovers));
        }
        if matches!(self.overlay, Overlay::None) {
            self.dropped(&ctx);
            self.shortcuts(&ctx);
        }
        #[cfg(target_os = "linux")]
        self.global_menu(&ctx);
        self.tick(&ctx);
        crate::layout::show(ui, self);
        self.apply();
        self.sync();
        crate::overlays::show(&ctx, self);
        self.window_title(&ctx);
        self.sync();
    }

    /// Files dropped on the window.
    fn dropped(&mut self, ctx: &Context) {
        let files: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| p.is_absolute())
                .collect()
        });
        for path in files {
            if !matches!(self.overlay, Overlay::None) {
                break;
            }
            let extension = path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase)
                .unwrap_or_default();
            let params =
                json!({ "path": path.to_string_lossy(), "at": beats(self.position_tick()) });
            match extension.as_str() {
                EXTENSION => self.guarded(ctx, Pending::Open(path)),
                "mid" | "midi" => {
                    self.execute("midi.import", &params);
                }
                _ => {
                    self.execute("media.import", &params);
                }
            }
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn desktop_menu_translates_commands_without_changing_their_ids() {
    use nodalia_global_menu::Entry;

    for (lang, file, new) in [
        (Lang::Es, "Archivo", "Proyecto nuevo"),
        (Lang::En, "File", "New project"),
    ] {
        let menus = App::desktop_menus(lang);
        assert_eq!(menus[0].title, file);
        assert!(matches!(
            &menus[0].entries[0],
            Entry::Action(a) if a.id == Cmd::New.id() && a.label == new
        ));
    }
}
