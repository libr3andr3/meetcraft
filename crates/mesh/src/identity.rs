// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Who someone is: one secret of 32 bytes, from which come a key that signs (their name, their
//! place in the network) and a key that conversations are set up with.

use crate::Result;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};
use std::net::Ipv4Addr;
use std::path::Path;

/// A public key, written as 64 hexadecimal digits.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key(pub [u8; 32]);

impl std::fmt::Display for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self}")
    }
}

impl std::str::FromStr for Key {
    type Err = String;
    fn from_str(s: &str) -> Result<Key> {
        unhex(s).and_then(|v| v.try_into().ok()).map(Key).ok_or_else(|| "A key is 64 hexadecimal digits.".to_string())
    }
}

impl Serialize for Key {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Key {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Key, D::Error> {
        String::deserialize(d)?.parse().map_err(serde::de::Error::custom)
    }
}

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || s.len() > 4096 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    s.as_bytes().chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok()).collect()
}

fn derive(seed: &[u8; 32], what: &str) -> [u8; 32] {
    Sha256::new().chain_update(b"yaya-mesh/1 key ").chain_update(what).chain_update([0]).chain_update(seed).finalize().into()
}

pub struct Identity {
    seed: [u8; 32],
    sign: SigningKey,
    pub(crate) noise_secret: [u8; 32],
    noise: Key,
}

impl Identity {
    pub fn from_seed(seed: [u8; 32]) -> Identity {
        let noise_secret = derive(&seed, "noise");
        let noise = Key(curve25519_dalek::MontgomeryPoint::mul_base_clamped(noise_secret).to_bytes());
        Identity { sign: SigningKey::from_bytes(&derive(&seed, "sign")), seed, noise_secret, noise }
    }

    pub fn new() -> Result<Identity> {
        Ok(Identity::from_seed(crate::random()?))
    }

    /// The one kept in `path`, or a new one kept there from now on, readable by its owner alone.
    pub fn load_or_create(path: &Path) -> Result<Identity> {
        let wrong = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        match std::fs::read_to_string(path) {
            Ok(s) => Ok(Identity::from_seed(s.trim().parse::<Key>().map_err(|e| wrong(&e))?.0)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let me = Identity::new()?;
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir).map_err(|e| wrong(&e))?;
                }
                let mut options = std::fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
                let mut f = options.open(path).map_err(|e| wrong(&e))?;
                std::io::Write::write_all(&mut f, format!("{}\n", Key(me.seed)).as_bytes()).map_err(|e| wrong(&e))?;
                Ok(me)
            }
            Err(e) => Err(wrong(&e)),
        }
    }

    /// The key that signs.
    pub fn id(&self) -> Key {
        Key(self.sign.verifying_key().to_bytes())
    }

    /// The key conversations are set up with.
    pub fn noise(&self) -> Key {
        self.noise
    }

    pub fn fingerprint(&self) -> String {
        fingerprint(&self.id(), &self.noise)
    }

    pub(crate) fn signature(&self, bytes: &[u8]) -> String {
        hex(&self.sign.sign(bytes).to_bytes())
    }
}

/// Did the owner of `id` sign these bytes?
pub(crate) fn signed_by(id: &Key, bytes: &[u8], signature: &str) -> bool {
    let Some(sig) = unhex(signature).and_then(|v| <[u8; 64]>::try_from(v).ok()) else { return false };
    VerifyingKey::from_bytes(&id.0).is_ok_and(|k| k.verify_strict(bytes, &Signature::from_bytes(&sig)).is_ok())
}

/// Both public keys in 24 letters (120 bits), short enough to read to each other or to put after
/// a name: `ana.yaya.tech#abcd-…`.
pub fn fingerprint(id: &Key, noise: &Key) -> String {
    const LETTERS: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let h = Sha256::new().chain_update(b"yaya-mesh/1 fingerprint").chain_update(id.0).chain_update(noise.0).finalize();
    let (mut bits, mut held, mut out) = (0u32, 0u32, String::new());
    for b in h.iter().take(15) {
        held = (held << 8) | u32::from(*b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            let i = ((held >> bits) & 31) as usize;
            if out.len() % 5 == 4 {
                out.push('-');
            }
            out.push(LETTERS.get(i).copied().unwrap_or(b'a') as char);
        }
    }
    out
}

/// The loopback address a person's meetings are at, on their own computer and on that of whoever
/// calls them: one for each person, so that hosting and calling don't get in each other's way.
pub fn service_ip(id: &Key) -> Ipv4Addr {
    let [a, b, c, ..] = <[u8; 32]>::from(Sha256::new().chain_update(b"yaya-mesh/1 service").chain_update(id.0).finalize());
    Ipv4Addr::new(127, 64 + a % 64, b, 1 + c % 254)
}
