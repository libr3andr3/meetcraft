# Study: Zoom Workplace for Linux (clean room)

Made with Craft Anything 0.7.0 (`craft-anything-cli`, project `study/zoom.cany`) on
2026-12-21, target: the installed Zoom Workplace 7.2.5.6661.

**Mode: clean room.** Nothing inside the program was read. Craft Anything's Deep mode
(decompiling, reading its files) was left off on purpose: Zoom's terms forbid it, and a free
reimplementation must not be derived from the original. On Linux, clean-room mode has no reader
for a native program's interface tree (that exists for macOS and Windows only), so what follows
is what a person sees: a picture of the home window, and behaviour known from using the product.

## What was observed
- **Home window:** a narrow rail down the left (Notes, Home, Chat, Apps, More; Settings at the
  bottom), four large square actions in the middle (New meeting, Join, Schedule, Share screen),
  and a right column with a clock card over the day's meetings, each with topic, time and host.
- **A meeting is addressed** by a number of 9 to 11 digits shown in groups, a passcode, and a link.
- **In a meeting (known behaviour):** tiles for everyone, a bar underneath (mute, video,
  participants, chat, share, reactions, raise hand, leave), side panes for participants and chat;
  hosts mute one or all, ask to unmute, remove, lock, and admit from a waiting room; the host
  role passes on when the host leaves.

## What MeetCraft takes from it
The shape of the experience, nothing else: the four actions, number + passcode + link, the bar,
the panes, the host's tools. Names, colours, icons, sounds and wording are MeetCraft's own; the
protocol is open standards (WebRTC, Opus), not Zoom's.
