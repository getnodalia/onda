// SPDX-License-Identifier: MIT OR Apache-2.0
//! Small egui pieces drawn with the NDL palette.

use egui::accesskit::Role;
use egui::{Color32, CornerRadius, Response, Sense, Ui, WidgetInfo, vec2};
use nodalia_theme::Palette;
use nodalia_theme::for_egui::color;
use nodalia_theme::icons;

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
        if let Some(icon) = icons::get(name) {
            icons::paint(
                ui.painter(),
                egui::Rect::from_center_size(rect.center(), vec2(16.0, 16.0)),
                icon,
                icons::Style::bold(ink),
            );
        }
    }
    response.on_hover_text(label)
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
