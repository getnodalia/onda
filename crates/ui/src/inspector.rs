// SPDX-License-Identifier: MIT OR Apache-2.0
//! The panel on the right: the selected track's instrument, effects and sends, and the selected
//! clip.

use egui::{Align, Layout, RichText, ScrollArea, Ui};
use nodalia_theme::for_egui::color;
use nodalia_theme::slider::Slider;
use onda_dsp::{EffectKind, ParamInfo, ParamScale};
use onda_engine::instrument_params;
use onda_project::{Content, Id, InstrumentKind, TrackKind};
use serde_json::{Value, json};

use crate::app::App;
use crate::i18n::Lang;
use crate::mixer::kind_name;
use crate::shared::{Action, Shared, beats};
use crate::widgets::{icon_button, section};

pub(crate) fn param_name(lang: Lang, id: &str, english: &'static str) -> &'static str {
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
fn slider(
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

fn param_row(
    ui: &mut Ui,
    s: &Shared,
    lang: Lang,
    info: &'static ParamInfo,
    value: f32,
    run: impl Fn(f64) -> (&'static str, Value),
) {
    let name = param_name(lang, info.id, info.name);
    if info.scale == ParamScale::Toggle {
        let mut on = value >= 0.5;
        if ui.checkbox(&mut on, name).changed() {
            let (id, params) = run(f64::from(u8::from(on)));
            s.run(id, params);
        }
        return;
    }
    ui.label(RichText::new(name).small());
    let range = f64::from(info.min)..=f64::from(info.max);
    let log = info.scale == ParamScale::Log;
    let unit = if info.unit.is_empty() {
        String::new()
    } else {
        format!(" {}", info.unit)
    };
    slider(
        ui,
        s,
        |v| {
            Slider::new(v, range)
                .logarithmic(log)
                .suffix(unit)
                .max_decimals(2)
                .width(130.0)
        },
        f64::from(value),
        run,
    );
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
    let clip = clip.and_then(|c| project.clip(c).cloned());
    let s = app.shared.clone();
    let name_edit = &mut app.name_edit;
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().slider_width = 130.0;
        ui.add_space(6.0);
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
        let kind = match track.kind {
            TrackKind::Audio => lang.tr("Audio track"),
            TrackKind::Instrument => lang.tr("Instrument track"),
            TrackKind::Bus => lang.tr("Bus"),
            TrackKind::Master => lang.tr("Mix output"),
        };
        ui.label(
            RichText::new(kind)
                .small()
                .color(color(palette.text_secondary)),
        );
        if track.kind == TrackKind::Audio {
            let mut arm = track.arm;
            if ui
                .checkbox(&mut arm, lang.tr("Armed for recording"))
                .changed()
            {
                s.run("track.set", json!({ "track": track.id, "arm": arm }));
            }
        }

        if let Some(instrument) = &track.instrument {
            section(ui, &palette, lang.tr("Instrument"));
            let names = [
                (InstrumentKind::Synth, "synth", lang.tr("Synth")),
                (InstrumentKind::Sampler, "sampler", lang.tr("Sampler")),
                (InstrumentKind::Drums, "drums", lang.tr("Drums")),
            ];
            ui.horizontal(|ui| {
                for (kind, key, name) in names {
                    if ui.selectable_label(instrument.kind == kind, name).clicked()
                        && instrument.kind != kind
                    {
                        s.run("instrument.set", json!({ "track": track.id, "kind": key }));
                    }
                }
            });
            for info in instrument_params(instrument.kind) {
                let value = instrument
                    .params
                    .get(info.id)
                    .copied()
                    .unwrap_or(info.default);
                let id = track.id;
                param_row(ui, &s, lang, info, value, |v| {
                    (
                        "instrument.set",
                        json!({ "track": id, "param": info.id, "value": v }),
                    )
                });
            }
        }

        section(ui, &palette, lang.tr("Effects"));
        for (index, device) in track.inserts.iter().enumerate() {
            ui.push_id(device.id, |ui| {
                let kind = EffectKind::from_id(&device.kind);
                let header = ui.horizontal(|ui| {
                    let mut enabled = device.enabled;
                    if ui.checkbox(&mut enabled, "").changed() {
                        s.run(
                            "device.set",
                            json!({ "device": device.id, "enabled": enabled }),
                        );
                    }
                    ui.label(RichText::new(kind_name(lang, &device.kind)).strong());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon_button(
                            ui,
                            &palette,
                            "close",
                            lang.tr("Remove effect"),
                            false,
                            None,
                            true,
                        )
                        .clicked()
                        {
                            s.run("device.remove", json!({ "device": device.id }));
                        }
                        if index > 0 && ui.small_button("↑").clicked() {
                            s.run(
                                "device.move",
                                json!({ "device": device.id, "index": index - 1 }),
                            );
                        }
                        if index + 1 < track.inserts.len() && ui.small_button("↓").clicked() {
                            s.run(
                                "device.move",
                                json!({ "device": device.id, "index": index + 1 }),
                            );
                        }
                    });
                });
                let _ = header;
                let Some(kind) = kind else {
                    return;
                };
                egui::CollapsingHeader::new(lang.tr("Settings"))
                    .default_open(track.inserts.len() < 3)
                    .show(ui, |ui| {
                        for info in kind.params() {
                            let value = device.params.get(info.id).copied().unwrap_or(info.default);
                            let id = device.id;
                            param_row(ui, &s, lang, info, value, |v| {
                                (
                                    "device.set",
                                    json!({ "device": id, "param": info.id, "value": v }),
                                )
                            });
                        }
                    });
            });
        }
        ui.menu_button(format!("+ {}", lang.tr("Effect")), |ui| {
            for kind in EffectKind::ALL {
                if ui.button(kind_name(lang, kind.id())).clicked() {
                    s.run(
                        "device.add",
                        json!({ "track": track.id, "kind": kind.id() }),
                    );
                    ui.close();
                }
            }
        });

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
                    let (id, bus) = (track.id, *bus);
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

        let Some(clip) = &clip else {
            return;
        };
        section(ui, &palette, lang.tr("Clip"));
        ui.label(RichText::new(&clip.name).strong());
        ui.label(
            RichText::new(format!(
                "{} {:.2}",
                lang.tr("Starts at beat"),
                beats(clip.start)
            ))
            .small()
            .color(color(palette.text_secondary)),
        );
        let id = clip.id;
        match &clip.content {
            Content::Audio(audio) => {
                ui.label(RichText::new(lang.tr("Clip gain")).small());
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
                    ui.label(RichText::new(label).small());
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
            }
            Content::Midi(midi) => {
                ui.label(
                    RichText::new(format!("{} {}", midi.notes.len(), lang.tr("notes")))
                        .small()
                        .color(color(palette.text_secondary)),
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
        ui.horizontal(|ui| {
            if ui.button(lang.tr("Duplicate")).clicked() {
                s.run("clip.duplicate", json!({ "clip": id }));
            }
            if ui.button(lang.tr("Delete")).clicked() {
                s.run("clip.delete", json!({ "clip": id }));
            }
        });
    });
}
