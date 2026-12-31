// SPDX-License-Identifier: MIT OR Apache-2.0
//! The panel on the right: the selected track's mix, output and sends, and the selected clip.

use egui::{Align, Layout, RichText, ScrollArea, Sense, Ui, vec2};
use nodalia_theme::Palette;
use nodalia_theme::for_egui::color;
use nodalia_theme::slider::Slider;
use onda_engine::Externals;
use onda_project::{Content, Id, Output, SILENT_DB, TrackKind};
use serde_json::{Value, json};

use crate::app::App;
use crate::automation;
use crate::i18n::Lang;
use crate::icons::{self, Ink};
use crate::plugins::device_name;
use crate::shared::{Action, Shared, beats};
use crate::surround;
use crate::widgets::{is_dark, section};

/// The colours a track can take.
const SWATCHES: [[u8; 3]; 10] = [
    [0x14, 0xBF, 0xCB],
    [0x3B, 0x82, 0xF6],
    [0x8B, 0x5C, 0xF6],
    [0xD9, 0x46, 0xEF],
    [0xEC, 0x48, 0x99],
    [0xEF, 0x44, 0x44],
    [0xF9, 0x73, 0x16],
    [0xEA, 0xB3, 0x08],
    [0x22, 0xC5, 0x5E],
    [0x78, 0x71, 0x6C],
];

pub(crate) fn param_name<'a>(lang: Lang, id: &str, english: &'a str) -> &'a str {
    match id {
        "gain_db" | "gain" => lang.tr("Gain"),
        "invert_left" => lang.tr("Invert left"),
        "invert_right" => lang.tr("Invert right"),
        "mono" => lang.tr("Mono"),
        "width" => lang.tr("Width"),
        "highpass_hz" => lang.tr("High-pass"),
        "lowpass_hz" => lang.tr("Low-pass"),
        "low_hz" => lang.tr("Low shelf"),
        "low_db" => lang.tr("Low gain"),
        "mid1_hz" => lang.tr("Mid 1"),
        "mid1_db" => lang.tr("Mid 1 gain"),
        "mid1_q" => lang.tr("Mid 1 Q"),
        "mid2_hz" => lang.tr("Mid 2"),
        "mid2_db" => lang.tr("Mid 2 gain"),
        "mid2_q" => lang.tr("Mid 2 Q"),
        "high_hz" => lang.tr("High shelf"),
        "high_db" => lang.tr("High gain"),
        "wave" => lang.tr("Waveform"),
        "root" => lang.tr("Root note"),
        "tune" => lang.tr("Tune"),
        "attack_ms" => lang.tr("Attack"),
        "decay_ms" => lang.tr("Decay time"),
        "decay_s" => lang.tr("Decay time"),
        "decay" => lang.tr("Decay"),
        "release_ms" => lang.tr("Release"),
        "hold_ms" => lang.tr("Hold"),
        "sustain" => lang.tr("Sustain"),
        "cutoff_hz" => lang.tr("Cutoff"),
        "resonance" => lang.tr("Resonance"),
        "threshold_db" => lang.tr("Threshold"),
        "range_db" => lang.tr("Range"),
        "ratio" => lang.tr("Ratio"),
        "knee_db" => lang.tr("Knee"),
        "makeup_db" => lang.tr("Make-up"),
        "input_db" => lang.tr("Input gain"),
        "output_db" => lang.tr("Output"),
        "ceiling_db" => lang.tr("Ceiling"),
        "time_ms" => lang.tr("Time"),
        "predelay_ms" => lang.tr("Pre-delay"),
        "feedback" => lang.tr("Feedback"),
        "ping_pong" => lang.tr("Ping-pong"),
        "mix" => lang.tr("Mix"),
        "size" => lang.tr("Size"),
        "damping" | "damping_hz" => lang.tr("Damping"),
        "drive_db" => lang.tr("Drive"),
        "rate_hz" => lang.tr("Rate"),
        "depth_ms" | "depth" | "depth_oct" => lang.tr("Depth"),
        "delay_ms" => lang.tr("Delay"),
        "spread" => lang.tr("Stereo spread"),
        "center_hz" => lang.tr("Center"),
        "shape" => lang.tr("Shape"),
        "auto_pan" => lang.tr("Auto pan"),
        "bits" => lang.tr("Bits"),
        "downsample" => lang.tr("Downsample"),
        "unison" => lang.tr("Unison"),
        "detune_ct" => lang.tr("Detune"),
        "sub" => lang.tr("Sub oscillator"),
        "env_oct" => lang.tr("Filter envelope"),
        "env_decay_ms" => lang.tr("Filter decay"),
        "lfo_hz" => lang.tr("LFO rate"),
        "vibrato_ct" => lang.tr("Vibrato"),
        "lfo_cutoff_oct" => lang.tr("LFO to filter"),
        "index" => lang.tr("Brightness"),
        "index_decay_ms" => lang.tr("Brightness decay"),
        _ => english,
    }
}

/// A slider whose drag is one undo step.
pub(crate) fn slider(
    ui: &mut Ui,
    s: &Shared,
    slider: impl FnOnce(&mut f64) -> Slider<'_>,
    value: f64,
    run: impl Fn(f64) -> (&'static str, Value),
) {
    let mut current = value;
    let response = ui.add(slider(&mut current));
    if response.drag_started() {
        s.push(Action::BeginGesture);
    }
    if response.changed() && current != value {
        let (id, params) = run(current);
        s.run(id, params);
    }
    if response.drag_stopped() {
        s.push(Action::EndGesture);
    }
}

fn caption(ui: &mut Ui, palette: &Palette, text: &str) {
    ui.label(
        RichText::new(text)
            .small()
            .color(color(palette.text_secondary)),
    );
}

fn swatches(ui: &mut Ui, palette: &Palette, s: &Shared, track: Id, current: [u8; 3]) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for [r, g, b] in SWATCHES {
            let (rect, response) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
            let fill = egui::Color32::from_rgb(r, g, b);
            ui.painter().circle_filled(rect.center(), 7.0, fill);
            if current == [r, g, b] {
                ui.painter().circle_stroke(
                    rect.center(),
                    8.5,
                    egui::Stroke::new(1.5, color(palette.text_primary)),
                );
            }
            if response.clicked() {
                s.run("track.set", json!({ "track": track, "color": [r, g, b] }));
            }
        }
    });
}

pub(crate) fn show(ui: &mut Ui, app: &mut App) {
    let lang = app.lang();
    let palette = app.palette();
    let (selected, clip) = {
        let m = app.shared.model.borrow();
        (m.track, m.clip)
    };
    let project = app.session.project();
    let id = selected.unwrap_or(project.master.id);
    let Some(track) = project
        .tracks
        .iter()
        .chain(std::iter::once(&project.master))
        .find(|t| t.id == id)
    else {
        return;
    };
    let track = track.clone();
    let buses: Vec<(Id, String)> = project
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Bus && t.id != track.id)
        .map(|t| (t.id, t.name.clone()))
        .collect();
    let rate = f64::from(project.sample_rate.max(1));
    let layout = project.layout;
    let clip = clip.and_then(|c| project.clip(c).cloned());
    let s = app.shared.clone();
    let name_edit = &mut app.name_edit;
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().slider_width = 140.0;
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
            let instrument = track.instrument.as_ref().map(|i| i.kind);
            icons::paint(
                ui.painter(),
                rect,
                22.0,
                icons::track(track.kind, instrument),
                Ink::Node {
                    ink: color(palette.text_primary),
                    accent: color(palette.accent_default),
                    dark: is_dark(&palette),
                },
            );
            if track.kind == TrackKind::Master {
                ui.label(RichText::new(lang.tr("Master")).strong().size(15.0));
            } else {
                let mut text = match name_edit {
                    Some((of, text)) if *of == track.id => text.clone(),
                    _ => track.name.clone(),
                };
                let response =
                    ui.add(egui::TextEdit::singleline(&mut text).desired_width(f32::INFINITY));
                if response.has_focus() || response.changed() {
                    *name_edit = Some((track.id, text.clone()));
                }
                if response.lost_focus() {
                    if text != track.name && !text.trim().is_empty() {
                        s.run("track.set", json!({ "track": track.id, "name": text }));
                    }
                    *name_edit = None;
                }
            }
        });
        let kind = match track.kind {
            TrackKind::Audio => lang.tr("Audio track"),
            TrackKind::Instrument => lang.tr("Instrument track"),
            TrackKind::Bus => lang.tr("Bus"),
            TrackKind::Master => lang.tr("Mix output"),
        };
        caption(ui, &palette, kind);
        if track.kind != TrackKind::Master {
            ui.add_space(2.0);
            swatches(ui, &palette, &s, track.id, track.color);
        }

        if track.kind == TrackKind::Master {
            section(ui, &palette, lang.tr("Format"));
            surround::format(ui, &s, lang, layout);
            if layout.is_surround() {
                surround::speakers(ui, &palette, &s, layout, track.id);
            }
        }

        if track.kind != TrackKind::Master {
            section(ui, &palette, lang.tr("Automation"));
            let shown = s.model.borrow().automation.get(&track.id).cloned();
            automation::picker(ui, &s, lang, project, &track, shown.as_ref());
        }

        section(ui, &palette, lang.tr("Mix"));
        let id = track.id;
        caption(ui, &palette, lang.tr("Volume"));
        slider(
            ui,
            &s,
            |v| Slider::new(v, -60.0..=6.0).suffix(" dB").max_decimals(1),
            f64::from(track.volume_db.max(-60.0)),
            |v| ("track.set", json!({ "track": id, "volume_db": v })),
        );
        // In surround a track is placed in the room, and buses and the master keep every channel.
        if !layout.is_surround() {
            caption(ui, &palette, lang.tr("Pan"));
            slider(
                ui,
                &s,
                |v| Slider::new(v, -1.0..=1.0).max_decimals(2),
                f64::from(track.pan),
                |v| ("track.set", json!({ "track": id, "pan": v })),
            );
        } else if matches!(track.kind, TrackKind::Audio | TrackKind::Instrument) {
            caption(ui, &palette, lang.tr("Surround position"));
            surround::pad(ui, &palette, &s, layout, &track);
            let place = track.surround;
            if layout.speakers().iter().any(|x| x.z > 0.0) {
                caption(ui, &palette, lang.tr("Height"));
                slider(
                    ui,
                    &s,
                    |v| Slider::new(v, 0.0..=1.0).max_decimals(2),
                    f64::from(place.height),
                    |v| ("track.set", json!({ "track": id, "height": v })),
                );
            }
            caption(ui, &palette, lang.tr("Width"));
            slider(
                ui,
                &s,
                |v| Slider::new(v, 0.0..=1.0).max_decimals(2),
                f64::from(place.width),
                |v| ("track.set", json!({ "track": id, "width": v })),
            );
            // The bottom of the slider turns the send off.
            let off = lang.tr("Off");
            caption(ui, &palette, lang.tr("LFE send"));
            slider(
                ui,
                &s,
                |v| {
                    Slider::new(v, -60.0..=6.0).custom_formatter(move |db, _| {
                        if db <= -60.0 {
                            off.into()
                        } else {
                            format!("{db:.1} dB")
                        }
                    })
                },
                f64::from(place.lfe_db.max(-60.0)),
                |v| {
                    let db = if v <= -60.0 { f64::from(SILENT_DB) } else { v };
                    ("track.set", json!({ "track": id, "lfe_db": db }))
                },
            );
        }
        if track.kind != TrackKind::Master {
            caption(ui, &palette, lang.tr("Output"));
            let current = match track.output {
                Output::Master => lang.tr("Master").to_owned(),
                Output::Bus(bus) => buses
                    .iter()
                    .find(|b| b.0 == bus)
                    .map_or_else(|| lang.tr("Unknown").to_owned(), |b| b.1.clone()),
            };
            egui::ComboBox::from_id_salt("onda_output")
                .width(ui.available_width().min(200.0))
                .selected_text(current)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(track.output == Output::Master, lang.tr("Master"))
                        .clicked()
                    {
                        s.run("track.set", json!({ "track": id, "output": "master" }));
                    }
                    for (bus, name) in &buses {
                        if ui
                            .selectable_label(track.output == Output::Bus(*bus), name)
                            .clicked()
                        {
                            s.run("track.set", json!({ "track": id, "output": bus }));
                        }
                    }
                });
        }
        if track.kind == TrackKind::Audio {
            let mut arm = track.arm;
            if ui
                .checkbox(&mut arm, lang.tr("Armed for recording"))
                .changed()
            {
                s.run("track.set", json!({ "track": track.id, "arm": arm }));
            }
        }

        if track.kind != TrackKind::Master && !buses.is_empty() {
            section(ui, &palette, lang.tr("Sends"));
            for (bus, name) in &buses {
                let send = track.sends.iter().find(|x| x.target == *bus);
                let mut on = send.is_some();
                if ui.checkbox(&mut on, name).changed() {
                    let params = if on {
                        json!({ "track": track.id, "bus": bus, "level_db": -12.0 })
                    } else {
                        json!({ "track": track.id, "bus": bus, "remove": true })
                    };
                    s.run("send.set", params);
                }
                if let Some(send) = send {
                    let bus = *bus;
                    slider(
                        ui,
                        &s,
                        |v| Slider::new(v, -60.0..=6.0).suffix(" dB").max_decimals(1),
                        f64::from(send.level_db),
                        |v| {
                            (
                                "send.set",
                                json!({ "track": id, "bus": bus, "level_db": v }),
                            )
                        },
                    );
                    let mut pre = send.pre_fader;
                    if ui.checkbox(&mut pre, lang.tr("Before the fader")).changed() {
                        s.run(
                            "send.set",
                            json!({ "track": id, "bus": bus, "pre_fader": pre }),
                        );
                    }
                }
            }
        }

        section(ui, &palette, lang.tr("Devices"));
        if track.inserts.is_empty() {
            caption(ui, &palette, lang.tr("No effects yet."));
        }
        let known = s.model.borrow().plugins.clone();
        for device in &track.inserts {
            ui.horizontal(|ui| {
                let mut enabled = device.enabled;
                if ui.checkbox(&mut enabled, "").changed() {
                    s.run(
                        "device.set",
                        json!({ "device": device.id, "enabled": enabled }),
                    );
                }
                let name = RichText::new(device_name(
                    lang,
                    known.as_deref().map(|p| p as &dyn Externals),
                    &device.kind,
                ));
                if ui.add(egui::Button::new(name).frame(false)).clicked() {
                    s.push(Action::OpenDevices(track.id));
                }
            });
        }
        if ui.button(lang.tr("Open devices")).clicked() {
            s.push(Action::OpenDevices(track.id));
        }

        let Some(clip) = &clip else {
            return;
        };
        section(ui, &palette, lang.tr("Clip"));
        ui.label(RichText::new(&clip.name).strong());
        caption(
            ui,
            &palette,
            &format!("{} {:.2}", lang.tr("Starts at beat"), beats(clip.start)),
        );
        let id = clip.id;
        let mut muted = clip.muted;
        if ui.checkbox(&mut muted, lang.tr("Muted")).changed() {
            s.run("clip.set", json!({ "clip": id, "muted": muted }));
        }
        match &clip.content {
            Content::Audio(audio) => {
                caption(ui, &palette, lang.tr("Clip gain"));
                slider(
                    ui,
                    &s,
                    |v| Slider::new(v, -24.0..=24.0).suffix(" dB").max_decimals(1),
                    f64::from(audio.gain_db),
                    |v| ("clip.set", json!({ "clip": id, "gain_db": v })),
                );
                let length = audio.frames as f64 / rate;
                for (label, key, frames) in [
                    (lang.tr("Fade in"), "fade_in_s", audio.fade_in),
                    (lang.tr("Fade out"), "fade_out_s", audio.fade_out),
                ] {
                    caption(ui, &palette, label);
                    slider(
                        ui,
                        &s,
                        |v| {
                            Slider::new(v, 0.0..=length.min(30.0))
                                .suffix(" s")
                                .max_decimals(2)
                        },
                        frames as f64 / rate,
                        |v| ("clip.set", json!({ "clip": id, key: v })),
                    );
                }
                let mut reverse = audio.reverse;
                if ui.checkbox(&mut reverse, lang.tr("Reverse")).changed() {
                    s.run("clip.set", json!({ "clip": id, "reverse": reverse }));
                }
                if ui.button(lang.tr("Normalize")).clicked() {
                    s.run("clip.normalize", json!({ "clip": id }));
                }
                caption(ui, &palette, lang.tr("Pitch"));
                ui.horizontal(|ui| {
                    for (label, semitones) in [("-12", -12), ("-1", -1), ("+1", 1), ("+12", 12)] {
                        if ui.button(label).clicked() {
                            s.run("clip.pitch", json!({ "clip": id, "semitones": semitones }));
                        }
                    }
                });
                caption(ui, &palette, lang.tr("Time stretch"));
                ui.horizontal(|ui| {
                    for (label, ratio) in [("×0.5", 0.5), ("×0.9", 0.9), ("×1.1", 1.1), ("×2", 2.0)]
                    {
                        if ui.button(label).clicked() {
                            s.run("clip.stretch", json!({ "clip": id, "ratio": ratio }));
                        }
                    }
                });
            }
            Content::Midi(midi) => {
                caption(
                    ui,
                    &palette,
                    &format!("{} {}", midi.notes.len(), lang.tr("notes")),
                );
                ui.horizontal(|ui| {
                    if ui.button(lang.tr("Edit notes")).clicked() {
                        s.push(Action::OpenRoll(id));
                    }
                    if ui.button(lang.tr("Quantize 1/16")).clicked() {
                        s.run("midi.quantize", json!({ "clip": id, "grid": 0.25 }));
                    }
                });
            }
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            if ui.button(lang.tr("Duplicate")).clicked() {
                s.run("clip.duplicate", json!({ "clip": id }));
            }
            if ui.button(lang.tr("Delete")).clicked() {
                s.run("clip.delete", json!({ "clip": id }));
            }
        });
    });
}
