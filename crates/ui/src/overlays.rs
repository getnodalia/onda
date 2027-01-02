// SPDX-License-Identifier: MIT OR Apache-2.0
//! The dialogs: preferences, shortcuts, About and unsaved changes.

use std::path::{Path, PathBuf};

use egui::{Context, RichText, ScrollArea, Ui, vec2};
use nodalia_app_icon::Style;
use nodalia_theme::about::{self, Info, Link};
use nodalia_theme::creator::{self, Look};
use nodalia_theme::engineering::preferences::{self, Card, Cx, Labels, Page, pictures};
use nodalia_theme::{Accent, Mode, engineering};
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

/// Measure the outer frame before any page runs. In small windows the minimum
/// layout scrolls as a unit and never displaces the title or the close button.
fn preference_view(ui: &mut Ui, draw: impl FnOnce(&mut Ui)) {
    let height = (ui.ctx().content_rect().height() - 150.0).clamp(72.0, 550.0);
    let extent = egui::vec2(ui.available_width(), height);
    let (rect, _) = ui.allocate_exact_size(extent, egui::Sense::hover());
    let mut body = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    body.shrink_clip_rect(rect);
    body.spacing_mut().scroll.floating_allocated_width = 12.0;
    if extent.x < 560.0 || extent.y < 240.0 {
        egui::ScrollArea::both()
            .id_salt("compact-preferences")
            .auto_shrink([false, false])
            .show(&mut body, |ui| {
                ui.set_width(extent.x.max(560.0));
                ui.set_height(extent.y.max(240.0));
                draw(ui);
            });
    } else {
        draw(&mut body);
    }
}

fn preferences(ctx: &Context, app: &mut App, look: &Look) -> bool {
    let lang = app.lang();
    let mut close = false;
    let mut prefs = app.prefs;
    close |= modal(ctx, look, "onda_prefs", 860.0, |ui| {
        close |= title(ui, look, lang.tr("Preferences"), "onda_prefs");
        ui.add_space(10.0);
        let pages = [
            Page::new("look", lang.tr("Appearance"), "Onda").icon("palette"),
            Page::new("plugins", lang.tr("Plug-ins"), "Onda").icon("effects"),
            Page::new("assistant", lang.tr("AI assistant"), "Onda").icon("sparkle"),
        ];
        let labels = Labels {
            search: lang.tr("Search"),
            no_match: lang.tr("No setting matches"),
        };
        let mut state = std::mem::take(&mut app.preference_state);
        let style = engineering::Look::new(look.palette);
        preference_view(ui, |ui| {
            preferences::show(
                ui,
                &style,
                &pages,
                &mut state,
                &labels,
                |ui, cx, page| match page {
                    "plugins" => cx.block(ui, lang.tr("Plug-ins"), |ui| {
                        app.plugin_preferences(ui, look);
                    }),
                    "assistant" => cx.block(ui, lang.tr("AI assistant"), |ui| {
                        app.assistant_preferences(ui);
                    }),
                    _ => appearance(ui, cx, app, &mut prefs),
                },
            );
        });
        app.preference_state = state;
    });
    if close {
        app.preference_state.query.clear();
    }
    if prefs.scale != app.prefs.scale {
        ctx.set_zoom_factor(f32::from(prefs.scale.unwrap_or(100)) / 100.0);
    }
    if prefs != app.prefs {
        app.prefs = prefs;
        app.save_prefs();
    }
    close
}

fn appearance(ui: &mut Ui, cx: &Cx, app: &mut App, prefs: &mut crate::prefs::Prefs) {
    let lang = app.lang();
    let system = pictures::theme_system(Accent::Onda);
    let light = pictures::theme(Mode::Light, Accent::Onda);
    let dark = pictures::theme(Mode::Dark, Accent::Onda);
    let cards = [
        Card::new(lang.tr("System"), &system),
        Card::new(lang.tr("Light"), &light),
        Card::new(lang.tr("Dark"), &dark),
    ];
    let choices = [Theme::System, Theme::Light, Theme::Dark];
    let index = choices.iter().position(|v| *v == prefs.theme).unwrap_or(0);
    if let Some(i) = cx.cards(ui, lang.tr("Theme"), "", &cards, index) {
        prefs.theme = choices[i];
    }
    let names = [lang.tr("System"), "Español", "English"];
    let languages = [None, Some(Lang::Es), Some(Lang::En)];
    let index = languages
        .iter()
        .position(|v| *v == prefs.language)
        .unwrap_or(0);
    if let Some(i) = cx.choice(ui, lang.tr("Language"), "", &names, index) {
        prefs.language = languages[i];
    }
    let sizes = crate::prefs::SCALES;
    let captions = sizes.map(|n| format!("{n} %"));
    let samples = sizes.map(|n| pictures::interface_size(f32::from(n) / 100.0));
    let cards: Vec<_> = captions
        .iter()
        .zip(&samples)
        .map(|(name, sample)| Card::new(name, sample))
        .collect();
    let selected = sizes
        .iter()
        .position(|n| *n == prefs.scale.unwrap_or(100))
        .unwrap_or(1);
    let pick = cx.cards(ui, lang.tr("Interface size"), "", &cards, selected);
    if let Some(&n) = pick.and_then(|i| sizes.get(i)) {
        prefs.scale = (n != 100).then_some(n);
    }
    if crate::chrome::NDL_CONTROLS_POSSIBLE {
        let own = pictures::window_buttons(true);
        let native = pictures::window_buttons(false);
        let cards = [
            Card::new("Nodalia", &own),
            Card::new(lang.tr("Desktop"), &native),
        ];
        let current = usize::from(prefs.native_controls);
        if let Some(i) = cx.cards(
            ui,
            lang.tr("Window controls"),
            lang.tr("Applies the next time Onda starts."),
            &cards,
            current,
        ) {
            prefs.native_controls = i == 1;
        }
    }
    cx.section(ui, lang.tr("Window"), |ui| {
        cx.block(ui, lang.tr("App icon"), |ui| {
            ui.label(RichText::new(lang.tr("App icon")).strong());
            if nodalia_app_icon::preferences(ui, lang.id()) {
                app.icon_changed();
            }
        });
    });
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
    ctx.set_fonts(engineering::font_definitions());
    let mut app = App::new(crate::Options::default());
    app.overlay = Overlay::Preferences;
    let id = egui::Id::unique("onda_prefs");
    let small = egui::vec2(900.0, 560.0);
    for size in [small, egui::vec2(1440.0, 900.0)] {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        let mut initial = None;
        for page in ["look", "plugins", "assistant", "look"] {
            app.preference_state.page = page.to_owned();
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
