// SPDX-License-Identifier: MIT OR Apache-2.0
//! The browser on the left: what can be added to the project, and the markers in it.

use egui::accesskit::Role;
use egui::{Align2, FontId, Response, ScrollArea, Sense, Ui, WidgetInfo, pos2, vec2};
use nodalia_theme::Palette;
use nodalia_theme::creator::{self, Look};
use nodalia_theme::for_egui::color;
use onda_dsp::EffectKind;
use onda_engine::Externals;
use onda_project::InstrumentKind;
use serde_json::json;

use crate::app::App;
use crate::i18n::Lang;
use crate::icons::{self, Ink};
use crate::mixer::kind_name;
use crate::plugins;
use crate::shared::{Action, beats};
use crate::widgets::{icon_button, is_dark, section};

pub(crate) fn instrument_name(lang: Lang, kind: InstrumentKind) -> &'static str {
    match kind {
        InstrumentKind::Synth => lang.tr("Synth"),
        InstrumentKind::Sampler => lang.tr("Sampler"),
        InstrumentKind::Drums => lang.tr("Drums"),
        InstrumentKind::Fm => lang.tr("FM synth"),
        InstrumentKind::Clap => lang.tr("Plug-in"),
    }
}

pub(crate) fn instrument_key(kind: InstrumentKind) -> &'static str {
    match kind {
        InstrumentKind::Synth => "synth",
        InstrumentKind::Sampler => "sampler",
        InstrumentKind::Drums => "drums",
        InstrumentKind::Fm => "fm",
        InstrumentKind::Clap => "clap",
    }
}

/// A full-width row with an icon and a name.
fn row(ui: &mut Ui, palette: &Palette, icon: &str, text: &str) -> Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, text));
    if ui.is_rect_visible(rect) {
        if response.hovered() {
            ui.painter()
                .rect_filled(rect, 8.0, color(palette.control_bg));
        }
        let icon_rect =
            egui::Rect::from_min_size(pos2(rect.min.x + 6.0, rect.min.y + 5.0), vec2(20.0, 20.0));
        icons::paint(
            ui.painter(),
            icon_rect,
            18.0,
            icon,
            Ink::Node {
                ink: color(palette.text_primary),
                accent: color(palette.accent_default),
                dark: is_dark(palette),
            },
        );
        ui.painter().text(
            pos2(rect.min.x + 34.0, rect.center().y),
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(13.0),
            color(palette.text_primary),
        );
        if response.hovered() {
            let plus = egui::Rect::from_min_size(
                pos2(rect.max.x - 24.0, rect.min.y + 7.0),
                vec2(16.0, 16.0),
            );
            icons::paint(
                ui.painter(),
                plus,
                13.0,
                "new-item",
                Ink::Mono(color(palette.text_secondary)),
            );
        }
    }
    response
}

pub(crate) fn show(ui: &mut Ui, app: &mut App) {
    let lang = app.lang();
    let palette = app.palette();
    let look = Look::new(palette);
    let selected = {
        let m = app.shared.model.borrow();
        m.track
    };
    let project = app.session.project();
    let target = selected
        .and_then(|id| project.track(id))
        .map_or_else(|| lang.tr("Master").to_owned(), |t| t.name.clone());
    let markers: Vec<(f64, String)> = project
        .markers
        .iter()
        .map(|m| (beats(m.at), m.name.clone()))
        .collect();
    let next_marker = markers.len() + 1;
    let track_id = selected
        .filter(|&id| project.track(id).is_some())
        .unwrap_or(project.master.id);
    let playhead = beats(app.position_tick());
    let s = app.shared.clone();
    let width = ui.available_width();
    ui.scope(|ui| {
        // Keep the text in the middle of the field.
        ui.spacing_mut().interact_size.y = 20.0;
        creator::search_field(ui, &look, &mut app.search, lang.tr("Search"), width);
    });
    let needle = app.search.to_lowercase();
    let known = s.model.borrow().plugins.clone();
    let matches = |name: &str| needle.is_empty() || name.to_lowercase().contains(&needle);
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        let instruments: Vec<InstrumentKind> = InstrumentKind::ALL
            .iter()
            .copied()
            .filter(|&k| matches(instrument_name(lang, k)))
            .collect();
        let played = plugins::instruments(known.as_deref().map(|p| p as &dyn Externals), &needle);
        if !instruments.is_empty() || !played.is_empty() {
            section(ui, &palette, lang.tr("Instruments"));
            for kind in instruments {
                if row(
                    ui,
                    &palette,
                    icons::instrument(kind),
                    instrument_name(lang, kind),
                )
                .clicked()
                {
                    s.run(
                        "track.add",
                        json!({ "kind": "instrument", "instrument": instrument_key(kind),
                                "name": instrument_name(lang, kind) }),
                    );
                }
            }
            for (kind, name) in &played {
                if row(ui, &palette, icons::instrument(InstrumentKind::Clap), name).clicked() {
                    s.run(
                        "track.add",
                        json!({ "kind": "instrument", "instrument": kind, "name": name }),
                    );
                }
            }
        }
        let effects: Vec<EffectKind> = EffectKind::ALL
            .iter()
            .copied()
            .filter(|k| matches(kind_name(lang, k.id())))
            .collect();
        if !effects.is_empty() {
            section(ui, &palette, lang.tr("Effects"));
            ui.label(
                egui::RichText::new(format!("{} {target}", lang.tr("Adds to")))
                    .small()
                    .color(color(palette.text_tertiary)),
            );
            for kind in effects {
                if row(
                    ui,
                    &palette,
                    icons::effect(kind),
                    kind_name(lang, kind.id()),
                )
                .clicked()
                {
                    s.run(
                        "device.add",
                        json!({ "track": track_id, "kind": kind.id() }),
                    );
                    s.push(Action::OpenDevices(track_id));
                }
            }
        }
        let found = plugins::effects(known.as_deref().map(|p| p as &dyn Externals), &needle);
        if !found.is_empty() {
            section(ui, &palette, lang.tr("Plug-ins"));
            for (kind, name) in &found {
                if row(ui, &palette, "utility", name).clicked() {
                    s.run("device.add", json!({ "track": track_id, "kind": kind }));
                    s.push(Action::OpenDevices(track_id));
                }
            }
        }
        let tracks = [
            ("waveform", "audio", lang.tr("Audio track")),
            ("bus", "bus", lang.tr("Bus")),
        ];
        if tracks.iter().any(|t| matches(t.2)) {
            section(ui, &palette, lang.tr("Tracks"));
            for (icon, kind, name) in tracks {
                if matches(name) && row(ui, &palette, icon, name).clicked() {
                    s.run("track.add", json!({ "kind": kind }));
                }
            }
        }
        if !needle.is_empty() {
            return;
        }
        section(ui, &palette, lang.tr("Markers"));
        for (at, name) in &markers {
            ui.horizontal(|ui| {
                if ui
                    .add(egui::Button::new(name).frame(false).truncate())
                    .clicked()
                {
                    s.push(Action::Seek((at * onda_time::PPQ as f64).round() as u64));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icon_button(
                        ui,
                        &palette,
                        "close",
                        lang.tr("Remove marker"),
                        false,
                        None,
                        true,
                    )
                    .clicked()
                    {
                        s.run("marker.remove", json!({ "at": at }));
                    }
                });
            });
        }
        let add = format!("{} {next_marker}", lang.tr("Marker"));
        if row(ui, &palette, "marker", lang.tr("Add marker at playhead")).clicked() {
            s.run("marker.add", json!({ "at": playhead, "name": add }));
        }
    });
}
