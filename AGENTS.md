# Onda: instructions for agents

Engineering rules for every Nodalia repository: [getnodalia/foundation](https://github.com/getnodalia/foundation)
([engineering](https://github.com/getnodalia/foundation/blob/main/standards/engineering.md),
[CI](https://github.com/getnodalia/foundation/blob/main/standards/ci.md),
[security](https://github.com/getnodalia/foundation/blob/main/standards/security.md),
[dependencies and licences](https://github.com/getnodalia/foundation/blob/main/standards/dependencies.md),
[release](https://github.com/getnodalia/foundation/blob/main/standards/release.md),
[NDL](https://github.com/getnodalia/foundation/blob/main/standards/ndl.md)).

## What this is

Onda is Nodalia's audio workstation: record, edit, sequence, mix and export, written in Rust with its
own audio engine. The interface runs on Nodui (getnodalia/nodalia-ui) with `nodalia-theme`. The
product name is **Onda** in prose and in the interface; machine names are `onda`. App ID
`dev.danielmiguelt.Onda`, licence `MIT OR Apache-2.0`. Onda is its own app, written from scratch:
keep it that way. `README.md` says what runs today and `ROADMAP.md` what does not exist yet; planned
features are never described as existing.

## Architecture

| Path | Responsibility |
|---|---|
| `crates/time` | Ticks, tempo and signature maps, sample positions. Integers only |
| `crates/dsp` | Onda's processors: filters, dynamics, delay, reverb, resampling, FFT, loudness |
| `crates/media` | Own WAV/RF64, AIFF, FLAC and MIDI readers and writers |
| `crates/project` | The project model, its validation and the `.ond` file |
| `crates/engine` | The mixing graph: tracks, buses, sends, instruments, latency compensation, offline and live rendering |
| `crates/session` | Commands, undo, save, autosave and import. The app and the CLI edit only through it |
| `crates/assistant` | What the in-app assistant and MCP can do: the session's commands, without files or history |
| `crates/clap` | The CLAP ABI and a safe host wrapper. The only crate with `unsafe`; only the plug-in host loads it |
| `crates/plugins` | Finds plug-in files, and runs them as the engine's effects through the host process |
| `apps/onda-plugin-host` | The separate process that loads third-party plug-ins |
| `crates/io` | The sound card, through `cpal`. The only crate that knows a device exists |
| `crates/ui` | The egui interface with Nodui's core for the timeline, mixer and piano roll |
| `apps/onda`, `apps/onda-cli` | The desktop app and the headless command line |

More in [docs/architecture.md](docs/architecture.md). `cargo xtask layers` enforces which crate may
depend on which; a new crate needs a row in `xtask/src/main.rs`.

## Build and test

```bash
cargo xtask ci                                  # the gate: fmt, layers, assets, clippy, test, wasm
cargo run -p onda -- --demo                     # the app with the demo project
cargo run -p onda-cli -- demo /tmp/demo.ond    # headless
```

The `wasm` step needs `rustup target add wasm32-unknown-unknown`. Linux needs
`libasound2-dev libxkbcommon-dev libwayland-dev libx11-dev` to build and `libxkbcommon-x11-0 libegl1`
to run the app. Tests need no display, sound card or network.

To look at the interface with no display:
`xvfb-run -a cargo run -p onda -- --demo --size 1360x860 --screenshot shot.png`
(also `--dark`, `--lang es`, `--mixer`, `--roll`). Set `XDG_CONFIG_HOME` and `XDG_STATE_HOME` to
temporary folders for a clean profile.

## Rules

- **The audio thread never allocates, locks or does I/O.** `crates/engine/tests/no_alloc.rs` fails if
  it does. Anything large is built on another thread and swapped in.
- **Time is integers** (ticks and samples), never `f64` seconds in edit math.
- **The same project renders the same bits.** No wall clock or unseeded randomness in the engine.
- **Never lose work.** Files are written complete and then renamed; an autosave is removed only once
  its work is saved or the person gives it up.
- **Never crash.** No `unwrap`, `expect`, `panic!`, `todo!`, `unimplemented!` or `unreachable!` outside
  tests (workspace lints) and no `unsafe` outside `crates/clap`, whose blocks each say why they
  are sound. Third-party plug-in code never runs in the app's own process. Project, audio and MIDI files and command parameters are
  hostile: check sizes before allocating, use `get()` and checked arithmetic, return an error.
- **Everything is a command** (`crates/session/src/commands.rs`): the app and `onda-cli` share it, and
  a command that fails changes nothing.
- **All code and engines are Onda's own.** Never copy code from another DAW or an audio library;
  learn from specifications and papers and verify against independent tools (ffmpeg only as a test
  oracle, never shipped). External pieces are the toolkit, the operating system interfaces
  (`cpal`, `rfd`, `zbus` through `nodalia-global-menu`) and Nodalia's shared `nodalia-assistant`.
- **Strings** go through `Lang::tr` with their Spanish in the sorted table (a test enforces it).
  Colours come from `nodalia-theme` tokens.
- **Assets** get a row in `ATTRIBUTION.md` in the same change. New source files carry
  `// SPDX-License-Identifier: MIT OR Apache-2.0`.
- **Report only what ran.** Real playback and recording need a sound card; say when it was not tried.
- Commits: conventional commits (`feat:`, `fix:`, `refactor:`, `chore:`, `docs:`).

## NDL

`nodalia-theme` from getnodalia/nodalia-design and Nodui from getnodalia/nodalia-ui, both pinned by
`rev`; the egui crates and `winit` come from the same Nodui commit (`[patch.crates-io]`). Never copy
NDL here. NDL window controls are drawn on Linux only, unless the person picks the system's title
bar; macOS and Windows keep theirs. The hamburger menu holds Preferences, Keyboard shortcuts and
About; the light and dark choice lives in Preferences; on Linux the menu is exported over D-Bus. About
has no Contributors or Models tabs. Onda's accent is `Accent::Onda` and its icon comes from
`nodalia-app-icon`, with the style chosen in Preferences.

## Release

There are no releases yet and none is cut until the owner asks. When that happens, releases follow
Foundation's [release standard](https://github.com/getnodalia/foundation/blob/main/standards/release.md):
a version bump with `docs/release-notes/vX.Y.Z.md`, tagged and published by CI. Nobody pushes a tag
by hand. The packages are built by `packaging/<system>/` and `release-{linux,macos,windows}.yml`;
a pull request that touches the Linux or Windows packaging builds and tries those packages.

## Pull requests

A change is ready when `cargo xtask ci` passes, new behaviour has a test that fails without it, UI
changes come with a screenshot taken from the running app, and the docs that describe the behaviour
are updated. `main` changes only through pull requests.

## Parity and superiority directive

This repository follows Foundation's [parity and superiority directive](https://github.com/getnodalia/foundation/blob/main/standards/parity-directive.md): a pull request that implements, fixes or validates a feature updates the matching rows of this repository's parity matrix in the same PR ([schema](https://github.com/getnodalia/foundation/blob/main/standards/parity-matrix-schema.md)). The matrix in this repository is the source of truth: [docs/parity.md](docs/parity.md).
