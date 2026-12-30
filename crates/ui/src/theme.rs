// SPDX-License-Identifier: MIT OR Apache-2.0
//! NDL colours for the widgets drawn on Nodui.

use nodalia_theme::{Mode, Palette, Rgba};
use nodui_kit_core::scene::Color;

pub(crate) fn color(c: Rgba) -> Color {
    Color::rgba(c.r, c.g, c.b, c.a)
}

/// The colours the arrangement, mixer and piano roll draw with.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Colors {
    pub panel: Color,
    pub raised: Color,
    pub sunken: Color,
    pub text: Color,
    pub dim: Color,
    pub faint: Color,
    pub line: Color,
    pub strong_line: Color,
    pub accent: Color,
    pub on_accent: Color,
    pub control: Color,
    pub track: Color,
    pub danger: Color,
    pub warning: Color,
    pub success: Color,
}

impl Colors {
    pub fn new(mode: Mode) -> Self {
        let p: Palette = *mode.palette();
        Self {
            panel: color(p.surface_panel),
            raised: color(p.surface_raised),
            sunken: color(p.surface_sunken),
            text: color(p.text_primary),
            dim: color(p.text_secondary),
            faint: color(p.text_tertiary),
            line: color(p.border_subtle),
            strong_line: color(p.border_strong),
            accent: color(p.accent_default),
            on_accent: color(p.text_on_accent),
            control: color(p.control_bg),
            track: color(p.control_track),
            danger: color(p.status_danger_fg),
            warning: color(p.status_warning_fg),
            success: color(p.status_success_fg),
        }
    }
}

/// A track's own colour.
pub(crate) fn track_color([r, g, b]: [u8; 3]) -> Color {
    Color::rgb(r, g, b)
}
