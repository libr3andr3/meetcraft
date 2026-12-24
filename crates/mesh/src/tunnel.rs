// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A call between two people, and a meeting inside it: whoever is called has a MeetCraft server
//! on their computer; the caller's app finds it at a loopback address of its own computer, and
//! what goes there comes out at the other end.

use crate::circuit::Net;
use crate::contacts::Contacts;
use crate::identity::{Identity, Key, service_ip};
use crate::records::{Ask, NameRecord, Reply, clean_label, full_name, listen_bytes, split_address};
use crate::wire::{Grip, Line, Tx, call_in, call_out, pad, tell, unpad};
use crate::{Result, lock};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The biggest datagram carried: what WebRTC sends stays under this.
const MAX_DATAGRAM: usize = 1400;
/// What fits, with its head, in the frame a datagram goes in.
const CHUNK: usize = 1400;
/// Frames waiting to go out, and how many of them may be sound and pictures: a late picture is
/// worth less than none.
const QUEUE: usize = 128;
const QUEUE_DATAGRAMS: usize = 64;
/// Connections and datagram flows in one call, at once, and connections in all.
const MAX_STREAMS: usize = 8;
const MAX_STREAMS_EVER: u32 = 64;
const MAX_FLOWS: usize = 8;
/// Calls one person takes at once.
const MAX_CALLS: usize = 32;
/// Relays one can be reached at.
const LINES: usize = 2;
const PING: Duration = Duration::from_secs(20);
const IDLE: Duration = Duration::from_secs(70);

/// Where the server of whoever is called listens, on their own computer.
#[derive(Debug, Clone, Copy)]
pub struct Doors {
    /// Its door for people from outside (they join, they don't start meetings).
    pub signalling: SocketAddr,
    pub media: SocketAddr,
}

/// Who may call.
#[derive(Debug, Clone)]
pub enum Policy {
    /// Anyone who has the name; the meeting's own passcode still stands before them.
    Anyone,
    /// These names (`ana`, `ana.yaya.tech`, `ana.yaya.tech#fingerprint`), and nobody nameless.
    Only(Vec<String>),
}

#[derive(Serialize, Deserialize, Default)]
struct Hello {
    /// The caller's name, when they give one. It is checked against the directory.
    #[serde(default)]
    name: Option<String>,
}

/// The first thing said by whoever is called.
#[derive(Serialize, Deserialize)]
struct Greeting {
    /// Empty: come in.
    refused: String,
    /// The port their server sends and takes sound and pictures on.
    media_port: u16,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Open = 1,
    Data = 2,
    Close = 3,
    Datagram = 4,
    Ping = 5,
}

fn frame(kind: Kind, id: u32, data: &[u8]) -> Result<Vec<u8>> {
    let mut b = Vec::with_capacity(data.len() + 5);
    b.push(kind as u8);
    b.extend_from_slice(&id.to_be_bytes());
    b.extend_from_slice(data);
    pad(&b)
}

fn parse(frame: &[u8]) -> Result<(Kind, u32, &[u8])> {
    let bad = || "A frame was not well formed.".to_string();
    let (head, data) = unpad(frame)?.split_first_chunk::<5>().ok_or_else(bad)?;
    let [kind, a, b, c, d] = *head;
    let kind = match kind {
        1 => Kind::Open,
        2 => Kind::Data,
        3 => Kind::Close,
        4 => Kind::Datagram,
        5 => Kind::Ping,
        _ => return Err(bad()),
    };
    Ok((kind, u32::from_be_bytes([a, b, c, d]), data))
}

/// Many connections and flows of datagrams in one line.
struct Mux {
    out: SyncSender<(bool, Vec<u8>)>,
    datagrams: AtomicUsize,
    streams: Mutex<HashMap<u32, TcpStream>>,
    over: AtomicBool,
    grip: Grip,
}

impl Mux {
    fn new(mut tx: Box<dyn Tx>, grip: Grip) -> Result<Arc<Mux>> {
        let (out, queue) = sync_channel::<(bool, Vec<u8>)>(QUEUE);
        let mux = Arc::new(Mux { out, datagrams: AtomicUsize::new(0), streams: Mutex::default(), over: AtomicBool::new(false), grip });
        let m = mux.clone();
        spawn("mesh-out", move || {
            loop {
                match queue.recv_timeout(PING) {
                    Ok((datagram, f)) => {
                        if datagram {
                            m.datagrams.fetch_sub(1, Ordering::SeqCst);
                        }
                        if tx.send(&f).is_err() {
                            break;
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    Err(_) => break,
                }
                if m.over.load(Ordering::SeqCst) {
                    break;
                }
            }
            m.end();
        })?;
        // Pings on their own clock: a line that only listens has to say something too.
        let m = Arc::downgrade(&mux);
        spawn("mesh-ping", move || {
            loop {
                std::thread::sleep(PING);
                let Some(m) = m.upgrade() else { return };
                if m.over.load(Ordering::SeqCst) || m.send(Kind::Ping, 0, &[]).is_err() {
                    return;
                }
            }
        })?;
        Ok(mux)
    }

    fn end(&self) {
        self.over.store(true, Ordering::SeqCst);
        self.grip.close();
        lock(&self.streams).drain().for_each(|(_, s)| drop(s.shutdown(Shutdown::Both)));
    }

    /// Waits for room.
    fn send(&self, kind: Kind, id: u32, data: &[u8]) -> Result<()> {
        if self.over.load(Ordering::SeqCst) {
            return Err("The call is over.".into());
        }
        self.out.send((false, frame(kind, id, data)?)).map_err(|_| "The call is over.".into())
    }

    /// Dropped when there is no room.
    fn send_datagram(&self, id: u32, data: &[u8]) -> Result<()> {
        if self.over.load(Ordering::SeqCst) {
            return Err("The call is over.".into());
        }
        if data.len() > MAX_DATAGRAM || self.datagrams.load(Ordering::SeqCst) >= QUEUE_DATAGRAMS {
            return Ok(());
        }
        self.datagrams.fetch_add(1, Ordering::SeqCst);
        match self.out.try_send((true, frame(Kind::Datagram, id, data)?)) {
            Ok(()) => Ok(()),
            Err(e) => {
                self.datagrams.fetch_sub(1, Ordering::SeqCst);
                if matches!(e, TrySendError::Full(_)) { Ok(()) } else { Err("The call is over.".into()) }
            }
        }
    }

    /// Carry a local connection as `id` until either side closes it. `opens`: say so first.
    fn carry(self: &Arc<Mux>, id: u32, tcp: TcpStream, opens: bool) -> Result<()> {
        let _ = tcp.set_nodelay(true);
        let _ = tcp.set_write_timeout(Some(Duration::from_secs(5)));
        let mut from = tcp.try_clone().map_err(|e| e.to_string())?;
        {
            let mut streams = lock(&self.streams);
            if streams.len() >= MAX_STREAMS || streams.contains_key(&id) {
                return Err("Too many connections in one call.".into());
            }
            streams.insert(id, tcp);
        }
        let m = self.clone();
        spawn("mesh-stream", move || {
            let mut buf = [0u8; CHUNK];
            let mut fine = !opens || m.send(Kind::Open, id, &[]).is_ok();
            while fine {
                match from.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => fine = m.send(Kind::Data, id, buf.get(..n).unwrap_or(&[])).is_ok(),
                }
            }
            if m.close(id) {
                let _ = m.send(Kind::Close, id, &[]);
            }
        })
    }

    /// False when it was closed already.
    fn close(&self, id: u32) -> bool {
        lock(&self.streams).remove(&id).map(|s| s.shutdown(Shutdown::Both)).is_some()
    }

    fn deliver(&self, id: u32, data: &[u8]) {
        let to = lock(&self.streams).get(&id).and_then(|s| s.try_clone().ok());
        if let Some(mut to) = to
            && to.write_all(data).is_err()
            && self.close(id)
        {
            let _ = self.send(Kind::Close, id, &[]);
        }
    }
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> Result<()> {
    std::thread::Builder::new().name(name.into()).spawn(f).map(|_| ()).map_err(|e| e.to_string())
}

// --- Whoever is called

struct Hosting {
    me: Identity,
    net: Arc<Net>,
    label: String,
    policy: Policy,
    contacts: Contacts,
    doors: Doors,
    stop: AtomicBool,
    calls: AtomicUsize,
    /// The relays a line is open to now.
    at: Mutex<Vec<Key>>,
    /// The relays taken, with the line's grip once there is one.
    grips: Mutex<HashMap<Key, Option<Grip>>>,
    published: AtomicBool,
    trouble: Mutex<String>,
}

pub struct HostHandle(Arc<Hosting>);

impl HostHandle {
    /// Can people call now?
    pub fn ready(&self) -> bool {
        self.0.published.load(Ordering::SeqCst)
    }
    /// The last thing that went wrong, for as long as nobody can call.
    pub fn trouble(&self) -> String {
        lock(&self.0.trouble).clone()
    }
    pub fn calls(&self) -> usize {
        self.0.calls.load(Ordering::SeqCst)
    }
    pub fn stop(&self) {
        self.0.stop.store(true, Ordering::SeqCst);
        lock(&self.0.grips).values().flatten().for_each(Grip::close);
    }
}

/// Be reachable as `label` until stopped, and lead whoever calls to `doors`.
pub fn host(me: Identity, net: Arc<Net>, label: &str, policy: Policy, contacts: Contacts, doors: Doors) -> Result<HostHandle> {
    let label = clean_label(label).ok_or("That can't be a name: 3 to 32 letters a-z, digits and hyphens.")?;
    if let Policy::Only(names) = &policy
        && let Some(bad) = names.iter().find(|n| split_address(n).is_none())
    {
        return Err(format!("`{bad}` is not a name."));
    }
    let h = Arc::new(Hosting {
        me,
        net,
        label,
        policy,
        contacts,
        doors,
        stop: AtomicBool::new(false),
        calls: AtomicUsize::new(0),
        at: Mutex::default(),
        grips: Mutex::default(),
        published: AtomicBool::new(false),
        trouble: Mutex::default(),
    });
    for _ in 0..LINES {
        let h = h.clone();
        spawn("mesh-listen", move || {
            let mut wait = 1;
            while !h.stop.load(Ordering::SeqCst) {
                match listen_once(&h) {
                    Ok(()) => wait = 1,
                    Err(e) => {
                        *lock(&h.trouble) = e;
                        wait = (wait * 2).min(60);
                    }
                }
                nap(&h.stop, wait);
            }
        })?;
    }
    let p = h.clone();
    spawn("mesh-publish", move || publish_loop(&p))?;
    Ok(HostHandle(h))
}

fn nap(stop: &AtomicBool, seconds: u64) {
    for _ in 0..seconds * 5 {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Keep the directory told of where we can be reached.
fn publish_loop(h: &Hosting) {
    let work = NameRecord::work_for(&h.label, &h.me.id());
    let (mut told, mut rounds) = (Vec::new(), 0u32);
    while !h.stop.load(Ordering::SeqCst) {
        let mut at = lock(&h.at).clone();
        at.sort();
        // Again twice a day, so that the record is seen to be alive.
        rounds += 1;
        if !at.is_empty() && (at != told || rounds > 43_200) {
            match h.net.publish(&h.me, &h.label, at.clone(), work) {
                Ok(()) => {
                    (told, rounds) = (at, 0);
                    h.published.store(true, Ordering::SeqCst);
                }
                Err(e) => {
                    *lock(&h.trouble) = e;
                    nap(&h.stop, 5);
                }
            }
        }
        nap(&h.stop, 1);
    }
}

/// A line to one relay, for as long as it holds.
fn listen_once(h: &Arc<Hosting>) -> Result<()> {
    let place = {
        // Taken at once, so that the two lines don't end at the same relay.
        let mut grips = lock(&h.grips);
        let busy: Vec<Key> = grips.keys().copied().collect();
        let place = h.net.meeting_place(&busy)?;
        grips.insert(place, None);
        place
    };
    let done = listen_at(h, place);
    lock(&h.grips).remove(&place);
    lock(&h.at).retain(|k| *k != place);
    done
}

fn listen_at(h: &Arc<Hosting>, place: Key) -> Result<()> {
    let mut line = h.net.to_relay(&place)?;
    let sig = h.me.signature(&listen_bytes(&line.hash));
    Net::ask(&mut line, &Ask::Listen { id: h.me.id(), sig })?;
    line.grip.patience(IDLE);
    lock(&h.grips).insert(place, Some(line.grip.clone()));
    lock(&h.at).push(place);
    let Line { mut tx, mut rx, grip, .. } = line;
    let g = grip.clone();
    let over = Arc::new(AtomicBool::new(false));
    let o = over.clone();
    spawn("mesh-ping", move || {
        while !o.load(Ordering::SeqCst) && tell(&mut *tx, &Ask::Ping).is_ok() {
            nap(&o, PING.as_secs());
        }
        g.close();
    })?;
    while !h.stop.load(Ordering::SeqCst) {
        let Ok(frame) = rx.recv() else { break };
        let Ok(reply) = unpad(&frame).and_then(|f| serde_json::from_slice::<Reply>(f).map_err(|e| e.to_string())) else { break };
        if let Reply::Incoming { token } = reply {
            if h.calls.fetch_add(1, Ordering::SeqCst) >= MAX_CALLS {
                h.calls.fetch_sub(1, Ordering::SeqCst);
                continue;
            }
            let h2 = h.clone();
            let answered = spawn("mesh-call", move || {
                if let Err(e) = answer(&h2, place, token) {
                    log::info!("a call ended: {e}");
                }
                h2.calls.fetch_sub(1, Ordering::SeqCst);
            });
            if answered.is_err() {
                h.calls.fetch_sub(1, Ordering::SeqCst);
            }
        }
    }
    over.store(true, Ordering::SeqCst);
    grip.close();
    Err("The line to a neighbour was lost.".into())
}

/// Take a call: a new way to the relay where the caller waits, then the two keys.
fn answer(h: &Arc<Hosting>, place: Key, token: Key) -> Result<()> {
    let mut line = h.net.to_relay(&place)?;
    Net::ask(&mut line, &Ask::Accept { token })?;
    let (mut line, them, hello) = call_in(line, &h.me.noise_secret)?;
    let hello: Hello = serde_json::from_slice(&hello).unwrap_or_default();
    let who = match allowed(h, &them, hello.name.as_deref()) {
        Ok(who) => who,
        Err(why) => {
            line.say(&Greeting { refused: "They are not taking this call.".into(), media_port: 0 })?;
            return Err(why);
        }
    };
    line.say(&Greeting { refused: String::new(), media_port: h.doors.media.port() })?;
    log::info!("{who} is calling");
    line.grip.patience(IDLE);
    let mux = Mux::new(line.tx, line.grip)?;
    let r = hosting_side(h, &mux, line.rx.as_mut());
    mux.end();
    log::info!("{who} hung up");
    r
}

/// Who is calling, when they may.
fn allowed(h: &Hosting, them: &Key, name: Option<&str>) -> Result<String> {
    let Some(label) = name else {
        return match h.policy {
            Policy::Anyone => Ok("someone nameless".into()),
            Policy::Only(_) => Err("Someone nameless was turned away.".into()),
        };
    };
    let label = clean_label(label).ok_or("A caller gave something that is not a name.")?;
    let asked = match &h.policy {
        Policy::Anyone => None,
        Policy::Only(names) => {
            let found = names.iter().filter_map(|n| split_address(n)).find(|(l, _)| *l == label);
            found.ok_or_else(|| format!("{} is not on the list and was turned away.", full_name(&label)))?.1
        }
    };
    // The name is theirs only if the key they proved is the one the directory has for it.
    let record = h.net.lookup(&label)?;
    if record.noise != *them {
        return Err(format!("Someone passing for {} was turned away.", full_name(&label)));
    }
    h.contacts.check(&record, asked.as_deref())?;
    Ok(full_name(&label))
}

fn hosting_side(h: &Hosting, mux: &Arc<Mux>, rx: &mut dyn crate::wire::Rx) -> Result<()> {
    let mut opened = 0u32;
    let mut flows: HashMap<u32, Arc<UdpSocket>> = HashMap::new();
    while !h.stop.load(Ordering::SeqCst) {
        let f = rx.recv()?;
        let (kind, id, data) = parse(&f)?;
        match kind {
            Kind::Open => {
                opened += 1;
                let tcp = TcpStream::connect_timeout(&h.doors.signalling, Duration::from_secs(5)).map_err(|e| e.to_string());
                if opened > MAX_STREAMS_EVER || tcp.and_then(|t| mux.carry(id, t, false)).is_err() {
                    mux.send(Kind::Close, id, &[])?;
                }
            }
            Kind::Data => mux.deliver(id, data),
            Kind::Close => drop(mux.close(id)),
            Kind::Datagram => {
                // Sound and pictures only come once there is a connection they belong to.
                if opened == 0 || (!flows.contains_key(&id) && flows.len() >= MAX_FLOWS) {
                    continue;
                }
                if let std::collections::hash_map::Entry::Vacant(e) = flows.entry(id) {
                    let socket = UdpSocket::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)).map_err(|e| e.to_string())?;
                    socket.connect(h.doors.media).map_err(|e| e.to_string())?;
                    socket.set_read_timeout(Some(Duration::from_secs(1))).map_err(|e| e.to_string())?;
                    let socket = Arc::new(socket);
                    let (s, m) = (socket.clone(), mux.clone());
                    spawn("mesh-flow", move || {
                        let mut buf = [0u8; 2048];
                        while !m.over.load(Ordering::SeqCst) {
                            if let Ok(n) = s.recv(&mut buf)
                                && m.send_datagram(id, buf.get(..n).unwrap_or(&[])).is_err()
                            {
                                break;
                            }
                        }
                    })?;
                    e.insert(socket);
                }
                if let Some(s) = flows.get(&id) {
                    let _ = s.send(data);
                }
            }
            Kind::Ping => {}
        }
    }
    Ok(())
}

// --- Whoever calls

/// A call that goes on until dropped or stopped.
pub struct Call {
    /// Who was called.
    pub record: NameRecord,
    /// Where the app finds their server, on this computer.
    pub signalling: SocketAddr,
    mux: Arc<Mux>,
}

impl Call {
    pub fn over(&self) -> bool {
        self.mux.over.load(Ordering::SeqCst)
    }
    pub fn stop(&self) {
        self.mux.end();
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Call `address` (`ana.yaya.tech`, with `#fingerprint` when known), as `my_name` or nameless.
pub fn call(me: &Identity, my_name: Option<&str>, net: &Net, contacts: &Contacts, address: &str) -> Result<Call> {
    let (label, asked) = split_address(address).ok_or_else(|| format!("`{address}` is not a name like ana.yaya.tech."))?;
    let record = net.lookup(&label)?;
    contacts.check(&record, asked.as_deref())?;
    let hello = serde_json::to_vec(&Hello { name: my_name.and_then(clean_label) }).map_err(|e| e.to_string())?;
    let mut why = format!("{} is not reachable now (last seen {} hours ago).", full_name(&label), crate::directory::age(&record) / 3600);
    for place in &record.at {
        let reached = net.to_relay(place).and_then(|mut line| {
            line.grip.patience(Duration::from_secs(45));
            Net::ask(&mut line, &Ask::Connect { id: record.id })?;
            let mut line = call_out(line, &me.noise_secret, &record.noise, &hello)?;
            let greeting: Greeting = line.hear()?;
            Ok((line, greeting))
        });
        match reached {
            Ok((_, g)) if !g.refused.is_empty() => return Err(g.refused.chars().filter(|c| !c.is_control()).take(200).collect()),
            Ok((line, g)) => return calling_side(record.clone(), line, g.media_port),
            Err(e) => why = e,
        }
    }
    Err(why)
}

fn calling_side(record: NameRecord, line: Line, media_port: u16) -> Result<Call> {
    let ip = IpAddr::V4(service_ip(&record.id));
    // Their server names this address and port as the place for sound and pictures.
    let media = SocketAddr::new(ip, media_port);
    // A call that was just hung up may take a moment to let go of it.
    let mut tries = 0;
    let udp = loop {
        match UdpSocket::bind(media) {
            Ok(u) => break u,
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && tries < 30 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                return Err(format!("{media}: {e} (is a call to them going on already?)"));
            }
            Err(e) => return Err(format!("{media}: {e}")),
        }
    };
    let door = TcpListener::bind(SocketAddr::new(ip, 7400)).or_else(|_| TcpListener::bind(SocketAddr::new(ip, 0))).map_err(|e| e.to_string())?;
    let signalling = door.local_addr().map_err(|e| e.to_string())?;
    line.grip.patience(IDLE);
    let mux = Mux::new(line.tx, line.grip)?;
    let mut rx = line.rx;

    // The app's connections.
    door.set_nonblocking(true).map_err(|e| e.to_string())?;
    let m = mux.clone();
    spawn("mesh-door", move || {
        let mut next = 1u32;
        while !m.over.load(Ordering::SeqCst) {
            match door.accept() {
                Ok((tcp, _)) => {
                    let _ = tcp.set_nonblocking(false);
                    let _ = m.carry(next, tcp, true);
                    next = next.wrapping_add(1);
                }
                Err(_) => std::thread::sleep(Duration::from_millis(15)),
            }
        }
    })?;

    // Its sound and pictures: each of its sockets is a flow.
    udp.set_read_timeout(Some(Duration::from_secs(1))).map_err(|e| e.to_string())?;
    let udp = Arc::new(udp);
    let flows: Arc<Mutex<Vec<SocketAddr>>> = Arc::default();
    let (m, u, f) = (mux.clone(), udp.clone(), flows.clone());
    spawn("mesh-flow", move || {
        let mut buf = [0u8; 2048];
        while !m.over.load(Ordering::SeqCst) {
            let Ok((n, from)) = u.recv_from(&mut buf) else { continue };
            let id = {
                let mut flows = lock(&f);
                match flows.iter().position(|a| *a == from) {
                    Some(i) => i,
                    None if flows.len() < MAX_FLOWS && from.ip().is_loopback() => {
                        flows.push(from);
                        flows.len() - 1
                    }
                    None => continue,
                }
            };
            if m.send_datagram(id as u32, buf.get(..n).unwrap_or(&[])).is_err() {
                break;
            }
        }
    })?;

    let m = mux.clone();
    spawn("mesh-in", move || {
        while let Ok(frame) = rx.recv() {
            match parse(&frame) {
                Ok((Kind::Data, id, data)) => m.deliver(id, data),
                Ok((Kind::Close, id, _)) => drop(m.close(id)),
                Ok((Kind::Datagram, id, data)) => {
                    if let Some(to) = lock(&flows).get(id as usize).copied() {
                        let _ = udp.send_to(data, to);
                    }
                }
                Ok((Kind::Ping, ..)) => {}
                // Nobody we call opens connections on our computer.
                Ok((Kind::Open, ..)) | Err(_) => break,
            }
        }
        m.end();
    })?;
    Ok(Call { record, signalling, mux })
}
