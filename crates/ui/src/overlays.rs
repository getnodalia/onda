// SPDX-License-Identifier: MIT OR Apache-2.0
//! The dialogs: preferences, shortcuts, About and unsaved changes.

use std::path::{Path, PathBuf};

use egui::{Context, RichText, ScrollArea, Ui, vec2};
use nodalia_app_icon::Style;
use nodalia_theme::about::{self, Info, Link};
use nodalia_theme::creator::{self, Look};
use nodalia_theme::for_egui::color;
use onda_session::autosave_path;

use crate::app::{App, Overlay, Pending};
use crate::commands::ALL;
use crate::i18n::Lang;
use crate::prefs::Theme;

fn modal(
    ctx: &Context,
    look: &Look,
    id: &'static str,
    width: f32,
    add: impl FnOnce(&mut Ui),
) -> bool {
    let frame = creator::island(look).inner_margin(18);
    egui::Modal::new(egui::Id::unique(id))
        .frame(frame)
        .show(ctx, |ui| {
            let screen = ctx.content_rect();
            ui.set_width(width.min((screen.width() - 60.0).max(1.0)));
            if matches!(id, "onda_prefs" | "onda_shortcuts") {
                add(ui);
            } else {
                ScrollArea::vertical()
                    .max_height((screen.height() - 60.0).max(1.0))
                    .show(ui, add);
            }
        })
        .should_close()
}

fn title(ui: &mut Ui, look: &Look, text: &str, id: &'static str) -> bool {
    about::heading(ui, look, text, egui::Id::unique((id, "close"))).closed
}

pub(crate) fn show(ctx: &Context, app: &mut App) {
    let overlay = std::mem::take(&mut app.overlay);
    if matches!(overlay, Overlay::None) {
        return;
    }
    let look = Look::new(app.palette());
    let close = match &overlay {
        Overlay::None => true,
        Overlay::Preferences => preferences(ctx, app, &look),
        Overlay::Shortcuts => shortcuts(ctx, app.lang(), &look),
        Overlay::About => about_window(ctx, app.lang(), &look, app.icon_style),
        Overlay::Unsaved(pending) => unsaved(ctx, app, &look, pending.clone()),
        Overlay::Takes(paths) => takes(ctx, app, &look, paths),
        Overlay::Recover { path, untitled } => recover(ctx, app, &look, path, *untitled),
    };
    if matches!(app.overlay, Overlay::None) && !close {
        app.overlay = overlay;
    }
}

fn preferences(ctx: &Context, app: &mut App, look: &Look) -> bool {
    let lang = app.lang();
    let mut close = false;
    let mut prefs = app.prefs;
    close |= modal(ctx, look, "onda_prefs", 780.0, |ui| {
        close |= title(ui, look, lang.tr("Preferences"), "onda_prefs");
        ui.add_space(10.0);
        let height = (ctx.content_rect().height() - 150.0).clamp(100.0, 480.0);
        let pages = [
            ("palette", lang.tr("Appearance")),
            ("effects", lang.tr("Plug-ins")),
            ("sparkle", lang.tr("AI assistant")),
        ];
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(184.0);
                for (i, (icon, name)) in pages.into_iter().enumerate() {
                    let active = app.preferences_page == i;
                    if creator::home_row(ui, look, icon, name, active).clicked() {
                        app.preferences_page = i;
                    }
                }
            });
            ui.add_space(12.0);
            let page = app.preferences_page;
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                ui.set_height(height);
                ScrollArea::both()
                    .id_salt(("onda_preferences", page))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_width((ui.available_width() - 16.0).max(340.0));
                        match page {
                            1 => {
                                ui.heading(lang.tr("Plug-ins"));
                                app.plugin_preferences(ui, look);
                            }
                            2 => {
                                ui.heading(lang.tr("AI assistant"));
                                app.assistant_preferences(ui);
                            }
                            _ => appearance(ui, app, look, &mut prefs),
                        }
                    });
            });
        });
    });
    if prefs != app.prefs {
        app.prefs = prefs;
        app.save_prefs();
    }
    close
}

fn appearance(ui: &mut Ui, app: &mut App, look: &Look, prefs: &mut crate::prefs::Prefs) {
    let lang = app.lang();
    ui.heading(lang.tr("Appearance"));
    ui.horizontal(|ui| {
        for (value, name) in [
            (Theme::System, lang.tr("System")),
            (Theme::Light, lang.tr("Light")),
            (Theme::Dark, lang.tr("Dark")),
        ] {
            if creator::tab(ui, look, name, prefs.theme == value).clicked() {
                prefs.theme = value;
            }
        }
    });
    ui.add_space(12.0);
    ui.label(RichText::new(lang.tr("App icon")).strong());
    ui.add_space(4.0);
    if nodalia_app_icon::preferences(ui, lang.id()) {
        app.icon_changed();
    }
    ui.add_space(12.0);
    ui.label(RichText::new(lang.tr("Language")).strong());
    ui.horizontal(|ui| {
        for (value, name) in [
            (None, lang.tr("System")),
            (Some(Lang::En), "English"),
            (Some(Lang::Es), "Español"),
        ] {
            if creator::tab(ui, look, name, prefs.language == value).clicked() {
                prefs.language = value;
            }
        }
    });
    if crate::chrome::NDL_CONTROLS_POSSIBLE {
        ui.add_space(12.0);
        ui.label(RichText::new(lang.tr("Window")).strong());
        ui.checkbox(
            &mut prefs.native_controls,
            lang.tr("Use the desktop's own title bar"),
        );
        ui.label(
            RichText::new(lang.tr("Applies the next time Onda starts."))
                .small()
                .color(color(look.palette.text_secondary)),
        );
    }
}

fn shortcuts(ctx: &Context, lang: Lang, look: &Look) -> bool {
    let mut close = false;
    close |= modal(ctx, look, "onda_shortcuts", 460.0, |ui| {
        close |= title(ui, look, lang.tr("Keyboard shortcuts"), "onda_shortcuts");
        ui.add_space(8.0);
        let height = (ctx.content_rect().height() - 150.0).clamp(100.0, 420.0);
        let body = ScrollArea::both()
            .max_height(height)
            .min_scrolled_height(height)
            .auto_shrink([false, false]);
        body.show(ui, |ui| {
            egui::Grid::new("onda_keys")
                .num_columns(2)
                .spacing(vec2(30.0, 6.0))
                .striped(true)
                .show(ui, |ui| {
                    for cmd in ALL {
                        if let Some(shortcut) = cmd.shortcut() {
                            ui.label(cmd.label(lang));
                            ui.label(RichText::new(ctx.format_shortcut(&shortcut)).monospace());
                            ui.end_row();
                        }
                    }
                    for (what, keys) in [
                        (lang.tr("Zoom the timeline"), lang.tr("Ctrl + wheel")),
                        (lang.tr("Loop a range"), lang.tr("Shift + drag the ruler")),
                        (lang.tr("Move without snapping"), lang.tr("Alt + drag")),
                        (lang.tr("New MIDI clip or note"), lang.tr("Double-click")),
                    ] {
                        ui.label(what);
                        ui.label(RichText::new(keys).monospace());
                        ui.end_row();
                    }
                });
        });
    });
    close
}

fn about_window(ctx: &Context, lang: Lang, look: &Look, style: Style) -> bool {
    let links = [
        Link {
            label: lang.tr("Website"),
            url: "https://getnodalia.com",
        },
        Link {
            label: lang.tr("Source code"),
            url: "https://github.com/getnodalia/onda",
        },
    ];
    let info = Info {
        name: "Onda",
        version: env!("CARGO_PKG_VERSION"),
        tagline: lang.tr("Music and audio production"),
        suite: "Nodalia Creator",
        links: &links,
        footer: "MIT OR Apache-2.0 · © Nodalia",
    };
    let mut close = false;
    close |= modal(ctx, look, "onda_about", about::measures::WIDTH, |ui| {
        close |= title(ui, look, lang.tr("About Onda"), "onda_about");
        let page = about::page(ui, look, &info, |ui, rect| {
            let icon = &nodalia_app_icon::apps::ONDA;
            if let Some(texture) = nodalia_app_icon::texture(ui.ctx(), icon, style, rect.width()) {
                let whole = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
                ui.painter()
                    .image(texture.id(), rect, whole, egui::Color32::WHITE);
            }
        });
        if let Some(link) = page.picked.and_then(|i| links.get(i)) {
            ui.ctx().open_url(egui::OpenUrl::new_tab(link.url));
        }
    });
    close
}

fn unsaved(ctx: &Context, app: &mut App, look: &Look, pending: Pending) -> bool {
    let lang = app.lang();
    let mut answer = None;
    let escaped = modal(ctx, look, "onda_unsaved", 380.0, |ui| {
        ui.label(
            RichText::new(lang.tr("Save your changes first?"))
                .strong()
                .size(15.0),
        );
        ui.add_space(6.0);
        ui.label(lang.tr("Changes that are not saved are lost."));
        ui.add_space(14.0);
        ui.horizontal_wrapped(|ui| {
            if creator::primary_button(ui, look, lang.tr("Save"), true).clicked() {
                answer = Some(true);
            }
            if creator::secondary_button(ui, look, lang.tr("Don't save"), true).clicked() {
                answer = Some(false);
            }
            if creator::secondary_button(ui, look, lang.tr("Cancel"), true).clicked() {
                ui.close();
            }
        });
    });
    match answer {
        Some(save) => {
            if !save {
                app.discard_autosave();
            }
            if !save || app.save(false) {
                app.proceed(ctx, pending);
            }
            true
        }
        None => escaped,
    }
}

/// Stays until answered, so that a recording cut short is not forgotten by accident.
fn takes(ctx: &Context, app: &mut App, look: &Look, paths: &[PathBuf]) -> bool {
    let lang = app.lang();
    let mut answer = None;
    modal(ctx, look, "onda_takes", 440.0, |ui| {
        ui.label(
            RichText::new(lang.tr("Recover an interrupted recording?"))
                .strong()
                .size(15.0),
        );
        ui.add_space(6.0);
        ui.label(lang.tr("Onda closed while recording. What had been recorded is safe."));
        ui.add_space(14.0);
        ui.horizontal_wrapped(|ui| {
            if creator::primary_button(ui, look, lang.tr("Recover"), true).clicked() {
                answer = Some(Answer::Recover);
            }
            if creator::secondary_button(ui, look, lang.tr("Not now"), true).clicked() {
                answer = Some(Answer::Later);
            }
            if creator::secondary_button(ui, look, lang.tr("Delete the recording"), true).clicked()
            {
                answer = Some(Answer::Delete);
            }
        });
    });
    match answer {
        Some(Answer::Recover) => app.recover_takes(paths),
        Some(Answer::Delete) => {
            for path in paths {
                if let Err(e) = std::fs::remove_file(path) {
                    app.fail(e.to_string());
                }
            }
        }
        Some(Answer::Later) => {}
        None => return false,
    }
    true
}

#[derive(Clone, Copy)]
enum Answer {
    Recover,
    Later,
    Delete,
}

/// Stays until answered: closing it by accident would let the next autosave replace the work.
fn recover(ctx: &Context, app: &mut App, look: &Look, path: &Path, untitled: bool) -> bool {
    let lang = app.lang();
    let mut answer = None;
    modal(ctx, look, "onda_recover", 400.0, |ui| {
        ui.label(
            RichText::new(lang.tr("Recover unsaved work?"))
                .strong()
                .size(15.0),
        );
        ui.add_space(6.0);
        ui.label(lang.tr("Onda saved a copy of changes that are not in the project file."));
        ui.add_space(14.0);
        ui.horizontal_wrapped(|ui| {
            if creator::primary_button(ui, look, lang.tr("Recover"), true).clicked() {
                answer = Some(true);
            }
            if creator::secondary_button(ui, look, lang.tr("Delete the copy"), true).clicked() {
                answer = Some(false);
            }
        });
    });
    match answer {
        Some(true) => app.recover(path, untitled),
        Some(false) => {
            if let Err(e) = std::fs::remove_file(autosave_path(path)) {
                app.fail(e.to_string());
            }
        }
        None => return false,
    }
    true
}

#[test]
fn preference_pages_keep_the_same_frame() {
    let ctx = Context::default();
    let mut app = App::new(crate::Options::default());
    app.overlay = Overlay::Preferences;
    let id = egui::Id::unique("onda_prefs");
    let small = egui::vec2(900.0, 560.0);
    for size in [small, egui::vec2(1440.0, 900.0)] {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        let mut initial = None;
        for page in [0, 1, 2, 0] {
            app.preferences_page = page;
            for tick in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| app.show(ui));
                out.textures_delta.clear();
                // Allow sizing only on opening, never on a page change.
                if initial.is_none() && tick < 2 {
                    continue;
                }
                assert!(matches!(app.overlay, Overlay::Preferences));
                let rect = ctx.memory(|m| m.area_rect(id)).expect("Preferences");
                assert!(screen.contains_rect(rect), "{page} at {size:?}: {rect:?}");
                assert_eq!(rect, *initial.get_or_insert(rect), "page {page}");
            }
        }
    }
}
