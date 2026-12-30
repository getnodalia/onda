# Known gaps

Pick from the top. Each closed gap updates its row in [parity.md](parity.md).

| # | Gap | Effect today |
|---|---|---|
| 1 | Playback and recording never tried on a real sound card | device code may fail on real systems |
| 2 | A take is held in memory until stop | a crash while recording loses the take |
| 3 | No recording latency compensation; no device or buffer choice | overdubs land late |
| 4 | Automation can only be edited with `onda-cli` | the interface only draws volume automation |
| 5 | No multiple selection, clipboard, crossfades or comping | slow arranging |
| 6 | No time-stretch or pitch shift | loops do not follow the tempo |
| 7 | No third-party plug-ins | only the built-in instruments and effects |
| 8 | No MIDI input or controller mapping | notes are drawn with the mouse |
| 9 | Autosave of unsaved projects uses one file | two instances of Onda overwrite each other's copy |
| 10 | No stem export, metronome or count-in | |
| 11 | No app icon, accent colour or installers | |
| 12 | Global menu on Linux not verified on a desktop that shows it | |
