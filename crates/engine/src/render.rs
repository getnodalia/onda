// SPDX-License-Identifier: MIT OR Apache-2.0
//! Offline rendering: the same engine, as fast as it can go.

use onda_media::{AudioData, MAX_SAMPLES};
use onda_project::Project;

use crate::{Engine, EngineError, Externals, MediaPool};

#[derive(Clone, Copy, Debug, Default)]
pub struct RenderOptions {
    /// First sample of the timeline to render.
    pub start: u64,
    /// One past the last; `None` renders to the end of the last clip plus the effects' tails.
    pub end: Option<u64>,
    /// Fold a surround mix down to stereo.
    pub downmix: bool,
}

/// Longest effect tail added after the last clip, in seconds.
const MAX_TAIL_SECONDS: u64 = 20;

/// Render the mix with every channel of the project's format, or folded down to stereo. The loop
/// is ignored, the engine's latency removed, and the same project always gives the same samples.
pub fn render(
    project: &Project,
    media: &MediaPool,
    options: RenderOptions,
) -> Result<AudioData, EngineError> {
    render_with(project, media, options, None)
}

/// [`render`] with plug-ins. A plug-in that cannot run, or that fails on the way, makes this an
/// error: a mix without it would not be the mix asked for.
pub fn render_with(
    project: &Project,
    media: &MediaPool,
    options: RenderOptions,
    mut externals: Option<&mut dyn Externals>,
) -> Result<AudioData, EngineError> {
    let mut engine = {
        let externals: Option<&mut dyn Externals> = match externals {
            Some(ref mut e) => Some(&mut **e),
            None => None,
        };
        Engine::with_externals(project, media, externals)?
    };
    if let Some((_, why)) = engine.missing().first() {
        return Err(EngineError(format!("a plug-in cannot run: {why}")));
    }
    engine.set_loop(None);
    let rate = u64::from(project.sample_rate);
    let end = match options.end {
        Some(end) => end,
        None => {
            let tail: u64 = engine
                .strips
                .iter()
                .map(|s| {
                    let instrument = s.instrument.as_ref().map_or(0, crate::source::Source::tail);
                    let effects: u64 = s.slots.iter().map(|s| s.effect.tail() as u64).sum();
                    instrument as u64 + effects
                })
                .sum();
            // Half a second lets instruments release.
            project
                .end_sample()
                .saturating_add(rate / 2)
                .saturating_add(tail.min(rate * MAX_TAIL_SECONDS))
        }
    };
    let channels = if options.downmix {
        2
    } else {
        project.layout.channels()
    };
    let frames = end.saturating_sub(options.start);
    if frames.saturating_mul(channels as u64) > MAX_SAMPLES as u64 {
        return Err(EngineError("the mix is too long to render".into()));
    }
    let frames = frames as usize;
    let latency = engine.latency();
    let mut mix = vec![vec![0.0; frames + latency]; channels];
    engine.seek(options.start);
    engine.play();
    let mut at = 0;
    while at < frames + latency {
        let block = 4_096.min(frames + latency - at);
        let mut slices: Vec<&mut [f32]> = mix
            .iter_mut()
            .filter_map(|c| c.get_mut(at..at + block))
            .collect();
        if options.downmix {
            if let [left, right] = slices.as_mut_slice() {
                engine.process(left, right);
            }
        } else {
            engine.process_channels(&mut slices);
        }
        at += block;
    }
    // Effects answer for their failures once they are closed.
    drop(engine);
    if let Some(externals) = externals
        && let Some(why) = externals.failures().into_iter().next()
    {
        return Err(EngineError(why));
    }
    for channel in &mut mix {
        channel.drain(..latency.min(channel.len()));
    }
    Ok(AudioData {
        sample_rate: project.sample_rate,
        channels: mix,
    })
}
