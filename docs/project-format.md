# The `.ond` project file

UTF-8 JSON, written whole and then renamed over the old file:

```json
{ "format": "onda-project", "version": 1, "project": { "name": "…", "sample_rate": 48000, … } }
```

- Imported audio is copied as 32-bit float WAV to `<name> Media/` beside the project; the file stores
  relative paths. Sources outside the project are never changed.
- While there are unsaved changes, `<name>.ond.autosave` holds them (work with no file yet goes to
  `untitled.ond.autosave` in the state folder). Saving removes it.
- A newer version or an unknown field is refused with an error rather than half read, and a file that
  breaks an invariant (see `crates/project/src/validate.rs`) does not load.
