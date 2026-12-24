# The neighbour network

A person has a name, `ana.yaya.tech`. Others call that name and are in her meeting, without
either learning the other's address and without any one computer in between knowing who talks to
whom. What passes things on are neighbours: a town hall, a school, a friend with a computer that
others can reach.

```
Bob ── neighbour ── neighbour ──┐
                                R ── R holds a line to Ana, and knows neither address
Ana ── neighbour ── neighbour ──┘
```

Each side goes through three neighbours; the third, `R`, is where the two ways meet. Between Bob
and Ana there are five.

## Who knows what

| | Bob's address | Ana's address | That Ana is called | That it is Bob | What is said |
|---|---|---|---|---|---|
| Bob's first neighbour | yes | no | no | no | no |
| the ones in the middle | no | no | no | no | no |
| `R` | no | no | her key | no | no |
| Ana's first neighbour | no | yes | no | no | no |
| the directory | that he uses the network | that she uses the network | that someone looked her up | no | no |
| Ana | no | | yes | if he says so | yes |

## Names

A name is a subdomain of `yaya.tech` and stands for a key. It belongs to the first who claims it;
only that key can change what it says. Claiming costs about a second of work, so that nobody takes
them all. No DNS question is ever asked, not for a name nor for a neighbour: the directory is
asked, through three neighbours. The names therefore cost nothing and need no DNS entry.

The directory could lie about whose key a name is. Three things stand against it:
- a program remembers the key a name had the first time and stops when it changes;
- the key has a short form of 24 letters (`meetcraft-node id`) to read to each other, or to put in
  a message; `--expect` goes on only if it matches;
- records are signed, so an old one can be withheld or repeated, not altered.

## How a call goes

1. Everyone fetches the list of neighbours from the directory. Whoever runs it lets each in by
   its key (`meetcraft-node allow`); without that, one person with a thousand computers would be most
   of the network.
2. Ana opens a way to two neighbours, `R1` and `R2`, and proves there that a key is hers. She signs a
   record saying "`ana` is this key, reach me at `R1`, `R2`" and gives it to the directory, through
   neighbours.
3. Bob looks up `ana` through neighbours, opens a way to `R1` and asks for her key. `R1` tells Ana;
   she comes back to `R1` on a new way, and `R1` joins the two.
4. On that line Bob and Ana do a handshake of their own. Bob knows it is Ana before he says who he is.
5. In it goes what the app and Ana's own MeetCraft server say to each other: signalling, sound,
   pictures. On Bob's computer her server is at a loopback address of its own (`127.x.y.z`, from
   her key), so the app needs to know nothing about any of this.

A **way** is a line in a line in a line: Bob does a handshake with the first neighbour, through it
one with the second, through that one with the third. Each takes off one layer and passes on what is
inside. The first neighbour is one of two that a program always starts with: were it another each
time, sooner or later one that spies would have its turn, and it is the one that sees the address.
The others are drawn anew for every call. No two are in the same `/24`. If there are too few
neighbours a call fails; it never goes through fewer.

## What it is made of

- Neighbour to neighbour line: `Noise_NK_25519_ChaChaPoly_BLAKE2s`. Person to person:
  `Noise_XK_25519_ChaChaPoly_BLAKE2s`. Signatures: Ed25519. The libraries are `snow` and
  `ed25519-dalek`; no cipher or handshake is our own. How they are put together is, and **nobody
  outside has reviewed it.**
- Frames are filled up to a few fixed sizes. Numbers are counted, not sent: a frame that is lost,
  repeated or altered ends the line.
- A neighbour connects only to other neighbours on the list. It is not a way out to the internet.
- A neighbour writes down nothing about lines. The directory keeps the names (`names.jsonl`).
- Whoever comes in through the network can join a meeting, not start one, and the meeting's
  passcode and waiting room still stand before them.

## Against whom it does not protect

- **Someone who sees both ends.** Whoever watches Bob's line and Ana's line at once (a provider they
  share, a state, the first neighbours of both if they work together) can match them by when and how
  much is sent. Three neighbours don't help, nor does the usual talk of volume: there is no cover
  traffic, and a video call is easy to recognise. Tor has the same limit.
- **A small network.** With five neighbours, guessing is easy and working together is likely.
  Hiding among others takes others.
- **Whoever runs the directory**, if they let in mostly neighbours of their own.
- **The provider sees that the network is used**, though not with whom.
- **What people say themselves:** a name typed in the meeting, a face, a voice.

It is not for someone whose freedom depends on it. That person should use Tor.

## Costs

- Everything goes six links instead of one, over TCP. On loopback that is not felt; over real
  distances it adds up, and a lost packet holds up what follows. **Not measured yet.**
- Each neighbour on a way carries the whole call: about 1 Mbit/s for a camera, 1.8 for a screen.

## Trying it

At the directory, and on three or more computers that others can reach:

```sh
meetcraft-node directory --public 203.0.113.5:7600        # prints --directory KEY@203.0.113.5:7600
meetcraft-node relay --public 198.51.100.7:7600 --directory KEY@203.0.113.5:7600   # prints its key
meetcraft-node allow <that key> "Municipality of …"       # at the directory
```

Then anyone:

```sh
meetcraft-node host ana --anyone --directory KEY@203.0.113.5:7600   # the app opens; New meeting, Copy link
meetcraft-node join 'yaya://ana.yaya.tech/j/…?pwd=…' --directory KEY@203.0.113.5:7600
```

For a network of one's own on private addresses the directory takes `--private-addresses`.

## Not there yet

- Joining from a browser: the page would have to do the handshakes itself, or whoever serves
  `ana.yaya.tech` would see who comes in.
- Datagrams between neighbours (QUIC) in place of TCP; cover traffic; more than one directory, so that
  none has to be trusted alone; a call that comes back by itself after a neighbour is lost.
- A limit on what a neighbour gives. Until then: a few calls each on an ordinary home line.
