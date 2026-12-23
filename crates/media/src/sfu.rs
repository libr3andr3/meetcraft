// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The server's forwarding unit. It never decodes anything: what someone says goes, as it came,
//! onto a free listening line of everyone else in the same meeting.

use crate::install_crypto;
use meetcraft_model::ParticipantId;
use meetcraft_net::MediaHook;
use meetcraft_proto::ConnId;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};
use str0m::change::SdpOffer;
use str0m::media::{Direction, Frequency, KeyframeRequestKind, MediaData, MediaKind, MediaTime, Mid};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc};

enum Cmd {
    Offer { conn: ConnId, meeting: String, who: ParticipantId, sdp: String, addr: SocketAddr, reply: Sender<Result<String, String>> },
    Watch { conn: ConnId, lines: Vec<Option<(ParticipantId, bool)>> },
    Gone(ConnId),
}

pub struct Sfu {
    cmd: Mutex<Sender<Cmd>>,
    /// The address clients send media to.
    pub addr: SocketAddr,
}

/// A line on which a client listens.
struct Slot {
    mid: Mid,
    source: Option<ConnId>,
    last: Instant,
    in_base: u64,
    out_base: u64,
    last_out: u64,
}

/// A line on which a client sees someone: their camera, or (`screen`) what they share.
struct VideoSlot {
    mid: Mid,
    source: Option<(ConnId, bool)>,
    /// Nothing is sent on until the source's next keyframe.
    wait_key: bool,
    asked: Instant,
    in_base: u64,
    out_base: u64,
    last_out: u64,
    fresh: bool,
}

struct Peer {
    conn: ConnId,
    meeting: String,
    #[allow(dead_code)]
    who: ParticipantId,
    rtc: Rtc,
    /// The address this client was told to send media to.
    addr: SocketAddr,
    /// The line this client speaks on.
    mic: Option<Mid>,
    slots: Vec<Slot>,
    /// The lines this client sends pictures on: the camera first, then the shared screen.
    video_in: Vec<Mid>,
    video_slots: Vec<VideoSlot>,
}

impl Sfu {
    /// Open the media port on `bind`; `public_ip` is the address clients reach it at.
    pub fn start(bind: &str, public_ip: IpAddr) -> Result<Sfu, String> {
        install_crypto();
        let socket = UdpSocket::bind(bind).map_err(|e| format!("{bind} (media): {e}"))?;
        let port = socket.local_addr().map_err(|e| e.to_string())?.port();
        let addr = SocketAddr::new(public_ip, port);
        let (tx, rx) = channel();
        std::thread::Builder::new().name("meetcraft-sfu".into()).spawn(move || run(&socket, &rx)).map_err(|e| e.to_string())?;
        Ok(Sfu { cmd: Mutex::new(tx), addr })
    }

    fn send(&self, cmd: Cmd) {
        let _ = self.cmd.lock().unwrap_or_else(|e| e.into_inner()).send(cmd);
    }
}

impl MediaHook for Sfu {
    fn offer(&self, conn: ConnId, meeting: &str, who: ParticipantId, sdp: &str, direct: Option<IpAddr>) -> Result<String, String> {
        let addr = direct.map_or(self.addr, |ip| SocketAddr::new(ip, self.addr.port()));
        let (reply, answer) = channel();
        self.send(Cmd::Offer { conn, meeting: meeting.to_string(), who, sdp: sdp.to_string(), addr, reply });
        answer.recv_timeout(Duration::from_secs(5)).map_err(|_| "The media unit didn't answer.".to_string())?
    }

    fn watch(&self, conn: ConnId, lines: Vec<Option<(ParticipantId, bool)>>) {
        self.send(Cmd::Watch { conn, lines });
    }

    fn gone(&self, conn: ConnId) {
        self.send(Cmd::Gone(conn));
    }
}

fn accept(conn: ConnId, meeting: String, who: ParticipantId, sdp: &str, addr: SocketAddr) -> Result<(Peer, String), String> {
    let offer = SdpOffer::from_sdp_string(sdp).map_err(|e| format!("The media offer was not understood: {e}"))?;
    let mut rtc = Rtc::builder().set_ice_lite(true).clear_codecs().enable_opus(true, false).enable_vp8(true).build(Instant::now());
    rtc.add_local_candidate(Candidate::host(addr, "udp").map_err(|e| e.to_string())?);
    let answer = rtc.sdp_api().accept_offer(offer).map_err(|e| format!("The media offer was refused: {e}"))?;
    Ok((Peer { conn, meeting, who, rtc, addr, mic: None, slots: Vec::new(), video_in: Vec::new(), video_slots: Vec::new() }, answer.to_sdp_string()))
}

fn run(socket: &UdpSocket, cmds: &Receiver<Cmd>) {
    let mut peers: Vec<Peer> = Vec::new();
    let mut buf = vec![0u8; 2000];
    loop {
        loop {
            match cmds.try_recv() {
                Ok(Cmd::Offer { conn, meeting, who, sdp, addr, reply }) => {
                    // Someone who offers again starts afresh.
                    peers.retain(|p| p.conn != conn);
                    let result =
                        if peers.len() >= 2000 { Err("The media unit is full.".to_string()) } else { accept(conn, meeting, who, &sdp, addr) };
                    let _ = reply.send(result.map(|(peer, answer)| {
                        peers.push(peer);
                        answer
                    }));
                }
                Ok(Cmd::Watch { conn, lines }) => {
                    let Some(meeting) = peers.iter().find(|p| p.conn == conn).map(|p| p.meeting.clone()) else { continue };
                    // Who is meant, by their connection; only people of the same meeting.
                    let wanted: Vec<Option<(ConnId, bool)>> = lines
                        .iter()
                        .map(|l| {
                            l.and_then(|(who, screen)| {
                                peers.iter().find(|p| p.meeting == meeting && p.who == who && p.conn != conn).map(|p| (p.conn, screen))
                            })
                        })
                        .collect();
                    let mut ask = Vec::new();
                    if let Some(p) = peers.iter_mut().find(|p| p.conn == conn) {
                        for (i, slot) in p.video_slots.iter_mut().enumerate() {
                            let source = wanted.get(i).copied().flatten();
                            if slot.source != source {
                                slot.source = source;
                                slot.wait_key = true;
                                slot.fresh = true;
                                slot.asked = Instant::now();
                                ask.extend(source);
                            }
                        }
                    }
                    for (source, screen) in ask {
                        ask_keyframe(&mut peers, source, screen);
                    }
                }
                Ok(Cmd::Gone(conn)) => {
                    peers.retain(|p| p.conn != conn);
                    for p in &mut peers {
                        for s in p.slots.iter_mut().filter(|s| s.source == Some(conn)) {
                            s.source = None;
                        }
                        for s in p.video_slots.iter_mut().filter(|s| s.source.is_some_and(|(c, _)| c == conn)) {
                            s.source = None;
                        }
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        peers.retain(|p| p.rtc.is_alive());

        let mut timeout = Instant::now() + Duration::from_millis(50);
        let mut heard: Vec<(ConnId, MediaData)> = Vec::new();
        let mut seen: Vec<(ConnId, bool, MediaData)> = Vec::new();
        let mut wanted_keys: Vec<(ConnId, bool)> = Vec::new();
        for p in &mut peers {
            loop {
                match p.rtc.poll_output() {
                    Ok(Output::Timeout(t)) => {
                        timeout = timeout.min(t);
                        break;
                    }
                    Ok(Output::Transmit(t)) => {
                        let _ = socket.send_to(&t.contents, t.destination);
                    }
                    Ok(Output::Event(Event::MediaAdded(m))) if m.kind == MediaKind::Audio => match m.direction {
                        Direction::RecvOnly | Direction::SendRecv if p.mic.is_none() => p.mic = Some(m.mid),
                        Direction::SendOnly => {
                            p.slots.push(Slot { mid: m.mid, source: None, last: Instant::now(), in_base: 0, out_base: 0, last_out: 0 })
                        }
                        _ => {}
                    },
                    Ok(Output::Event(Event::MediaAdded(m))) if m.kind == MediaKind::Video => match m.direction {
                        Direction::RecvOnly if p.video_in.len() < 2 => p.video_in.push(m.mid),
                        Direction::SendOnly if p.video_slots.len() < 32 => p.video_slots.push(VideoSlot {
                            mid: m.mid,
                            source: None,
                            wait_key: true,
                            asked: Instant::now(),
                            in_base: 0,
                            out_base: 0,
                            last_out: 0,
                            fresh: true,
                        }),
                        _ => {}
                    },
                    Ok(Output::Event(Event::MediaData(d))) => {
                        if Some(d.mid) == p.mic {
                            heard.push((p.conn, d));
                        } else if let Some(i) = p.video_in.iter().position(|m| *m == d.mid) {
                            seen.push((p.conn, i == 1, d));
                        }
                    }
                    // A viewer lost something: its source is asked for a keyframe.
                    Ok(Output::Event(Event::KeyframeRequest(req))) => {
                        if let Some(source) = p.video_slots.iter().find(|s| s.mid == req.mid).and_then(|s| s.source) {
                            wanted_keys.push(source);
                        }
                    }
                    Ok(Output::Event(Event::IceConnectionStateChange(IceConnectionState::Disconnected))) => {
                        p.rtc.disconnect();
                        break;
                    }
                    Ok(Output::Event(_)) => {}
                    Err(e) => {
                        log::warn!("media of connection {}: {e}", p.conn);
                        p.rtc.disconnect();
                        break;
                    }
                }
            }
        }
        let busy = !heard.is_empty() || !seen.is_empty();
        for (from, data) in heard {
            let Some(meeting) = peers.iter().find(|p| p.conn == from).map(|p| p.meeting.clone()) else { continue };
            for p in peers.iter_mut().filter(|p| p.conn != from && p.meeting == meeting) {
                forward(p, from, &data);
            }
        }
        for (from, screen, data) in seen {
            // A VP8 frame says in its first bit whether it stands on its own.
            let is_key = data.data.first().is_some_and(|b| b & 1 == 0);
            for p in peers.iter_mut().filter(|p| p.conn != from) {
                for slot in p.video_slots.iter_mut().filter(|s| s.source == Some((from, screen))) {
                    if slot.wait_key && !is_key {
                        if slot.asked.elapsed() > Duration::from_secs(1) {
                            slot.asked = Instant::now();
                            wanted_keys.push((from, screen));
                        }
                        continue;
                    }
                    slot.wait_key = false;
                    let time_in = data.time.numer();
                    if slot.fresh {
                        slot.fresh = false;
                        slot.in_base = time_in;
                        slot.out_base = slot.last_out + 9000;
                    }
                    let time_out = slot.out_base.wrapping_add(time_in.wrapping_sub(slot.in_base));
                    slot.last_out = time_out;
                    let Some(writer) = p.rtc.writer(slot.mid) else { continue };
                    let Some(pt) = writer.match_params(data.params) else { continue };
                    let _ = writer.write(pt, data.network_time, MediaTime::new(time_out, Frequency::NINETY_KHZ), data.data.clone());
                }
            }
        }
        wanted_keys.sort_unstable();
        wanted_keys.dedup();
        for (source, screen) in wanted_keys {
            ask_keyframe(&mut peers, source, screen);
        }
        if busy {
            continue; // what was just written wants sending
        }

        let wait = timeout.saturating_duration_since(Instant::now()).clamp(Duration::from_millis(1), Duration::from_millis(50));
        if socket.set_read_timeout(Some(wait)).is_err() {
            return;
        }
        buf.resize(2000, 0);
        if let Ok((n, source)) = socket.recv_from(&mut buf)
            && let Some(Ok(contents)) = buf.get(..n).map(|b| b.try_into())
        {
            let now = Instant::now();
            // Whose it is doesn't hang on where it was sent; that is filled in after.
            let mut input = Input::Receive(now, Receive { proto: Protocol::Udp, source, destination: source, contents });
            if let Some(p) = peers.iter_mut().find(|p| p.rtc.accepts(&input)) {
                // To the address this client was given, though a relay may have changed it on the way.
                if let Input::Receive(_, r) = &mut input {
                    r.destination = p.addr;
                }
                if p.rtc.handle_input(input).is_err() {
                    p.rtc.disconnect();
                }
            }
        }
        let now = Instant::now();
        for p in &mut peers {
            if p.rtc.is_alive() && p.rtc.handle_input(Input::Timeout(now)).is_err() {
                p.rtc.disconnect();
            }
        }
    }
}

/// Ask someone's client for a keyframe of its camera or its shared screen.
fn ask_keyframe(peers: &mut [Peer], source: ConnId, screen: bool) {
    if let Some(p) = peers.iter_mut().find(|p| p.conn == source)
        && let Some(mid) = p.video_in.get(usize::from(screen)).copied()
        && let Some(mut writer) = p.rtc.writer(mid)
    {
        let _ = writer.request_keyframe(None, KeyframeRequestKind::Pli);
    }
}

/// Put one packet of `from` onto a listening line of `to`: the line `from` already has, or one
/// that has been quiet for a moment. With more talkers than lines, the latest ones aren't heard.
fn forward(to: &mut Peer, from: ConnId, data: &MediaData) {
    let now = Instant::now();
    let index = to
        .slots
        .iter()
        .position(|s| s.source == Some(from))
        .or_else(|| to.slots.iter().position(|s| s.source.is_none() || now.duration_since(s.last) > Duration::from_millis(1500)));
    let Some(slot) = index.and_then(|i| to.slots.get_mut(i)) else { return };
    let time_in = data.time.numer();
    if slot.source != Some(from) {
        // Another voice on this line: its clock carries on from where the last one stopped.
        slot.source = Some(from);
        slot.in_base = time_in;
        slot.out_base = slot.last_out + 960 * 5;
    }
    slot.last = now;
    let time_out = slot.out_base.wrapping_add(time_in.wrapping_sub(slot.in_base));
    slot.last_out = time_out;
    let Some(writer) = to.rtc.writer(slot.mid) else { return };
    let Some(pt) = writer.match_params(data.params) else { return };
    let writer = match (data.ext_vals.audio_level, data.ext_vals.voice_activity) {
        (Some(level), Some(voice)) => writer.audio_level(level, voice),
        _ => writer,
    };
    let _ = writer.write(pt, data.network_time, MediaTime::new(time_out, Frequency::FORTY_EIGHT_KHZ), data.data.clone());
}
