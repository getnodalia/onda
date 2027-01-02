// SPDX-License-Identifier: MIT OR Apache-2.0
//! Creator Home is a view of the current session, not a second project.

use egui::{Color32, Painter, Pos2, Rect, Ui, pos2};
use nodalia_theme::creator::home::{self, Link, Pick, Rail, RecentLabels, RecentPick};
use nodalia_theme::creator::{self, Look};

use crate::app::{App, Options, Pending, Tab};
use crate::commands::Cmd;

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

pub(crate) fn show(ui: &mut Ui, app: &mut App, look: &Look) {
    let lang = app.lang();
    let ctx = ui.ctx().clone();
    let links = [
        Link {
            icon: "globe",
            label: lang.tr("Website"),
            url: "https://getnodalia.com",
        },
        Link {
            icon: "code",
            label: lang.tr("Source code"),
            url: "https://github.com/getnodalia/onda",
        },
    ];
    let rail = Rail {
        new_file: Cmd::New.label(lang),
        open: Cmd::Open.label(lang),
        home: lang.tr("Home"),
        learn: None,
        links: &links,
    };
    let style = app.icon_style;
    let mark = |p: &Painter, rect: Rect| {
        let icon = &nodalia_app_icon::apps::ONDA;
        if let Some(texture) = nodalia_app_icon::texture(&ctx, icon, style, rect.width()) {
            let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
            p.image(texture.id(), rect, uv, Color32::WHITE);
        }
    };
    let labels = RecentLabels {
        heading: lang.tr("Recent projects"),
        grid: lang.tr("Grid"),
        list: lang.tr("List"),
        remove: lang.tr("Remove from recent projects"),
        clear: lang.tr("Clear recent projects"),
        no_folder: lang.tr("On this computer"),
        drop: lang.tr("Drop a project or audio file here."),
        drop_icon: "waveform",
    };
    let mut command = None;
    let mut recent = None;
    let rect = ui.max_rect();
    let pick = home::view(ui, look, rect, "Onda", &mark, &rail, |ui| {
        ui.horizontal_wrapped(|ui| {
            for cmd in [Cmd::ImportAudio, Cmd::ImportMidi, Cmd::Demo] {
                if creator::secondary_button(ui, look, cmd.label(lang), true).clicked() {
                    command = Some(cmd);
                }
            }
        });
        if let Some((message, true)) = &app.status {
            let ink = nodalia_theme::for_egui::color(look.palette.status_danger_fg);
            ui.colored_label(ink, message.as_str());
        }
        ui.add_space(24.0);
        recent = app
            .history
            .show(|files, grid| home::recents(ui, look, &labels, files, grid));
    });
    match pick {
        Some(Pick::NewFile) => command = Some(Cmd::New),
        Some(Pick::Open) => command = Some(Cmd::Open),
        Some(Pick::Home) => app.at_home = false,
        Some(Pick::Link(i)) => {
            if let Some(link) = links.get(i) {
                ctx.open_url(egui::OpenUrl::new_tab(link.url));
            }
        }
        _ => {}
    }
    match recent {
        Some(RecentPick::Open(i)) => {
            if let Some(path) = app.history.path(i) {
                app.guarded(&ctx, Pending::Open(path));
            }
        }
        Some(RecentPick::OpenDialog) => command = Some(Cmd::Open),
        _ => {}
    }
    if let Some(cmd) = command {
        app.run_cmd(&ctx, cmd);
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
}
