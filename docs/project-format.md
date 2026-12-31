# The `.ond` project file

UTF-8 JSON, written whole and then renamed over the old file:

```json
{ "format": "onda-project", "version": 2, "project": { "name": "…", "sample_rate": 48000, … } }
```

- Imported audio is copied as 32-bit float WAV to `<name> Media/` beside the project; the file stores
  relative paths. Sources outside the project are never changed.
- While there are unsaved changes, `<name>.ond.autosave` holds them (work with no file yet goes to
  `untitled.ond.autosave` in the state folder). Saving removes it.
- A newer version is refused with an error rather than half read, and a file that breaks an
  invariant (see `crates/project/src/validate.rs`) does not load. Version 1 files still open.
- `layout` is the output format (`"2.0"`, `"5.1"`, `"7.1"`, `"5.1.2"`, `"5.1.4"`, `"7.1.2"`,
  `"7.1.4"`, `"7.1.6"`, `"9.1.4"`, `"9.1.6"`) and each track's `surround` holds `front` (-1 back,
  1 front), `height`, `width` and `lfe_db` (-96 and below is off). Both came with version 2 and
  default when absent, so version 1 projects open as stereo.
- Each track's `lanes` are its automation: a `target` (`volume`, `pan`, the surround settings, a
  `send` to a bus, a `param` of a device or an `instrument` setting) and `points` with `at` (ticks),
  `value`, `hold` and `curve` (-1 to 1, how the slide to the next point bends; absent is straight).
- A device's `kind` is one of Onda's effects or `clap:<plug-in id>`, with its settings keyed by the
  plug-in's parameter numbers. No file path is stored: the plug-in is found among those installed, and
  a project whose plug-in is missing opens, keeps the device and will not export.
- An instrument of kind `clap` names its plug-in in `plugin` (`clap:<plug-in id>`), with settings in
  `params` keyed the same way. A missing one behaves as a missing effect.
- Surround channels are in the order L R C LFE, rear surrounds, side surrounds, wides, then heights
  from front to back.
