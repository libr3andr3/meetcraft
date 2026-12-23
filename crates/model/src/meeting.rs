// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A meeting and the people in it.

use serde::{Deserialize, Serialize};

/// A person's number within one meeting; never reused in that meeting.
pub type ParticipantId = u32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Host,
    CoHost,
    Attendee,
}

impl Role {
    /// Hosts and co-hosts may mute, admit, remove and lock.
    pub fn can_manage(self) -> bool {
        matches!(self, Role::Host | Role::CoHost)
    }
    pub fn label(self) -> &'static str {
        match self {
            Role::Host => "Host",
            Role::CoHost => "Co-host",
            Role::Attendee => "",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Participant {
    pub id: ParticipantId,
    pub name: String,
    pub role: Role,
    pub muted: bool,
    pub video: bool,
    pub hand: bool,
    pub sharing: bool,
    /// Milliseconds since the Unix epoch, by the server's clock.
    pub joined_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: u64,
    pub from: ParticipantId,
    pub from_name: String,
    /// `None`: to everyone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<ParticipantId>,
    pub text: String,
    pub at: u64,
}

/// Someone held in the waiting room.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitingPerson {
    pub id: ParticipantId,
    pub name: String,
}

/// What everyone in a meeting sees of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Meeting {
    /// Digits only.
    pub id: String,
    pub topic: String,
    pub locked: bool,
    pub waiting_room: bool,
    pub started_at: u64,
    pub participants: Vec<Participant>,
    pub chat: Vec<ChatMessage>,
    /// Filled only for those who may admit.
    #[serde(default)]
    pub waiting: Vec<WaitingPerson>,
}

impl Meeting {
    pub fn participant(&self, id: ParticipantId) -> Option<&Participant> {
        self.participants.iter().find(|p| p.id == id)
    }
    pub fn participant_mut(&mut self, id: ParticipantId) -> Option<&mut Participant> {
        self.participants.iter_mut().find(|p| p.id == id)
    }
    pub fn host(&self) -> Option<&Participant> {
        self.participants.iter().find(|p| p.role == Role::Host)
    }
    /// Find someone by number or by name (exact first, then a case-blind beginning).
    pub fn find(&self, who: &str) -> Option<&Participant> {
        if let Ok(id) = who.trim().parse::<ParticipantId>() {
            return self.participant(id);
        }
        let want = who.trim().to_lowercase();
        self.participants
            .iter()
            .find(|p| p.name.to_lowercase() == want)
            .or_else(|| self.participants.iter().find(|p| p.name.to_lowercase().starts_with(&want)))
    }
}

/// `1234567890` as people read it: `123 456 7890`.
pub fn format_meeting_id(id: &str) -> String {
    let digits: Vec<char> = id.chars().filter(char::is_ascii_digit).collect();
    let n = digits.len();
    let mut out = String::new();
    for (i, c) in digits.iter().enumerate() {
        // Two groups of three, then the rest.
        if (i == 3 || i == 6) && i < n {
            out.push(' ');
        }
        out.push(*c);
    }
    out
}

/// What someone typed or pasted as a meeting number: its digits, when there are 9 to 11 of them.
pub fn normalize_meeting_id(raw: &str) -> Option<String> {
    if raw.chars().any(|c| !(c.is_ascii_digit() || c == ' ' || c == '-')) {
        return None;
    }
    let digits: String = raw.chars().filter(char::is_ascii_digit).collect();
    (9..=11).contains(&digits.len()).then_some(digits)
}
