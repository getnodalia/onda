// SPDX-License-Identifier: MIT OR Apache-2.0
//! Dragging and resizing for the integrated top bar. Windows uses Nodalia Caption,
//! macOS overlays its own traffic lights, and Linux can use the desktop frame.

use egui::{CursorIcon, PointerButton, Rect, ResizeDirection, Sense, Ui, ViewportCommand, pos2};
use nodalia_theme::titlebar::{Placement, Side};
use nodalia_theme::window_controls::{self, Action};
use nodalia_theme::{Mode, Palette, space};

use crate::i18n::Lang;

/// Whether this platform may draw NDL window controls at all.
pub const NDL_CONTROLS_POSSIBLE: bool = cfg!(target_os = "linux");

pub(crate) fn caption(ui: &Ui, row: Rect, lang: Lang) {
    let labels = nodalia_caption::Labels {
        minimize: lang.tr("Minimize"),
        maximize: lang.tr("Maximize"),
        restore: lang.tr("Restore"),
        close: lang.tr("Close"),
    };
    if let Some(command) = nodalia_caption::show(ui, row, labels) {
        ui.ctx().send_viewport_cmd(command);
    }
}

/// Room the controls take at the right of the bar, margin included.
pub(crate) const CONTROLS_WIDTH: f32 = window_controls::WIDTH + space::SM;

const EDGE: f32 = 5.0;

/// Let the empty area of the bar move and maximize the window. Call before drawing the bar's own
/// widgets, so they sit on top of it.
pub(crate) fn drag_area(ui: &Ui, rect: Rect) {
    let response = ui.interact(
        rect,
        ui.scope_id().with("onda_title_drag"),
        Sense::click_and_drag(),
    );
    if response.drag_started_by(PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
    if response.double_clicked() {
        let maximized = ui.input(|i| i.viewport().maximized).unwrap_or(false);
        ui.ctx()
            .send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    }
}

/// Draw the NDL window buttons in `rect` and do what was clicked.
pub(crate) fn controls(ui: &mut Ui, rect: Rect, palette: &Palette, mode: Mode, lang: Lang) {
    let labels = window_controls::Labels {
        minimize: lang.tr("Minimize"),
        maximize: lang.tr("Maximize"),
        restore: lang.tr("Restore"),
        close: lang.tr("Close"),
    };
    let (focused, maximized) = ui.input(|i| {
        let v = i.viewport();
        (v.focused.unwrap_or(true), v.maximized.unwrap_or(false))
    });
    let area = Placement::nodalia(Side::Right).controls_rect(rect);
    let action = window_controls::show_on(
        ui,
        area,
        Side::Right,
        palette,
        mode,
        focused,
        maximized,
        labels,
    );
    let ctx = ui.ctx();
    match action {
        Some(Action::Minimize) => ctx.send_viewport_cmd(ViewportCommand::Minimized(true)),
        Some(Action::Maximize) => ctx.send_viewport_cmd(ViewportCommand::Maximized(true)),
        Some(Action::Restore) => ctx.send_viewport_cmd(ViewportCommand::Maximized(false)),
        Some(Action::Close) => ctx.send_viewport_cmd(ViewportCommand::Close),
        None => {}
    }
}

/// Resize an undecorated window from its edges.
pub(crate) fn resize_edges(ui: &mut Ui) {
    if ui.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let ctx = ui.ctx().clone();
    let screen = ctx.content_rect();
    let Some(pointer) = ctx.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    let west = pointer.x < screen.left() + EDGE;
    let east = pointer.x > screen.right() - EDGE;
    let north = pointer.y < screen.top() + EDGE;
    let south = pointer.y > screen.bottom() - EDGE;
    let direction = match (north, south, west, east) {
        (true, _, true, _) => ResizeDirection::NorthWest,
        (true, _, _, true) => ResizeDirection::NorthEast,
        (_, true, true, _) => ResizeDirection::SouthWest,
        (_, true, _, true) => ResizeDirection::SouthEast,
        (true, ..) => ResizeDirection::North,
        (_, true, ..) => ResizeDirection::South,
        (_, _, true, _) => ResizeDirection::West,
        (_, _, _, true) => ResizeDirection::East,
        _ => return,
    };
    let icon = match direction {
        ResizeDirection::North => CursorIcon::ResizeNorth,
        ResizeDirection::South => CursorIcon::ResizeSouth,
        ResizeDirection::West => CursorIcon::ResizeWest,
        ResizeDirection::East => CursorIcon::ResizeEast,
        ResizeDirection::NorthWest => CursorIcon::ResizeNorthWest,
        ResizeDirection::NorthEast => CursorIcon::ResizeNorthEast,
        ResizeDirection::SouthWest => CursorIcon::ResizeSouthWest,
        ResizeDirection::SouthEast => CursorIcon::ResizeSouthEast,
    };
    ctx.set_cursor_icon(icon);
    let near = Rect::from_min_max(
        pos2(pointer.x - 1.0, pointer.y - 1.0),
        pos2(pointer.x + 1.0, pointer.y + 1.0),
    );
    let response = ui.interact(near, ui.scope_id().with("onda_resize"), Sense::drag());
    if response.drag_started_by(PointerButton::Primary)
        || ctx.input(|i| i.pointer.primary_pressed())
    {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
    }
}
