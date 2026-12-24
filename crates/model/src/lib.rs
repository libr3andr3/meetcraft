// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! MeetCraft's data model: a meeting, the people in it, its chat, and the words and files that
//! invite someone to it. No I/O, no clock of its own: times are given by the caller.

mod invite;
mod meeting;

pub use invite::{JoinLink, NEIGHBOUR_SCHEME, ScheduledMeeting, civil, ics_escape, invite_text, parse_join_link};
pub use meeting::{ChatMessage, Meeting, Participant, ParticipantId, Role, WaitingPerson, format_meeting_id, normalize_meeting_id};

/// Longest name a person may carry into a meeting, in characters.
pub const MAX_NAME_CHARS: usize = 64;
/// Longest chat message, in bytes.
pub const MAX_CHAT_BYTES: usize = 8 * 1024;
/// Longest meeting topic, in characters.
pub const MAX_TOPIC_CHARS: usize = 200;
/// Most chat messages a meeting keeps; older ones are dropped.
pub const MAX_CHAT_MESSAGES: usize = 5000;

/// A name as it is shown: trimmed, control characters removed, cut at `MAX_NAME_CHARS`; `None` when
/// nothing is left.
pub fn clean_name(raw: &str) -> Option<String> {
    let name: String = raw.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(MAX_NAME_CHARS).collect();
    if name.is_empty() { None } else { Some(name) }
}

/// Text as it is kept: control characters but newline and tab removed, cut at a character boundary
/// within `max_bytes`.
pub fn clean_text(raw: &str, max_bytes: usize) -> String {
    let mut out = String::new();
    for c in raw.chars().filter(|c| !c.is_control() || *c == '\n' || *c == '\t') {
        if out.len() + c.len_utf8() > max_bytes {
            break;
        }
        out.push(c);
    }
    out.trim().to_string()
}

/// The two letters shown on a person's tile when their camera is off.
pub fn initials(name: &str) -> String {
    let mut words = name.split_whitespace();
    let first = words.next().and_then(|w| w.chars().next());
    let last = words.last().and_then(|w| w.chars().next());
    match (first, last) {
        (Some(a), Some(b)) => a.to_uppercase().chain(b.to_uppercase()).collect(),
        (Some(a), None) => a.to_uppercase().collect(),
        _ => "?".to_string(),
    }
}
