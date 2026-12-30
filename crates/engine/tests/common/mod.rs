// SPDX-License-Identifier: MIT OR Apache-2.0
//! Small projects for the engine's tests.
#![allow(dead_code)]

use std::sync::Arc;

use onda_engine::MediaPool;
use onda_media::AudioData;
use onda_project::{
    AudioClip, Clip, Content, Device, MediaRef, MidiClip, Note, PALETTE, Project, Track, TrackKind,
};

pub struct Builder {
    pub project: Project,
    pub media: MediaPool,
}

impl Default for Builder {
    fn default() -> Self {
        Self {
            project: Project::new("Test", 48_000),
            media: MediaPool::new(),
        }
    }
}

impl Builder {
    pub fn track(&mut self, kind: TrackKind) -> u64 {
        let id = self.project.allocate_id();
        let track = Track::new(id, format!("T{id}"), kind, PALETTE[0]);
        self.project.tracks.push(track);
        id
    }

    /// An audio track playing `channels` from the given tick.
    pub fn audio(&mut self, at: u64, channels: Vec<Vec<f32>>) -> u64 {
        let track = self.track(TrackKind::Audio);
        let id = self.project.allocate_id();
        let frames = channels.first().map_or(0, Vec::len) as u64;
        self.project.media.push(MediaRef {
            id,
            name: "clip".into(),
            path: String::new(),
            frames,
            channels: channels.len() as u16,
        });
        self.media.insert(
            id,
            Arc::new(AudioData {
                sample_rate: 48_000,
                channels,
            }),
        );
        let clip = self.project.allocate_id();
        self.get(track).clips.push(Clip {
            id: clip,
            name: "clip".into(),
            start: at,
            content: Content::Audio(AudioClip {
                media: id,
                offset: 0,
                frames,
                gain_db: 0.0,
                fade_in: 0,
                fade_out: 0,
                reverse: false,
            }),
            muted: false,
        });
        track
    }

    pub fn notes(&mut self, track: u64, at: u64, length: u64, notes: &[(u64, u64, u8)]) {
        let id = self.project.allocate_id();
        self.get(track).clips.push(Clip {
            id,
            name: "notes".into(),
            start: at,
            content: Content::Midi(MidiClip {
                length,
                notes: notes
                    .iter()
                    .map(|&(start, length, pitch)| Note {
                        start,
                        length,
                        pitch,
                        velocity: 100,
                    })
                    .collect(),
            }),
            muted: false,
        });
    }

    pub fn device(&mut self, track: u64, kind: &str, params: &[(&str, f32)]) -> u64 {
        let id = self.project.allocate_id();
        let device = Device {
            id,
            kind: kind.into(),
            enabled: true,
            params: params.iter().map(|&(k, v)| (k.into(), v)).collect(),
        };
        self.get(track).inserts.push(device);
        id
    }

    pub fn get(&mut self, track: u64) -> &mut Track {
        self.project.track_mut(track).unwrap()
    }
}

pub fn ramp(frames: usize) -> Vec<f32> {
    (0..frames).map(|i| (i as f32 * 0.02).sin() * 0.4).collect()
}
