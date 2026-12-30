// SPDX-License-Identifier: MIT OR Apache-2.0
//! A rotary control: drag up or down (Shift for fine steps), double-click to reset.

use std::f32::consts::{PI, TAU};

use egui::{Pos2, Response, Sense, Stroke, Ui, WidgetInfo, pos2, vec2};
use nodalia_theme::Palette;
use nodalia_theme::for_egui::color;

/// Where the travel starts and how far it goes, clockwise from the right, in radians.
const START: f32 = PI * 0.75;
const SWEEP: f32 = PI * 1.5;
/// Points of drag that cover the whole range.
const DRAG: f32 = 160.0;

/// The range of a knob.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Range {
    pub min: f32,
    pub max: f32,
    pub default: f32,
    /// Equal distances are equal ratios.
    pub log: bool,
    /// The values are whole numbers.
    pub whole: bool,
}

impl Range {
    /// From 0 to 1 along the knob.
    pub fn position(self, value: f32) -> f32 {
        let p = if self.log && self.min > 0.0 {
            (value.max(self.min) / self.min).ln() / (self.max / self.min).ln()
        } else {
            (value - self.min) / (self.max - self.min)
        };
        if p.is_finite() {
            p.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    pub fn value(self, position: f32) -> f32 {
        let p = if position.is_finite() {
            position.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if self.log && self.min > 0.0 {
            self.min * (self.max / self.min).powf(p)
        } else {
            self.min + (self.max - self.min) * p
        }
    }

    /// Where the lit arc starts: the middle for a range around zero.
    fn origin(self) -> f32 {
        if self.min < 0.0 && self.max > 0.0 {
            self.position(0.0)
        } else {
            0.0
        }
    }
}

/// The value as the knob writes it.
pub(crate) fn format(value: f32, unit: &str) -> String {
    let number = if value.abs() >= 1000.0 {
        format!("{:.1}k", value / 1000.0)
    } else if value.abs() >= 100.0 || (value.fract() == 0.0 && value.abs() >= 1.0) {
        format!("{value:.0}")
    } else if value.abs() >= 10.0 {
        format!("{value:.1}")
    } else {
        format!("{value:.2}")
    };
    if unit.is_empty() {
        number
    } else {
        format!("{number} {unit}")
    }
}

fn arc(centre: Pos2, radius: f32, from: f32, to: f32) -> Vec<Pos2> {
    let steps = (((to - from).abs() * SWEEP / TAU * 64.0).ceil() as usize).max(2);
    (0..=steps)
        .map(|i| {
            let a = START + SWEEP * (from + (to - from) * i as f32 / steps as f32);
            pos2(centre.x + radius * a.cos(), centre.y + radius * a.sin())
        })
        .collect()
}

/// A knob with its name above and value below. The response's `changed` tells that `value` moved.
pub(crate) fn knob(
    ui: &mut Ui,
    palette: &Palette,
    name: &str,
    value: &mut f32,
    range: Range,
    unit: &str,
) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(vec2(66.0, 74.0), Sense::click_and_drag());
    if response.dragged() {
        let fine = if ui.input(|i| i.modifiers.shift) {
            0.1
        } else {
            1.0
        };
        let delta = -response.drag_delta().y * fine / DRAG;
        // The travel is remembered apart from the value, so whole values do not stick.
        let id = response.id;
        let start = range.position(*value);
        let travel = ui.ctx().data_mut(|d| {
            let travel = d.get_temp_mut_or(id, start);
            if response.drag_started() {
                *travel = start;
            }
            *travel = (*travel + delta).clamp(0.0, 1.0);
            *travel
        });
        let mut next = range.value(travel);
        if range.whole {
            next = next.round();
        }
        if delta != 0.0 && next != *value {
            *value = next;
            response.mark_changed();
        }
    }
    if response.double_clicked() && *value != range.default {
        *value = range.default;
        response.mark_changed();
    }
    let shown = *value;
    response.widget_info(|| WidgetInfo::slider(true, f64::from(shown), name));
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.text(
            pos2(rect.center().x, rect.min.y + 6.0),
            egui::Align2::CENTER_CENTER,
            name,
            egui::FontId::proportional(10.0),
            color(palette.text_secondary),
        );
        let centre = pos2(rect.center().x, rect.min.y + 34.0);
        painter.circle_filled(centre, 14.0, color(palette.control_bg));
        painter.add(egui::Shape::line(
            arc(centre, 18.0, 0.0, 1.0),
            Stroke::new(3.0, color(palette.control_track)),
        ));
        let position = range.position(*value);
        let origin = range.origin();
        if (position - origin).abs() > 0.002 {
            painter.add(egui::Shape::line(
                arc(centre, 18.0, origin, position),
                Stroke::new(3.0, color(palette.accent_default)),
            ));
        }
        let a = START + SWEEP * position;
        let ink = if response.hovered() || response.dragged() {
            color(palette.accent_default)
        } else {
            color(palette.text_primary)
        };
        painter.line_segment(
            [
                pos2(centre.x + 4.0 * a.cos(), centre.y + 4.0 * a.sin()),
                pos2(centre.x + 12.0 * a.cos(), centre.y + 12.0 * a.sin()),
            ],
            Stroke::new(2.0, ink),
        );
        painter.text(
            pos2(rect.center().x, rect.min.y + 63.0),
            egui::Align2::CENTER_CENTER,
            format(*value, unit),
            egui::FontId::proportional(10.5),
            color(palette.text_primary),
        );
    }
    response
}

#[cfg(test)]
mod tests {
    use super::{Range, format};

    #[test]
    fn a_range_goes_both_ways_and_survives_nonsense() {
        let linear = Range {
            min: -48.0,
            max: 12.0,
            default: 0.0,
            log: false,
            whole: false,
        };
        let log = Range {
            min: 40.0,
            max: 20_000.0,
            default: 6_000.0,
            log: true,
            whole: false,
        };
        for range in [linear, log] {
            for value in [range.min, range.default, range.max] {
                let back = range.value(range.position(value));
                assert!(
                    (back - value).abs() < value.abs() * 1e-4 + 1e-4,
                    "{value} {back}"
                );
            }
            assert_eq!(range.position(f32::NAN), 0.0);
            assert_eq!(range.value(f32::NAN), range.min);
        }
        assert_eq!(format(6000.0, "Hz"), "6.0k Hz");
        assert_eq!(format(1.0, ""), "1");
        assert_eq!(format(0.5, "s"), "0.50 s");
    }
}
