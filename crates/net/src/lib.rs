// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The part of MeetCraft that owns sockets. `Host` carries a `Session`'s requests to a server and
//! the server's words back; `serve` runs a `Hub` behind a listener.

mod client;
mod server;

pub use client::Host;
pub use server::{MediaHook, NoMedia, ServerHandle, Web, WebTls, self_signed, serve, serve_with_web};

/// An unpredictable number from the system.
pub fn random_u64() -> u64 {
    let mut b = [0u8; 8];
    if getrandom::fill(&mut b).is_err() {
        // No system randomness: the clock is better than a constant; the server refuses to start
        // without it (see `serve`), so this only reaches a client's scheduled-meeting number.
        return std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
    }
    u64::from_le_bytes(b)
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}
