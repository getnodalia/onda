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
            ui.set_width(width.min(ctx.content_rect().width() - 40.0));
            add(ui);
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
    close |= modal(ctx, look, "onda_prefs", 560.0, |ui| {
        close |= title(ui, look, lang.tr("Preferences"), "onda_prefs");
        ui.add_space(10.0);
        // One height, so that nothing in it makes the dialog grow or shrink.
        let height = (ui.ctx().content_rect().height() - 160.0).clamp(200.0, 520.0);
        ScrollArea::vertical()
            .max_height(height)
            .min_scrolled_height(height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.label(RichText::new(lang.tr("Appearance")).strong());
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
                ui.add_space(16.0);
                ui.label(RichText::new(lang.tr("Plug-ins")).strong());
                ui.add_space(4.0);
                app.plugin_preferences(ui, look);
                ui.add_space(16.0);
                ui.label(RichText::new(lang.tr("AI assistant")).strong());
                ui.add_space(4.0);
                app.assistant_preferences(ui);
                ui.add_space(8.0);
            });
    });
    if prefs != app.prefs {
        app.prefs = prefs;
        app.save_prefs();
    }
    close
}

fn shortcuts(ctx: &Context, lang: Lang, look: &Look) -> bool {
    let mut close = false;
    close |= modal(ctx, look, "onda_shortcuts", 460.0, |ui| {
        close |= title(ui, look, lang.tr("Keyboard shortcuts"), "onda_shortcuts");
        ui.add_space(8.0);
        ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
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
        ui.horizontal(|ui| {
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
        ui.horizontal(|ui| {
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
        ui.horizontal(|ui| {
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
