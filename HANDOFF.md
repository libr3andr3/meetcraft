# MeetCraft 0.1.0: start here

For whoever picks this up next, a person or an agent. MeetCraft is a self-hosted video-meeting
app in Rust, in the style of the ArtCraft "Craft" apps: a native window, a server you run
yourself, a page guests join on from a browser, and a CLI and MCP server over the same commands.
By yaya.tech, for the ArtCraft suite. MIT or Apache-2.0.

## What is in the bundle
- `packages/meetcraft-0.1.0-linux-x86_64.AppImage`: the app, one file; make it executable and run it.
- `packages/meetcraft-0.1.0-linux-x86_64.deb`: app, `meetcraft-cli`, `meetcraft-server`, menu entry.
- `packages/meetcraft-0.1.0-linux-x86_64.tar.gz`: the three programs alone.
- `packages/meetcraft-0.1.0-source.tar.gz` and `source/`: the same source, packed and unpacked.
- `packages/SHA256SUMS.txt`.

The programs need Linux on x86_64 with glibc 2.35 or newer (Ubuntu 22.04, Debian 12, Fedora 36).
There is no Windows, macOS or phone app; those people join in a browser.

## Try it in a minute
```sh
tar xzf packages/meetcraft-0.1.0-linux-x86_64.tar.gz && cd meetcraft-0.1.0-linux-x86_64
./meetcraft-server &      # this computer only: 127.0.0.1:7400
./meetcraft               # New meeting, Invite, Copy link
```
The app does nothing without a server: its address is in Settings (`127.0.0.1:7400` to begin
with). There is no public server built in. To hold meetings with people elsewhere, read "On the
internet" in `README.md`.

## Read, in this order
1. `AGENTS.md`: rules that are not negotiable, the layout, how to run and check things.
2. `docs/architecture.md`, `docs/gaps.md` (what is wrong or missing, worst first), `ROADMAP.md`.

## Decisions already made
- The client connects, the server hosts; they stay two programs and never mix.
- Everything a person can do is a command in `crates/engine/src/cmd.rs`.
- Open standards and free codecs (WebRTC, Opus, VP8). No joining Zoom meetings; clean room only.
- People who come through the public door join meetings and can't start them.
- An invitation never carries a private address once the server has a public one.
- MIT OR Apache-2.0, as the other Craft apps.

## Where it stands
- Works, with automated tests: meetings, chat, host tools, waiting room, scheduling with `.ics`,
  audio, video, invitations, the public door.
- Run by hand on one computer: screen sharing, remote control, changing devices.
- The public door ran behind a Caddy proxy with a relay for UDP; picture and sound crossed both
  ways with headless Chromium. Firefox, Safari and phones are untried.
- Next, by what hurts most: echo cancellation, `wss` for the app itself (today only browsers can
  join through a public address), a TCP/TURN fallback for networks that block UDP, reconnection.

## Before publishing
- The app's id is `tech.yaya.meetcraft` (yaya.tech is the publisher). Changing it later loses
  people's menu entries.
- `packaging/launcher-entry.toml` is the entry for the ArtCraft Launcher's catalog ("By yaya.tech",
  a community app like MailCraft and SolidCraft). The ArtCraft team adds it; it needs
  a GitHub release holding the files in `packages/` under the names they have.
- `packaging/build.sh` makes every file above; `MAINTAINER_EMAIL` sets the contact in the `.deb`.
- The packages are not signed.
