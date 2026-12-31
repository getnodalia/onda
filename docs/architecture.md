# Architecture

```
apps/onda, apps/onda-cli
        │
crates/ui ── crates/io (cpal)
        │            │
crates/session       │
        │            │
crates/engine ───────┘
   │      │      │
 dsp    media  project ── time
```

`crates/notation` (on `time` alone) is used by the session and the interface. `crates/assistant` (on
`session` and `nodalia-assistant`) is used by the interface and the command line.

- **Time** is integer ticks (15 360 000 per quarter) and integer samples; the tempo map converts
  between them without drift.
- **Recording** goes from the capture callback through a lock-free ring to a thread that writes a
  WAV file and keeps its header current. The file is locked while the take runs and removed once
  the autosave holds its audio; one found unlocked at start was cut short and is offered back.
- **The project** is a plain model checked by `Project::validate` after loading and after every edit.
  The file is described in [project-format.md](project-format.md).
- **The engine** compiles a project into strips in dependency order (buses after what feeds them).
  Offline renders and the live callback run the same code, so what is heard is what is exported.
  Latency (the limiter's look-ahead) is compensated between paths and trimmed from renders.
- **Live playback:** the interface builds a new engine off the audio thread and sends it over a queue;
  the callback takes over the voices, effect tails and gains of the old one and returns it to be freed
  elsewhere. The callback never allocates, locks or does I/O.
- **Notation** turns notes on the timeline into bars, staves and note values (quantised, with
  ties, beams, key and spelling) and writes MusicXML. The app lays the same model out on a page and
  draws it with Nodui; no music font is used.
- **Third-party plug-ins** load only in `onda-plugin-host`, a separate process, through `crates/clap`.
  `crates/plugins` starts it for each file, waits with a time limit and reads its report, so a crash or
  a hang costs one entry in the list. Several files are asked at once, and each answer is kept in the
  user's cache folder with the file's size and date, so later starts ask only what changed; a new
  build of the host, or "Scan again", asks everything.
- **Plug-ins on tracks:** the engine knows them only through its `Externals` trait, which
  `crates/plugins` implements with one host process for each device and pair of channels, spoken to
  over a local socket with a one-time token. Offline, the renderer waits for each block. Live, the
  audio thread only moves samples through lock-free queues that a worker thread serves, 2048 samples
  behind (made up by delay compensation); a plug-in that crashes or stops answering is bypassed. A
  project names a plug-in by its identifier, never by a file path. An instrument plug-in is a
  `Player`: it takes each block's notes with their offsets, so a note starts on its own sample.
- **Scripts and agents:** a script is a list of session commands run as one change. `assistant` gives
  the same commands, and a few read-only questions, to the in-app assistant and to MCP clients. File
  and history commands are refused to both.
- **The session** owns the project, its audio and 200 undo steps, and is the only way to change them.
  Each command is all or nothing.
- **The interface** is egui from Nodui; the timeline, mixer, piano roll and score are drawn with Nodui's own
  core (`nodui-kit-core`), which redraws only what changes.
