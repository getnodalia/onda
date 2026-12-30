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

- **Time** is integer ticks (15 360 000 per quarter) and integer samples; the tempo map converts
  between them without drift.
- **The project** is a plain model checked by `Project::validate` after loading and after every edit.
  The file is described in [project-format.md](project-format.md).
- **The engine** compiles a project into strips in dependency order (buses after what feeds them).
  Offline renders and the live callback run the same code, so what is heard is what is exported.
  Latency (the limiter's look-ahead) is compensated between paths and trimmed from renders.
- **Live playback:** the interface builds a new engine off the audio thread and sends it over a queue;
  the callback takes over the voices, effect tails and gains of the old one and returns it to be freed
  elsewhere. The callback never allocates, locks or does I/O.
- **The session** owns the project, its audio and 200 undo steps, and is the only way to change them.
  Each command is all or nothing.
- **The interface** is egui from Nodui; the timeline, mixer and piano roll are drawn with Nodui's own
  core (`nodui-kit-core`), which redraws only what changes.
