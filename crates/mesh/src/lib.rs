// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The neighbour network. A person has a name (`ana.yaya.tech`) that stands for a key; calls
//! between two people go through relays run by neighbours, each of which knows only the one
//! before it and the one after it. `docs/neighbour-network.md` says how, and against whom it
//! protects and against whom it doesn't.
//!
//! Every cryptographic step is a Noise handshake (`snow`) or an Ed25519 signature
//! (`ed25519-dalek`): nothing here makes up a cipher of its own.

mod circuit;
mod contacts;
mod directory;
mod identity;
mod records;
mod relay;
mod tunnel;
mod wire;

pub use circuit::{Net, Place, place_of};
pub use contacts::Contacts;
pub use directory::Directory;
pub use identity::{Identity, Key, fingerprint, service_ip};
pub use records::{DOMAIN, NameRecord, RelayRecord, WORK_BITS, clean_label, full_name, split_address};
pub use relay::{Relay, RelayHandle};
pub use tunnel::{Call, Doors, HostHandle, Policy, call, host};

/// What went wrong, in words for a person.
pub type Result<T> = std::result::Result<T, String>;

pub(crate) fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub(crate) fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).map_err(|e| format!("No system randomness: {e}"))?;
    Ok(b)
}

/// One of `0..n`, each as likely as the others. `None` when there is nothing to choose from.
pub(crate) fn pick(n: usize) -> Result<Option<usize>> {
    let n = n as u64;
    if n == 0 {
        return Ok(None);
    }
    let fair = u64::MAX - u64::MAX % n;
    loop {
        let r = u64::from_le_bytes(random()?);
        if r < fair {
            return Ok(Some((r % n) as usize));
        }
    }
}
