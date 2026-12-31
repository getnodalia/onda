// SPDX-License-Identifier: MIT OR Apache-2.0
//! The editor under the timeline: the piano roll of a clip, or the devices of a track as a rack of
//! knobs.

use egui::{Align, Frame, Layout, Margin, RichText, ScrollArea, Ui, vec2};
use nodalia_theme::Palette;
use nodalia_theme::creator::{self, Look};
use nodalia_theme::for_egui::color;
use onda_dsp::{EffectKind, ParamInfo, ParamScale};
use onda_engine::instrument_params;
use onda_project::{Device, Id, InstrumentKind, Track};
use serde_json::{Value, json};

use crate::app::{App, Dock};
use crate::browser::{instrument_key, instrument_name};
use crate::commands::Cmd;
use crate::i18n::Lang;
use crate::icons::{self, Ink};
use crate::inspector::param_name;
use crate::knob::{self, Range};
use crate::mixer::kind_name;
use crate::shared::{Action, Shared};
use crate::widgets::{icon_button, is_dark};

/// The waveforms the synth has, in the order of its `wave` setting.
fn waves(lang: Lang) -> [&'static str; 4] {
    [
        lang.tr("Saw"),
        lang.tr("Square"),
        lang.tr("Sine"),
        lang.tr("Triangle"),
    ]
}

pub(crate) fn show(ui: &mut Ui, app: &mut App) {
    let lang = app.lang();
    let palette = app.palette();
    let look = Look::new(palette);
    let title = {
        let m = app.shared.model.borrow();
        match app.dock {
            Dock::Notes => m
                .roll
                .and_then(|id| {
                    m.project.tracks.iter().find_map(|t| {
                        t.clip(id).map(|c| {
                            if c.name.is_empty() {
                                t.name.clone()
                            } else {
                                c.name.clone()
                            }
                        })
                    })
                })
                .unwrap_or_default(),
            Dock::Score => crate::score::shown_track(&m.project, m.track, m.roll)
                .and_then(|id| m.project.track(id))
                .map(|t| t.name.clone())
                .unwrap_or_default(),
            Dock::Devices => m
                .track
                .and_then(|id| m.project.track(id))
                .map_or_else(|| lang.tr("Master").to_owned(), |t| t.name.clone()),
        }
    };
    let mut close = false;
    let mut export_score = false;
    let mut tab = app.dock;
    let roll_clip = app.shared.model.borrow().roll;
    let s = app.shared.clone();
    ui.horizontal(|ui| {
        ui.add_space(4.0);
        if creator::tab(ui, &look, lang.tr("Piano roll"), tab == Dock::Notes).clicked() {
            tab = Dock::Notes;
        }
        if creator::tab(ui, &look, lang.tr("Devices"), tab == Dock::Devices).clicked() {
            tab = Dock::Devices;
        }
        if creator::tab(ui, &look, lang.tr("Score"), tab == Dock::Score).clicked() {
            tab = Dock::Score;
        }
        ui.add_space(8.0);
        ui.label(RichText::new(&title).color(color(palette.text_secondary)));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            close =
                icon_button(ui, &palette, "close", lang.tr("Close"), false, None, true).clicked();
            if app.dock == Dock::Notes
                && let Some(clip) = roll_clip
            {
                note_tools(ui, &palette, lang, &s, clip);
            }
            if app.dock == Dock::Score
                && ui
                    .add(
                        egui::Button::new(lang.tr("Export score…"))
                            .fill(color(palette.control_bg))
                            .min_size(vec2(0.0, 24.0)),
                    )
                    .clicked()
            {
                export_score = true;
            }
        });
    });
    if tab != app.dock {
        app.dock = tab;
    }
    if close {
        app.editor_open = false;
    }
    match app.dock {
        Dock::Notes => roll(ui, app, &look),
        Dock::Devices => rack(ui, app),
        Dock::Score => {
            let size = ui.available_size();
            let host = app.score_host();
            let response = host.show(ui, size);
            creator::round_island_corners(ui.painter(), &look, response.rect.expand(1.0));
        }
    }
    if export_score {
        app.run_cmd(&ui.ctx().clone(), Cmd::ExportScore);
    }
}

fn note_tools(ui: &mut Ui, palette: &Palette, lang: Lang, s: &Shared, clip: Id) {
    for (label, semitones, hint) in [
        ("+12", 12, lang.tr("Up an octave")),
        ("+1", 1, lang.tr("Up a semitone")),
        ("-1", -1, lang.tr("Down a semitone")),
        ("-12", -12, lang.tr("Down an octave")),
    ] {
        if ui
            .add(
                egui::Button::new(label)
                    .fill(color(palette.control_bg))
                    .min_size(vec2(32.0, 24.0)),
            )
            .on_hover_text(hint)
            .clicked()
        {
            s.run(
                "midi.transpose",
                json!({ "clip": clip, "semitones": semitones }),
            );
        }
    }
    ui.add_space(6.0);
    let button =
        egui::Button::new(format!("{} ▾", lang.tr("Quantize"))).fill(color(palette.control_bg));
    egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
        for (name, grid) in [
            ("1/4", 1.0),
            ("1/8", 0.5),
            ("1/8 T", 1.0 / 3.0),
            ("1/16", 0.25),
            ("1/16 T", 1.0 / 6.0),
            ("1/32", 0.125),
        ] {
            if ui.button(name).clicked() {
                s.run("midi.quantize", json!({ "clip": clip, "grid": grid }));
                ui.close();
            }
        }
    });
}

fn roll(ui: &mut Ui, app: &mut App, look: &Look) {
    let size = ui.available_size();
    let (_, _, host) = app.hosts();
    let response = host.show(ui, size);
    creator::round_island_corners(ui.painter(), look, response.rect.expand(1.0));
    let zoom = ui.input(|i| i.zoom_delta());
    if response.hovered() && (zoom - 1.0).abs() > 1e-3 {
        let mut m = app.shared.model.borrow_mut();
        m.roll_zoom = (m.roll_zoom * zoom).clamp(10.0, 800.0);
        drop(m);
        app.shared.changed();
    }
}

fn rack(ui: &mut Ui, app: &mut App) {
    let lang = app.lang();
    let palette = app.palette();
    let selected = app.shared.model.borrow().track;
    let project = app.session.project();
    let id = selected.unwrap_or(project.master.id);
    let Some(track) = project
        .tracks
        .iter()
        .chain(std::iter::once(&project.master))
        .find(|t| t.id == id)
    else {
        return;
    };
    let track = track.clone();
    let s = app.shared.clone();
    ScrollArea::horizontal().auto_shrink(false).show(ui, |ui| {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if track.instrument.is_some() {
                instrument_card(ui, &palette, lang, &s, &track);
            }
            for (index, device) in track.inserts.iter().enumerate() {
                ui.push_id(device.id, |ui| {
                    effect_card(ui, &palette, lang, &s, device, index, track.inserts.len());
                });
            }
            add_card(ui, &palette, lang, &s, track.id);
        });
    });
}

/// The frame of a card in the rack.
fn card(ui: &mut Ui, palette: &Palette, add: impl FnOnce(&mut Ui)) {
    Frame::NONE
        .fill(color(palette.surface_sunken))
        .corner_radius(12)
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_min_height(ui.available_height().max(150.0) - 4.0);
            ui.vertical(add);
        });
}

fn icon_label(ui: &mut Ui, palette: &Palette, icon: &str, name: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(20.0, 20.0), egui::Sense::hover());
    icons::paint(
        ui.painter(),
        rect,
        18.0,
        icon,
        Ink::Node {
            ink: color(palette.text_primary),
            accent: color(palette.accent_default),
            dark: is_dark(palette),
        },
    );
    ui.label(RichText::new(name).strong());
}

/// The controls of a device: the waveform as a row of choices, switches in a column, and the knobs in
/// two rows read left to right.
fn knobs(
    ui: &mut Ui,
    palette: &Palette,
    lang: Lang,
    s: &Shared,
    params: &'static [ParamInfo],
    value: impl Fn(&'static ParamInfo) -> f32,
    run: impl Fn(&'static ParamInfo, f64) -> (&'static str, Value),
) {
    let toggle = |p: &&ParamInfo| p.scale == ParamScale::Toggle;
    let toggles: Vec<&'static ParamInfo> = params.iter().filter(toggle).collect();
    let rest: Vec<&'static ParamInfo> = params
        .iter()
        .filter(|p| !toggle(p) && p.id != "wave")
        .collect();
    if let Some(info) = params.iter().find(|p| p.id == "wave") {
        wave_choice(ui, palette, lang, value(info), |v| {
            let (id, params) = run(info, v);
            s.run(id, params);
        });
    }
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing = vec2(2.0, 4.0);
        if !toggles.is_empty() {
            ui.vertical(|ui| {
                for &info in &toggles {
                    let on = value(info) >= 0.5;
                    let name = param_name(lang, info.id, info.name);
                    let button = egui::Button::new(RichText::new(name).size(11.0))
                        .fill(color(if on {
                            palette.selection_bg
                        } else {
                            palette.control_bg
                        }))
                        .min_size(vec2(72.0, 24.0));
                    if ui.add(button).clicked() {
                        let (id, params) = run(info, f64::from(u8::from(!on)));
                        s.run(id, params);
                    }
                }
            });
        }
        ui.vertical(|ui| {
            for row in rest.chunks(rest.len().div_ceil(2).max(1)) {
                ui.horizontal(|ui| {
                    for &info in row {
                        let current = value(info);
                        let mut new = current;
                        let range = Range {
                            min: info.min,
                            max: info.max,
                            default: info.default,
                            log: info.scale == ParamScale::Log,
                            whole: matches!(info.id, "root" | "unison" | "bits" | "downsample"),
                        };
                        let response = knob::knob(
                            ui,
                            palette,
                            param_name(lang, info.id, info.name),
                            &mut new,
                            range,
                            info.unit,
                        );
                        if response.drag_started() {
                            s.push(Action::BeginGesture);
                        }
                        if response.changed() && new != current {
                            let (id, params) = run(info, f64::from(new));
                            s.run(id, params);
                        }
                        if response.drag_stopped() {
                            s.push(Action::EndGesture);
                        }
                    }
                });
            }
        });
    });
}

fn wave_choice(ui: &mut Ui, palette: &Palette, lang: Lang, value: f32, mut set: impl FnMut(f64)) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for (i, name) in waves(lang).into_iter().enumerate() {
            let on = value.round() as usize == i;
            let fill = if on {
                palette.selection_bg
            } else {
                palette.control_bg
            };
            let button = egui::Button::new(RichText::new(name).size(11.0))
                .fill(color(fill))
                .min_size(vec2(64.0, 22.0));
            if ui.add(button).clicked() && !on {
                set(i as f64);
            }
        }
    });
}

fn instrument_card(ui: &mut Ui, palette: &Palette, lang: Lang, s: &Shared, track: &Track) {
    let Some(instrument) = &track.instrument else {
        return;
    };
    card(ui, palette, |ui| {
        ui.horizontal(|ui| {
            icon_label(
                ui,
                palette,
                icons::instrument(instrument.kind),
                instrument_name(lang, instrument.kind),
            );
            ui.add_space(8.0);
            for kind in InstrumentKind::ALL {
                if icon_button(
                    ui,
                    palette,
                    icons::instrument(kind),
                    instrument_name(lang, kind),
                    instrument.kind == kind,
                    None,
                    true,
                )
                .clicked()
                    && instrument.kind != kind
                {
                    s.run(
                        "instrument.set",
                        json!({ "track": track.id, "kind": instrument_key(kind) }),
                    );
                }
            }
        });
        let id = track.id;
        knobs(
            ui,
            palette,
            lang,
            s,
            instrument_params(instrument.kind),
            |info| {
                instrument
                    .params
                    .get(info.id)
                    .copied()
                    .unwrap_or(info.default)
            },
            |info, v| {
                (
                    "instrument.set",
                    json!({ "track": id, "param": info.id, "value": v }),
                )
            },
        );
    });
}

fn effect_card(
    ui: &mut Ui,
    palette: &Palette,
    lang: Lang,
    s: &Shared,
    device: &Device,
    index: usize,
    count: usize,
) {
    let kind = EffectKind::from_id(&device.kind);
    card(ui, palette, |ui| {
        ui.horizontal(|ui| {
            icon_label(
                ui,
                palette,
                kind.map_or("utility", icons::effect),
                kind_name(lang, &device.kind),
            );
            ui.add_space(8.0);
            let mut enabled = device.enabled;
            if ui.toggle_value(&mut enabled, lang.tr("On")).clicked() {
                s.run(
                    "device.set",
                    json!({ "device": device.id, "enabled": enabled }),
                );
            }
            if index > 0
                && ui
                    .small_button("◀")
                    .on_hover_text(lang.tr("Move left"))
                    .clicked()
            {
                s.run(
                    "device.move",
                    json!({ "device": device.id, "index": index - 1 }),
                );
            }
            if index + 1 < count
                && ui
                    .small_button("▶")
                    .on_hover_text(lang.tr("Move right"))
                    .clicked()
            {
                s.run(
                    "device.move",
                    json!({ "device": device.id, "index": index + 1 }),
                );
            }
            if icon_button(
                ui,
                palette,
                "close",
                lang.tr("Remove effect"),
                false,
                None,
                true,
            )
            .clicked()
            {
                s.run("device.remove", json!({ "device": device.id }));
            }
        });
        let Some(kind) = kind else {
            return;
        };
        ui.add_enabled_ui(device.enabled, |ui| {
            let id = device.id;
            knobs(
                ui,
                palette,
                lang,
                s,
                kind.params(),
                |info| device.params.get(info.id).copied().unwrap_or(info.default),
                |info, v| {
                    (
                        "device.set",
                        json!({ "device": id, "param": info.id, "value": v }),
                    )
                },
            );
        });
    });
}

fn add_card(ui: &mut Ui, palette: &Palette, lang: Lang, s: &Shared, track: Id) {
    card(ui, palette, |ui| {
        ui.set_width(150.0);
        ui.label(RichText::new(lang.tr("Add effect")).color(color(palette.text_secondary)));
        ScrollArea::vertical().show(ui, |ui| {
            for kind in EffectKind::ALL {
                if ui
                    .add(
                        egui::Button::new(kind_name(lang, kind.id()))
                            .frame(false)
                            .min_size(vec2(130.0, 20.0)),
                    )
                    .clicked()
                {
                    s.run("device.add", json!({ "track": track, "kind": kind.id() }));
                }
            }
        });
    });
}
