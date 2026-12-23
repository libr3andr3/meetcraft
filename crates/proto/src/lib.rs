// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! MeetCraft's signalling protocol, version 1: JSON text messages over a WebSocket, and the
//! server's side of it (`Hub`) as a state machine that does no I/O. Everything from a connection is
//! hostile: sizes are capped, permissions are checked on the server, never trusted from a client.

mod hub;
mod msg;

pub use hub::{ConnId, Hub, Limits, Out};
pub use msg::{ClientMsg, ControlAction, ErrorCode, LeftReason, PROTOCOL_VERSION, ServerMsg, WatchLine, decode_client, decode_server, encode};

/// Largest signalling message taken from a connection, in bytes (an SDP offer with many tracks fits).
pub const MAX_MESSAGE_BYTES: usize = 256 * 1024;
