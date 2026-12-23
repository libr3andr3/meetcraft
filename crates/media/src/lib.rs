// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! MeetCraft's media. Audio is Opus over WebRTC (ICE, DTLS, SRTP), so that a browser can be the
//! other end one day. A client sends its microphone on one line and hears the meeting on a few
//! fixed lines; the server's forwarding unit (`Sfu`) puts whoever is talking onto those lines, so
//! nothing is ever renegotiated when people come and go.

mod audio;
#[cfg(feature = "devices")]
mod camera;
mod client;
#[cfg(feature = "devices")]
mod devices;
mod link;
#[cfg(feature = "devices")]
mod screen;
mod sfu;
mod video;
mod vrecv;
mod vsend;

pub use audio::{FRAME, Mixer, RATE, Resampler, level_dbov};
pub use client::{AudioIn, AudioOut, MediaClient, MediaUp};
pub use link::{DeviceList, MediaLink, ShownFrame};
pub use sfu::Sfu;
pub use video::{FrameStore, I420, RgbaFrame, VideoKey, Waker, packed_to_i420, to_rgba, yuyv_to_i420};
pub use vsend::{VideoIn, probe};

/// How many pictures of other people (cameras and shared screens) a client receives at once.
pub const VIDEO_SLOTS: usize = 6;

/// How many people a client hears at once.
pub const LISTEN_SLOTS: usize = 3;

pub(crate) fn install_crypto() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| str0m::crypto::from_feature_flags().install_process_default());
}
