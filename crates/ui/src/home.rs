// SPDX-License-Identifier: MIT OR Apache-2.0
//! Creator Home is a view of the current session, not a second project.

use egui::{Color32, Pos2, Rect, Ui, pos2, vec2};
use nodalia_theme::Accent;
use nodalia_theme::creator::Look;
use nodalia_theme::creator_start::{self as start, Pick, Sheet, Work};
use nodalia_theme::engineering::{MEDIUM, SEMIBOLD};
use nodalia_theme::shell::{Colors, Style};
use onda_project::Project;

use crate::app::{App, Options, Pending, Tab};
use crate::commands::Cmd;
use crate::i18n::Lang;

pub(crate) fn starts_at_home(options: &Options) -> bool {
    options.open.is_none()
        && !options.demo
        && options.tab == Tab::Arrange
        && !options.roll
        && !options.devices
        && !options.score
        && !options.assistant
}

pub(crate) fn available(cmd: Cmd) -> bool {
    matches!(
        cmd,
        Cmd::New
            | Cmd::Open
            | Cmd::Demo
            | Cmd::ImportAudio
            | Cmd::ImportMidi
            | Cmd::Preferences
            | Cmd::Shortcuts
            | Cmd::About
            | Cmd::Quit
    )
}

pub(crate) fn brand(ui: &mut Ui, app: &App) {
    let icon = &nodalia_app_icon::apps::ONDA;
    if let Some(texture) = nodalia_app_icon::texture(ui.ctx(), icon, app.icon_style, 24.0) {
        let (rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), egui::Sense::hover());
        let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
        ui.painter().image(texture.id(), rect, uv, Color32::WHITE);
    }
    ui.strong("Onda");
}

const EXTRAS: [Cmd; 3] = [Cmd::ImportAudio, Cmd::ImportMidi, Cmd::Demo];

/// The label and the rate travel together, including through the unsaved-changes dialog.
fn presets(lang: Lang) -> [(Sheet<'static>, u32); 3] {
    let sheet = |name, detail| Sheet {
        name,
        detail,
        size: (16, 10),
    };
    [
        (
            sheet(lang.tr("New project"), "48 kHz"),
            Project::DEFAULT_SAMPLE_RATE,
        ),
        (sheet(lang.tr("Audio CD"), lang.tr("44.1 kHz")), 44_100),
        (sheet(lang.tr("High resolution"), "96 kHz"), 96_000),
    ]
}

pub(crate) fn show(ui: &mut Ui, app: &mut App, look: &Look) {
    let lang = app.lang();
    if let Some((message, true)) = &app.status {
        let ink = nodalia_theme::for_egui::color(look.palette.status_danger_fg);
        ui.colored_label(ink, message.as_str());
    }
    let menu = [
        lang.tr("Remove from recent projects"),
        lang.tr("Clear recent projects"),
    ];
    let works: Vec<_> = app
        .history
        .paths()
        .iter()
        .map(|path| Work {
            title: path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default(),
            path: path.to_str().unwrap_or_default(),
            menu: &menu,
            ..Work::default()
        })
        .collect();
    let shelves = [start::Shelf {
        title: lang.tr("Recent projects"),
        works: &works,
        empty: lang.tr("Drop a project or audio file here."),
    }];
    let sheets = presets(lang).map(|(sheet, _)| sheet);
    let extras = EXTRAS.map(|cmd| cmd.label(lang));
    let page = start::Home {
        words: start::words(lang.id()),
        // Use the shared "What shall we create today?" with our own tray title.
        kind: start::Kind::Image,
        sheets: &sheets,
        custom: false,
        shelves: &shelves,
        extras: &extras,
    };
    let mut colors = Colors::new(app.dark_mode().is_dark(), Accent::Onda);
    colors.bg = look.palette.surface_window;
    let mut style = Style::new(colors);
    // The font definitions installed on startup take effect on the next pass.
    let strong = egui::FontFamily::Name(SEMIBOLD.into());
    if ui.fonts(|f| f.definitions().families.contains_key(&strong)) {
        style = style
            .strong_family(strong)
            .medium_family(egui::FontFamily::Name(MEDIUM.into()));
    }
    let area = ui.available_rect_before_wrap();
    if let Some(pick) = start::view(ui, &style, Accent::Onda, area, &page, &mut app.home_start) {
        activate(app, ui.ctx(), pick);
    }
}

fn activate(app: &mut App, ctx: &egui::Context, pick: Pick) {
    match pick {
        Pick::Sheet(i) => {
            if let Some(&(_, rate)) = presets(app.lang()).get(i) {
                app.guarded(ctx, Pending::New(rate));
            }
        }
        Pick::Open => app.run_cmd(ctx, Cmd::Open),
        Pick::Extra(i) => {
            if let Some(&cmd) = EXTRAS.get(i) {
                app.run_cmd(ctx, cmd);
            }
        }
        Pick::Work { shelf: 0, index } => {
            if let Some(path) = app.history.path(index) {
                app.guarded(ctx, Pending::Open(path));
            }
        }
        Pick::Menu {
            shelf: 0,
            index,
            item: 0,
        } => app.history.remove(index),
        Pick::Menu {
            shelf: 0, item: 1, ..
        } => app.history.clear(),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_launch_shows_home() {
        let mut options = Options::default();
        assert!(starts_at_home(&options));
        options.open = Some("session.ond".into());
        assert!(!starts_at_home(&options));
        options.open = None;
        options.demo = true;
        assert!(!starts_at_home(&options));
        assert!(available(Cmd::Preferences));
        assert!(!available(Cmd::Record));
        assert!(!available(Cmd::Delete));
    }

    #[test]
    fn creator_home_offers_real_rates_and_preserves_a_dirty_session() {
        let ctx = egui::Context::default();
        let mut app = App::new(Options {
            lang: Some(Lang::Es),
            ..Default::default()
        });
        app.history = Default::default();
        app.prefs.language = Some(Lang::En);
        app.apply_language();
        assert_eq!(app.lang(), Lang::Es);
        for size in [vec2(900.0, 560.0), vec2(1440.0, 900.0)] {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| app.show(ui));
            out.textures_delta.clear();
            let visible = |pick| app.home_start.spots().iter().any(|(p, _)| *p == pick);
            assert!(visible(Pick::Open));
            for i in 0..3 {
                assert!(visible(Pick::Sheet(i)));
                assert!(visible(Pick::Extra(i)));
            }
        }
        for (i, rate) in [48_000, 44_100, 96_000].into_iter().enumerate() {
            app.at_home = true;
            activate(&mut app, &ctx, Pick::Sheet(i));
            assert!(!app.at_home);
            assert_eq!(app.session.project().sample_rate, rate);
        }
        app.execute("track.add", &serde_json::json!({ "kind": "audio" }));
        assert!(app.session.dirty());
        app.at_home = true;
        activate(&mut app, &ctx, Pick::Sheet(1));
        assert!(matches!(
            app.overlay,
            crate::app::Overlay::Unsaved(Pending::New(44_100))
        ));
        assert_eq!(app.session.project().sample_rate, 96_000);
    }
}
