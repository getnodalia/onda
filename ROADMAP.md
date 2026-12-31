# Roadmap

Goal: a professional audio workstation at the level of Ableton Live, Logic Pro, Pro Tools, FL Studio
and REAPER, with every engine written by Nodalia. Where it stands, feature by feature:
[docs/parity.md](docs/parity.md). What is missing: [docs/gaps.md](docs/gaps.md).

A complete digital audio workstation, and then further: a full mixer, automation, MIDI, surround up
to 9.1.6, notation, video, VST3, CLAP and AU plug-ins, and scripting with AI.

Where each of those stands:

| Goal | State |
|---|---|
| Full mixer | tracks, buses, sends, inserts and meters work; groups, VCAs and control-room routing are missing |
| Surround up to 9.1.6 | mixing, placement, meters and export work; never heard on surround hardware |
| Automation | every track control, with curves; no master lane in the interface, no recording of knob moves |
| MIDI | piano roll and files work; no keyboard input or controllers |
| Notation | a score of every instrument track and MusicXML export; no editing on the page, printing, voices, dynamics or lyrics |
| Scripting and AI | scripts of commands, an MCP server and an assistant in the app; no programming language, and no real provider tried |
| CLAP, VST3, AU | CLAP effects and instruments in the app and the command line, each in its own process; no plug-in state or plug-in windows; VST3 and AU not started |
| Video | not started |

Next, in this order:

1. **Plug-ins:** plug-in windows and presets, with their saved state; then VST3 (after a licence review) and AU (needs macOS).
2. **Trust on real hardware:** playback and recording on Linux, macOS and Windows; record to disk;
   compensate the recording latency; choose devices and buffer size.
3. **Editing and time:** crossfades, takes, comping, warp markers, groups, MIDI keyboard input.
4. **Automation, the rest:** a lane for the master, recording knob moves while playing.
5. **Notation, the rest:** editing on the page, two voices, printing, dynamics and lyrics.
6. **Video:** a video track that stays in sync, with Nodalia's own decoders.
7. **Loop-based work:** a session view for launching clips.
8. **Scripting, the rest:** loops and conditions in scripts, and tools that listen to the mix.

No release is planned until the owner asks for one.
