// SPDX-License-Identifier: MIT OR Apache-2.0
//! The plug-ins of this computer in the window: found in the background, so the app opens at once,
//! and played by a live rack that keeps their processes running between edits.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use onda_engine::Externals;
use onda_plugins::{Rack, Scan};
use onda_project::{CLAP_PREFIX, Id, Instrument, is_external};

use crate::browser::instrument_name;
use crate::i18n::Lang;
use crate::mixer::kind_name;

/// What a search found: the host program and the plug-ins it could read.
pub(crate) type Found = (PathBuf, Scan);

#[derive(Default)]
pub(crate) struct Plugins {
    pending: Option<Receiver<Option<Found>>>,
    /// Plays the plug-ins of the engine that is heard.
    pub live: Option<Rack>,
    /// The effects already reported as left out, so each is said once.
    reported: Vec<(Id, String)>,
}

impl Plugins {
    /// Look for plug-ins on another thread. Does nothing useful without the host program.
    pub fn search() -> Self {
        let mut plugins = Self::default();
        plugins.look(false);
        plugins
    }

    /// Ask every plug-in file again. What is playing stays until the new search ends.
    pub fn search_afresh(&mut self) {
        if !self.searching() {
            self.look(true);
        }
    }

    fn look(&mut self, afresh: bool) {
        let (tx, rx) = channel();
        let started = std::thread::Builder::new()
            .name("onda-plugin-search".into())
            .spawn(move || {
                let found = onda_plugins::host_path().map(|host| {
                    let dirs = onda_plugins::search_paths();
                    let scan = match onda_plugins::cache_path() {
                        Some(cache) => onda_plugins::scan_cached(&host, &dirs, &cache, afresh),
                        None => onda_plugins::scan(&host, &dirs),
                    };
                    (host, scan)
                });
                // Nobody waiting means the window has closed.
                let _ = tx.send(found);
            });
        self.pending = started.is_ok().then_some(rx);
    }

    pub fn searching(&self) -> bool {
        self.pending.is_some()
    }

    /// What the search found, once, when it ends.
    pub fn take(&mut self) -> Option<Found> {
        match self.pending.as_ref()?.try_recv() {
            Ok(found) => {
                self.pending = None;
                found
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.pending = None;
                None
            }
        }
    }

    /// Of the effects the engine left out, those not said yet.
    pub fn news(&mut self, missing: &[(Id, String)]) -> Option<String> {
        self.reported.retain(|old| missing.contains(old));
        let new = missing.iter().find(|m| !self.reported.contains(m))?.clone();
        let why = new.1.clone();
        self.reported.push(new);
        Some(why)
    }
}

/// What a device is called: Onda's effects in the person's language, plug-ins by their own name, or
/// by their identifier when they are not here.
pub(crate) fn device_name(lang: Lang, plugins: Option<&dyn Externals>, kind: &str) -> String {
    if !is_external(kind) {
        return kind_name(lang, kind).to_owned();
    }
    plugins.and_then(|p| p.describe(kind)).map_or_else(
        || kind.strip_prefix(CLAP_PREFIX).unwrap_or(kind).to_owned(),
        |found| found.name.to_owned(),
    )
}

/// What a track's instrument is called.
pub(crate) fn instrument_label(
    lang: Lang,
    plugins: Option<&dyn Externals>,
    instrument: &Instrument,
) -> String {
    match &instrument.plugin {
        Some(kind) => device_name(lang, plugins, kind),
        None => instrument_name(lang, instrument.kind).to_owned(),
    }
}

/// The plug-in effects, `(kind, name)`, whose name has `needle`.
pub(crate) fn effects(plugins: Option<&dyn Externals>, needle: &str) -> Vec<(String, String)> {
    named(plugins, needle, false)
}

/// The plug-in instruments, `(kind, name)`, whose name has `needle`.
pub(crate) fn instruments(plugins: Option<&dyn Externals>, needle: &str) -> Vec<(String, String)> {
    named(plugins, needle, true)
}

fn named(plugins: Option<&dyn Externals>, needle: &str, instrument: bool) -> Vec<(String, String)> {
    let Some(plugins) = plugins else {
        return Vec::new();
    };
    let needle = needle.trim().to_lowercase();
    plugins
        .kinds()
        .into_iter()
        .filter_map(|kind| {
            let found = plugins.describe(&kind)?;
            (found.instrument == instrument && found.name.to_lowercase().contains(&needle))
                .then(|| (kind, found.name.to_owned()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use onda_dsp::Effect;
    use onda_engine::{Description, ExternalParam, Externals};
    use onda_project::Device;

    use super::*;

    struct Two;

    impl Externals for Two {
        fn describe(&self, kind: &str) -> Option<Description<'_>> {
            let (name, instrument) = match kind {
                "clap:a.comp" => ("Glue Compressor", false),
                "clap:a.synth" => ("Big Synth", true),
                _ => return None,
            };
            let params: &[ExternalParam] = &[];
            Some(Description {
                name,
                params,
                instrument,
            })
        }

        fn kinds(&self) -> Vec<String> {
            vec!["clap:a.synth".into(), "clap:a.comp".into()]
        }

        fn open(&mut self, _: &Device, _: u32, _: usize) -> Result<Vec<Box<dyn Effect>>, String> {
            Err("not here".into())
        }
    }

    #[test]
    fn a_device_is_named_and_effects_and_instruments_are_offered_apart() {
        let lang = Lang::En;
        let two: Option<&dyn Externals> = Some(&Two);
        assert_eq!(device_name(lang, two, "clap:a.comp"), "Glue Compressor");
        assert_eq!(device_name(lang, two, "clap:a.gone"), "a.gone");
        assert_eq!(device_name(lang, None, "eq"), "EQ");
        assert_eq!(effects(two, " glue ").len(), 1);
        assert_eq!(effects(two, "").len(), 1);
        assert!(effects(two, "synth").is_empty());
        assert!(effects(None, "").is_empty());
        assert_eq!(
            instruments(two, "big"),
            [("clap:a.synth".into(), "Big Synth".into())]
        );
        let played = Instrument {
            plugin: Some("clap:a.synth".into()),
            kind: onda_project::InstrumentKind::Clap,
            ..Instrument::default()
        };
        assert_eq!(instrument_label(lang, two, &played), "Big Synth");
        assert_eq!(instrument_label(lang, two, &Instrument::default()), "Synth");
    }

    #[test]
    fn an_effect_left_out_is_said_once() {
        let mut plugins = Plugins::default();
        let missing = [(7, "gone".to_owned())];
        assert_eq!(plugins.news(&missing), Some("gone".to_owned()));
        assert_eq!(plugins.news(&missing), None);
        assert_eq!(plugins.news(&[]), None);
        assert_eq!(plugins.news(&missing), Some("gone".to_owned()));
    }
}
