# Onda

Nodalia's audio workstation: record, edit, sequence and mix, written in Rust with its own audio
engine. In early development; there is no release yet.

## What works today

- **Tracks:** audio, instrument and bus tracks, sends (pre or post fader), buses feeding buses, solo,
  mute, volume and pan, automation, markers and a loop.
- **Audio editing:** import WAV, AIFF and FLAC; move, trim, split, duplicate, fades, clip gain and
  reverse. Nothing rewrites the source file.
- **MIDI:** a piano roll (notes, lengths, velocity), quantise, MIDI file import and export.
- **Sound:** Onda's synthesiser, sampler and drum kit; utility, equaliser, compressor, limiter, gate,
  delay, reverb and saturator, with plug-in latency compensated between tracks.
- **Mixing and export:** a mixer with meters; export WAV, AIFF or FLAC (16, 24, 32 bit) and measure
  loudness (BS.1770: integrated, range, true peak).
- **Safety:** 200 steps of undo, autosave every minute with recovery, and files replaced only once
  complete.
- **Headless:** `onda-cli` runs every edit command, renders, converts and measures.

The app speaks English and Spanish, in light and dark, with Nodalia Design.

## What does not work yet

No third-party plug-ins (VST, CLAP, LV2), no time-stretching, no MIDI keyboard input, no
latency compensation for recording, and automation can only be edited from the command line.
Recording and playback have not been tried on real hardware yet. See [docs/gaps.md](docs/gaps.md) and
[ROADMAP.md](ROADMAP.md).

## Build

```bash
cargo run --release -p onda -- --demo
```

On Debian or Ubuntu: `apt install libasound2-dev pkg-config libxkbcommon-dev libwayland-dev libx11-dev`
to build, and `libxkbcommon-x11-0 libegl1` to run.

Licence: MIT OR Apache-2.0.
