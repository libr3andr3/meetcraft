# MeetCraft

*By [yaya.tech](https://yaya.tech), a community app for the ArtCraft suite.*

Free meetings. A native, Rust video-meeting app in the style of the Craft apps: the same layered
crates, the same "everything is a command" engine, the same egui front end, a CLI and an MCP
server over the same commands. Self-hosted: the server is one small program you run yourself.

![The home screen](docs/images/home.png)
![In a meeting](docs/images/meeting.png)

![Cameras in a meeting](docs/images/video.png)

**Status: an early working slice (0.1.0), not a product yet.** See [ROADMAP.md](ROADMAP.md) and
[docs/gaps.md](docs/gaps.md) for what is missing; the big ones are echo cancellation,
a fallback for networks that block UDP and end-to-end encryption.

The client and the server are two programs. The client (`meetcraft`) only ever *connects* to a
server, whose address is in Settings; hosting one (`meetcraft-server`) is a separate matter.

## What works today

- **Meetings:** start one, join by link or by number and passcode, leave, end for all. A
  meeting has a ten-digit number, a passcode and a link (`meetcraft://host:port/j/<id>?pwd=…`).
- **Audio:** Opus over WebRTC (ICE, DTLS, SRTP); mute and unmute. Up to three people are heard
  at once. No echo cancellation yet: use headphones.
- **Devices:** choose the microphone, the speakers and the camera by the names the system
  gives them, in Settings or from the arrows beside the Mute and Video buttons, also in the
  middle of a meeting; a level meter shows what the microphone hears.
- **Video:** cameras (Video4Linux, MJPEG or YUYV) as VP8 over WebRTC; up to six pictures of
  other people at once; your own picture in your tile.
- **Screen sharing:** the whole screen or one window (X11); what is shared takes the stage and
  everyone lines up above it.
- **Remote control:** someone watching a shared screen asks; the person sharing allows or
  not; then the watcher's pointer and keys work in what is shared, until either side stops it or
  the sharing ends.
- **Guests in a browser:** the server serves a join page over HTTPS; a link like
  `https://host:7443/j/<number>?pwd=…` puts someone in the meeting with camera, microphone,
  screen sharing, chat and raised hand, with nothing installed. Typing the server's plain
  address into a browser leads there too.
- **A room of your own:** your meetings keep one number and passcode, so a link sent once keeps
  working; a guest who arrives early waits on the page and is let in when the meeting starts.
- **People:** participant list, raise hand, reactions, rename; host and co-hosts mute one or
  all, ask to unmute, lower hands, remove, lock the meeting, run a waiting room, hand over hosting.
- **Chat:** to everyone or to one person.
- **Scheduling:** a meeting for later gets its own link and a calendar file (`.ics`).
- **The suite:** the Apps page finds the Craft apps on this computer; a scheduled meeting is
  handed to MailCraft's calendar, an invitation to a new MailCraft message.
- **Agents and scripts:** `meetcraft-cli session` (JSON lines) and `meetcraft-cli mcp` (MCP) take
  part in meetings, with a tone or the microphone as voice and colour bars or the camera as face;
  `meetcraft --control PORT` lets a script run commands in the open window.

## Install

Linux, x86_64, Ubuntu 22.04 or anything as new: the AppImage (the app), the `.deb` (app, command
line and server) or the `.tar.gz` (the programs alone). `packaging/build.sh` makes them all.

## Build and try it

Rust 1.95 or newer, a C compiler, and ALSA's headers (`libasound2-dev`).

```sh
cargo run -p meetcraft-server                       # 127.0.0.1:7400, media on UDP 7401, browsers on https 7443
cargo run -p meetcraft -- --name Ada                # the window; "New meeting"
cargo run -p meetcraft -- --name Bob --join 'meetcraft://127.0.0.1:7400/j/…?pwd=…'
cargo run -p meetcraft -- --sample --panes          # the interface with made-up people, no server
cargo run -p meetcraft-cli -- commands              # every command
```

For people on other computers, bind the server to an address they reach
(`--bind 192.168.1.20:7400`). For people anywhere, see "On the internet" below. On a private
network, invitations carry a browser link; the certificate is one the
server signs for itself, so a browser warns once ("not private": Advanced, Proceed). The app's own
signalling to a server's plain port (`meetcraft://`) is not encrypted, so keep that to networks you trust;
through a public address (below) it is.

## On the internet

```sh
meetcraft-server --bind 0.0.0.0:7400 --public-url https://meet.example.org --public-ip 203.0.113.5
```

A TLS proxy (Caddy, say) holds the name and its certificate and passes requests on to port 7400,
setting `X-Forwarded-For` itself; UDP 7401 of the public address is relayed to this computer.
Every invitation, copied link and calendar file then carries the public address. People who come
through it **join** meetings and can't start them, from a browser or from the app (which takes the
same `https://` link and checks the certificate); starting one takes reaching port 7400 directly,
so keep that port on a private network.

## Through neighbours

A meeting can also be reached by a person's name (`ana.yaya.tech`) through computers of neighbours,
none of which knows who talks to whom, with no DNS and no open port at home:

```sh
meetcraft-node host ana --anyone
meetcraft-node join 'yaya://ana.yaya.tech/j/…?pwd=…'
```

It is young, has not been reviewed by anyone outside, and needs a directory and at least three
neighbours, none of which are run by anyone yet. What it protects against and what it doesn't:
[docs/neighbour-network.md](docs/neighbour-network.md).

## Principles

- **Clean room.** Built from public specifications (WebRTC, RFC 6716 Opus, RFC 5545 iCalendar)
  and from watching how meeting programs behave, never from anyone's code or assets. Every icon
  is drawn in code.
- **Everything is a command.** One registry behind the window, the shortcuts, the CLI and MCP.
- **Never crash.** Everything from a connection is hostile: sizes capped, permissions checked on
  the server, no panics in non-test code.
- **Rust only**, free codecs only (Opus, VP8), both in pure Rust. One exception: the guest page is a single handwritten HTML file with its script, until the client itself builds for the browser.

## Licence

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option (`MIT OR Apache-2.0`), like the
other Craft apps; contributions are taken under the same two. The programs contain other people's work under their own free licences:
`THIRD-PARTY-LICENCES.txt`, made by `packaging/licences.py`, goes with every package.
