// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A server: a listener, a thread per connection, one `Hub` behind a lock.

use meetcraft_model::ParticipantId;
use meetcraft_proto::{ClientMsg, ConnId, ErrorCode, Hub, Limits, MAX_MESSAGE_BYTES, Out, ServerMsg, decode_client, encode};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tungstenite::Message;
use tungstenite::protocol::{Role, WebSocket, WebSocketConfig};

/// The media side of a server, told who is where so that it can forward their audio and video.
pub trait MediaHook: Send + Sync + 'static {
    /// A WebRTC offer from someone in a meeting; the answer, or why not. `direct` is the address
    /// of this computer that they reached it at, when they did so without the public door.
    fn offer(&self, conn: ConnId, meeting: &str, who: ParticipantId, sdp: &str, direct: Option<IpAddr>) -> Result<String, String>;
    /// Whose picture someone wants on each of their video lines: `(person, their screen?)`.
    fn watch(&self, _conn: ConnId, _lines: Vec<Option<(ParticipantId, bool)>>) {}
    /// Someone is no longer in a meeting (left, removed, ended, disconnected).
    fn gone(&self, conn: ConnId);
}

/// A server that carries no media.
pub struct NoMedia;

impl MediaHook for NoMedia {
    fn offer(&self, _: ConnId, _: &str, _: ParticipantId, _: &str, _: Option<IpAddr>) -> Result<String, String> {
        Err("This server carries no media.".into())
    }
    fn gone(&self, _: ConnId) {}
}

/// Connections at once, and at once from one address. Loopback is exempt from the second: a proxy
/// or a neighbour node on this computer speaks for many people.
const MAX_CONNECTIONS: usize = 4096;
const MAX_PER_ADDRESS: usize = 64;
/// How long someone has to say what they want, TLS included.
const HANDSHAKE: Duration = Duration::from_secs(10);
/// Messages waiting for someone who doesn't read them; past this they are cut off.
const MAX_QUEUED: usize = 1024;
/// Wrong passcodes on one connection, and from one address within `WRONG_WINDOW`.
const MAX_WRONG: u32 = 10;
const MAX_WRONG_PER_ADDRESS: u32 = 40;
const WRONG_WINDOW: Duration = Duration::from_secs(600);

/// Who is connected from where, and who has been guessing passcodes.
#[derive(Default)]
struct Gate {
    total: usize,
    from: HashMap<IpAddr, usize>,
    wrong: HashMap<IpAddr, (u32, Instant)>,
}

/// A place taken at the gate, given back when dropped.
struct Pass {
    shared: Arc<Shared>,
    /// Counted against this address (`None`: against the total alone).
    ip: Option<IpAddr>,
    counts_total: bool,
}

impl Pass {
    fn take(shared: &Arc<Shared>, ip: IpAddr, counts_total: bool) -> Option<Pass> {
        let ip = Some(ip.to_canonical()).filter(|ip| !ip.is_loopback());
        let mut gate = lock(&shared.gate);
        if counts_total && gate.total >= MAX_CONNECTIONS {
            return None;
        }
        if let Some(ip) = ip {
            let n = gate.from.entry(ip).or_insert(0);
            if *n >= MAX_PER_ADDRESS {
                return None;
            }
            *n += 1;
        }
        if counts_total {
            gate.total += 1;
        }
        Some(Pass { shared: shared.clone(), ip, counts_total })
    }
}

impl Drop for Pass {
    fn drop(&mut self) {
        let mut gate = lock(&self.shared.gate);
        if self.counts_total {
            gate.total = gate.total.saturating_sub(1);
        }
        if let Some(ip) = self.ip
            && let Some(n) = gate.from.get_mut(&ip)
        {
            *n = n.saturating_sub(1);
            if *n == 0 {
                gate.from.remove(&ip);
            }
        }
    }
}

impl Gate {
    fn may_try(&self, ip: IpAddr) -> bool {
        self.wrong.get(&ip).is_none_or(|(n, since)| *n < MAX_WRONG_PER_ADDRESS || since.elapsed() > WRONG_WINDOW)
    }
    fn guessed_wrong(&mut self, ip: IpAddr) {
        if ip.is_loopback() {
            return;
        }
        if self.wrong.len() >= 10_000 {
            self.wrong.retain(|_, (_, since)| since.elapsed() <= WRONG_WINDOW);
        }
        let e = self.wrong.entry(ip).or_insert((0, Instant::now()));
        if e.1.elapsed() > WRONG_WINDOW {
            *e = (0, Instant::now());
        }
        e.0 = e.0.saturating_add(1);
    }
}

/// A socket that gives up at a moment, however slowly the bytes drip in, until `armed` is off.
struct Timed {
    tcp: TcpStream,
    until: Instant,
    armed: Arc<AtomicBool>,
}

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.armed.load(Ordering::Relaxed) {
            let left = self.until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            self.tcp.set_read_timeout(Some(left))?;
        }
        self.tcp.read(buf)
    }
}

impl Write for Timed {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.tcp.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.tcp.flush()
    }
}

struct Shared {
    hub: Mutex<Hub>,
    conns: Mutex<HashMap<ConnId, SyncSender<ServerMsg>>>,
    gate: Mutex<Gate>,
    media: Arc<dyn MediaHook>,
    stop: AtomicBool,
    next: AtomicU64,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic elsewhere must not take every meeting down with it.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct ServerHandle {
    pub addr: SocketAddr,
    shared: Arc<Shared>,
}

impl ServerHandle {
    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::SeqCst);
    }
    /// Open a door of its own on `bind` for people who come through the neighbour network. They
    /// join meetings and don't start them; invitations lead to `base_url` (`yaya://ana.yaya.tech`).
    pub fn open_to_neighbours(&self, bind: &str, base_url: &str) -> Result<SocketAddr, String> {
        let listener = TcpListener::bind(bind).map_err(|e| format!("{bind} (neighbours): {e}"))?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        lock(&self.shared.hub).set_web(Some(base_url.to_string()));
        listen(self.shared.clone(), listener, Some(Door { base_url: base_url.to_string(), page: "", tls: None, proxied: false, outside: true }))?;
        Ok(addr)
    }
    pub fn meetings(&self) -> usize {
        lock(&self.shared.hub).meeting_count()
    }
}

/// The door for browsers: a page and the same signalling, over TLS.
pub struct Web {
    /// What people type or click: `https://host:port`.
    pub base_url: String,
    /// The page a browser is given.
    pub page: &'static str,
    pub tls: WebTls,
}

/// Who does the TLS of the door for browsers.
pub enum WebTls {
    /// This server, on a port of its own (`bind`), with this certificate and key (DER).
    Own { bind: String, cert_der: Vec<u8>, key_der: Vec<u8> },
    /// A proxy in front, with the public name and its certificate. It passes requests on to the
    /// plain port and must set `X-Forwarded-For` itself: whoever comes with that header is from
    /// outside, may join meetings, and may not start them.
    Proxy,
}

/// A certificate this server signs for itself, for the names and addresses it is reached at:
/// `(certificate, key)`, DER. Browsers warn about it once; it encrypts all the same.
pub fn self_signed(names: Vec<String>) -> Result<(Vec<u8>, Vec<u8>), String> {
    let made = rcgen::generate_simple_self_signed(names).map_err(|e| e.to_string())?;
    Ok((made.cert.der().to_vec(), made.signing_key.serialize_der()))
}

fn tls_config(cert_der: &[u8], key_der: &[u8]) -> Result<Arc<rustls::ServerConfig>, String> {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    // Marked deprecated only for lacking post-quantum key exchange, which browsers don't need here.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(cert_der.to_vec())], PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_der.to_vec())))
        .map_err(|e| format!("The certificate can't be used: {e}"))?;
    Ok(Arc::new(config))
}

/// What a connection is for a browser, when there is a door for them.
#[derive(Clone)]
struct Door {
    base_url: String,
    page: &'static str,
    tls: Option<Arc<rustls::ServerConfig>>,
    /// A proxy in front speaks for people from outside.
    proxied: bool,
    /// Whoever comes in here is from outside, whatever they say: the door of the neighbour
    /// network. No pages are given out at it.
    outside: bool,
}

fn listen(shared: Arc<Shared>, listener: TcpListener, door: Option<Door>) -> Result<(), String> {
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    std::thread::Builder::new()
        .name("meetcraft-listener".into())
        .spawn(move || {
            while !shared.stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, peer)) => {
                        // Counted from here on, so that silent connections can't pile up either.
                        let Some(pass) = Pass::take(&shared, peer.ip(), true) else { continue };
                        let (s2, d2) = (shared.clone(), door.clone());
                        let _ = std::thread::Builder::new().name("meetcraft-conn".into()).spawn(move || {
                            connection(s2, stream, peer, d2);
                            drop(pass);
                        });
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(15)),
                }
            }
        })
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Listen on `bind` and serve meetings until stopped. Returns once listening.
pub fn serve(bind: &str, name: &str, limits: Limits, media: Arc<dyn MediaHook>) -> Result<ServerHandle, String> {
    serve_with_web(bind, name, limits, media, None)
}

/// As `serve`, with a door for browsers when `web` is given.
pub fn serve_with_web(bind: &str, name: &str, limits: Limits, media: Arc<dyn MediaHook>, web: Option<Web>) -> Result<ServerHandle, String> {
    let mut probe = [0u8; 8];
    getrandom::fill(&mut probe).map_err(|e| format!("No system randomness, so no safe meeting numbers: {e}"))?;
    let listener = TcpListener::bind(bind).map_err(|e| format!("{bind}: {e}"))?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    let mut hub = Hub::new(name, limits);
    hub.set_web(web.as_ref().map(|w| w.base_url.clone()));
    let shared = Arc::new(Shared {
        hub: Mutex::new(hub),
        conns: Mutex::new(HashMap::new()),
        gate: Mutex::default(),
        media,
        stop: AtomicBool::new(false),
        next: AtomicU64::new(1),
    });
    // The plain door (the app) sends a browser that knocks there on to the secure one.
    let plain_door =
        web.as_ref().map(|w| Door { base_url: w.base_url.clone(), page: w.page, tls: None, proxied: matches!(w.tls, WebTls::Proxy), outside: false });
    if let Some(w) = &web
        && let WebTls::Own { bind, cert_der, key_der } = &w.tls
    {
        let door = Door { base_url: w.base_url.clone(), page: w.page, tls: Some(tls_config(cert_der, key_der)?), proxied: false, outside: false };
        let web_listener = TcpListener::bind(bind).map_err(|e| format!("{bind} (web): {e}"))?;
        listen(shared.clone(), web_listener, Some(door))?;
    }
    listen(shared.clone(), listener, plain_door)?;
    Ok(ServerHandle { addr, shared })
}

fn deliver(shared: &Shared, out: Vec<Out>) {
    let mut conns = lock(&shared.conns);
    for (to, msg) in out {
        // Whoever is told they are out is out for the media too.
        if matches!(msg, ServerMsg::Removed | ServerMsg::Ended | ServerMsg::Denied) {
            shared.media.gone(to);
        }
        // Someone who doesn't read what they are sent is let go rather than kept in memory: with
        // the sender gone, their thread closes the connection.
        if conns.get(&to).is_some_and(|tx| tx.try_send(msg).is_err()) {
            conns.remove(&to);
        }
    }
}

trait Stream: Read + Write {}
impl<T: Read + Write> Stream for T {}

fn respond(stream: &mut dyn Stream, status: &str, headers: &str, body: &[u8]) {
    let head =
        format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\n{headers}\r\n", body.len());
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

/// `/j/<number>` with or without `?pwd=<passcode>`, and nothing else, as a path to send on.
fn join_path(target: &str) -> Option<String> {
    let rest = target.strip_prefix("/j/")?;
    let (id, query) = rest.split_once('?').unwrap_or((rest, ""));
    let id: String = id.chars().filter(char::is_ascii_digit).collect();
    if !(9..=11).contains(&id.len()) {
        return None;
    }
    let pwd: String =
        query.split('&').find_map(|kv| kv.strip_prefix("pwd=")).unwrap_or("").chars().filter(char::is_ascii_alphanumeric).take(32).collect();
    Some(if pwd.is_empty() { format!("/j/{id}") } else { format!("/j/{id}?pwd={pwd}") })
}

fn connection(shared: Arc<Shared>, tcp: TcpStream, peer: SocketAddr, door: Option<Door>) {
    tcp.set_nonblocking(false).ok();
    tcp.set_nodelay(true).ok();
    // A slow or silent peer doesn't hold the handshake open for ever.
    tcp.set_write_timeout(Some(Duration::from_secs(10))).ok();
    let Ok(raw) = tcp.try_clone() else { return };
    let armed = Arc::new(AtomicBool::new(true));
    let tcp = Timed { tcp, until: Instant::now() + HANDSHAKE, armed: armed.clone() };
    let mut stream: Box<dyn Stream> = match door.as_ref().and_then(|d| d.tls.clone()) {
        Some(config) => match rustls::ServerConnection::new(config) {
            Ok(conn) => Box::new(rustls::StreamOwned::new(conn, tcp)),
            Err(_) => return,
        },
        None => Box::new(tcp),
    };
    // The request: its first line and headers, at most 16 KiB.
    let mut head = Vec::new();
    let mut buf = [0u8; 2048];
    let end = loop {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => head.extend_from_slice(buf.get(..n).unwrap_or(&[])),
        }
        if let Some(i) = head.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        if head.len() > 16 * 1024 {
            return;
        }
    };
    let rest = head.get(end + 4..).unwrap_or(&[]).to_vec();
    let text = String::from_utf8_lossy(head.get(..end).unwrap_or(&[])).into_owned();
    let mut lines = text.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let (method, target) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
    let header = |name: &str| {
        text.split("\r\n")
            .skip(1)
            .find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string()))
    };
    // From outside, through the proxy: its TLS counts as ours.
    let proxied = door.as_ref().is_some_and(|d| d.proxied);
    let neighbours = door.as_ref().is_some_and(|d| d.outside);
    let outside = if neighbours { Some(String::new()) } else { header("x-forwarded-for").filter(|_| proxied) };
    let secure = outside.is_some() || door.as_ref().is_some_and(|d| d.tls.is_some());
    // Where someone who came straight here reached this computer: their media comes there too.
    let direct = if proxied && outside.is_none() { raw.local_addr().ok().map(|a| a.ip().to_canonical()) } else { None };
    let upgrade = header("upgrade").is_some_and(|u| u.eq_ignore_ascii_case("websocket"));
    if !upgrade {
        // A browser asking for a page.
        match (&door, method) {
            (Some(d), "GET") if secure && !neighbours && (target == "/" || target.starts_with("/?") || join_path(target).is_some()) => respond(
                &mut *stream,
                "200 OK",
                "Content-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self' wss:; media-src 'self' blob:; img-src data:; frame-ancestors 'none'\r\n",
                d.page.as_bytes(),
            ),
            (Some(d), "GET") if !secure => {
                // The plain door: on to the secure one, to the same meeting.
                let to = format!("{}{}", d.base_url, join_path(target).unwrap_or_else(|| "/".into()));
                respond(&mut *stream, "302 Found", &format!("Location: {to}\r\n"), b"");
            }
            (None, "GET") => respond(
                &mut *stream,
                "200 OK",
                "Content-Type: text/plain; charset=utf-8\r\n",
                b"This is a MeetCraft server. Join its meetings with the MeetCraft app.\n",
            ),
            _ => respond(&mut *stream, "404 Not Found", "Content-Type: text/plain; charset=utf-8\r\n", b"Not found.\n"),
        }
        return;
    }
    // Signalling. A page of another site must not speak for whoever has it open.
    let host = header("host").unwrap_or_default();
    if let Some(origin) = header("origin")
        && origin.split_once("://").map(|(_, a)| a) != Some(host.as_str())
    {
        respond(&mut *stream, "403 Forbidden", "", b"");
        return;
    }
    let Some(key) = header("sec-websocket-key").filter(|k| k.len() <= 64) else {
        respond(&mut *stream, "400 Bad Request", "", b"");
        return;
    };
    let accept = tungstenite::handshake::derive_accept_key(key.as_bytes());
    if stream
        .write_all(
            format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n")
                .as_bytes(),
        )
        .is_err()
        || stream.flush().is_err()
    {
        return;
    }
    let config = WebSocketConfig::default().max_message_size(Some(MAX_MESSAGE_BYTES)).max_frame_size(Some(MAX_MESSAGE_BYTES));
    let mut ws = WebSocket::from_partially_read(stream, rest, Role::Server, Some(config));
    armed.store(false, Ordering::Relaxed);
    if raw.set_read_timeout(Some(Duration::from_millis(10))).is_err() {
        return;
    }
    // Where they really come from: behind the proxy, the last address it put down.
    let outside_ip = outside.as_deref().and_then(|f| f.rsplit(',').next()?.trim().parse::<IpAddr>().ok());
    let source = outside_ip.unwrap_or(peer.ip()).to_canonical();
    let _outside_pass = match outside_ip {
        Some(ip) => match Pass::take(&shared, ip, false) {
            Some(p) => Some(p),
            None => return,
        },
        None => None,
    };
    let conn = shared.next.fetch_add(1, Ordering::SeqCst);
    let (tx, rx): (SyncSender<ServerMsg>, Receiver<ServerMsg>) = sync_channel(MAX_QUEUED);
    lock(&shared.conns).insert(conn, tx);
    match (&outside, outside_ip) {
        (Some(_), Some(ip)) => log::info!("connection {conn} from outside, {ip}"),
        (Some(_), None) => log::info!("connection {conn} from outside"),
        (None, _) => log::info!("connection {conn} from {peer}"),
    }
    let welcome = lock(&shared.hub).welcome();
    let mut alive = ws.send(Message::text(encode(&welcome))).is_ok();
    let mut last_heard = Instant::now();
    // A budget of messages that refills: 120 a second (a pointer under remote control moves
    // often), bursts of 240.
    let (mut budget, mut refilled) = (240.0f64, Instant::now());
    let mut wrong = 0u32;
    while alive && !shared.stop.load(Ordering::SeqCst) {
        loop {
            match rx.try_recv() {
                Ok(msg) => {
                    if ws.send(Message::text(encode(&msg))).is_err() {
                        alive = false; // not another ten seconds for every message still queued
                        break;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    alive = false;
                    break;
                }
            }
        }
        match ws.read() {
            Ok(Message::Text(t)) => {
                last_heard = Instant::now();
                budget = (budget + refilled.elapsed().as_secs_f64() * 120.0).min(240.0);
                refilled = Instant::now();
                if budget < 1.0 {
                    alive = false; // flooding
                    continue;
                }
                budget -= 1.0;
                let out = match decode_client(t.as_str()) {
                    Some(ClientMsg::Offer { sdp }) => offer(&shared, conn, &sdp, direct),
                    // The world may come to a meeting it has the link of; it may not hold its own here.
                    Some(ClientMsg::Create { .. }) if outside.is_some() => vec![(
                        conn,
                        ServerMsg::Error { code: ErrorCode::NotAllowed, message: "Meetings can't be started from outside on this server.".into() },
                    )],
                    Some(ClientMsg::Watch { lines }) => {
                        if lock(&shared.hub).seat_of(conn).is_some() {
                            shared.media.watch(conn, lines.into_iter().take(64).map(|l| l.map(|l| (l.who, l.screen))).collect());
                        }
                        Vec::new()
                    }
                    Some(ClientMsg::Join { .. }) if wrong >= MAX_WRONG || !lock(&shared.gate).may_try(source) => {
                        vec![(conn, ServerMsg::Error { code: ErrorCode::TooMany, message: "Too many wrong passcodes. Try again later.".into() })]
                    }
                    Some(msg) => {
                        let leaving = matches!(msg, ClientMsg::Leave);
                        let out = lock(&shared.hub).handle(conn, msg, crate::now_ms(), &mut crate::random_u64);
                        if leaving {
                            shared.media.gone(conn);
                        }
                        if out.iter().any(|(_, m)| matches!(m, ServerMsg::Error { code: ErrorCode::WrongPasscode, .. })) {
                            wrong += 1;
                            lock(&shared.gate).guessed_wrong(source);
                        }
                        out
                    }
                    None => vec![(conn, ServerMsg::Error { code: ErrorCode::BadMessage, message: "That message was not understood.".into() })],
                };
                deliver(&shared, out);
            }
            Ok(Message::Close(_)) => alive = false,
            Ok(_) => last_heard = Instant::now(),
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                // Clients ping every 20 seconds; a minute of silence is a dead connection.
                if last_heard.elapsed() > Duration::from_secs(60) {
                    alive = false;
                }
            }
            Err(_) => alive = false,
        }
    }
    // Out of the meeting first; the goodbye may wait on someone who doesn't read.
    lock(&shared.conns).remove(&conn);
    shared.media.gone(conn);
    let out = lock(&shared.hub).disconnect(conn);
    deliver(&shared, out);
    log::info!("connection {conn} closed");
    let _ = raw.set_write_timeout(Some(Duration::from_secs(1)));
    let _ = ws.close(None);
    let _ = ws.flush();
}

fn offer(shared: &Shared, conn: ConnId, sdp: &str, direct: Option<IpAddr>) -> Vec<Out> {
    let seat = lock(&shared.hub).seat_of(conn).map(|(m, id)| (m.to_string(), id));
    let Some((meeting, who)) = seat else {
        return vec![(conn, ServerMsg::Error { code: ErrorCode::NotInMeeting, message: "You are not in a meeting.".into() })];
    };
    match shared.media.offer(conn, &meeting, who, sdp, direct) {
        Ok(sdp) => vec![(conn, ServerMsg::Answer { sdp })],
        Err(message) => vec![(conn, ServerMsg::Error { code: ErrorCode::Media, message })],
    }
}
