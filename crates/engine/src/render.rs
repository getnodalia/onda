// SPDX-License-Identifier: MIT OR Apache-2.0
//! Offline rendering: the same engine, as fast as it can go.

use onda_media::{AudioData, MAX_SAMPLES};
use onda_project::Project;

use crate::{Engine, EngineError, MediaPool};

#[derive(Clone, Copy, Debug, Default)]
pub struct RenderOptions {
    /// First sample of the timeline to render.
    pub start: u64,
    /// One past the last; `None` renders to the end of the last clip plus the effects' tails.
    pub end: Option<u64>,
}

/// Longest effect tail added after the last clip, in seconds.
const MAX_TAIL_SECONDS: u64 = 20;

/// Render the mix to stereo. The loop is ignored, the engine's latency removed, and the same
/// project always gives the same samples.
pub fn render(
    project: &Project,
    media: &MediaPool,
    options: RenderOptions,
) -> Result<AudioData, EngineError> {
    let mut engine = Engine::new(project, media)?;
    engine.set_loop(None);
    let rate = u64::from(project.sample_rate);
    let end = match options.end {
        Some(end) => end,
        None => {
            let tail: u64 = engine
                .strips
                .iter()
                .flat_map(|s| &s.slots)
                .map(|s| s.effect.tail() as u64)
                .sum();
            // Half a second lets instruments release.
            project
                .end_sample()
                .saturating_add(rate / 2)
                .saturating_add(tail.min(rate * MAX_TAIL_SECONDS))
        }
    };
    let frames = end.saturating_sub(options.start);
    if frames.saturating_mul(2) > MAX_SAMPLES as u64 {
        return Err(EngineError("the mix is too long to render".into()));
    }
    let frames = frames as usize;
    let latency = engine.latency();
    let mut left = vec![0.0; frames + latency];
    let mut right = vec![0.0; frames + latency];
    engine.seek(options.start);
    engine.play();
    for (l, r) in left.chunks_mut(4_096).zip(right.chunks_mut(4_096)) {
        engine.process(l, r);
    }
    left.drain(..latency.min(left.len()));
    right.drain(..latency.min(right.len()));
    Ok(AudioData {
        sample_rate: project.sample_rate,
        channels: vec![left, right],
    })
}
