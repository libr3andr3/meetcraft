# AGENTS.md — MeetCraft

## Start here
- `README.md` (what it is), `ROADMAP.md` (direction), `docs/gaps.md` (ranked shortfalls),
  `docs/architecture.md` (how it fits together).

## Rules that are not negotiable
- **Clean room.** Public specs and observed behaviour only. Never read, decompile or adapt
  another meeting program's code or assets (Craft Anything stays in clean-room mode on such
  targets; `docs/study-zoom.md` records what was observed and how).
- **Everything from outside is hostile:** signalling messages, SDP, RTP, command and MCP params,
  settings files. `get()` instead of `[i]`, checked or saturating arithmetic, capped sizes and
  counts, bounded loops. No panic in non-test code. `unsafe` is forbidden in the workspace.
- **The server decides.** Roles and permissions are checked in `crates/proto/src/hub.rs`; a
  client's word about who it is or what it may do counts for nothing.
- **Nobody is unmuted from outside.** A host can mute and can ask; only the person unmutes.
- **Control of someone's computer is theirs to give.** Remote control is asked for, allowed by
  the sharer each time, visible while it lasts, and ends with the sharing. The sharer's side
  checks who a step comes from; never trust the controller or the server for that.
- **The client connects, the server hosts.** Keep them apart: nothing in `meetcraft` starts or
  embeds a server. (`meetcraft-node host` starts both, as separate programs.)
- **The neighbour network makes up no cryptography**: handshakes are Noise (`snow`), signatures
  Ed25519. A relay writes down nothing about who comes and goes, connects only to relays on the
  list, and a call never takes fewer hops than promised: it fails. No name is ever asked of the DNS.
- **No handwritten JavaScript, with one exception:** `apps/meetcraft-server/web/guest.html`, the
  page a browser joins on. Keep it one file, no libraries, nothing fetched from elsewhere; text
  from the meeting goes into the page with `textContent`, never as HTML. Test it with headless
  Chromium (`--use-fake-device-for-media-stream --use-fake-ui-for-media-stream
  --ignore-certificate-errors`, and `&auto=1&unmute=1&video=1&report=1` on the link: the page
  then joins by itself and says in the chat what it received) against `--audio listen|tone
  --video pattern` bots and their `video.seen` / `audio.heard`.
- **Every asset is original** (drawn in code: `crates/ui-egui/src/widgets.rs`), public domain or
  under an open licence. Free codecs only (Opus, VP8).

## Layout
| Layer | Crate | What |
|---|---|---|
| L1 | `model` | a meeting, people, chat, join links, invitations, iCalendar |
| L3 | `proto` | signalling messages; the server's rooms (`Hub`), no I/O |
| L4 | `engine` | the client `Session`, the **command registry**; no I/O (`HostRequest`) |
| host | `net` | sockets: a client's signalling link, the server's listener |
| host | `media` | Opus and VP8, devices, cameras, screens, the client's WebRTC media thread, the server's forwarding unit (`Sfu`) |
| host | `mesh` | the neighbour network: names, relays, circuits, calls (`docs/neighbour-network.md`) |
| L5 | `mcp` | MCP server over the commands |
| L6 | `ui-egui` | the window (swappable; nothing below depends on egui) |
| apps | `meetcraft`, `meetcraft-cli`, `meetcraft-server`, `meetcraft-node` | binaries |

- **Everything is a command:** user-visible behaviour is a `CommandSpec` in
  `crates/engine/src/cmd.rs` plus tests. A dialog only collects input, then runs a command.
- **The engine never does I/O.** It pushes `HostRequest`s; a host (`meetcraft-net`,
  `meetcraft-media`) carries them out and calls `Session::apply`.
- The window asks for things outside itself through `MeetUi::outward`; only the known suite apps
  are ever started, never through a shell (`apps/meetcraft/src/suite.rs`).

## Quality gates
Before every commit: `cargo fmt`, `cargo clippy --all-targets` (no warnings), `cargo test`.
`crates/media/tests/tone.rs` sends a tone through a real server on loopback: keep it green.
`hostile_params_never_panic` (engine) and `junk_never_panics` (proto) run every command and
message with junk.

## Running and looking at it
- **Judge speed and smoothness on `--release` only.** Our own crates build at `opt-level = 1` in
  debug; colour conversion and scaling are several times slower there.
- `cargo run -p meetcraft-server -- --bind 127.0.0.1:7400`
- `cargo run -p meetcraft -- --sample --panes` (no server needed); for UI work look at the
  result: run under `Xvfb :99` and `import -window root shot.png`, in light and `--dark`.
- `cargo run -p meetcraft-media --example devices` lists this computer's devices and takes
  pictures from the camera and the screen.
- `meetcraft --control 7521` opens a keyed localhost control channel (key in
  `<config>/meetcraft/control-key.7521`): `{"key":"…","command":"share.start","params":{}}`.
  Two windows on two `Xvfb` displays plus a `--video pattern` bot exercise everything.
- **Pictures of real people never go into `docs/`**: use `--video pattern` bots for screenshots.
- `meetcraft-cli session --new --audio tone` is a bot with a voice; `meetcraft-cli mcp` is the
  MCP server.
