// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Nodalia icons Onda draws: the suite drawings where there is one, the plain glyph otherwise.

use egui::{Color32, Painter, Rect, vec2};
use nodalia_theme::icons::{self, suite};
use onda_dsp::EffectKind;
use onda_project::{InstrumentKind, TrackKind};

/// How an icon is inked.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Ink {
    /// Ink with the node in the accent.
    Node {
        ink: Color32,
        accent: Color32,
        dark: bool,
    },
    /// One colour.
    Mono(Color32),
}

/// Paint `name` centred in `rect`, `side` points wide. Unknown names paint nothing.
pub(crate) fn paint(painter: &Painter, rect: Rect, side: f32, name: &str, ink: Ink) {
    let rect = Rect::from_center_size(rect.center(), vec2(side, side));
    if let Some(icon) = suite::get(name) {
        let colors = match ink {
            Ink::Node { ink, accent, dark } => {
                let mut c = suite::Colors::new(dark, accent);
                c.ink = ink;
                c.second = ink.gamma_multiply(0.55);
                c
            }
            Ink::Mono(c) => suite::Colors::mono(c),
        };
        suite::paint(painter, rect, icon, suite::Finish::Node, &colors);
    } else if let Some(icon) = icons::get(name) {
        let color = match ink {
            Ink::Node { ink, .. } => ink,
            Ink::Mono(c) => c,
        };
        icons::paint(painter, rect, icon, icons::Style::bold(color));
    }
}

pub(crate) fn effect(kind: EffectKind) -> &'static str {
    match kind {
        EffectKind::Utility => "utility",
        EffectKind::Eq => "equalizer",
        EffectKind::Compressor => "compressor",
        EffectKind::Limiter => "limiter",
        EffectKind::Gate => "gate",
        EffectKind::Delay => "delay",
        EffectKind::Reverb => "reverb",
        EffectKind::Saturator => "saturator",
        EffectKind::Chorus => "chorus",
        EffectKind::Phaser => "phaser",
        EffectKind::AutoFilter => "auto-filter",
        EffectKind::Tremolo => "tremolo",
        EffectKind::Bitcrusher => "bitcrusher",
    }
}

pub(crate) fn instrument(kind: InstrumentKind) -> &'static str {
    match kind {
        InstrumentKind::Synth => "synth",
        InstrumentKind::Sampler => "sampler",
        InstrumentKind::Drums => "drum-pads",
        InstrumentKind::Fm => "sine-wave",
        InstrumentKind::Clap => "synth",
    }
}

pub(crate) fn track(kind: TrackKind, instrument_kind: Option<InstrumentKind>) -> &'static str {
    match (kind, instrument_kind) {
        (TrackKind::Instrument, Some(i)) => instrument(i),
        (TrackKind::Instrument, None) => "piano",
        (TrackKind::Audio, _) => "waveform",
        (TrackKind::Bus, _) => "bus",
        (TrackKind::Master, _) => "meter",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_name_is_drawn() {
        let mut names: Vec<&str> = EffectKind::ALL.iter().map(|&k| effect(k)).collect();
        names.extend(InstrumentKind::ALL.iter().map(|&k| instrument(k)));
        for kind in [TrackKind::Audio, TrackKind::Bus, TrackKind::Master] {
            names.push(track(kind, None));
        }
        names.extend(crate::shared::Tool::ALL.iter().map(|t| t.icon()));
        names.extend([
            "play",
            "pause",
            "stop",
            "record",
            "skip-previous",
            "loop-region",
            "metronome",
            "piano-roll",
            "mixer",
            "timeline",
            "sidebar",
            "panel-right",
            "panel-bottom",
            "undo",
            "redo",
            "menu",
            "close",
            "automation",
            "new-item",
            "piano",
        ]);
        for name in names {
            assert!(
                suite::get(name).is_some() || icons::get(name).is_some(),
                "no icon {name}"
            );
        }
    }
}
