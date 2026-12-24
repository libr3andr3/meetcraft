// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A client's media, on a thread of its own: the microphone out, the meeting in.

use crate::audio::{FRAME, Mixer, RATE, level_dbov};
use crate::video::{FrameStore, VideoKey};
use crate::vrecv::Incoming;
use crate::vsend::{VideoEvent, VideoIn, VideoSender};
use crate::{LISTEN_SLOTS, VIDEO_SLOTS, install_crypto};
use rusty_opus::{Application, OpusDecoder, OpusEncoder};
use std::collections::VecDeque;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use str0m::change::{SdpAnswer, SdpPendingOffer};
use str0m::media::{Direction, Frequency, KeyframeRequestKind, MediaKind, MediaTime, Mid};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc};

/// Where what this person says comes from.
#[derive(Clone)]
pub enum AudioIn {
    /// A microphone by the name the system gives it; empty: the default one.
    Device(String),
    /// A steady tone of so many hertz (for tests, and for telling that a line works).
    Tone(f32),
    Silence,
}

/// Where what this person hears goes.
#[derive(Clone)]
pub enum AudioOut {
    /// Speakers by the name the system gives them; empty: the default ones.
    Device(String),
    /// Kept in memory (for tests and for bots that listen).
    Capture(Arc<Mutex<Vec<f32>>>),
    Null,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaUp {
    /// The offer to send to the server.
    Offer(String),
    Connected,
    Failed(String),
    /// The camera or the shared screen stopped: there is none, or it was taken away.
    VideoFailed {
        screen: bool,
        why: String,
    },
}

enum Cmd {
    Answer(String),
    /// Start or stop the camera (`screen` false) or the shared screen.
    Video {
        screen: bool,
        input: Option<VideoIn>,
    },
    /// Other devices for the sound.
    Audio {
        input: AudioIn,
        output: AudioOut,
    },
}

struct Shared {
    muted: AtomicBool,
    stop: AtomicBool,
    /// How loud the microphone is now (dB below full scale; 127 is silence).
    mic_level: AtomicU8,
}

pub struct MediaClient {
    cmd: Sender<Cmd>,
    up: Receiver<MediaUp>,
    shared: Arc<Shared>,
    /// The latest picture of everything seen and sent.
    pub frames: FrameStore,
}

impl MediaClient {
    /// Start. `server` is the `host:port` of the signalling server: it tells which of this
    /// computer's addresses faces it. The offer comes back through `poll`.
    pub fn start(server: &str, input: AudioIn, output: AudioOut) -> MediaClient {
        let (cmd, cmd_rx) = channel();
        let (up_tx, up) = channel();
        let shared = Arc::new(Shared { muted: AtomicBool::new(true), stop: AtomicBool::new(false), mic_level: AtomicU8::new(127) });
        let (s, server) = (shared.clone(), server.to_string());
        let frames = FrameStore::default();
        let store = frames.clone();
        let spawned = std::thread::Builder::new().name("meetcraft-media".into()).spawn(move || {
            if let Err(e) = run(&server, input, output, &cmd_rx, &up_tx, &s, &store) {
                let _ = up_tx.send(MediaUp::Failed(e));
            }
        });
        if spawned.is_err() {
            shared.stop.store(true, Ordering::SeqCst);
        }
        MediaClient { cmd, up, shared, frames }
    }

    pub fn poll(&self) -> Option<MediaUp> {
        self.up.try_recv().ok()
    }

    /// The server's answer to the offer.
    pub fn answer(&self, sdp: String) {
        let _ = self.cmd.send(Cmd::Answer(sdp));
    }

    /// Start (`Some`) or stop the camera, or with `screen` the shared screen.
    pub fn video(&self, screen: bool, input: Option<VideoIn>) {
        let _ = self.cmd.send(Cmd::Video { screen, input });
    }

    /// Change the microphone and the speakers while the meeting goes on.
    pub fn audio_devices(&self, input: AudioIn, output: AudioOut) {
        let _ = self.cmd.send(Cmd::Audio { input, output });
    }

    pub fn set_muted(&self, muted: bool) {
        self.shared.muted.store(muted, Ordering::Relaxed);
    }

    pub fn mic_level(&self) -> u8 {
        self.shared.mic_level.load(Ordering::Relaxed)
    }
}

impl Drop for MediaClient {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
    }
}

/// The address of this computer that packets to `server` leave from.
fn local_ip_toward(server: &str) -> Result<IpAddr, String> {
    // A name alone is one behind TLS (`https://meet.example.org`); which port hardly matters here.
    let port_given = server.rsplit_once(':').is_some_and(|(_, p)| p.parse::<u16>().is_ok());
    let server = if port_given { server.to_string() } else { format!("{server}:443") };
    let target = server.to_socket_addrs().map_err(|e| format!("{server}: {e}"))?.next().ok_or_else(|| format!("{server}: no address"))?;
    let probe = UdpSocket::bind(if target.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }).map_err(|e| e.to_string())?;
    // Connecting a UDP socket sends nothing; it only asks the system for a route.
    probe.connect(target).map_err(|e| e.to_string())?;
    probe.local_addr().map(|a| a.ip()).map_err(|e| e.to_string())
}

/// What the microphone side gives: frames of `FRAME` samples when they are due.
enum Source {
    Tone { hz: f32, phase: f32, started: Instant, made: u64 },
    Silence { started: Instant, made: u64 },
    Queue(Arc<Mutex<VecDeque<f32>>>),
}

impl Source {
    fn next(&mut self, frame: &mut [f32; FRAME]) -> bool {
        match self {
            Source::Tone { hz, phase, started, made } => {
                if !due(*started, *made) {
                    return false;
                }
                *made += 1;
                for s in frame.iter_mut() {
                    *s = 0.3 * phase.sin();
                    *phase = (*phase + std::f32::consts::TAU * *hz / RATE as f32) % std::f32::consts::TAU;
                }
                true
            }
            Source::Silence { started, made } => {
                if !due(*started, *made) {
                    return false;
                }
                *made += 1;
                frame.fill(0.0);
                true
            }
            Source::Queue(q) => {
                let mut q = q.lock().unwrap_or_else(|e| e.into_inner());
                if q.len() < FRAME {
                    return false;
                }
                for s in frame.iter_mut() {
                    *s = q.pop_front().unwrap_or(0.0);
                }
                true
            }
        }
    }
}

fn due(started: Instant, made: u64) -> bool {
    started.elapsed().as_micros() as u64 >= made * 20_000
}

#[cfg(feature = "devices")]
type Stream = Option<cpal::Stream>;
#[cfg(not(feature = "devices"))]
type Stream = Option<()>;

fn open_input(input: AudioIn, up: &Sender<MediaUp>) -> (Source, Stream) {
    let silence = || Source::Silence { started: Instant::now(), made: 0 };
    match input {
        AudioIn::Tone(hz) => (Source::Tone { hz, phase: 0.0, started: Instant::now(), made: 0 }, None),
        AudioIn::Silence => (silence(), None),
        #[cfg(feature = "devices")]
        AudioIn::Device(name) => {
            let q = Arc::new(Mutex::new(VecDeque::new()));
            match crate::devices::microphone(&name, q.clone()) {
                Ok(stream) => (Source::Queue(q), Some(stream)),
                Err(e) => {
                    let _ = up.send(MediaUp::Failed(format!("No microphone: {e}")));
                    (silence(), None)
                }
            }
        }
        #[cfg(not(feature = "devices"))]
        AudioIn::Device(_) => {
            let _ = up;
            (silence(), None)
        }
    }
}

fn open_output(output: AudioOut, mixer: &Arc<Mutex<Mixer>>, up: &Sender<MediaUp>) -> (Option<Arc<Mutex<Vec<f32>>>>, Stream) {
    match output {
        AudioOut::Capture(c) => (Some(c), None),
        AudioOut::Null => (None, None),
        #[cfg(feature = "devices")]
        AudioOut::Device(name) => match crate::devices::speakers(&name, mixer.clone()) {
            Ok(stream) => (None, Some(stream)),
            Err(e) => {
                let _ = up.send(MediaUp::Failed(format!("No speakers: {e}")));
                (None, None)
            }
        },
        #[cfg(not(feature = "devices"))]
        AudioOut::Device(_) => {
            let _ = (mixer, up);
            (None, None)
        }
    }
}

fn run(
    server: &str,
    input: AudioIn,
    output: AudioOut,
    cmd: &Receiver<Cmd>,
    up: &Sender<MediaUp>,
    shared: &Shared,
    store: &FrameStore,
) -> Result<(), String> {
    install_crypto();
    let ip = local_ip_toward(server)?;
    let socket = UdpSocket::bind(SocketAddr::new(ip, 0)).map_err(|e| format!("No UDP port for media: {e}"))?;
    let local = socket.local_addr().map_err(|e| e.to_string())?;
    let mut rtc = Rtc::builder().clear_codecs().enable_opus(true, false).enable_vp8(true).build(Instant::now());
    rtc.add_local_candidate(Candidate::host(local, "udp").map_err(|e| e.to_string())?);
    let mut change = rtc.sdp_api();
    let mic = change.add_media(MediaKind::Audio, Direction::SendOnly, None, None, None);
    let slots: Vec<Mid> = (0..LISTEN_SLOTS).map(|_| change.add_media(MediaKind::Audio, Direction::RecvOnly, None, None, None)).collect();
    // Pictures: the camera, the shared screen, and the lines on which others are seen.
    let camera_mid = change.add_media(MediaKind::Video, Direction::SendOnly, None, None, None);
    let screen_mid = change.add_media(MediaKind::Video, Direction::SendOnly, None, None, None);
    let vslots: Vec<Mid> = (0..VIDEO_SLOTS).map(|_| change.add_media(MediaKind::Video, Direction::RecvOnly, None, None, None)).collect();
    let (offer, pending) = change.apply().ok_or("No offer could be made.")?;
    let mut pending: Option<SdpPendingOffer> = Some(pending);
    let _ = up.send(MediaUp::Offer(offer.to_sdp_string()));

    let mixer = Arc::new(Mutex::new(Mixer::new(LISTEN_SLOTS)));
    // The devices live as long as these do.
    let (mut source, mut _in_stream) = open_input(input, up);
    let (mut capture, mut _out_stream) = open_output(output, &mixer, up);

    // Pictures: senders on threads of their own, one thread decoding what arrives.
    let (vtx, vrx) = channel::<VideoEvent>();
    let (dtx, drx) = channel::<Incoming>();
    let (ktx, krx) = channel::<usize>();
    let decode_store = store.clone();
    std::thread::Builder::new()
        .name("meetcraft-decode".into())
        .spawn(move || crate::vrecv::run(VIDEO_SLOTS, &drx, &decode_store, &ktx))
        .map_err(|e| e.to_string())?;
    let (mut camera_sender, mut screen_sender): (Option<VideoSender>, Option<VideoSender>) = (None, None);
    let mut asked_key = [Instant::now() - Duration::from_secs(5); VIDEO_SLOTS];

    let mut encoder = OpusEncoder::new(RATE as i32, 1, Application::Voip).map_err(|e| format!("{e:?}"))?;
    encoder.bitrate_bps = 32_000;
    encoder.use_inband_fec = true;
    encoder.packet_loss_perc = 10;
    let mut decoders: Vec<OpusDecoder> = Vec::new();
    for _ in 0..LISTEN_SLOTS {
        decoders.push(OpusDecoder::new(RATE as i32, 1).map_err(|e| format!("{e:?}"))?);
    }
    let (mut frame, mut packet, mut pcm) = ([0.0f32; FRAME], [0u8; 1500], vec![0.0f32; FRAME * 6]);
    let mut rtp_time: u64 = 0;
    let (mut connected, mut was_muted) = (false, true);
    let (capture_started, mut captured) = (Instant::now(), 0u64);
    let mut buf = vec![0u8; 2000];
    let started = Instant::now();

    while !shared.stop.load(Ordering::SeqCst) && rtc.is_alive() {
        loop {
            match cmd.try_recv() {
                Ok(Cmd::Answer(sdp)) => {
                    let answer = SdpAnswer::from_sdp_string(&sdp).map_err(|e| format!("The server's media answer was not understood: {e}"))?;
                    if let Some(p) = pending.take() {
                        rtc.sdp_api().accept_answer(p, answer).map_err(|e| format!("The server's media answer was refused: {e}"))?;
                    }
                }
                Ok(Cmd::Video { screen, input }) => {
                    let sender = input.map(|i| crate::vsend::start(screen, i, store.clone(), vtx.clone()));
                    if screen { screen_sender = sender } else { camera_sender = sender }
                }
                Ok(Cmd::Audio { input, output }) => {
                    // The old devices are let go before the new ones are opened.
                    (_in_stream, _out_stream) = (None, None);
                    (source, _in_stream) = open_input(input, up);
                    (capture, _out_stream) = open_output(output, &mixer, up);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
        }
        // Pictures that were encoded since the last turn.
        while let Ok(event) = vrx.try_recv() {
            match event {
                VideoEvent::Frame { screen, data, rtp_time } => {
                    if !connected {
                        continue;
                    }
                    let Some(writer) = rtc.writer(if screen { screen_mid } else { camera_mid }) else { continue };
                    let Some(pt) = writer.payload_params().next().map(|p| p.pt()) else { continue };
                    let _ = writer.write(pt, Instant::now(), MediaTime::new(rtp_time, Frequency::NINETY_KHZ), data);
                }
                VideoEvent::Failed { screen, why } => {
                    if screen {
                        screen_sender = None
                    } else {
                        camera_sender = None
                    }
                    let _ = up.send(MediaUp::VideoFailed { screen, why });
                }
            }
        }
        // Lines whose decoder is stuck until a keyframe: ask, at most once a second each.
        while let Ok(line) = krx.try_recv() {
            if let (Some(mid), Some(last)) = (vslots.get(line), asked_key.get_mut(line))
                && last.elapsed() > Duration::from_secs(1)
                && let Some(mut writer) = rtc.writer(*mid)
            {
                *last = Instant::now();
                let _ = writer.request_keyframe(None, KeyframeRequestKind::Pli);
            }
        }
        if !connected && started.elapsed() > Duration::from_secs(20) {
            return Err("Audio couldn't connect to the server (UDP may be blocked).".into());
        }

        // The microphone: every frame that is due.
        while source.next(&mut frame) {
            rtp_time += FRAME as u64;
            let level = level_dbov(&frame);
            shared.mic_level.store(level, Ordering::Relaxed);
            let muted = shared.muted.load(Ordering::Relaxed);
            if muted || !connected {
                was_muted = true;
                continue;
            }
            let Ok(len) = encoder.encode(&frame, FRAME, &mut packet) else { continue };
            let Some(writer) = rtc.writer(mic) else { continue };
            let Some(pt) = writer.payload_params().next().map(|p| p.pt()) else { continue };
            let data: Vec<u8> = packet.get(..len).unwrap_or(&[]).to_vec();
            let _ = writer.audio_level(-(level.min(127) as i8), level < 55).start_of_talkspurt(was_muted).write(
                pt,
                Instant::now(),
                MediaTime::new(rtp_time, Frequency::FORTY_EIGHT_KHZ),
                data,
            );
            was_muted = false;
        }

        // What a test or a bot listens to: as many samples as time has passed.
        if let Some(c) = &capture {
            let want = capture_started.elapsed().as_micros() as u64 * u64::from(RATE) / 1_000_000;
            if want > captured + FRAME as u64 {
                let n = ((want - captured) as usize).min(RATE as usize);
                let mut out = vec![0.0f32; n];
                mixer.lock().unwrap_or_else(|e| e.into_inner()).pull(&mut out);
                let mut c = c.lock().unwrap_or_else(|e| e.into_inner());
                c.extend_from_slice(&out);
                // A bot that never reads doesn't grow without end: a minute is kept.
                let most = RATE as usize * 60;
                if c.len() > most {
                    let extra = c.len() - most;
                    c.drain(..extra);
                }
                captured += n as u64;
            }
        }

        // The connection: send what it wants sent, take what it has for us.
        let timeout = loop {
            match rtc.poll_output().map_err(|e| e.to_string())? {
                Output::Timeout(t) => break t,
                Output::Transmit(t) => {
                    let _ = socket.send_to(&t.contents, t.destination);
                }
                Output::Event(Event::Connected) => {
                    connected = true;
                    let _ = up.send(MediaUp::Connected);
                }
                Output::Event(Event::IceConnectionStateChange(IceConnectionState::Disconnected)) => {
                    return Err("The audio connection was lost.".into());
                }
                Output::Event(Event::KeyframeRequest(req)) => {
                    let sender = if req.mid == camera_mid {
                        &camera_sender
                    } else if req.mid == screen_mid {
                        &screen_sender
                    } else {
                        &None
                    };
                    if let Some(s) = sender {
                        s.keyframe.store(true, Ordering::SeqCst);
                    }
                }
                Output::Event(Event::MediaData(d)) => {
                    if let Some(line) = vslots.iter().position(|m| *m == d.mid) {
                        let _ = dtx.send(Incoming { line, data: d.data, contiguous: d.contiguous });
                    } else if let Some(i) = slots.iter().position(|m| *m == d.mid)
                        && let Some(dec) = decoders.get_mut(i)
                    {
                        if !d.contiguous {
                            // Something was lost before this packet: let the decoder smooth it over.
                            if let Ok(n) = dec.decode(&[], FRAME, &mut pcm) {
                                mixer.lock().unwrap_or_else(|e| e.into_inner()).push(i, pcm.get(..n).unwrap_or(&[]));
                            }
                        }
                        if let Ok(n) = dec.decode(&d.data, FRAME * 6, &mut pcm) {
                            mixer.lock().unwrap_or_else(|e| e.into_inner()).push(i, pcm.get(..n).unwrap_or(&[]));
                        }
                    }
                }
                Output::Event(_) => {}
            }
        };
        let wait = timeout.saturating_duration_since(Instant::now()).clamp(Duration::from_millis(1), Duration::from_millis(5));
        socket.set_read_timeout(Some(wait)).map_err(|e| e.to_string())?;
        buf.resize(2000, 0);
        if let Ok((n, source_addr)) = socket.recv_from(&mut buf)
            && let Some(Ok(contents)) = buf.get(..n).map(|b| b.try_into())
        {
            let input = Input::Receive(Instant::now(), Receive { proto: Protocol::Udp, source: source_addr, destination: local, contents });
            if rtc.accepts(&input) {
                rtc.handle_input(input).map_err(|e| e.to_string())?;
            }
        }
        rtc.handle_input(Input::Timeout(Instant::now())).map_err(|e| e.to_string())?;
    }
    rtc.disconnect();
    store.remove(VideoKey::Mine { screen: false });
    store.remove(VideoKey::Mine { screen: true });
    Ok(())
}
