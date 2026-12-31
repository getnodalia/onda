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
| Scripting and AI | every edit is a command in `onda-cli`; no script language, MCP server or assistant yet |
| CLAP, VST3, AU | not started |
| Video | not started |

Next, in this order:

1. **Scripting and AI:** scripts over the command set, an MCP server and an assistant in the app.
2. **Plug-ins:** CLAP in a separate process; then VST3 (after a licence review) and AU (needs macOS).
3. **Trust on real hardware:** playback and recording on Linux, macOS and Windows; record to disk;
   compensate the recording latency; choose devices and buffer size.
4. **Editing and time:** crossfades, takes, comping, warp markers, groups, MIDI keyboard input.
5. **Automation, the rest:** a lane for the master, recording knob moves while playing.
6. **Notation, the rest:** editing on the page, two voices, printing, dynamics and lyrics.
7. **Video:** a video track that stays in sync, with Nodalia's own decoders.
8. **Loop-based work:** a session view for launching clips.

No release is planned until the owner asks for one.
