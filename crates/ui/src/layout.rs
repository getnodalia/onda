// SPDX-License-Identifier: MIT OR Apache-2.0
//! The window's layout: the top bar, the status bar, the piano roll, the inspector and the
//! arrangement or mixer in the middle.

use egui::{Align, Frame, Layout, Margin, RichText, Ui, pos2, vec2};
use nodalia_theme::for_egui::color;

use crate::app::{App, Tab};
use crate::chrome;
use crate::commands::{Cmd, MENUS, menu_title};
use crate::inspector;
use crate::widgets::icon_button;

const BAR: f32 = 44.0;

pub(crate) fn show(ui: &mut Ui, app: &mut App) {
    let ndl = chrome::NDL_CONTROLS_POSSIBLE && !app.prefs.native_controls;
    if ndl {
        chrome::resize_edges(ui);
    }
    let palette = app.palette();
    let panel = Frame::NONE.fill(color(palette.surface_panel));
    egui::Panel::top("onda_bar")
        .exact_size(BAR)
        .frame(panel.inner_margin(Margin::symmetric(8, 0)))
        .show(ui, |ui| header(ui, app, ndl));
    egui::Panel::bottom("onda_status")
        .exact_size(24.0)
        .frame(panel.inner_margin(Margin::symmetric(10, 0)))
        .show(ui, |ui| status(ui, app));
    let roll_open = app.shared.model.borrow().roll.is_some();
    if roll_open {
        egui::Panel::bottom("onda_roll")
            .resizable(true)
            .default_size(280.0)
            .size_range(140.0..=700.0)
            .frame(Frame::NONE.fill(color(palette.surface_sunken)))
            .show(ui, |ui| roll(ui, app));
    }
    egui::Panel::right("onda_inspector")
        .resizable(true)
        .default_size(276.0)
        .size_range(220.0..=420.0)
        .frame(panel.inner_margin(Margin::symmetric(10, 4)))
        .show(ui, |ui| inspector::show(ui, app));
    egui::CentralPanel::default()
        .frame(Frame::NONE.fill(color(palette.surface_sunken)))
        .show(ui, |ui| centre(ui, app));
}

fn menu(ui: &mut Ui, app: &mut App) {
    let lang = app.lang();
    let ctx = ui.ctx().clone();
    let palette = app.palette();
    let button = egui::Button::new(
        RichText::new("☰")
            .size(18.0)
            .color(color(palette.text_primary)),
    )
    .frame(false)
    .min_size(vec2(30.0, 28.0));
    let mut picked = None;
    let (response, _) = egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
        ui.set_min_width(230.0);
        for (title, entries) in MENUS {
            ui.menu_button(menu_title(title, lang), |ui| {
                ui.set_min_width(240.0);
                for entry in *entries {
                    let Some(cmd) = entry else {
                        ui.separator();
                        continue;
                    };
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
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, lang.tr("Menu"))
    });
    if let Some(cmd) = picked {
        app.run_cmd(&ctx, cmd);
    }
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

fn header(ui: &mut Ui, app: &mut App, ndl: bool) {
    let lang = app.lang();
    let ctx = ui.ctx().clone();
    let palette = app.palette();
    let full = ui.max_rect();
    if ndl {
        chrome::drag_area(ui, full);
    }
    let right = if ndl { chrome::CONTROLS_WIDTH } else { 0.0 };
    let content = egui::Rect::from_min_max(full.min, pos2(full.max.x - right, full.max.y));
    let mut picked: Option<Cmd> = None;
    let mut bpm_edit = None;
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(content)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            menu(ui, app);
            let name = app.project_name();
            let dirty = if app.session.dirty() { "• " } else { "" };
            ui.add_space(4.0);
            ui.add_sized(
                vec2(150.0, 20.0),
                egui::Label::new(RichText::new(format!("{dirty}{name}")).strong())
                    .truncate()
                    .selectable(false),
            );
            ui.add_space(8.0);
            let mut button = |ui: &mut Ui, icon: &str, cmd: Cmd, on: bool, lit, enabled| {
                if icon_button(ui, &palette, icon, cmd.label(lang), on, lit, enabled).clicked() {
                    picked = Some(cmd);
                }
            };
            let playing = app.playing();
            button(ui, "skip-previous", Cmd::ToStart, false, None, true);
            let play = if playing { "pause" } else { "play" };
            button(
                ui,
                play,
                Cmd::PlayPause,
                playing,
                Some(color(palette.status_success_fg)),
                true,
            );
            button(ui, "stop", Cmd::Stop, false, None, true);
            let red = Some(color(palette.status_danger_fg));
            button(ui, "record", Cmd::Record, app.recording(), red, true);
            let looping = app.session.project().loop_region.is_some_and(|r| r.enabled);
            let accent = Some(color(palette.accent_default));
            button(ui, "repeat", Cmd::Loop, looping, accent, true);
            ui.add_space(8.0);
            let (bars, time) = position_text(app);
            Frame::NONE
                .fill(color(palette.surface_sunken))
                .corner_radius(7)
                .inner_margin(Margin::symmetric(10, 4))
                .show(ui, |ui| {
                    ui.add_sized(
                        vec2(74.0, 20.0),
                        egui::Label::new(RichText::new(bars).monospace().size(15.0))
                            .selectable(false),
                    );
                    ui.add_sized(
                        vec2(70.0, 20.0),
                        egui::Label::new(
                            RichText::new(time)
                                .monospace()
                                .color(color(palette.text_secondary)),
                        )
                        .selectable(false),
                    );
                });
            let project = app.session.project();
            let mut bpm = f64::from(project.tempo.milli_bpm_at(app.position_tick())) / 1000.0;
            let signature = project.tempo.signature;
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
            ui.label(
                RichText::new(format!("{}/{}", signature.beats, signature.unit))
                    .color(color(palette.text_secondary)),
            );
            ui.add_space(10.0);
            if ui
                .selectable_label(app.tab == Tab::Arrange, lang.tr("Arrangement"))
                .clicked()
            {
                picked = Some(Cmd::ArrangeTab);
            }
            if ui
                .selectable_label(app.tab == Tab::Mixer, lang.tr("Mixer"))
                .clicked()
                && app.tab != Tab::Mixer
            {
                picked = Some(Cmd::MixerTab);
            }
            ui.add_space(6.0);
            ui.menu_button(format!("+ {}", lang.tr("Track")), |ui| {
                for cmd in [Cmd::AddAudio, Cmd::AddInstrument, Cmd::AddBus] {
                    if ui.button(cmd.label(lang)).clicked() {
                        picked = Some(cmd);
                        ui.close();
                    }
                }
            });
            let undo = app.session.can_undo();
            let redo = app.session.can_redo();
            let mut button = |ui: &mut Ui, icon: &str, cmd: Cmd, enabled| {
                if icon_button(ui, &palette, icon, cmd.label(lang), false, None, enabled).clicked()
                {
                    picked = Some(cmd);
                }
            };
            button(ui, "undo", Cmd::Undo, undo.is_some());
            button(ui, "redo", Cmd::Redo, redo.is_some());
        },
    );
    if ndl {
        let mode = app.dark_mode();
        chrome::controls(ui, full, &palette, mode, lang);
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
    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
        if let Some((text, error)) = &app.status {
            let ink = if *error {
                palette.status_danger_fg
            } else {
                palette.text_secondary
            };
            ui.label(RichText::new(text).small().color(color(ink)));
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

fn roll(ui: &mut Ui, app: &mut App) {
    let lang = app.lang();
    let palette = app.palette();
    let mut close = false;
    let title = {
        let m = app.shared.model.borrow();
        let track = m.roll.and_then(|id| {
            m.project
                .tracks
                .iter()
                .find(|t| t.clip(id).is_some())
                .map(|t| (t, id))
        });
        track.map_or_else(String::new, |(t, id)| {
            let name = t.clip(id).map_or("", |c| c.name.as_str());
            if name.is_empty() {
                t.name.clone()
            } else {
                name.to_owned()
            }
        })
    };
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        ui.label(RichText::new(format!("{} · {title}", lang.tr("Piano roll"))).strong());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            close =
                icon_button(ui, &palette, "close", lang.tr("Close"), false, None, true).clicked();
        });
    });
    let size = ui.available_size();
    let (_, _, host) = app.hosts();
    let response = host.show(ui, size);
    let zoom = ui.input(|i| i.zoom_delta());
    if response.hovered() && (zoom - 1.0).abs() > 1e-3 {
        let mut m = app.shared.model.borrow_mut();
        m.roll_zoom = (m.roll_zoom * zoom).clamp(10.0, 800.0);
        drop(m);
        app.shared.changed();
    }
    if close {
        app.shared.model.borrow_mut().roll = None;
        app.shared.changed();
    }
}

fn centre(ui: &mut Ui, app: &mut App) {
    let size = ui.available_size();
    app.arrange_width = size.x;
    let tab = app.tab;
    let (arrange, mixer, _) = app.hosts();
    let response = match tab {
        Tab::Arrange => arrange.show(ui, size),
        Tab::Mixer => mixer.show(ui, size),
    };
    let zoom = ui.input(|i| i.zoom_delta());
    if tab == Tab::Arrange && response.hovered() && (zoom - 1.0).abs() > 1e-3 {
        app.zoom(zoom);
    }
}
