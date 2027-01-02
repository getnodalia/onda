# Onda

Nodalia's audio workstation: record, edit, sequence and mix, written in Rust with its own audio
engine. Download the [latest release](https://github.com/getnodalia/onda/releases/latest).

[**Onda 0.2.0**](docs/release-notes/v0.2.0.md) · From Home, open a recent project, import audio or MIDI, or try the demo. Opening an .ond file takes you straight to the editor.

## Home and language in this branch

Start a project at 48 kHz, 44.1 kHz or 96 kHz from the Creator Home sheets. Open a recent
project, import audio or MIDI, or open the demo from the tray. Use **Back to editor** to
return to a session without replacing it. The recent project menu changes only the list.

**Preferences → Language → System** follows the first English or Spanish entry in the
desktop's preferred languages and falls back to English. A saved language overrides System.
Use `--lang es` or `--lang en` to override it at launch.

## What works today

- **Tracks:** audio, instrument and bus tracks, sends (pre or post fader), buses feeding buses, solo,
  mute, volume and pan, markers and a loop.
- **Automation:** every control of a track (volume, pan, surround position, sends, instrument and
  effect settings) has a lane: pick it in the inspector, draw points, and Alt and drag a slide to
  bend it. Frequencies and times slide by ratio.
- **Arranging:** pointer, pencil, knife, eraser and mute tools; multiple selection, copy and paste,
  grid snapping.
- **Audio editing:** import WAV, AIFF and FLAC; move, trim, split, duplicate, fades, clip gain,
  reverse, normalise, time-stretch and pitch shift. Nothing rewrites the source file.
- **MIDI:** a piano roll (notes, lengths, velocity), quantise, MIDI file import and export.
- **Notation:** every instrument track as a score, engraved by Onda (clefs, key, rests, ties, beams,
  triplets, drum notation), and export to MusicXML for score editors. Notes are written to a
  sixteenth or eighth-triplet grid; the score is edited through the piano roll.
- **Sound:** Onda's synthesiser, FM synthesiser, sampler and drum kit; utility, equaliser,
  compressor, limiter, gate, delay, reverb, saturator, chorus, phaser, auto filter, tremolo and bit
  crusher, edited with knobs in a device rack, with plug-in latency compensated between tracks.
- **Mixing and export:** a mixer with inserts, sends and meters; a metronome; export WAV, AIFF or
  FLAC (16, 24, 32 bit), one file per track (stems), and measure loudness (BS.1770: integrated,
  range, true peak).
- **Surround:** mix in 5.1, 7.1 and immersive formats up to 9.1.6: place each track in the room,
  send to the LFE, meter every speaker, export surround WAV or a stereo fold-down.
- **Safety:** 200 steps of undo, autosave every minute with recovery, and files replaced only once
  complete. A take is written to disk while it is recorded: if Onda closes in the middle of one,
  the next start offers it back.
- **Scripts:** File > Run script runs a list of commands from a JSON file as one change, and
  `onda-cli script song.ond steps.json` does the same with no window. If a step fails, nothing
  changes.
- **AI assistant and agents:** an assistant panel (your own provider and key) reads the project and
  edits it through the same commands, one undo step per request. Agents that speak MCP can do the
  same: `onda --mcp` on the open window, once allowed in Preferences, or `onda-cli mcp song.ond`
  with no window. Neither can open, save over or delete files of their choosing.
- **CLAP effects and instruments:** Onda finds the installed CLAP plug-ins when it opens. Add an
  effect from the browser or the device rack, or play an instrument track with a plug-in
  instrument; search and move their settings, automate them; playback and exports go through them.
  `onda-cli` does the same with no window (`onda-cli plugins` lists them). What each file holds is
  remembered, so only new or changed files are read at start; Preferences has "Scan again", and
  `onda-cli plugins --rescan` does the same. Each one runs in a
  process of its own: one that crashes is bypassed while playing and fails an export, and never
  takes Onda with it. Saved plug-in state and the plug-ins' own windows are not there, and they have
  not been heard on real hardware.
- **Headless:** `onda-cli` runs every edit command, renders, converts and measures.

The app speaks English and Spanish, in light and dark, with Nodalia Design.

## What does not work yet

No saved plug-in state or plug-in windows (CLAP only; VST3, AU
and LV2 not at all), no video, no warping to the tempo, no MIDI keyboard input, no latency compensation for recording, and the
master's automation can only be written from the command line. A score cannot be edited on the page,
printed or given dynamics, lyrics or voices. A script is a list of commands, with no loops or
conditions, and the assistant has not been tried against a real provider. Surround has not been heard on surround hardware.
Recording and playback have not been tried on real hardware yet. See [docs/gaps.md](docs/gaps.md) and
[ROADMAP.md](ROADMAP.md).

## Build

```bash
cargo build --release -p onda-plugin-host   # once, to use plug-ins
cargo run --release -p onda -- --demo
```

On Debian or Ubuntu: `apt install libasound2-dev pkg-config libxkbcommon-dev libwayland-dev libx11-dev`
to build, and `libxkbcommon-x11-0 libegl1` to run.

The installers (AppImage, `.deb`, `.rpm` and tarball for Linux, DMG for macOS, MSI and portable zip
for Windows) are on the [releases page](https://github.com/getnodalia/onda/releases). They are
made by the scripts in `packaging/` and the release workflows.

Licence: MIT OR Apache-2.0.
