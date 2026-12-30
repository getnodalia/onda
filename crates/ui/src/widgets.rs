// SPDX-License-Identifier: MIT OR Apache-2.0
//! Small egui pieces drawn with the NDL palette.

use egui::accesskit::Role;
use egui::{Color32, CornerRadius, Response, Sense, Ui, WidgetInfo, vec2};
use nodalia_theme::Palette;
use nodalia_theme::for_egui::color;

use crate::icons::{self, Ink};

/// A borderless button with an icon, lit in `lit` while `on`, with a name for screen readers and
/// a hint.
pub(crate) fn icon_button(
    ui: &mut Ui,
    palette: &Palette,
    name: &str,
    label: &str,
    on: bool,
    lit: Option<Color32>,
    enabled: bool,
) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(30.0, 28.0), sense);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
    if ui.is_rect_visible(rect) {
        let fill = if on {
            Some(color(palette.control_bg_hover))
        } else if enabled && response.hovered() {
            Some(color(palette.control_bg))
        } else {
            None
        };
        if let Some(fill) = fill {
            ui.painter().rect_filled(rect, CornerRadius::same(7), fill);
        }
        let ink = if !enabled {
            color(palette.text_disabled)
        } else if let Some(lit) = lit.filter(|_| on) {
            lit
        } else {
            color(palette.text_primary)
        };
        let ink = if !enabled || lit.is_some() && on {
            Ink::Mono(ink)
        } else {
            Ink::Node {
                ink,
                accent: color(palette.accent_default),
                dark: is_dark(palette),
            }
        };
        icons::paint(ui.painter(), rect, 18.0, name, ink);
    }
    response.on_hover_text(label)
}

/// Whether the palette is the dark one.
pub(crate) fn is_dark(p: &Palette) -> bool {
    let c = p.surface_window;
    u16::from(c.r) + u16::from(c.g) + u16::from(c.b) < 384
}

/// A small dim heading inside a panel.
pub(crate) fn section(ui: &mut Ui, palette: &Palette, title: &str) {
    ui.add_space(12.0);
    ui.label(
        egui::RichText::new(title)
            .small()
            .strong()
            .color(color(palette.text_secondary)),
    );
    ui.add_space(2.0);
}
