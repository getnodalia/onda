# Parity matrix

```text
Matrix revision: 2 · Reviewed: 2026-12-30 · App version at review: 0.1.0-dev
Method version: 1 (see Method) · Targets: Ableton Live, Logic Pro, Pro Tools, FL Studio, REAPER
(reference behaviour from general product knowledge; their documentation not yet read)
Platforms verified: Linux build and headless tests; no sound card, no macOS or Windows
```

## Method (version 1)

States follow Foundation's vocabulary: planned, experimental (runs, own synthetic tests only),
functional (works end to end for the common cases, tested, reachable from the interface), verified,
validated, production-mature. Evidence: 0 none, 1 own synthetic tests, 2 round trip of own files,
3 open corpus or reference files, 4 independent oracle. Coverage percentages: **not evaluated**.
Readiness for real work: **not evaluated**; no session has run on real hardware.

## Features

| Id | Feature | State | Reach | Evidence | Limits |
|---|---|---|---|---|---|
| P1 | Audio, instrument and bus tracks | functional | UI, `track.*` | 1 (`session`, `engine` tests) | no groups or folders |
| P2 | Sends and bus routing | functional | UI, `send.set`, `track.set` | 1 (`buses_and_sends_carry_their_tracks_and_solo_keeps_them`, `pre_fader_sends_ignore_the_fader`) | |
| P3 | Clip editing (move, trim, split, duplicate, fades, gain, reverse, mute) | functional | UI, `clip.*` | 1 (`splitting_audio_changes_nothing_you_hear`, `trimming_and_extending_back_restores_the_clip`); clicks tried by hand under Xvfb | no crossfades or comping |
| P9 | Arrange tools (pointer, pencil, knife, eraser, mute), multi-selection, copy, cut and paste, snap | experimental | UI | 0; tried by hand under Xvfb | no automated UI test |
| P4 | Piano roll and quantise | functional | UI, `note.*`, `midi.quantize` | 1 | |
| P5 | Automation | experimental | UI (volume), `automation.*` | 1 (`automation_moves_the_fader`); point editing tried by hand | only volume; no curves |
| P6 | Tempo and signature changes, markers, loop | functional | UI (tempo, loop), `tempo.*`, `marker.*` | 1 (`tempo_changes_accumulate_without_drift`, `the_loop_repeats_the_region_while_playing`) | changes along the song are command line only |
| P7 | Undo and redo | functional | UI, `edit.*` | 1 (`every_edit_can_be_undone_and_redone`) | 200 steps |
| P8 | Save, autosave and recovery | functional | UI, `file.*` | 1 (`a_broken_project_is_reported_and_its_autosave_recovers_it`, `work_never_saved_is_recovered_without_taking_a_file_and_can_be_given_up`) | one autosave for unsaved projects |
| M1 | WAV, RF64, AIFF, FLAC read and write | functional | UI, `media.import`, `file.export` | 2; ffmpeg cross-check run by hand, not in CI | no MP3, Ogg or AAC |
| M2 | MIDI file import and export | functional | UI, `midi.*` | 2 (`export_import_and_midi_round_trip`) | |
| E1 | Utility, EQ, compressor, limiter, gate, delay, reverb, saturator, chorus, phaser, auto filter, tremolo, bit crusher | experimental | UI, `device.*` | 1 (`dsp` tests) | not compared with reference plug-ins |
| E2 | Plug-in delay compensation | functional | automatic | 1 (`latency_is_compensated_between_tracks_and_trimmed_from_renders`) | |
| E3 | Loudness (BS.1770) and true peak | functional | UI, `analyze.loudness` | 1; checked by hand against ffmpeg `ebur128` (within 0.25 LU) | no live meter |
| I1 | Synthesiser, FM synthesiser, sampler, drum kit | experimental | UI, `instrument.set` | 1 | simple |
| X1 | Mixer with meters | functional | UI | 1 (`the_fader_scale_goes_both_ways`) | |
| X2 | Offline export and stems | functional | UI, `file.export`, `file.stems`, `onda-cli render` | 1 (`saving_and_opening_renders_the_same_samples`) | |
| X3 | Metronome | experimental | UI | 1 | no count-in; never heard on hardware |
| A1 | Real-time playback | experimental | UI | 1 (`the_live_callback_never_allocates_even_while_swapping_projects`) | never heard on hardware |
| A2 | Audio recording | experimental | UI | 0 | held in memory, no latency compensation |
| A3 | MIDI input and controllers | planned | | 0 | |
| T1 | Time-stretch and pitch shift | experimental | UI, `clip.stretch`, `clip.pitch` | 1 (`stretching_keeps_pitch_and_level`) | makes a new copy of the audio; no warp markers; quality not compared |
| G1 | Third-party plug-ins (CLAP, LV2, VST3) | planned | | 0 | |
| S1 | Session view (clip launching) | planned | | 0 | |

## Revision history

| Date | Rev | Change |
|---|---|---|
| 2026-12-30 | 1 | First matrix, with the first version of the app. Tests: `cargo xtask ci`. |
| 2026-12-30 | 2 | New interface (islands, browser, device rack with knobs, arrange tools, multi-selection, clipboard, volume automation editing); five effects, FM synthesiser, metronome, stems, time-stretch and pitch shift. |
