// SPDX-License-Identifier: MIT OR Apache-2.0
//! Small drawing helpers over the Nodui painter.

use nodui_kit_core::geometry::{Point, Rect, Size};
use nodui_kit_core::scene::{Color, Command, Painter, Stroke, TextStyle};

pub(crate) fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_size(Point::new(x, y), Size::new(w.max(0.0), h.max(0.0)))
}

pub(crate) fn line(p: &mut Painter, x0: f32, y0: f32, x1: f32, y1: f32, color: Color) {
    p.line(
        vec![Point::new(x0, y0), Point::new(x1, y1)],
        Stroke { width: 1.0, color },
    );
}

pub(crate) fn outline(p: &mut Painter, r: Rect, radius: f32, fill: Color, color: Color) {
    p.push(Command::Rect {
        rect: r,
        radius,
        fill,
        stroke: Stroke { width: 1.0, color },
    });
}

pub(crate) fn label(p: &mut Painter, x: f32, y: f32, w: f32, size: f32, text: &str, color: Color) {
    if w > 6.0 && !text.is_empty() {
        p.text(
            rect(x, y, w, size * 1.4),
            text,
            TextStyle::new(size).one_line(),
            color,
        );
    }
}

/// A small square button with a letter, lit when `on`.
pub(crate) fn chip(
    p: &mut Painter,
    r: Rect,
    text: &str,
    on: bool,
    lit: Color,
    c: &crate::theme::Colors,
) {
    // A shade off whatever card the chip sits on, in both themes.
    let fill = if on { lit } else { c.control.mix(c.text, 0.08) };
    p.fill(r, 4.0, fill);
    let ink = if on { c.on_accent } else { c.dim };
    label(
        p,
        r.min.x + (r.width() - 7.0) * 0.5,
        r.min.y + (r.height() - 15.0) * 0.5,
        16.0,
        11.0,
        text,
        ink,
    );
}
