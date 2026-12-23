# Architecture

```
            window (ui-egui)      CLI / JSON lines      MCP
                    \                  |                /
                     +------ commands (engine) --------+
                                   |
                         Session  (engine, no I/O)
                         |  HostRequest      ^ apply(ServerMsg)
                         v                   |
          net::Host (WebSocket)      media::MediaLink (WebRTC thread)
                         |                   |
   ======================|===================|======================
                         v                   v
          net::serve + proto::Hub      media::Sfu (UDP)
               meetcraft-server
```

- **Signalling** is JSON text over a WebSocket, protocol version 1 (`crates/proto/src/msg.rs`).
  The server's side is `Hub`, a state machine: one message in, a list of `(connection, message)`
  out. Sockets, clock and randomness belong to the host around it (`crates/net/src/server.rs`),
  which also limits message size (256 KiB) and rate (30 a second).
- **Media.** A client's offer never changes: one line it speaks on and three it listens on
  (`LISTEN_SLOTS`); two lines it sends pictures on (camera, shared screen) and six it receives
  them on (`VIDEO_SLOTS`). Nothing is renegotiated when people come and go, and the server
  never decodes anything. Audio: the forwarding unit puts each talker onto a free listening line
  of everyone else. Video: each client says whose picture it wants on which line
  (`ClientMsg::Watch`), so it always knows what a line shows; the unit forwards from the next
  keyframe on (it asks the source for one) and passes viewers' keyframe requests back.
  Timestamps are rewritten so that a line stays continuous when its source changes.
- **Pictures on the client.** A thread per sent stream captures (`camera.rs`, `screen.rs`),
  shows the owner their own picture and encodes VP8 (`vsend.rs`); one thread decodes every
  received line (`vrecv.rs`); the media thread only moves packets. The latest picture of each
  stream sits in a `FrameStore`; `MediaLink::frames` hands them to the window with whose they are.
- **Devices** are chosen by name in the settings (`microphone`, `speaker`, `camera`), found
  through the sound server when there is one (`devices.rs`); `MediaLink` reopens them when the
  choice changes.
- **Remote control** is three things: commands (`control.request`, `control.answer`,
  `control.input`, `control.stop`), messages the server only carries between two people of the
  same meeting (`ControlAction`), and an injector on the sharer's side (`screen.rs`, XTest).
  The sharer's own `Session` is the gate: steps count only from the one person it granted, only
  while sharing; positions are fractions of what is shared.
- **The door for browsers.** `net::serve_with_web` listens a second time, with TLS
  (`rustls`), and answers three things there: the guest page (`apps/meetcraft-server/web/guest.html`,
  compiled into the server), `/j/<number>` (the same page), and the WebSocket upgrade, which is
  the same signalling the app speaks. The page is a participant like any other: it makes the
  same fixed offer (1+3 audio lines, 2+6 video lines) with the browser's own WebRTC, and says
  whose picture it wants with `Watch`. A WebSocket whose `Origin` is another site is refused;
  a browser at the plain door is redirected, only ever to `/` or `/j/<digits>?pwd=<alphanumerics>`.
  The certificate is self-signed for the address the server is reached at and kept in
  `<state>/meetcraft/` so that a browser's exception keeps holding.
- **The public door.** With `--public-url` a proxy does the TLS (`WebTls::Proxy`) and passes on to
  the plain port. `X-Forwarded-For`, which the proxy must set, marks who is from outside: they get
  the page, may join and may not `Create`. Media: people from outside are given `--public-ip`,
  people who came straight are given the address they reached, so theirs doesn't take the detour.
- **A room of one's own.** `Create` may name its meeting number (ten digits, with a passcode of
  six or more, refused while in use); the app makes one number and passcode at first start and
  keeps them in its settings.
- **Commands.** `crates/engine/src/cmd.rs` is the whole surface: id, label, group, shortcut,
  parameters, `enabled`, `run`. The window's buttons, the CLI and MCP all call `Session::run`.
- **Suite.** `apps/meetcraft/src/suite.rs` knows the Craft apps by program name, finds the
  installed ones on `PATH`, and starts them with arguments (a `.ics` file or a `mailto:` link for
  MailCraft). Nothing else is ever started.
