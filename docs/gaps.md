# Known gaps

Pick from the top. Each closed gap updates its row in [parity.md](parity.md).

| # | Gap | Effect today |
|---|---|---|
| 1 | Playback and recording never tried on a real sound card | device code may fail on real systems |
| 2 | A take stops at 1 GiB of samples | a longer recording than 46 minutes of stereo at 48 kHz is cut there, and says so |
| 3 | No recording latency compensation; no device or buffer choice | overdubs land late |
| 4 | No master lane in the interface, no recording of knob moves | a fade-out of the whole mix needs `onda-cli` |
| 5 | No crossfades, takes or comping | overdubs need manual editing |
| 6 | Time-stretch rewrites the audio; no warp markers | loops do not follow the tempo |
| 7 | Plug-ins are CLAP only, with no plug-in windows or preset loading, and their own state is not saved | settings are lists of sliders; what only a plug-in's window can do (load a preset or a sample) cannot be done |
| 8 | No MIDI input or controller mapping | notes are drawn with the mouse |
| 9 | Autosave of unsaved projects uses one file | two instances of Onda overwrite each other's copy |
| 10 | No metronome count-in | takes start without a lead-in |
| 11 | The macOS and Windows installers never tried by hand, nothing signed, no in-app update check; on macOS a project double-clicked in Finder does not open | systems warn before the first start; new versions have to be downloaded by hand |
| 12 | Global menu on Linux not verified on a desktop that shows it | |
| 13 | The interface has no automated tests of its gestures | a regression in drag or selection shows only by hand |
| 14 | Surround never heard on real hardware; immersive channel order on multichannel devices is not mapped per speaker | speakers may need patching by hand |
| 15 | Effects on surround buses and the master run on channel pairs without linking | a compressor can shift the image |
| 16 | The score is read only: no editing on the page, voices, printing, dynamics or lyrics | parts are finished in a score editor through MusicXML |
| 17 | Scripts have no loops or conditions; the assistant cannot hear the mix beyond its loudness; no real provider tried | repetitive work is written out step by step |
| 18 | No video track | music cannot be cut to picture |
