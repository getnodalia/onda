// SPDX-License-Identifier: MIT OR Apache-2.0
//! The window's commands: one list behind the menu, the Linux global menu and the shortcuts.

use egui::{Key, KeyboardShortcut, Modifiers};

use crate::i18n::Lang;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cmd {
    New,
    Open,
    Demo,
    Save,
    SaveAs,
    ImportAudio,
    ImportMidi,
    Export,
    ExportMidi,
    Loudness,
    Preferences,
    Shortcuts,
    About,
    Quit,
    Undo,
    Redo,
    PlayPause,
    Stop,
    Record,
    ToStart,
    Loop,
    AddAudio,
    AddInstrument,
    AddBus,
    Split,
    Duplicate,
    Delete,
    ArrangeTab,
    MixerTab,
    ZoomIn,
    ZoomOut,
}

pub(crate) const ALL: &[Cmd] = &[
    Cmd::New,
    Cmd::Open,
    Cmd::Demo,
    Cmd::Save,
    Cmd::SaveAs,
    Cmd::ImportAudio,
    Cmd::ImportMidi,
    Cmd::Export,
    Cmd::ExportMidi,
    Cmd::Loudness,
    Cmd::Preferences,
    Cmd::Shortcuts,
    Cmd::About,
    Cmd::Quit,
    Cmd::Undo,
    Cmd::Redo,
    Cmd::PlayPause,
    Cmd::Stop,
    Cmd::Record,
    Cmd::ToStart,
    Cmd::Loop,
    Cmd::AddAudio,
    Cmd::AddInstrument,
    Cmd::AddBus,
    Cmd::Split,
    Cmd::Duplicate,
    Cmd::Delete,
    Cmd::ArrangeTab,
    Cmd::MixerTab,
    Cmd::ZoomIn,
    Cmd::ZoomOut,
];

/// The menus, in order. `None` is a separator.
pub(crate) const MENUS: &[(&str, &[Option<Cmd>])] = &[
    (
        "File",
        &[
            Some(Cmd::New),
            Some(Cmd::Open),
            Some(Cmd::Demo),
            None,
            Some(Cmd::Save),
            Some(Cmd::SaveAs),
            None,
            Some(Cmd::ImportAudio),
            Some(Cmd::ImportMidi),
            Some(Cmd::Export),
            Some(Cmd::ExportMidi),
            None,
            Some(Cmd::Quit),
        ],
    ),
    (
        "Edit",
        &[
            Some(Cmd::Undo),
            Some(Cmd::Redo),
            None,
            Some(Cmd::Split),
            Some(Cmd::Duplicate),
            Some(Cmd::Delete),
        ],
    ),
    (
        "Track",
        &[
            Some(Cmd::AddAudio),
            Some(Cmd::AddInstrument),
            Some(Cmd::AddBus),
        ],
    ),
    (
        "Transport",
        &[
            Some(Cmd::PlayPause),
            Some(Cmd::Stop),
            Some(Cmd::Record),
            Some(Cmd::ToStart),
            Some(Cmd::Loop),
        ],
    ),
    (
        "View",
        &[
            Some(Cmd::ArrangeTab),
            Some(Cmd::MixerTab),
            None,
            Some(Cmd::ZoomIn),
            Some(Cmd::ZoomOut),
            None,
            Some(Cmd::Loudness),
        ],
    ),
    (
        "Help",
        &[
            Some(Cmd::Preferences),
            Some(Cmd::Shortcuts),
            Some(Cmd::About),
        ],
    ),
];

impl Cmd {
    pub fn id(self) -> &'static str {
        match self {
            Self::New => "file.new",
            Self::Open => "file.open",
            Self::Demo => "file.demo",
            Self::Save => "file.save",
            Self::SaveAs => "file.save_as",
            Self::ImportAudio => "media.import",
            Self::ImportMidi => "midi.import",
            Self::Export => "file.export",
            Self::ExportMidi => "midi.export",
            Self::Loudness => "analyze.loudness",
            Self::Preferences => "view.preferences",
            Self::Shortcuts => "view.shortcuts",
            Self::About => "help.about",
            Self::Quit => "file.quit",
            Self::Undo => "edit.undo",
            Self::Redo => "edit.redo",
            Self::PlayPause => "transport.play",
            Self::Stop => "transport.stop",
            Self::Record => "transport.record",
            Self::ToStart => "transport.start",
            Self::Loop => "loop.toggle",
            Self::AddAudio => "track.add_audio",
            Self::AddInstrument => "track.add_instrument",
            Self::AddBus => "track.add_bus",
            Self::Split => "clip.split",
            Self::Duplicate => "clip.duplicate",
            Self::Delete => "edit.delete",
            Self::ArrangeTab => "view.arrange",
            Self::MixerTab => "view.mixer",
            Self::ZoomIn => "view.zoom_in",
            Self::ZoomOut => "view.zoom_out",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        ALL.iter().copied().find(|c| c.id() == id)
    }

    pub fn label(self, lang: Lang) -> &'static str {
        match self {
            Self::New => lang.tr("New project"),
            Self::Open => lang.tr("Open…"),
            Self::Demo => lang.tr("Open demo project"),
            Self::Save => lang.tr("Save"),
            Self::SaveAs => lang.tr("Save as…"),
            Self::ImportAudio => lang.tr("Import audio…"),
            Self::ImportMidi => lang.tr("Import MIDI…"),
            Self::Export => lang.tr("Export mix…"),
            Self::ExportMidi => lang.tr("Export MIDI…"),
            Self::Loudness => lang.tr("Analyse loudness"),
            Self::Preferences => lang.tr("Preferences"),
            Self::Shortcuts => lang.tr("Keyboard shortcuts"),
            Self::About => lang.tr("About Onda"),
            Self::Quit => lang.tr("Quit"),
            Self::Undo => lang.tr("Undo"),
            Self::Redo => lang.tr("Redo"),
            Self::PlayPause => lang.tr("Play / pause"),
            Self::Stop => lang.tr("Stop"),
            Self::Record => lang.tr("Record"),
            Self::ToStart => lang.tr("Go to start"),
            Self::Loop => lang.tr("Loop on/off"),
            Self::AddAudio => lang.tr("Add audio track"),
            Self::AddInstrument => lang.tr("Add instrument track"),
            Self::AddBus => lang.tr("Add bus"),
            Self::Split => lang.tr("Split at playhead"),
            Self::Duplicate => lang.tr("Duplicate"),
            Self::Delete => lang.tr("Delete"),
            Self::ArrangeTab => lang.tr("Arrangement"),
            Self::MixerTab => lang.tr("Mixer"),
            Self::ZoomIn => lang.tr("Zoom in"),
            Self::ZoomOut => lang.tr("Zoom out"),
        }
    }

    pub fn shortcut(self) -> Option<KeyboardShortcut> {
        let ctrl = |key| Some(KeyboardShortcut::new(Modifiers::COMMAND, key));
        let plain = |key| Some(KeyboardShortcut::new(Modifiers::NONE, key));
        match self {
            Self::New => ctrl(Key::N),
            Self::Open => ctrl(Key::O),
            Self::Save => ctrl(Key::S),
            Self::SaveAs => Some(KeyboardShortcut::new(
                Modifiers::COMMAND.plus(Modifiers::SHIFT),
                Key::S,
            )),
            Self::ImportAudio => ctrl(Key::I),
            Self::Export => ctrl(Key::E),
            Self::Preferences => ctrl(Key::Comma),
            Self::Quit => ctrl(Key::Q),
            Self::Undo => ctrl(Key::Z),
            Self::Redo => Some(KeyboardShortcut::new(
                Modifiers::COMMAND.plus(Modifiers::SHIFT),
                Key::Z,
            )),
            Self::PlayPause => plain(Key::Space),
            Self::Record => plain(Key::R),
            Self::ToStart => plain(Key::Home),
            Self::Loop => plain(Key::L),
            Self::AddAudio => ctrl(Key::T),
            Self::Split => plain(Key::S),
            Self::Duplicate => ctrl(Key::D),
            Self::Delete => plain(Key::Delete),
            Self::MixerTab => plain(Key::M),
            Self::ZoomIn => ctrl(Key::Plus),
            Self::ZoomOut => ctrl(Key::Minus),
            _ => None,
        }
    }
}

pub(crate) fn menu_title(id: &str, lang: Lang) -> &'static str {
    match id {
        "File" => lang.tr("File"),
        "Edit" => lang.tr("Edit"),
        "Track" => lang.tr("Track"),
        "Transport" => lang.tr("Transport"),
        "View" => lang.tr("View"),
        _ => lang.tr("Help"),
    }
}
