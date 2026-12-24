// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Ways through the neighbours: which relays, and a line through them.

use crate::identity::{Identity, Key};
use crate::records::{Ask, NameRecord, RelayRecord, Reply};
use crate::wire::{Line, dial, hop_out};
use crate::{Result, lock, pick};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Relays on the way to anyone.
pub const HOPS: usize = 3;
/// How long the list of relays is good for, and how soon it is asked for again when a relay is
/// missing from it.
const LIST_LIFE: Duration = Duration::from_secs(600);
const LIST_AGAIN: Duration = Duration::from_secs(20);
/// First relays one keeps going through.
const GUARDS: usize = 2;
const PATIENCE: Duration = Duration::from_secs(25);

/// Where the directory is, and the key that says it is the one: `<key>@<address>:<port>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub key: Key,
    pub addr: SocketAddr,
}

pub fn place_of(s: &str) -> Result<Place> {
    let bad = || "The directory is written <key>@<address>:<port>, the address a number.".to_string();
    let (key, addr) = s.trim().split_once('@').ok_or_else(bad)?;
    Ok(Place { key: key.parse()?, addr: addr.parse().map_err(|_| bad())? })
}

impl std::fmt::Display for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}@{}", self.key, self.addr)
    }
}

#[derive(Default)]
struct List {
    relays: HashMap<Key, RelayRecord>,
    asked: Option<Instant>,
}

/// The network as one computer sees it.
pub struct Net {
    directory: Place,
    list: Mutex<List>,
    /// Where the first relays are remembered between runs.
    guard_file: Option<PathBuf>,
    guards: Mutex<Vec<Key>>,
}

fn answer(line: &mut Line, ask: &Ask) -> Result<Reply> {
    line.say(ask)?;
    match line.hear()? {
        Reply::No { why } => {
            // What a relay says is shown to people: a line of text and nothing more.
            Err(why.chars().filter(|c| !c.is_control()).take(300).collect())
        }
        r => Ok(r),
    }
}

/// Two relays in one place see what one would.
fn same_place(a: IpAddr, b: IpAddr) -> bool {
    if a.is_loopback() && b.is_loopback() {
        return false; // a network on one computer, for trying it
    }
    match (a.to_canonical(), b.to_canonical()) {
        (IpAddr::V4(a), IpAddr::V4(b)) => a.octets().get(..3) == b.octets().get(..3),
        (IpAddr::V6(a), IpAddr::V6(b)) => a.segments().get(..3) == b.segments().get(..3),
        _ => false,
    }
}

impl Net {
    pub fn new(directory: Place, guard_file: Option<PathBuf>) -> Net {
        let guards = guard_file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
        let guards = guards.lines().filter_map(|l| l.trim().parse().ok()).take(GUARDS).collect();
        Net { directory, list: Mutex::default(), guard_file, guards: Mutex::new(guards) }
    }

    fn to_directory(&self) -> Result<Line> {
        let line = dial(self.directory.addr, PATIENCE).map_err(|e| format!("The directory can't be reached: {e}"))?;
        hop_out(line, &self.directory.key).map_err(|e| format!("The directory: {e}"))
    }

    pub(crate) fn announce(&self, relay: RelayRecord) -> Result<()> {
        answer(&mut self.to_directory()?, &Ask::Announce { relay }).map(|_| ())
    }

    /// Ask for the list again when it is older than `life`.
    fn refresh(&self, life: Duration) -> Result<()> {
        {
            let mut list = lock(&self.list);
            if list.asked.is_some_and(|t| t.elapsed() < life) {
                return Ok(());
            }
            list.asked = Some(Instant::now());
        }
        let got = self.to_directory().and_then(|mut l| answer(&mut l, &Ask::Relays));
        let mut list = lock(&self.list);
        match got {
            Ok(Reply::Relays { relays }) => {
                // The directory says who is in; each says itself where it is.
                list.relays = relays.into_iter().filter(|r| r.check_signature()).map(|r| (r.noise, r)).collect();
                Ok(())
            }
            Ok(_) => Err("The directory said something else.".into()),
            Err(e) => {
                list.asked = None;
                if list.relays.is_empty() { Err(e) } else { Ok(()) }
            }
        }
    }

    pub(crate) fn known_relay_ip(&self, ip: IpAddr) -> bool {
        lock(&self.list).relays.values().any(|r| r.addr.ip().to_canonical() == ip)
    }

    pub(crate) fn relay_addr(&self, key: &Key) -> Result<SocketAddr> {
        if *key == self.directory.key {
            return Ok(self.directory.addr);
        }
        self.refresh(LIST_LIFE)?;
        if !lock(&self.list).relays.contains_key(key) {
            self.refresh(LIST_AGAIN)?;
        }
        lock(&self.list).relays.get(key).map(|r| r.addr).ok_or_else(|| "Not a relay of this network.".into())
    }

    /// The relays there are now.
    pub fn relays(&self) -> Result<Vec<RelayRecord>> {
        self.refresh(LIST_LIFE)?;
        if lock(&self.list).relays.len() < HOPS {
            self.refresh(LIST_AGAIN)?;
        }
        Ok(lock(&self.list).relays.values().cloned().collect())
    }

    /// `HOPS` relays that end at `last`: first one of the few that are always first, then any.
    ///
    /// The first relay sees who we are. Were it another each time, sooner or later one that spies
    /// would have its turn; going through the same few, most people never meet it.
    fn way(&self, last: Place) -> Result<Vec<Place>> {
        let relays = self.relays()?;
        let mut way = vec![last];
        let mut guards = lock(&self.guards);
        guards.retain(|g| relays.iter().any(|r| r.noise == *g));
        // Replaced only when gone from the list, so nobody can hurry us on to the next.
        let before = guards.len();
        while guards.len() < GUARDS {
            let free: Vec<&RelayRecord> = relays.iter().filter(|r| !guards.contains(&r.noise)).collect();
            match pick(free.len())?.and_then(|i| free.get(i)) {
                Some(r) => guards.push(r.noise),
                None => break,
            }
        }
        if guards.len() != before
            && let Some(f) = &self.guard_file
        {
            let _ = std::fs::write(f, guards.iter().map(|g| format!("{g}\n")).collect::<String>());
        }
        while way.len() < HOPS {
            let first = way.len() + 1 == HOPS;
            let fits = |r: &&RelayRecord| way.iter().all(|w| w.key != r.noise && !same_place(w.addr.ip(), r.addr.ip()));
            let mut free: Vec<&RelayRecord> = relays.iter().filter(fits).collect();
            if first {
                let mine: Vec<&RelayRecord> = free.iter().filter(|r| guards.contains(&r.noise)).copied().collect();
                if !mine.is_empty() {
                    free = mine;
                }
            } else {
                // In the middle, not the ones that are to be first.
                let rest: Vec<&RelayRecord> = free.iter().filter(|r| !guards.contains(&r.noise)).copied().collect();
                if !rest.is_empty() {
                    free = rest;
                }
            }
            let Some(r) = pick(free.len())?.and_then(|i| free.get(i)) else {
                // Never fewer relays than promised.
                return Err(format!("There are not enough neighbours yet: a call takes {HOPS} in different places, and {} are known.", relays.len()));
            };
            way.push(Place { key: r.noise, addr: r.addr });
        }
        way.reverse();
        Ok(way)
    }

    /// A line to `last` that it can't tell the origin of.
    pub(crate) fn circuit(&self, last: Place) -> Result<Line> {
        let mut why = String::new();
        // Another way when a relay on this one is down.
        for _ in 0..4 {
            match self.way(last).and_then(|way| self.build(&way)) {
                Ok(line) => return Ok(line),
                Err(e) => why = e,
            }
        }
        Err(why)
    }

    fn build(&self, way: &[Place]) -> Result<Line> {
        let (first, rest) = way.split_first().ok_or("No way.")?;
        let mut line = hop_out(dial(first.addr, PATIENCE).map_err(|e| format!("The first neighbour can't be reached: {e}"))?, &first.key)?;
        for next in rest {
            answer(&mut line, &Ask::Extend { to: next.key })?;
            line = hop_out(line, &next.key)?;
        }
        Ok(line)
    }

    /// A relay to be reached at, other than `not`; one that isn't among those we always go through
    /// first, when there is a choice.
    pub(crate) fn meeting_place(&self, not: &[Key]) -> Result<Key> {
        let relays = self.relays()?;
        let guards = lock(&self.guards).clone();
        let free: Vec<Key> = relays.iter().map(|r| r.noise).filter(|k| !not.contains(k)).collect();
        let better: Vec<Key> = free.iter().filter(|k| !guards.contains(k)).copied().collect();
        let from = if better.is_empty() { free } else { better };
        pick(from.len())?.and_then(|i| from.get(i).copied()).ok_or_else(|| "There are no neighbours to be reached at yet.".into())
    }

    pub(crate) fn to_relay(&self, key: &Key) -> Result<Line> {
        self.circuit(Place { key: *key, addr: self.relay_addr(key)? })
    }

    /// Who a name is, asked in a way that doesn't say who asks. Whether it is who it was last time
    /// is for the caller to check (`Contacts`).
    pub fn lookup(&self, label: &str) -> Result<NameRecord> {
        let mut line = self.circuit(self.directory)?;
        match answer(&mut line, &Ask::Lookup { name: label.to_string() })? {
            Reply::Name { record } => {
                record.check()?;
                if record.name != label {
                    return Err("The directory answered about someone else.".into());
                }
                Ok(record)
            }
            _ => Err("The directory said something else.".into()),
        }
    }

    pub fn publish(&self, me: &Identity, label: &str, at: Vec<Key>, work: u64) -> Result<()> {
        let mut line = self.circuit(self.directory)?;
        answer(&mut line, &Ask::Publish { record: NameRecord::new(me, label, at, work) }).map(|_| ())
    }

    pub(crate) fn ask(line: &mut Line, ask: &Ask) -> Result<Reply> {
        answer(line, ask)
    }
}
