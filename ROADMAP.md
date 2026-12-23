# Roadmap

**Stage: 0.1, an early working slice.** People meet with audio, video, screen sharing,
remote control, chat and host tools; the window, the CLI and MCP drive the same commands.

The work is in two tracks that are kept apart.

## The client (now)
1. **Echo cancellation and noise suppression.**
2. **Who is speaking**, pinning, paging through many people, a preview before joining,
   mirroring and backgrounds.
3. **Sharper, smoother screen sharing** (full size, only what changed), the computer's sound,
   Wayland through the PipeWire portal.
4. **Bandwidth adaptation and simulcast.**
5. **Suite**: present a DeckCraft deck or a WordCraft, GridCraft or PdfCraft document into a
   meeting; notes into NoteCraft; MailCraft opens `meetcraft://` links and shows "Join" on
   invitations.
6. **Recording** to free formats, transcripts, captions.
7. Windows, macOS, phones.

## The service (later)
1. **TLS for the app's own signalling** (`wss`), and accounts, so that a meeting has an owner
   and can be started from anywhere. (The browser door with a real certificate, behind a proxy,
   is built: `--public-url`.)
2. **One shared server many people use** ("everything works by default"): the public
   instance, on our own machines or a rented one, and the same program for anyone who hosts
   their own. People on a private overlay network reach it there.
3. **End-to-end encryption** (SFrame keyed by MLS), so that the server forwards what it can't
   hear or see: the point of a shared server nobody has to trust.
4. The **browser guest** grown up: remote control, host tools, more browsers; later the Rust
   client compiled for the browser in place of the handwritten page.
5. STUN/TURN, several servers for one meeting, limits and abuse handling.

## Interoperability
MeetCraft does not join Zoom meetings: that protocol is closed and its terms forbid taking it
apart. Bridges go through open doors instead: SIP/H.323 room systems and dial-in numbers.
