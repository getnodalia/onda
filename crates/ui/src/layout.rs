// SPDX-License-Identifier: MIT OR Apache-2.0
//! The window's layout: islands on the window background. The top bar holds the menu, the
//! transport and the tools; under it, the browser, the arrangement or mixer with the editor below,
//! and the inspector.

use egui::{Align, Frame, Layout, Margin, RichText, Ui, pos2, vec2};
use nodalia_theme::Palette;
use nodalia_theme::creator::{self, Look};
use nodalia_theme::for_egui::color;

use crate::app::{App, Tab};
use crate::arrange;
use crate::browser;
use crate::chrome;
use crate::commands::{Cmd, MENUS, menu_title};
use crate::dock;
use crate::inspector;
use crate::mixer;
use crate::shared::{Snap, Tool};
use crate::widgets::icon_button;

/// The gap between islands, and half of it.
const GAP: i8 = 8;
const HALF: i8 = 4;
const BAR: f32 = 64.0;
/// What the arrangement and the inspector need beside an open assistant, past the track headers.
const ROOM: f32 = 760.0;
/// Where the "add track" button sits over the arrangement's header.
const ADD_TRACK: (f32, f32) = (arrange::HEADER - 38.0, 4.0);

fn bar_height(app: &App) -> f32 {
    if app.at_home {
        creator::layout::APP_BAR
    } else {
        BAR
    }
}

pub(crate) fn title_row(app: &App) -> egui::Rangef {
    egui::Rangef::new(f32::from(GAP), bar_height(app) - f32::from(HALF))
}

pub(crate) fn show(ui: &mut Ui, app: &mut App) {
    let ndl = chrome::NDL_CONTROLS_POSSIBLE && !app.prefs.native_controls;
    if ndl || nodalia_caption::WANTED {
        chrome::resize_edges(ui);
    }
    let palette = app.palette();
    let look = Look::new(palette);
    let window = color(palette.surface_window);
    let margin = |left, right, top, bottom| {
        Frame::NONE.fill(window).inner_margin(Margin {
            left,
            right,
            top,
            bottom,
        })
    };
    egui::Panel::top("onda_bar")
        .exact_size(bar_height(app))
        .frame(margin(GAP, GAP, GAP, HALF))
        .show_separator_line(false)
        .show(ui, |ui| top_bar(ui, app, ndl));
    if app.at_home {
        egui::CentralPanel::default()
            .frame(margin(GAP, GAP, HALF, GAP))
            .show(ui, |ui| crate::home::show(ui, app, &look));
        return;
    }
    egui::Panel::bottom("onda_status")
        .exact_size(26.0)
        .frame(margin(GAP + 6, GAP + 6, 0, 4))
        .show_separator_line(false)
        .show(ui, |ui| status(ui, app));
    let browser_open = app.browser_open;
    if browser_open {
        egui::Panel::left("onda_browser")
            .resizable(true)
            .default_size(220.0)
            .size_range(180.0..=320.0)
            .frame(margin(GAP, HALF, HALF, HALF))
            .show_separator_line(false)
            .show(ui, |ui| {
                island(ui, &look, 8, |ui| browser::show(ui, app));
            });
    }
    let assistant_open = app.assistant_open();
    if assistant_open {
        egui::Panel::right("onda_assistant")
            .resizable(false)
            .exact_size(nodalia_assistant::ui::PANEL_WIDTH + f32::from(HALF) + f32::from(GAP))
            .frame(margin(HALF, GAP, HALF, HALF))
            .show_separator_line(false)
            .show(ui, |ui| app.assistant_panel(ui));
    }
    // In a narrow window the assistant takes the inspector's place, so the timeline stays usable.
    app.inspector_crowded = assistant_open && ui.available_width() < arrange::HEADER + ROOM;
    let inspector_open = app.inspector_open && !app.inspector_crowded;
    if inspector_open {
        egui::Panel::right("onda_inspector")
            .resizable(true)
            .default_size(276.0)
            .size_range(240.0..=420.0)
            .frame(margin(
                HALF,
                if assistant_open { HALF } else { GAP },
                HALF,
                HALF,
            ))
            .show_separator_line(false)
            .show(ui, |ui| {
                island(ui, &look, 10, |ui| inspector::show(ui, app));
            });
    }
    let left = if browser_open { HALF } else { GAP };
    let right = if inspector_open || assistant_open {
        HALF
    } else {
        GAP
    };
    if app.editor_open {
        egui::Panel::bottom("onda_editor")
            .resizable(true)
            .default_size(272.0)
            .size_range(190.0..=640.0)
            .frame(margin(left, right, HALF, HALF))
            .show_separator_line(false)
            .show(ui, |ui| {
                island(ui, &look, 6, |ui| dock::show(ui, app));
            });
    }
    egui::CentralPanel::default()
        .frame(margin(left, right, HALF, HALF))
        .show(ui, |ui| {
            island(ui, &look, 0, |ui| centre(ui, app, &look));
        });
}

/// Draw `add` inside an island that fills what is left of the panel.
fn island(ui: &mut Ui, look: &Look, inner: i8, add: impl FnOnce(&mut Ui)) {
    creator::island(look)
        .inner_margin(Margin::same(inner))
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            add(ui);
        });
}

fn menu(ui: &mut Ui, app: &mut App) {
    let lang = app.lang();
    let ctx = ui.ctx().clone();
    let palette = app.palette();
    let button = egui::Button::new("")
        .frame(false)
        .min_size(vec2(32.0, 30.0));
    let mut picked = None;
    let (response, _) = egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
        ui.set_min_width(230.0);
        for (title, entries) in MENUS {
            ui.menu_button(menu_title(title, lang), |ui| {
                ui.set_min_width(260.0);
                for entry in *entries {
                    let Some(cmd) = entry else {
                        ui.separator();
                        continue;
                    };
                    // In a stereo project the mix is already stereo.
                    if *cmd == Cmd::ExportDownmix && !app.session.project().layout.is_surround() {
                        continue;
                    }
                    let mut item = egui::Button::new(cmd.label(lang));
                    if let Some(shortcut) = cmd.shortcut() {
                        item = item.shortcut_text(ui.ctx().format_shortcut(&shortcut));
                    }
                    if ui.add(item).clicked() {
                        picked = Some(*cmd);
                        ui.close();
                    }
                }
            });
        }
    });
    crate::icons::paint(
        ui.painter(),
        response.rect,
        18.0,
        "menu",
        crate::icons::Ink::Mono(color(palette.text_primary)),
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, lang.tr("Menu"))
    });
    if let Some(cmd) = picked {
        app.run_cmd(&ctx, cmd);
    }
}

fn home_menu_row(ui: &mut Ui, look: &Look, icon: &str, label: &str) -> egui::Response {
    let p = &look.palette;
    let (row, response) = ui.allocate_exact_size(vec2(220.0, 32.0), egui::Sense::click());
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(
            row,
            egui::CornerRadius::same(creator::layout::CONTROL_RADIUS),
            color(p.control_bg_hover),
        );
    }
    let center = pos2(row.left() + 18.0, row.center().y);
    crate::icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(center, vec2(16.0, 16.0)),
        16.0,
        icon,
        crate::icons::Ink::Mono(color(p.text_secondary)),
    );
    ui.painter().text(
        pos2(row.left() + 36.0, row.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::new(13.5, look.medium.clone()),
        color(p.text_primary),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, label));
    response
}

fn position_text(app: &App) -> (String, String) {
    let project = app.session.project();
    let tick = app.position_tick();
    let bar = project.tempo.bar_position(tick);
    let seconds = app.position() as f64 / f64::from(project.sample_rate.max(1));
    let minutes = (seconds / 60.0) as u64;
    (
        format!(
            "{}.{}.{:03}",
            bar.bar,
            bar.beat,
            bar.tick * 960 / onda_time::PPQ
        ),
        format!("{minutes:02}:{:06.3}", seconds - minutes as f64 * 60.0),
    )
}

/// A group of controls on a sunken background.
fn pill(ui: &mut Ui, palette: &Palette, add: impl FnOnce(&mut Ui)) {
    Frame::NONE
        .fill(color(palette.surface_sunken))
        .corner_radius(10)
        .inner_margin(Margin::symmetric(3, 3))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 1.0;
            ui.horizontal(add);
        });
}

fn top_bar(ui: &mut Ui, app: &mut App, ndl: bool) {
    let lang = app.lang();
    let ctx = ui.ctx().clone();
    let palette = app.palette();
    let full = ui.max_rect();
    ui.painter().rect_filled(
        full,
        egui::CornerRadius::same(creator::layout::ISLAND_RADIUS),
        color(palette.surface_panel),
    );
    if ndl || nodalia_caption::WANTED || cfg!(target_os = "macos") {
        chrome::drag_area(ui, full);
    }
    let room = if nodalia_caption::WANTED {
        nodalia_caption::WIDTH
    } else if ndl {
        chrome::CONTROLS_WIDTH
    } else {
        0.0
    };
    let inset = if cfg!(target_os = "macos") {
        nodalia_theme::titlebar::MAC_LIGHTS
    } else {
        0.0
    };
    let content = egui::Rect::from_min_max(
        pos2(full.min.x + inset + 6.0, full.min.y),
        pos2(full.max.x - room - 6.0, full.max.y),
    );
    let width = content.width();
    let mut picked: Option<Cmd> = None;
    let mut bpm_edit = None;
    let mut snap = app.shared.model.borrow().snap;
    let tool = app.shared.model.borrow().tool;
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(content)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if app.at_home {
                let look = Look::new(palette);
                let menu = icon_button(ui, &palette, "menu", lang.tr("Menu"), false, None, true);
                egui::Popup::menu(&menu).show(|ui| {
                    for (cmd, icon) in [
                        (Cmd::Preferences, "settings"),
                        (Cmd::Shortcuts, "keyboard"),
                        (Cmd::About, "info"),
                        (Cmd::Quit, "power"),
                    ] {
                        if home_menu_row(ui, &look, icon, cmd.label(lang)).clicked() {
                            picked = Some(cmd);
                            ui.close();
                        }
                    }
                });
                crate::home::brand(ui, app);
                if app.from_editor {
                    let back = lang.tr("Back to editor");
                    if creator::secondary_button(ui, &look, back, true).clicked() {
                        app.at_home = false;
                    }
                    ui.add(egui::Label::new(app.project_name()).truncate());
                }
                return;
            }
            menu(ui, app);
            let idle = !app.recording() && !app.playing();
            if icon_button(ui, &palette, "home", lang.tr("Home"), false, None, idle).clicked() {
                app.from_editor = true;
                app.at_home = true;
            }
            if width >= 1260.0 {
                let name = app.project_name();
                let dirty = if app.session.dirty() { "• " } else { "" };
                ui.add_sized(
                    vec2(130.0, 20.0),
                    egui::Label::new(RichText::new(format!("{dirty}{name}")).strong())
                        .truncate()
                        .selectable(false),
                );
            }
            let playing = app.playing();
            let looping = app.session.project().loop_region.is_some_and(|r| r.enabled);
            let success = Some(color(palette.status_success_fg));
            let danger = Some(color(palette.status_danger_fg));
            let accent = Some(color(palette.accent_default));
            pill(ui, &palette, |ui| {
                let mut button = |ui: &mut Ui, icon: &str, cmd: Cmd, on: bool, lit| {
                    if icon_button(ui, &palette, icon, cmd.label(lang), on, lit, true).clicked() {
                        picked = Some(cmd);
                    }
                };
                button(ui, "skip-previous", Cmd::ToStart, false, None);
                button(ui, "stop", Cmd::Stop, false, None);
                let play = if playing { "pause" } else { "play" };
                button(ui, play, Cmd::PlayPause, playing, success);
                button(ui, "record", Cmd::Record, app.recording(), danger);
                button(ui, "loop-region", Cmd::Loop, looping, accent);
                button(ui, "metronome", Cmd::Metronome, app.metronome, accent);
            });
            // The clock.
            let (bars, time) = position_text(app);
            let project = app.session.project();
            let mut bpm = f64::from(project.tempo.milli_bpm_at(app.position_tick())) / 1000.0;
            let signature = project.tempo.signature;
            Frame::NONE
                .fill(color(palette.surface_sunken))
                .corner_radius(10)
                .inner_margin(Margin::symmetric(12, 3))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(12.0, 0.0);
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width(92.0);
                            ui.add(
                                egui::Label::new(RichText::new(bars).monospace().size(17.0))
                                    .selectable(false),
                            );
                            ui.add(
                                egui::Label::new(
                                    RichText::new(time)
                                        .monospace()
                                        .size(10.5)
                                        .color(color(palette.text_secondary)),
                                )
                                .selectable(false),
                            );
                        });
                        let drag = ui.add(
                            egui::DragValue::new(&mut bpm)
                                .range(20.0..=999.0)
                                .speed(0.2)
                                .max_decimals(3)
                                .suffix(" BPM"),
                        );
                        if drag.drag_started() || drag.drag_stopped() || drag.changed() {
                            bpm_edit = Some((
                                drag.drag_started(),
                                drag.changed().then_some(bpm),
                                drag.drag_stopped(),
                            ));
                        }
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("{}/{}", signature.beats, signature.unit))
                                    .color(color(palette.text_secondary)),
                            )
                            .selectable(false),
                        );
                    });
                });
            if width >= 920.0 {
                pill(ui, &palette, |ui| {
                    for t in Tool::ALL {
                        let cmd = Cmd::Tool(t);
                        let lit = Some(color(palette.accent_default));
                        let current = tool == t;
                        let label = t.label(lang);
                        let tool = icon_button(ui, &palette, t.icon(), label, current, lit, true);
                        if tool.clicked() {
                            picked = Some(cmd);
                        }
                    }
                });
            }
            if width >= 1000.0 {
                egui::ComboBox::from_id_salt("onda_snap")
                    .width(92.0)
                    .selected_text(snap.label(lang))
                    .show_ui(ui, |ui| {
                        for s in Snap::ALL {
                            ui.selectable_value(&mut snap, s, s.label(lang));
                        }
                    });
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                app.assistant_button(ui);
                if width >= 1080.0 {
                    let undo = app.session.can_undo().is_some();
                    let redo = app.session.can_redo().is_some();
                    pill(ui, &palette, |ui| {
                        // Laid out right to left, so redo goes first.
                        for (icon, cmd, enabled) in
                            [("redo", Cmd::Redo, redo), ("undo", Cmd::Undo, undo)]
                        {
                            if icon_button(
                                ui,
                                &palette,
                                icon,
                                cmd.label(lang),
                                false,
                                None,
                                enabled,
                            )
                            .clicked()
                            {
                                picked = Some(cmd);
                            }
                        }
                    });
                }
                pill(ui, &palette, |ui| {
                    let lit = Some(color(palette.accent_default));
                    for (icon, cmd, on) in [
                        (
                            "panel-right",
                            Cmd::Inspector,
                            app.inspector_open && !app.inspector_crowded,
                        ),
                        ("panel-bottom", Cmd::Editor, app.editor_open),
                        ("sidebar", Cmd::Browser, app.browser_open),
                    ] {
                        if icon_button(ui, &palette, icon, cmd.label(lang), on, lit, true).clicked()
                        {
                            picked = Some(cmd);
                        }
                    }
                });
                pill(ui, &palette, |ui| {
                    let lit = Some(color(palette.accent_default));
                    for (icon, cmd, on) in [
                        ("mixer", Cmd::MixerTab, app.tab == Tab::Mixer),
                        ("timeline", Cmd::ArrangeTab, app.tab == Tab::Arrange),
                    ] {
                        if icon_button(ui, &palette, icon, cmd.label(lang), on, lit, true).clicked()
                            && !(cmd == Cmd::MixerTab && on)
                        {
                            picked = Some(cmd);
                        }
                    }
                });
            });
        },
    );
    if nodalia_caption::WANTED {
        chrome::caption(ui, full, lang);
    } else if ndl {
        let mode = app.dark_mode();
        chrome::controls(ui, full, &palette, mode, lang);
    }
    if snap != app.shared.model.borrow().snap {
        app.shared.model.borrow_mut().snap = snap;
        app.shared.changed();
    }
    if let Some((started, value, stopped)) = bpm_edit {
        if started {
            app.session.begin_gesture();
        }
        if let Some(bpm) = value {
            app.execute("tempo.set", &serde_json::json!({ "bpm": bpm }));
        }
        if stopped {
            app.session.end_gesture();
        }
    }
    if let Some(cmd) = picked {
        app.run_cmd(&ctx, cmd);
    }
}

fn status(ui: &mut Ui, app: &mut App) {
    let lang = app.lang();
    let palette = app.palette();
    let tool = app.shared.model.borrow().tool;
    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
        if let Some((text, error)) = &app.status {
            let ink = if *error {
                palette.status_danger_fg
            } else {
                palette.text_secondary
            };
            ui.label(RichText::new(text).small().color(color(ink)));
        } else if app.tab == Tab::Arrange {
            ui.label(
                RichText::new(tool.hint(lang))
                    .small()
                    .color(color(palette.text_tertiary)),
            );
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let rate = f64::from(app.session.project().sample_rate) / 1000.0;
            let device = app.device().map_or_else(
                || lang.tr("Audio starts when you press play").to_owned(),
                str::to_owned,
            );
            let text = if app.audio_error.is_some() {
                lang.tr("No audio output").to_owned()
            } else {
                format!("{device} · {rate} kHz")
            };
            ui.label(
                RichText::new(text)
                    .small()
                    .color(color(palette.text_tertiary)),
            );
        });
    });
}

fn centre(ui: &mut Ui, app: &mut App, look: &Look) {
    let lang = app.lang();
    let palette = app.palette();
    let ctx = ui.ctx().clone();
    let size = ui.available_size();
    app.arrange_width = size.x;
    let tab = app.tab;
    let (arrange_host, mixer_host, _) = app.hosts();
    let response = match tab {
        Tab::Arrange => arrange_host.show(ui, size),
        Tab::Mixer => mixer_host.show(ui, size),
    };
    let area = response.rect;
    {
        let m = app.shared.model.borrow();
        match tab {
            Tab::Arrange => arrange::overlay(ui.painter(), area, &m),
            Tab::Mixer => mixer::overlay(ui.painter(), area, &m),
        }
    }
    creator::round_island_corners(ui.painter(), look, area.expand(1.0));
    let zoom = ui.input(|i| i.zoom_delta());
    if tab == Tab::Arrange && response.hovered() && (zoom - 1.0).abs() > 1e-3 {
        app.zoom(zoom);
    }
    if tab != Tab::Arrange {
        return;
    }
    let at = area.min + vec2(ADD_TRACK.0, ADD_TRACK.1);
    let mut picked = None;
    ui.scope_builder(
        egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(at, vec2(30.0, 28.0))),
        |ui| {
            let button = icon_button(
                ui,
                &palette,
                "new-item",
                lang.tr("Add track"),
                false,
                None,
                true,
            );
            egui::Popup::menu(&button).show(|ui| {
                ui.set_min_width(200.0);
                for cmd in [Cmd::AddAudio, Cmd::AddInstrument, Cmd::AddBus] {
                    if ui.button(cmd.label(lang)).clicked() {
                        picked = Some(cmd);
                        ui.close();
                    }
                }
            });
        },
    );
    if let Some(cmd) = picked {
        app.run_cmd(&ctx, cmd);
    }
}
