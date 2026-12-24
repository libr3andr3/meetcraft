// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the directory holds, signed by whom it is about, and what is said to a relay.

use crate::identity::{Identity, Key, fingerprint, signed_by};
use crate::{Result, now};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::net::SocketAddr;

/// Names are subdomains of this one.
pub const DOMAIN: &str = "yaya.tech";
/// The work a new name costs: about a million hashes, a second or so. It makes taking every name
/// there is expensive; the directory can't count by address, as it never sees one.
pub const WORK_BITS: u32 = 20;
/// Relays a name can be reached at.
pub(crate) const MAX_AT: usize = 4;
/// A clock may be this wrong.
const SKEW: u64 = 600;

const RESERVED: &[&str] = &[
    "www",
    "mail",
    "smtp",
    "imap",
    "pop",
    "ftp",
    "api",
    "app",
    "admin",
    "root",
    "ns1",
    "ns2",
    "dns",
    "vpn",
    "meet",
    "talk",
    "chat",
    "directory",
    "relay",
    "support",
    "help",
    "security",
    "abuse",
    "postmaster",
    "hostmaster",
    "webmaster",
    "status",
    "blog",
    "docs",
    "dev",
    "test",
    "yaya",
];

/// The part before the domain, when it can be a name: 3 to 32 of `a-z 0-9 -`, starting and
/// ending with a letter or digit. Takes `ana` and `ana.yaya.tech` in any case.
pub fn clean_label(name: &str) -> Option<String> {
    let name = name.trim().to_ascii_lowercase();
    let label = name.strip_suffix(DOMAIN).and_then(|n| n.strip_suffix('.')).unwrap_or(&name);
    let fine = (3..=32).contains(&label.len())
        && label.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !label.starts_with('-')
        && !label.ends_with('-')
        // `xn--…` would show as other letters in a browser.
        && label.get(2..4) != Some("--")
        && !RESERVED.contains(&label);
    fine.then(|| label.to_string())
}

pub fn full_name(label: &str) -> String {
    format!("{label}.{DOMAIN}")
}

/// `ana.yaya.tech` or `ana.yaya.tech#fingerprint` as a label and the fingerprint asked for.
pub fn split_address(address: &str) -> Option<(String, Option<String>)> {
    let (name, print) = match address.split_once('#') {
        Some((n, p)) => (n, Some(p.trim().to_ascii_lowercase())),
        None => (address, None),
    };
    Some((clean_label(name)?, print))
}

/// "This name is mine, and these relays know how to reach me."
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NameRecord {
    /// Without the domain.
    pub name: String,
    pub id: Key,
    pub noise: Key,
    /// The relays (by key) that hold a line open to this person.
    pub at: Vec<Key>,
    /// Seconds since the epoch when it was signed; a later one replaces an earlier one.
    pub when: u64,
    pub work: u64,
    pub sig: String,
}

fn work_bits(name: &str, id: &Key, work: u64) -> u32 {
    let h = Sha256::new().chain_update(b"yaya-mesh/1 work").chain_update(id.0).chain_update(work.to_le_bytes()).chain_update(name).finalize();
    let mut bits = 0;
    for b in h.iter() {
        bits += b.leading_zeros();
        if *b != 0 {
            break;
        }
    }
    bits
}

impl NameRecord {
    /// Do the work for a name. Takes about a second.
    pub fn work_for(name: &str, id: &Key) -> u64 {
        (0..u64::MAX).find(|w| work_bits(name, id, *w) >= WORK_BITS).unwrap_or(0)
    }

    pub fn new(me: &Identity, name: &str, at: Vec<Key>, work: u64) -> NameRecord {
        let mut r = NameRecord { name: name.to_string(), id: me.id(), noise: me.noise(), at, when: now(), work, sig: String::new() };
        r.sig = me.signature(&r.bytes());
        r
    }

    fn bytes(&self) -> Vec<u8> {
        let mut b = b"yaya-mesh/1 name\0".to_vec();
        b.extend_from_slice(&(self.name.len() as u64).to_le_bytes());
        b.extend_from_slice(self.name.as_bytes());
        b.extend_from_slice(&self.id.0);
        b.extend_from_slice(&self.noise.0);
        b.extend_from_slice(&self.when.to_le_bytes());
        b.extend_from_slice(&self.work.to_le_bytes());
        for k in &self.at {
            b.extend_from_slice(&k.0);
        }
        b
    }

    pub fn check(&self) -> Result<()> {
        if clean_label(&self.name).as_deref() != Some(self.name.as_str()) {
            return Err("That can't be a name.".into());
        }
        if self.at.len() > MAX_AT || self.when > now().saturating_add(SKEW) {
            return Err("That record is not well formed (or a clock is wrong).".into());
        }
        if work_bits(&self.name, &self.id, self.work) < WORK_BITS {
            return Err("The work for this name was not done.".into());
        }
        if !signed_by(&self.id, &self.bytes(), &self.sig) {
            return Err("That record is not signed by its owner.".into());
        }
        Ok(())
    }

    pub fn fingerprint(&self) -> String {
        fingerprint(&self.id, &self.noise)
    }
}

/// "I pass things on, at this address."
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayRecord {
    pub id: Key,
    pub noise: Key,
    /// A number, never a name: nothing in this network asks the DNS.
    pub addr: SocketAddr,
    pub when: u64,
    pub sig: String,
}

impl RelayRecord {
    pub fn new(me: &Identity, addr: SocketAddr) -> RelayRecord {
        let mut r = RelayRecord { id: me.id(), noise: me.noise(), addr, when: now(), sig: String::new() };
        r.sig = me.signature(&r.bytes());
        r
    }
    fn bytes(&self) -> Vec<u8> {
        let mut b = b"yaya-mesh/1 relay\0".to_vec();
        b.extend_from_slice(&self.id.0);
        b.extend_from_slice(&self.noise.0);
        b.extend_from_slice(&self.when.to_le_bytes());
        b.extend_from_slice(self.addr.to_string().as_bytes());
        b
    }
    pub fn check(&self) -> Result<()> {
        if self.when > now().saturating_add(SKEW) || self.when < now().saturating_sub(SKEW) {
            return Err("That announcement is old, or a clock is wrong.".into());
        }
        if !self.check_signature() {
            return Err("That announcement is not signed by the relay.".into());
        }
        Ok(())
    }
    pub(crate) fn check_signature(&self) -> bool {
        signed_by(&self.id, &self.bytes(), &self.sig)
    }
}

/// What is asked of a relay or of the directory, over a line only it can read.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "ask", rename_all = "snake_case")]
pub(crate) enum Ask {
    /// Connect to that relay and from then on pass everything on.
    Extend {
        to: Key,
    },
    /// Keep this line, and say on it when someone wants `id`. `sig` signs the handshake of this
    /// very line with that key.
    Listen {
        id: Key,
        sig: String,
    },
    /// Join this line to one from whoever listens as `id`.
    Connect {
        id: Key,
    },
    /// This is the line for the caller announced with this token.
    Accept {
        token: Key,
    },
    Ping,
    // The directory alone:
    Relays,
    Announce {
        relay: RelayRecord,
    },
    Publish {
        record: NameRecord,
    },
    Lookup {
        name: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub(crate) enum Reply {
    Ok,
    No { why: String },
    Pong,
    Incoming { token: Key },
    Relays { relays: Vec<RelayRecord> },
    Name { record: NameRecord },
}

/// What a listener signs: "on this line, and no other, I am `id`".
pub(crate) fn listen_bytes(handshake: &[u8]) -> Vec<u8> {
    [b"yaya-mesh/1 listen\0".as_slice(), handshake].concat()
}
