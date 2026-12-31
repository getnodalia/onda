// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the automation lane of each track shows: its names, its values and the list to pick from.

use onda_engine::Externals;
use onda_project::{Id, Project, SILENT_DB, Target, Track};
use onda_session::{LaneInfo, Owner, lane, lanes};

use crate::i18n::Lang;
use crate::inspector::param_name;
use crate::knob;
use crate::mixer::kind_name;
use crate::plugins::{device_name, instrument_label};
use crate::shared::Shared;

/// The control a track's lane shows when `target` was chosen: its volume if that one is gone.
pub(crate) fn shown(
    project: &Project,
    track: &Track,
    target: &Target,
    plugins: Option<&dyn Externals>,
) -> Option<LaneInfo> {
    lane(project, track.id, target, plugins)
        .or_else(|| lane(project, track.id, &Target::Volume, plugins))
}

/// The control a lane opens on: the first one already automated, else the volume.
pub(crate) fn first(track: &Track) -> Target {
    track
        .lanes
        .iter()
        .find(|l| !l.points.is_empty())
        .map_or(Target::Volume, |l| l.target.clone())
}

/// The name of a control, with what it belongs to.
pub(crate) fn label(
    lang: Lang,
    project: &Project,
    track: &Track,
    info: &LaneInfo,
    plugins: Option<&dyn Externals>,
) -> String {
    let name = match info.target {
        Target::Volume => return lang.tr("Volume").to_owned(),
        Target::Pan => return lang.tr("Pan").to_owned(),
        Target::Front => return lang.tr("Front–back").to_owned(),
        Target::Height => return lang.tr("Height").to_owned(),
        Target::Width => return lang.tr("Width").to_owned(),
        Target::Lfe => return lang.tr("LFE send").to_owned(),
        _ => param_name(lang, &info.param, &info.name),
    };
    match info.owner {
        Owner::Send(bus) => {
            let bus = project.track(bus).map_or("?", |t| t.name.as_str());
            format!("{} · {bus}", lang.tr("Send"))
        }
        Owner::Effect(_, kind) => format!("{} · {name}", kind_name(lang, kind.id())),
        Owner::Plugin(device) => {
            let kind = track.device(device).map_or("", |d| d.kind.as_str());
            format!("{} · {name}", device_name(lang, plugins, kind))
        }
        Owner::Instrument => {
            let instrument = track
                .instrument
                .as_ref()
                .map_or_else(String::new, |i| instrument_label(lang, plugins, i));
            format!("{instrument} · {name}")
        }
        Owner::Track => name.to_owned(),
    }
}

/// A value the way its control writes it.
pub(crate) fn value(lang: Lang, info: &LaneInfo, value: f32) -> String {
    if info.silence && value <= SILENT_DB {
        lang.tr("Off").to_owned()
    } else if info.scale == onda_dsp::ParamScale::Toggle {
        lang.tr(if value >= 0.5 { "On" } else { "Off" }).to_owned()
    } else {
        knob::format(value, info.unit)
    }
}

/// The list of everything on a track that can be automated. Picking one shows its lane.
pub(crate) fn picker(
    ui: &mut egui::Ui,
    s: &Shared,
    lang: Lang,
    project: &Project,
    track: &Track,
    current: Option<&Target>,
) {
    let known = s.model.borrow().plugins.clone();
    let plugins = known.as_deref().map(|p| p as &dyn Externals);
    let selected = current
        .and_then(|t| shown(project, track, t, plugins))
        .map_or_else(
            || lang.tr("Hidden").to_owned(),
            |info| label(lang, project, track, &info, plugins),
        );
    egui::ComboBox::from_id_salt("onda_automation")
        .width(ui.available_width().min(200.0))
        .height(320.0)
        .selected_text(selected)
        .show_ui(ui, |ui| {
            if ui
                .selectable_label(current.is_none(), lang.tr("Hidden"))
                .clicked()
            {
                show(s, track.id, None);
            }
            for info in lanes(project, track.id, plugins) {
                let written = track
                    .lane(&info.target)
                    .is_some_and(|l| !l.points.is_empty());
                let mut text = label(lang, project, track, &info, plugins);
                if written {
                    text.push_str("  ●");
                }
                if ui
                    .selectable_label(current == Some(&info.target), text)
                    .clicked()
                {
                    show(s, track.id, Some(info.target));
                }
            }
        });
}

fn show(s: &Shared, track: Id, target: Option<Target>) {
    {
        let mut m = s.model.borrow_mut();
        match target {
            Some(target) => m.automation.insert(track, target),
            None => m.automation.remove(&track),
        };
    }
    s.changed();
}
