// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The directory: which name is which key, and which neighbours pass things on. It is asked about
//! names through a circuit, so it learns that someone looked for `ana`, not who.

use crate::identity::Key;
use crate::records::{Ask, NameRecord, RelayRecord, Reply, clean_label};
use crate::wire::{dial, hop_out};
use crate::{Result, lock, now};
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Relays in one answer (it has to fit in a frame), and names in all and new in an hour.
const MAX_RELAYS: usize = 150;
const MAX_NAMES: usize = 200_000;
const MAX_NEW_PER_HOUR: u32 = 500;
/// A relay that hasn't been heard of for this long is not handed out.
const RELAY_LIFE: Duration = Duration::from_secs(20 * 60);

struct Names {
    by_name: BTreeMap<String, NameRecord>,
    /// Lines in the file; the later one of a name counts.
    lines: usize,
    hour: Instant,
    new: u32,
}

pub struct Directory {
    dir: PathBuf,
    /// Relays on private addresses are taken too (a network of one's own, tests).
    private: bool,
    names: Mutex<Names>,
    relays: Mutex<HashMap<Key, (RelayRecord, Instant)>>,
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_unspecified()
                || ip.is_multicast()
                || ip.is_broadcast()
                || ip.is_documentation()
                || a == 0
                || a >= 240
                || (a == 100 && (64..128).contains(&b)))
        }
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(v4) => is_public(IpAddr::V4(v4)),
            None => ip.segments().first().is_some_and(|s| s & 0xe000 == 0x2000),
        },
    }
}

impl Directory {
    /// Kept in `dir`: `names.jsonl`, and `relays.allow`, the keys of the relays that are let in,
    /// one on a line, with whatever note after it.
    pub fn open(dir: &Path, private: bool) -> Result<Directory> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let path = dir.join("names.jsonl");
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            // Starting empty here would give every name away again.
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let mut by_name = BTreeMap::new();
        for line in text.lines() {
            match serde_json::from_str::<NameRecord>(line) {
                Ok(r) if r.check().is_ok() => {
                    by_name.insert(r.name.clone(), r);
                }
                _ => log::warn!("a line of {} is damaged and was left out", path.display()),
            }
        }
        let names = Names { lines: text.lines().count(), by_name, hour: Instant::now(), new: 0 };
        Ok(Directory { dir: dir.to_path_buf(), private, names: Mutex::new(names), relays: Mutex::default() })
    }

    /// Let a relay in.
    pub fn allow(&self, relay: &Key, note: &str) -> Result<()> {
        let note: String = note.chars().filter(|c| !c.is_control()).collect();
        let mut f = std::fs::OpenOptions::new().append(true).create(true).open(self.dir.join("relays.allow")).map_err(|e| e.to_string())?;
        writeln!(f, "{relay} {note}").map_err(|e| e.to_string())
    }

    fn allowed(&self, relay: &Key) -> bool {
        let list = std::fs::read_to_string(self.dir.join("relays.allow")).unwrap_or_default();
        list.lines().any(|l| l.split_whitespace().next().and_then(|k| k.parse::<Key>().ok()) == Some(*relay))
    }

    /// The relays heard of lately and still let in.
    pub fn relays(&self) -> Vec<RelayRecord> {
        let mut relays = lock(&self.relays);
        relays.retain(|k, (_, seen)| seen.elapsed() < RELAY_LIFE && self.allowed(k));
        relays.values().take(MAX_RELAYS).map(|(r, _)| r.clone()).collect()
    }

    fn announce(&self, relay: RelayRecord) -> Result<()> {
        relay.check()?;
        if !self.private && !is_public(relay.addr.ip()) {
            return Err("That is not a public address.".into());
        }
        if !self.allowed(&relay.noise) {
            return Err(format!("This relay has not been let in yet. Whoever runs the directory adds its key: {}", relay.noise));
        }
        // Only what can be reached, and is who it says, is handed out.
        let line = dial(relay.addr, Duration::from_secs(8)).map_err(|e| format!("{} can't be reached: {e}", relay.addr))?;
        hop_out(line, &relay.noise)?.grip.close();
        lock(&self.relays).insert(relay.noise, (relay, Instant::now()));
        Ok(())
    }

    fn publish(&self, record: NameRecord) -> Result<()> {
        record.check()?;
        let mut names = lock(&self.names);
        match names.by_name.get(&record.name) {
            Some(old) if old.id != record.id => return Err(format!("{} belongs to someone else.", record.name)),
            Some(old) if old.when > record.when => return Err("A later record is known already.".into()),
            Some(_) => {}
            None => {
                if names.hour.elapsed() > Duration::from_secs(3600) {
                    (names.hour, names.new) = (Instant::now(), 0);
                }
                if names.by_name.len() >= MAX_NAMES || names.new >= MAX_NEW_PER_HOUR {
                    return Err("Too many new names just now. Try again in an hour.".into());
                }
                names.new += 1;
            }
        }
        let line = serde_json::to_string(&record).map_err(|e| e.to_string())?;
        let path = self.dir.join("names.jsonl");
        let old = names.by_name.insert(record.name.clone(), record.clone());
        let kept = if names.lines > names.by_name.len() * 2 + 1000 {
            // Mostly lines that later ones replaced: write it anew, whole or not at all.
            let all: String = names.by_name.values().filter_map(|r| serde_json::to_string(r).ok()).map(|l| l + "\n").collect();
            let new = self.dir.join("names.new");
            std::fs::write(&new, all).and_then(|()| std::fs::rename(&new, &path)).map(|()| names.lines = names.by_name.len())
        } else {
            let file = std::fs::OpenOptions::new().append(true).create(true).open(&path);
            file.and_then(|mut f| f.write_all(format!("{line}\n").as_bytes())).map(|()| names.lines += 1)
        };
        kept.map_err(|e| {
            // Nothing is promised that isn't kept.
            match old {
                Some(o) => names.by_name.insert(record.name.clone(), o),
                None => names.by_name.remove(&record.name),
            };
            log::error!("{}: {e}", path.display());
            "The directory couldn't keep that.".to_string()
        })
    }

    pub(crate) fn answer(&self, ask: Ask) -> Option<Reply> {
        let done = |r: Result<()>| match r {
            Ok(()) => Reply::Ok,
            Err(why) => Reply::No { why },
        };
        Some(match ask {
            Ask::Relays => Reply::Relays { relays: self.relays() },
            Ask::Announce { relay } => done(self.announce(relay)),
            Ask::Publish { record } => done(self.publish(record)),
            Ask::Lookup { name } => match clean_label(&name).and_then(|n| lock(&self.names).by_name.get(&n).cloned()) {
                Some(record) => Reply::Name { record },
                None => Reply::No { why: "Nobody has that name.".into() },
            },
            _ => return None,
        })
    }
}

/// How long ago a record was signed, in seconds.
pub(crate) fn age(r: &NameRecord) -> u64 {
    now().saturating_sub(r.when)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Identity;

    #[test]
    fn a_name_stays_with_its_key() {
        let dir = std::env::temp_dir().join(format!("yaya-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (ana, eve) = (Identity::new().unwrap(), Identity::new().unwrap());
        let work = NameRecord::work_for("ana", &ana.id());
        let record = NameRecord::new(&ana, "ana", vec![], work);
        {
            let d = Directory::open(&dir, true).unwrap();
            d.publish(record.clone()).unwrap();
            let theft = NameRecord::new(&eve, "ana", vec![], NameRecord::work_for("ana", &eve.id()));
            assert!(d.publish(theft).unwrap_err().contains("someone else"));
            // No work, a changed record, an older one.
            assert!(d.publish(NameRecord::new(&eve, "eve-two", vec![], 0)).is_err());
            assert!(d.publish(NameRecord { noise: eve.noise(), ..record.clone() }).unwrap_err().contains("not signed"));
            let mut later = record.clone();
            later.when += 5;
            assert!(d.publish(later).is_err());
        }
        // It is still hers after a restart.
        let d = Directory::open(&dir, true).unwrap();
        assert!(matches!(d.answer(Ask::Lookup { name: "Ana.yaya.tech".into() }), Some(Reply::Name { record: r }) if r == record));
        assert!(matches!(d.answer(Ask::Lookup { name: "bob".into() }), Some(Reply::No { .. })));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_public_addresses() {
        for bad in ["127.0.0.1", "10.1.2.3", "192.168.0.4", "100.64.0.1", "169.254.1.1", "::1", "fe80::1", "fd00::1", "::ffff:10.0.0.1", "0.0.0.0"] {
            assert!(!is_public(bad.parse().unwrap()), "{bad}");
        }
        assert!(is_public("8.8.8.8".parse().unwrap()) && is_public("2606:4700::1".parse().unwrap()));
    }
}
