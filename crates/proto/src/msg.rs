// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The messages.

use meetcraft_model::{ChatMessage, Meeting, Participant, ParticipantId, Role, WaitingPerson};
use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 1;

/// What a client says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMsg {
    /// Start a meeting and enter it as its host.
    Create {
        name: String,
        #[serde(default)]
        topic: String,
        /// Empty: the server makes one.
        #[serde(default)]
        passcode: String,
        #[serde(default)]
        waiting_room: bool,
        /// The number wanted (a personal room, a scheduled meeting); empty: the server picks one.
        #[serde(default)]
        meeting: String,
    },
    Join {
        meeting: String,
        #[serde(default)]
        passcode: String,
        name: String,
    },
    Leave,
    Chat {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<ParticipantId>,
        text: String,
    },
    SetMuted {
        muted: bool,
    },
    SetVideo {
        on: bool,
    },
    SetHand {
        raised: bool,
    },
    SetSharing {
        on: bool,
    },
    Rename {
        name: String,
    },
    React {
        emoji: String,
    },
    // Those who manage the meeting:
    MuteAll,
    Mute {
        who: ParticipantId,
    },
    /// Ask someone to unmute; nobody is unmuted from outside.
    AskUnmute {
        who: ParticipantId,
    },
    LowerHand {
        who: ParticipantId,
    },
    Remove {
        who: ParticipantId,
    },
    Lock {
        locked: bool,
    },
    SetWaitingRoom {
        on: bool,
    },
    Admit {
        who: ParticipantId,
    },
    Deny {
        who: ParticipantId,
    },
    /// The host alone: make someone a co-host or an attendee again, or hand over hosting.
    SetRole {
        who: ParticipantId,
        role: Role,
    },
    SetTopic {
        topic: String,
    },
    /// The host alone: end the meeting for everyone.
    End,
    /// Media: a WebRTC offer for the server's selective forwarding unit.
    Offer {
        sdp: String,
    },
    /// Media: whose picture goes on each of this client's video lines, in order; `null` leaves a
    /// line empty.
    Watch {
        lines: Vec<Option<WatchLine>>,
    },
    /// Remote control of a shared screen, between two people in the meeting. The server only
    /// carries it; whoever shares decides whether to obey.
    Control {
        to: ParticipantId,
        action: ControlAction,
    },
    Ping,
}

/// One video line: a person's camera, or their shared screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchLine {
    pub who: ParticipantId,
    #[serde(default)]
    pub screen: bool,
}

/// A step in remote control. Positions are fractions of the shared picture, 0 to 65535.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ControlAction {
    /// A viewer asks to control.
    Request,
    /// Whoever shares says yes or no, or takes control back.
    Grant,
    Deny,
    Revoke,
    /// The viewer gives control back.
    Release,
    Move {
        x: u16,
        y: u16,
    },
    Button {
        button: u8,
        down: bool,
    },
    Scroll {
        dx: i16,
        dy: i16,
    },
    /// A key by its X11 keysym.
    Key {
        keysym: u32,
        down: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    BadMessage,
    NotInMeeting,
    AlreadyInMeeting,
    NoSuchMeeting,
    WrongPasscode,
    Locked,
    Full,
    NotAllowed,
    NoSuchPerson,
    /// The meeting number asked for is taken by a meeting that is going on.
    InUse,
    BadName,
    TooMany,
    Media,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeftReason {
    Left,
    Removed,
    Disconnected,
}

/// What a server says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMsg {
    Welcome {
        version: u32,
        server: String,
        /// Where a browser joins this server's meetings: `https://host:port`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        web: Option<String>,
    },
    /// You are in. `passcode` is what others need to follow you in.
    Joined {
        you: ParticipantId,
        passcode: String,
        meeting: Meeting,
    },
    /// You are in the waiting room until someone admits you.
    Waiting {
        topic: String,
    },
    Denied,
    ParticipantJoined {
        participant: Participant,
    },
    ParticipantLeft {
        id: ParticipantId,
        reason: LeftReason,
    },
    ParticipantChanged {
        participant: Participant,
    },
    Chat {
        message: ChatMessage,
    },
    MeetingChanged {
        topic: String,
        locked: bool,
        waiting_room: bool,
    },
    WaitingRoom {
        waiting: Vec<WaitingPerson>,
    },
    Reaction {
        from: ParticipantId,
        emoji: String,
    },
    /// Someone who manages the meeting muted you.
    MutedByHost,
    AskedToUnmute {
        by: ParticipantId,
    },
    Removed,
    Ended,
    Answer {
        sdp: String,
    },
    Control {
        from: ParticipantId,
        action: ControlAction,
    },
    Error {
        code: ErrorCode,
        message: String,
    },
    Pong,
}

pub fn encode<T: Serialize>(msg: &T) -> String {
    serde_json::to_string(msg).unwrap_or_else(|_| "{}".to_string())
}

pub fn decode_client(text: &str) -> Option<ClientMsg> {
    if text.len() > crate::MAX_MESSAGE_BYTES {
        return None;
    }
    serde_json::from_str(text).ok()
}

pub fn decode_server(text: &str) -> Option<ServerMsg> {
    if text.len() > 16 * 1024 * 1024 {
        return None;
    }
    serde_json::from_str(text).ok()
}
