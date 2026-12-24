// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A neighbour: passes things on between the one before it and the one after it, and keeps lines
//! open for people who can be called. It writes down nothing about either.

use crate::circuit::{Net, Place};
use crate::directory::Directory;
use crate::identity::{Identity, Key, signed_by};
use crate::records::{Ask, RelayRecord, Reply, listen_bytes};
use crate::wire::{Grip, Line, Tx, dial, hop_in, join, plain, tell, token};
use crate::{Result, lock};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Lines at once, and at once from one address that isn't a relay's. Each takes a thread or two.
const MAX_LINES: usize = 2000;
const MAX_PER_ADDRESS: usize = 64;
/// How long someone has to say what they want.
const SETTLE: Duration = Duration::from_secs(40);
/// Silence that ends a line in use; both ends ping more often.
const IDLE: Duration = Duration::from_secs(90);
/// Callers waiting on one person at once, and for how long.
const MAX_RINGING: usize = 8;
const RING: Duration = Duration::from_secs(20);

struct Listener {
    tx: Arc<Mutex<Box<dyn Tx>>>,
    grip: Grip,
    line: u64,
    ringing: Arc<AtomicUsize>,
}

struct Shared {
    me: Identity,
    net: Arc<Net>,
    directory: Option<Directory>,
    stop: AtomicBool,
    next: AtomicU64,
    lines: AtomicUsize,
    from: Mutex<HashMap<IpAddr, usize>>,
    /// Lines that haven't said what they want yet.
    unsettled: Mutex<HashMap<u64, (Grip, Instant)>>,
    listeners: Mutex<HashMap<Key, Listener>>,
    waiting: Mutex<HashMap<Key, SyncSender<(Line, Counted)>>>,
}

/// A line that counts against the limits for as long as this lives.
struct Counted {
    shared: Arc<Shared>,
    ip: IpAddr,
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.shared.lines.fetch_sub(1, Ordering::SeqCst);
        let mut from = lock(&self.shared.from);
        if let Some(n) = from.get_mut(&self.ip) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                from.remove(&self.ip);
            }
        }
    }
}

/// What a relay is told at its start.
pub struct Relay {
    pub me: Identity,
    /// Where to listen, `address:port`.
    pub bind: String,
    /// The address others reach it at; needed to be handed out by the directory.
    pub public: Option<SocketAddr>,
    /// Where the directory is. Ignored when this relay is the directory.
    pub directory: Option<Place>,
    /// Be the directory too.
    pub be_directory: Option<Directory>,
}

pub struct RelayHandle {
    pub addr: SocketAddr,
    pub key: Key,
    shared: Arc<Shared>,
}

impl RelayHandle {
    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        lock(&self.shared.listeners).values().for_each(|l| l.grip.close());
    }
    pub fn lines(&self) -> usize {
        self.shared.lines.load(Ordering::SeqCst)
    }
    /// Tell the directory about this relay now, rather than at the next turn.
    pub fn announce(&self, public: SocketAddr) -> Result<()> {
        self.shared.net.announce(RelayRecord::new(&self.shared.me, public))
    }
    pub fn directory(&self) -> Option<&Directory> {
        self.shared.directory.as_ref()
    }
}

impl Relay {
    /// Listen, and pass things on until stopped. Returns once listening.
    pub fn start(self) -> Result<RelayHandle> {
        let listener = TcpListener::bind(&self.bind).map_err(|e| format!("{}: {e}", self.bind))?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let key = self.me.noise();
        let place = match (&self.be_directory, self.directory) {
            (Some(_), _) => Place { key, addr: self.public.unwrap_or(addr) },
            (None, Some(p)) => p,
            (None, None) => return Err("A relay needs to know the directory.".into()),
        };
        let shared = Arc::new(Shared {
            net: Arc::new(Net::new(place, None)),
            me: self.me,
            directory: self.be_directory,
            stop: AtomicBool::new(false),
            next: AtomicU64::new(1),
            lines: AtomicUsize::new(0),
            from: Mutex::default(),
            unsettled: Mutex::default(),
            listeners: Mutex::default(),
            waiting: Mutex::default(),
        });
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let s = shared.clone();
        spawn("mesh-relay", move || accept(&s, &listener))?;
        if let (Some(public), None) = (self.public, &shared.directory) {
            let s = shared.clone();
            spawn("mesh-announce", move || {
                let mut said = String::new();
                while !s.stop.load(Ordering::SeqCst) {
                    let (now, wait) = match s.net.announce(RelayRecord::new(&s.me, public)) {
                        Ok(()) => ("The directory hands this relay out.".to_string(), 300),
                        Err(e) => (format!("The directory doesn't hand this relay out: {e}"), 60),
                    };
                    if now != said {
                        log::info!("{now}");
                        said = now;
                    }
                    for _ in 0..wait {
                        if s.stop.load(Ordering::SeqCst) {
                            return;
                        }
                        std::thread::sleep(Duration::from_secs(1));
                    }
                }
            })?;
        }
        Ok(RelayHandle { addr, key, shared })
    }
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> Result<()> {
    std::thread::Builder::new().name(name.into()).spawn(f).map(|_| ()).map_err(|e| e.to_string())
}

fn accept(shared: &Arc<Shared>, listener: &TcpListener) {
    let mut swept = Instant::now();
    while !shared.stop.load(Ordering::SeqCst) {
        if swept.elapsed() > Duration::from_secs(5) {
            swept = Instant::now();
            lock(&shared.unsettled).values().filter(|(_, since)| since.elapsed() > SETTLE).for_each(|(g, _)| g.close());
        }
        match listener.accept() {
            Ok((tcp, peer)) => {
                let _ = tcp.set_nonblocking(false);
                let Some(counted) = count(shared, peer.ip().to_canonical()) else { continue };
                let s = shared.clone();
                let _ = spawn("mesh-line", move || arrived(&s, tcp, counted));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

fn count(shared: &Arc<Shared>, ip: IpAddr) -> Option<Counted> {
    if shared.lines.load(Ordering::SeqCst) >= MAX_LINES {
        return None;
    }
    // Many people come through another relay, or a proxy here; one house is not that many.
    let many = || {
        ip.is_loopback() || shared.net.known_relay_ip(ip) || shared.directory.as_ref().is_some_and(|d| d.relays().iter().any(|r| r.addr.ip() == ip))
    };
    let mut from = lock(&shared.from);
    let n = from.entry(ip).or_insert(0);
    if *n >= MAX_PER_ADDRESS && !many() {
        return None;
    }
    *n += 1;
    drop(from);
    shared.lines.fetch_add(1, Ordering::SeqCst);
    Some(Counted { shared: shared.clone(), ip })
}

fn arrived(shared: &Arc<Shared>, tcp: TcpStream, counted: Counted) {
    let number = shared.next.fetch_add(1, Ordering::SeqCst);
    let line = plain(tcp, Duration::from_secs(15));
    lock(&shared.unsettled).insert(number, (line.grip.clone(), Instant::now()));
    // Whatever becomes of it, a line that failed is simply over.
    let _ = hop_in(line, &shared.me.noise_secret).and_then(|line| serve(shared, line, counted, number));
    lock(&shared.unsettled).remove(&number);
}

fn serve(shared: &Arc<Shared>, mut line: Line, counted: Counted, number: u64) -> Result<()> {
    let settled = || lock(&shared.unsettled).remove(&number);
    // A few questions, then what the line is for.
    for _ in 0..16 {
        match line.hear::<Ask>()? {
            Ask::Ping => line.say(&Reply::Pong)?,
            Ask::Extend { to } => {
                if to == shared.me.noise() {
                    return line.say(&Reply::No { why: "That is here already.".into() });
                }
                // Only to relays of this network: this is not a way out to anywhere else.
                let next = match find_relay(shared, &to).and_then(|addr| dial(addr, Duration::from_secs(15))) {
                    Ok(n) => n,
                    Err(_) => return line.say(&Reply::No { why: "The next relay can't be reached.".into() }),
                };
                line.say(&Reply::Ok)?;
                settled();
                join(line, next, IDLE);
                return Ok(());
            }
            Ask::Listen { id, sig } => {
                if !signed_by(&id, &listen_bytes(&line.hash), &sig) {
                    return line.say(&Reply::No { why: "That key is not yours.".into() });
                }
                settled();
                return listen(shared, line, id, number);
            }
            Ask::Connect { id } => {
                settled();
                return connect(shared, line, id, counted);
            }
            Ask::Accept { token } => {
                let Some(caller) = lock(&shared.waiting).remove(&token) else {
                    return line.say(&Reply::No { why: "The caller is gone.".into() });
                };
                settled();
                // The caller's thread takes it from here.
                return caller.send((line, counted)).map_err(|_| "The caller is gone.".into());
            }
            other => match shared.directory.as_ref().and_then(|d| d.answer(other)) {
                Some(r) => line.say(&r)?,
                None => return line.say(&Reply::No { why: "This relay is not the directory.".into() }),
            },
        }
    }
    Ok(())
}

fn find_relay(shared: &Shared, key: &Key) -> Result<SocketAddr> {
    if let Some(d) = &shared.directory {
        return d.relays().iter().find(|r| r.noise == *key).map(|r| r.addr).ok_or_else(|| "Not a relay of this network.".into());
    }
    shared.net.relay_addr(key)
}

fn listen(shared: &Arc<Shared>, line: Line, id: Key, number: u64) -> Result<()> {
    let Line { tx, mut rx, grip, .. } = line;
    let tx = Arc::new(Mutex::new(tx));
    grip.patience(IDLE);
    tell(&mut **lock(&tx), &Reply::Ok)?;
    let entry = Listener { tx: tx.clone(), grip: grip.clone(), line: number, ringing: Arc::default() };
    if let Some(old) = lock(&shared.listeners).insert(id, entry) {
        old.grip.close(); // they came back on a new line
    }
    // Nothing but pings comes on this line from here on.
    while rx.recv().is_ok() {
        if tell(&mut **lock(&tx), &Reply::Pong).is_err() {
            break;
        }
    }
    let mut listeners = lock(&shared.listeners);
    if listeners.get(&id).is_some_and(|l| l.line == number) {
        listeners.remove(&id);
    }
    grip.close();
    Ok(())
}

fn connect(shared: &Arc<Shared>, mut line: Line, id: Key, _counted: Counted) -> Result<()> {
    let found = lock(&shared.listeners).get(&id).map(|l| (l.tx.clone(), l.ringing.clone()));
    let Some((tx, ringing)) = found else { return line.say(&Reply::No { why: "They are not here now.".into() }) };
    if ringing.fetch_add(1, Ordering::SeqCst) >= MAX_RINGING {
        ringing.fetch_sub(1, Ordering::SeqCst);
        return line.say(&Reply::No { why: "Too many people are calling them. Try again in a moment.".into() });
    }
    let answered = (|| {
        let t = token()?;
        let (send, answer) = sync_channel(1);
        lock(&shared.waiting).insert(t, send);
        let told = tell(&mut **lock(&tx), &Reply::Incoming { token: t });
        let got = told.and_then(|()| answer.recv_timeout(RING).map_err(|_| "They didn't answer.".to_string()));
        lock(&shared.waiting).remove(&t);
        got
    })();
    ringing.fetch_sub(1, Ordering::SeqCst);
    match answered {
        Ok((mut theirs, _their_count)) => {
            theirs.say(&Reply::Ok)?;
            line.say(&Reply::Ok)?;
            join(line, theirs, IDLE);
            Ok(())
        }
        Err(why) => line.say(&Reply::No { why }),
    }
}
