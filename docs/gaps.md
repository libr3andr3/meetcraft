# Gaps, most serious first

The neighbour network has its own list, in `neighbour-network.md`.

1. **No echo cancellation or noise suppression.** With speakers and a microphone in the same
   room, others hear themselves. Headphones until it lands.
2. **On the plain port the app's signalling is plain text** (`ws`), and the passcode travels in it:
   trusted networks only. Through a public address (`--public-url`, a proxy with a real certificate)
   the app and browsers use TLS. A certificate the server signs for itself is refused by the app, and
   browsers warn about it.
   Media is UDP only, with no TURN or TCP fallback: a guest on a network that blocks UDP gets in
   but neither hears nor sees.
   Audio and video are encrypted to the server (DTLS-SRTP), **not end to end**: whoever runs
   the server could hear and see a meeting.
3. **Nobody has held a conversation over it yet.** Automated tests prove a tone and a picture
   cross a meeting; cameras, screen sharing, microphone switching and remote control were each
   run live on the development machine between two windows; sound has not been judged by ear.
4. **Remote control is powerful and young.** Whoever is given control can do anything the
   sharer can do inside what is shared (and, sharing the whole screen, on the whole screen).
   It is asked for and allowed each time, shown in a banner, and ends with the sharing; there
   is no "view only" lock, no clipboard, and keys follow the sharer's keyboard layout.
5. **Guests in a browser can't control or be controlled, see no waiting-room or host tools,
   and hear at most three people like everyone else.** The page was run in Chromium only
   (headless, with a made-up camera and microphone); Firefox and Safari, and phones, are untried.
6. **A room of one's own is as safe as its passcode**: the link doesn't change, so anyone who
   ever had it can come back. Use the waiting room, or a one-off meeting (`personal: false`).
5. **Linux and X11 only** for cameras, screens and control. Wayland needs the PipeWire portal;
   Windows and macOS need their own capture and input.
6. **Sound and picture are not locked together.** Each plays as soon as it can (sound about
   a tenth of a second mouth to ear on a local network, with 10 ms device buffers and a 40 ms
   cushion that catches up when it grows); there is no lip-sync between a person's two streams,
   and colours are still converted on the processor, not the graphics card.
6. **Screen sharing is 12 pictures a second, at most 1280 by 720**, shrunk by whole steps (a
   1920 by 1080 screen is sent at 960 by 540): text is soft. No sound of the computer.
7. **No bandwidth adaptation.** Cameras send 1 Mbit/s at 30 pictures a second and screens 1.8 Mbit/s whatever the
   path carries; no simulcast, so everyone gets the same picture size.
8. **Six pictures of others, three voices, first come.** No "who is speaking", no pinning, no
   paging through more people.
9. **No virtual background, no mirroring of your own picture, no camera preview before joining.**
10. **No NAT help beyond the server's own address** (no STUN/TURN): the server's media port
    (UDP) must be reachable; clients behind NAT are fine.
11. **No reconnection.** A dropped connection ends the meeting for that person.
12. **Nothing persists on the server**; scheduled meetings live only in the client that made
    them (and in the calendar file).
13. **English only**; no accessibility pass.
14. No recording, no single-instance handling; packages for Linux x86_64 only, unsigned.
