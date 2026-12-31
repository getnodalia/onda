// SPDX-License-Identifier: MIT OR Apache-2.0
//! The surround controls of the inspector: the output format, where a track is in the room, and a
//! meter for every speaker.

use egui::{Align2, FontId, Sense, Stroke, Ui, pos2, vec2};
use nodalia_theme::Palette;
use nodalia_theme::for_egui::color;
use onda_dsp::gain_to_db;
use onda_project::{Id, Layout, Track};
use serde_json::json;

use crate::i18n::Lang;
use crate::shared::{Action, Shared};

fn name(lang: Lang, layout: Layout) -> String {
    if layout.is_surround() {
        layout.id().to_owned()
    } else {
        lang.tr("Stereo").to_owned()
    }
}

/// The list of output formats.
pub(crate) fn format(ui: &mut Ui, s: &Shared, lang: Lang, current: Layout) {
    egui::ComboBox::from_id_salt("onda_format")
        .width(ui.available_width().min(200.0))
        .selected_text(name(lang, current))
        .show_ui(ui, |ui| {
            for layout in Layout::ALL {
                if ui
                    .selectable_label(layout == current, name(lang, layout))
                    .clicked()
                    && layout != current
                {
                    s.run("project.layout", json!({ "layout": layout.id() }));
                }
            }
        });
}

/// The room seen from above, front at the top. Dragging places the track.
pub(crate) fn pad(ui: &mut Ui, palette: &Palette, s: &Shared, layout: Layout, track: &Track) {
    let side = ui.available_width().min(200.0);
    let (area, response) = ui.allocate_exact_size(vec2(side, side), Sense::click_and_drag());
    let half = side * 0.5 - 16.0;
    let centre = area.center();
    let at = |x: f32, y: f32| pos2(centre.x + x * half, centre.y - y * half);
    let painter = ui.painter_at(area);
    painter.rect_filled(area, 10.0, color(palette.surface_window));
    let dim = color(palette.text_secondary);
    let faint = Stroke::new(1.0, dim.gamma_multiply(0.25));
    painter.line_segment([at(0.0, 1.0), at(0.0, -1.0)], faint);
    painter.line_segment([at(-1.0, 0.0), at(1.0, 0.0)], faint);
    for speaker in layout.speakers() {
        if speaker.name == "LFE" {
            continue;
        }
        // Speakers overhead are rings, drawn nearer the middle.
        let spot = if speaker.z > 0.0 {
            let spot = at(speaker.x * 0.55, speaker.y * 0.55);
            painter.circle_stroke(spot, 3.5, Stroke::new(1.0, dim));
            spot
        } else {
            let spot = at(speaker.x, speaker.y);
            painter.circle_filled(spot, 3.5, dim);
            spot
        };
        let below = if speaker.y > 0.6 { 9.0 } else { -9.0 };
        painter.text(
            spot + vec2(0.0, below),
            Align2::CENTER_CENTER,
            speaker.name,
            FontId::proportional(9.0),
            dim,
        );
    }
    let place = track.surround;
    let accent = color(palette.accent_default);
    let left = at((track.pan - place.width).clamp(-1.0, 1.0), place.front);
    let right = at((track.pan + place.width).clamp(-1.0, 1.0), place.front);
    painter.line_segment([left, right], Stroke::new(2.0, accent));
    painter.circle_filled(left, 3.0, accent);
    painter.circle_filled(right, 3.0, accent);
    painter.circle_filled(at(track.pan, place.front), 7.0, accent);

    if response.drag_started() {
        s.push(Action::BeginGesture);
    }
    if (response.dragged() || response.clicked())
        && let Some(pointer) = response.interact_pointer_pos()
        && half > 0.0
    {
        let round = |v: f32| (v.clamp(-1.0, 1.0) * 100.0).round() / 100.0;
        let pan = round((pointer.x - centre.x) / half);
        let front = round((centre.y - pointer.y) / half);
        if pan != track.pan || front != place.front {
            s.run(
                "track.set",
                json!({ "track": track.id, "pan": pan, "front": front }),
            );
        }
    }
    if response.drag_stopped() {
        s.push(Action::EndGesture);
    }
}

/// A level meter for every speaker of the mix.
pub(crate) fn speakers(ui: &mut Ui, palette: &Palette, s: &Shared, layout: Layout, master: Id) {
    let levels = s.levels.get();
    let level = levels.iter().find(|l| l.track == master);
    ui.add_space(4.0);
    let width = ui.available_width().min(200.0);
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        for (i, speaker) in layout.speakers().iter().enumerate() {
            let (row, _) = ui.allocate_exact_size(vec2(width, 11.0), Sense::hover());
            let painter = ui.painter_at(row);
            painter.text(
                row.left_center(),
                Align2::LEFT_CENTER,
                speaker.name,
                FontId::proportional(10.0),
                color(palette.text_secondary),
            );
            let bar = egui::Rect::from_min_max(pos2(row.left() + 30.0, row.top() + 3.0), row.max)
                .shrink2(vec2(0.0, 1.0));
            painter.rect_filled(bar, 2.0, color(palette.surface_window));
            let value = level.and_then(|l| l.channels.get(i)).map_or(0.0, |x| *x);
            if value > 0.0 {
                let fraction = ((gain_to_db(value).max(-60.0) + 60.0) / 66.0).clamp(0.0, 1.0);
                let mut filled = bar;
                filled.set_width(bar.width() * fraction);
                painter.rect_filled(filled, 2.0, color(palette.accent_default));
            }
        }
    });
}
