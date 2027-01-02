# Parity matrix

```text
Matrix revision: 15 · Reviewed: 2027-01-02 · App version at review: 0.2.1
Method version: 1 (see Method) · Targets: Ableton Live, Logic Pro, Pro Tools, FL Studio, REAPER
(reference behaviour from general product knowledge; their documentation not yet read)
Platforms verified: Linux build, tests and Xvfb launch. Standalone language selection on macOS. No audio hardware or Windows desktop test.
Daniel's goals (2026-12-31): full mixer, automation, MIDI, surround to 9.1.6, notation, video,
VST3/CLAP/AU, AI scripting, and beyond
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
| P5 | Automation of any track control, with curves | functional | UI, `automation.*` | 1 (`automation_moves_the_fader`, `a_curved_slide_bends_between_its_points`, `instrument_settings_follow_their_lane`, `any_control_of_a_track_can_be_automated_and_nothing_else`); drawing and bending tried by hand under Xvfb | one lane shown per track; master only from commands; no recording of knob moves; applied once per audio block |
| P6 | Tempo and signature changes, markers, loop | functional | UI (tempo, loop), `tempo.*`, `marker.*` | 1 (`tempo_changes_accumulate_without_drift`, `the_loop_repeats_the_region_while_playing`) | changes along the song are command line only |
| P7 | Undo and redo | functional | UI, `edit.*` | 1 (`every_edit_can_be_undone_and_redone`) | 200 steps |
| P8 | Save, autosave and recovery | functional | UI, `file.*` | 1 (`a_broken_project_is_reported_and_its_autosave_recovers_it`, `work_never_saved_is_recovered_without_taking_a_file_and_can_be_given_up`) | one autosave for unsaved projects |
| M1 | WAV, RF64, AIFF, FLAC read and write | functional | UI, `media.import`, `file.export` | 2; ffmpeg cross-check run by hand, not in CI | no MP3, Ogg or AAC |
| M2 | MIDI file import and export | functional | UI, `midi.*` | 2 (`export_import_and_midi_round_trip`) | |
| E1 | Utility, EQ, compressor, limiter, gate, delay, reverb, saturator, chorus, phaser, auto filter, tremolo, bit crusher | experimental | UI, `device.*` | 1 (`dsp` tests) | not compared with reference plug-ins |
| E2 | Plug-in delay compensation | functional | automatic | 1 (`latency_is_compensated_between_tracks_and_trimmed_from_renders`) | |
| E3 | Loudness (BS.1770) and true peak | functional | UI, `analyze.loudness` | 1; checked by hand against ffmpeg `ebur128` (within 0.25 LU) | no live meter |
| I1 | Synthesiser, FM synthesiser, sampler, drum kit | experimental | UI, `instrument.set` | 1 | simple |
| X1 | Mixer with meters | functional | UI | 1 (`the_fader_scale_goes_both_ways`) | no groups, VCAs or control room |
| U1 | Surround and immersive mixing: 5.1, 7.1, 5.1.2 to 9.1.6 | experimental | UI, `project.layout`, `track.set` | 1 (`the_surround_position_places_a_track_among_the_speakers`, `surround_buses_and_the_master_keep_every_channel`, `surround_processing_never_allocates`); screens checked under Xvfb | never heard on surround hardware; effects on buses and master work in pairs, not linked; no object-based audio or binaural monitoring |
| U2 | Surround export and stereo fold-down (BS.775), layout-weighted loudness (BS.1770-4) | functional | UI, `file.export`, `file.stems`, `analyze.loudness` | 1 (`a_surround_project_is_set_placed_saved_and_exported`, `a_five_one_mix_says_which_speaker_each_channel_is`) | WAV only for surround; no ADM BWF |
| X2 | Offline export and stems | functional | UI, `file.export`, `file.stems`, `onda-cli render` | 1 (`saving_and_opening_renders_the_same_samples`) | |
| X3 | Metronome | experimental | UI | 1 | no count-in; never heard on hardware |
| A1 | Real-time playback | experimental | UI | 1 (`the_live_callback_never_allocates_even_while_swapping_projects`) | never heard on hardware |
| A2 | Audio recording | experimental | UI | 3 (`a_take_reaches_the_disk_while_it_is_recorded`, `a_wav_being_written_is_readable_at_every_point`, `a_recorded_take_lands_where_it_was_recorded_at_the_project_rate`); killed mid-take and recovered by hand under Xvfb with ALSA's null device | never heard on hardware; no latency compensation; a take stops at 46 minutes of stereo at 48 kHz |
| A3 | MIDI input and controllers | planned | | 0 | |
| T1 | Time-stretch and pitch shift | experimental | UI, `clip.stretch`, `clip.pitch` | 1 (`stretching_keeps_pitch_and_level`) | makes a new copy of the audio; no warp markers; quality not compared |
| G1 | Third-party plug-ins on tracks (CLAP, LV2, VST3, AU) | experimental | UI, `onda-cli` (`device.add`, `device.set`, `track.add`, `instrument.set`, `automation.*`, `render`) | 3 (`a_render_runs_through_the_plug_in_in_step_with_the_mix`, `automation_moves_a_plug_in_control`, `a_plug_in_that_crashes_fails_the_render`, `playing_goes_through_the_plug_in_and_survives_its_crash`, `an_instrument_plug_in_plays_its_notes_on_their_samples`, `an_instrument_plug_in_plays_live_and_stops_with_the_transport`, `a_plugin_instrument_plays_a_track_and_is_set_and_saved`; LSP effects and the DISTRHO Kars and Nekobi synths tried by hand in the app under Xvfb and in `onda-cli`) | CLAP only, stereo; no plug-in state or windows; playback tried only without a sound card; Linux only tried |
| G2 | CLAP scan in a separate process: ports, notes, parameters | experimental | UI, `onda-cli plugins` | 3 (`a_scan_reads_what_it_can_and_reports_what_it_cannot`; `an_unchanged_file_is_not_asked_again`, `an_answer_is_believed_only_for_the_same_file_and_host`; the 187 LSP and DISTRHO plug-ins of Ubuntu's packages listed by hand) | Linux only tried |
| N1 | Notation: score view and MusicXML export | experimental | UI (Score tab), `notation.export` | 2 (`notation` and `session` tests; MusicXML checked by hand against the W3C 4.0 schema and music21) | read only; one voice per staff; no printing, dynamics, articulations or lyrics; not compared with another editor's engraving |
| V1 | Video in sync with the arrangement | planned | | 0 | |
| AI1 | Scripts over the command set, all or nothing, one undo step | functional | UI (File > Run script), `onda-cli script` | 2 (`a_script_is_one_change_and_can_use_earlier_results`, `a_failed_script_leaves_the_project_and_its_history_as_they_were`, `a_script_cannot_reach_files_or_the_history`, `a_script_edits_the_project_or_leaves_it_alone`) | a list of commands, no loops or conditions; no file commands |
| AI2 | MCP server over the open window or a project file | experimental | `onda --mcp`, `onda-cli mcp` | 1 (`assistant` tests, `mcp_reads_and_edits_the_project_over_standard_input`); the open window tried by hand under Xvfb | not tried with a third-party agent |
| AI3 | AI assistant in the app | experimental | UI (assistant panel, Preferences) | 1 for its tools; the panel seen under Xvfb | never run against a real provider |
| UI1 | Creator Home, integrated title bar and Preferences | experimental | Launch without a file, Home, Preferences | 1 | Linux Home checked. Native window controls and Preferences need desktop checks. |
| S1 | Session view (clip launching) | planned | | 0 | |
| UI2 | Creator start sheets and recent projects | experimental | Home, sample rate, imports and recent project menu | 1 | Linux launch checked at 940 × 620 and 1360 × 860 in light and dark themes. Interactive resizing at 940 × 620 remains unverified. |
| UI3 | System language | experimental | Automatic English or Spanish, Preferences and `--lang` | 1 | Spanish system startup checked on Linux. Isolated language module checked on macOS. Full app checks on macOS and Windows pending. |

## Revision history

| Date | Rev | Change |
|---|---|---|
| 2026-12-30 | 1 | First matrix, with the first version of the app. Tests: `cargo xtask ci`. |
| 2026-12-30 | 2 | New interface (islands, browser, device rack with knobs, arrange tools, multi-selection, clipboard, volume automation editing); five effects, FM synthesiser, metronome, stems, time-stretch and pitch shift. |
| 2026-12-31 | 3 | Surround and immersive mixing up to 9.1.6 (U1, U2); rows for notation, video and AI scripting. |
| 2026-12-31 | 4 | Automation of every track control, instrument settings included, with curves (P5). |
| 2026-12-31 | 5 | Score view and MusicXML export (N1). |
| 2026-12-31 | 6 | Scripts, MCP server and assistant (AI1 to AI3). |
| 2026-12-31 | 7 | CLAP host process and scanner (G2). |
| 2026-12-31 | 8 | CLAP effects on tracks from the command line, each in its own process (G1). |
| 2026-12-31 | 9 | CLAP effects in the app: found at start, added, set, automated and played (G1, G2). |
| 2026-12-31 | 10 | CLAP instruments on instrument tracks, played sample by sample (G1). |
| 2026-12-31 | 11 | Plug-in scans are remembered, and new files are read several at a time (G2). |
| 2026-12-31 | 12 | Takes are written to disk while recording, and one cut short is offered back at the next start (A2). |
| 2027-01-02 | 13 | Creator Home, recent projects, platform controls and separate preference pages. |
| 2027-01-02 | 14 | Creator start screen, sample-rate presets and native language selection, including the desktop menu on Linux. |
| 2027-01-02 | 15 | Verified Spanish system startup with fresh profiles in both themes and two sizes on Linux. |
