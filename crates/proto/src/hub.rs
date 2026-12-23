// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The server's rooms. `Hub::handle` takes one message from one connection and says what to send
//! to whom; the host around it owns the sockets, the clock and the randomness.

use crate::msg::{ClientMsg, ErrorCode, LeftReason, PROTOCOL_VERSION, ServerMsg};
use meetcraft_model::{
    ChatMessage, MAX_CHAT_BYTES, MAX_CHAT_MESSAGES, MAX_TOPIC_CHARS, Meeting, Participant, ParticipantId, Role, WaitingPerson, clean_name,
    clean_text, normalize_meeting_id,
};
use std::collections::BTreeMap;

/// One signalling connection, numbered by the host.
pub type ConnId = u64;

/// A message for a connection.
pub type Out = (ConnId, ServerMsg);

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_meetings: usize,
    pub max_participants: usize,
    pub max_waiting: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { max_meetings: 500, max_participants: 100, max_waiting: 100 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    In,
    Waiting,
}

#[derive(Debug, Clone)]
struct Seat {
    meeting: String,
    id: ParticipantId,
    place: Place,
}

struct Room {
    meeting: Meeting,
    passcode: String,
    next_participant: ParticipantId,
    next_chat: u64,
    /// Who is in or waiting, and on which connection.
    conns: BTreeMap<ParticipantId, ConnId>,
    waiting: Vec<WaitingPerson>,
}

impl Room {
    fn conn(&self, id: ParticipantId) -> Option<ConnId> {
        self.conns.get(&id).copied()
    }
    /// The connections of everyone in the meeting (not of those waiting).
    fn everyone(&self) -> Vec<ConnId> {
        self.meeting.participants.iter().filter_map(|p| self.conn(p.id)).collect()
    }
    fn managers(&self) -> Vec<ConnId> {
        self.meeting.participants.iter().filter(|p| p.role.can_manage()).filter_map(|p| self.conn(p.id)).collect()
    }
    fn to_all(&self, out: &mut Vec<Out>, msg: ServerMsg) {
        out.extend(self.everyone().into_iter().map(|c| (c, msg.clone())));
    }
    fn waiting_changed(&self, out: &mut Vec<Out>) {
        out.extend(self.managers().into_iter().map(|c| (c, ServerMsg::WaitingRoom { waiting: self.waiting.clone() })));
    }
    /// The meeting as one person sees it: private chat of others left out, the waiting list only
    /// for those who manage.
    fn view_for(&self, id: ParticipantId) -> Meeting {
        let mut m = self.meeting.clone();
        m.chat.retain(|c| c.to.is_none() || c.to == Some(id) || c.from == id);
        m.waiting = if m.participant(id).is_some_and(|p| p.role.can_manage()) { self.waiting.clone() } else { Vec::new() };
        m
    }
}

/// Every meeting on a server.
pub struct Hub {
    name: String,
    /// Where browsers join, told to every client.
    web: Option<String>,
    limits: Limits,
    rooms: BTreeMap<String, Room>,
    seats: BTreeMap<ConnId, Seat>,
}

fn err(conn: ConnId, code: ErrorCode, message: &str) -> Vec<Out> {
    vec![(conn, ServerMsg::Error { code, message: message.to_string() })]
}

impl Hub {
    pub fn new(name: &str, limits: Limits) -> Self {
        Hub { name: name.to_string(), web: None, limits, rooms: BTreeMap::new(), seats: BTreeMap::new() }
    }

    /// Say where browsers join this server's meetings (`https://host:port`).
    pub fn set_web(&mut self, base: Option<String>) {
        self.web = base;
    }

    /// What a new connection is told first.
    pub fn welcome(&self) -> ServerMsg {
        ServerMsg::Welcome { version: PROTOCOL_VERSION, server: self.name.clone(), web: self.web.clone() }
    }

    pub fn meeting_count(&self) -> usize {
        self.rooms.len()
    }

    /// The meeting a connection is in (not waiting for), and who it is there.
    pub fn seat_of(&self, conn: ConnId) -> Option<(&str, ParticipantId)> {
        self.seats.get(&conn).filter(|s| s.place == Place::In).map(|s| (s.meeting.as_str(), s.id))
    }

    /// The connections of the others in the same meeting.
    pub fn peers_of(&self, conn: ConnId) -> Vec<(ConnId, ParticipantId)> {
        let Some(seat) = self.seats.get(&conn).filter(|s| s.place == Place::In) else { return Vec::new() };
        let Some(room) = self.rooms.get(&seat.meeting) else { return Vec::new() };
        room.meeting.participants.iter().filter(|p| p.id != seat.id).filter_map(|p| room.conn(p.id).map(|c| (c, p.id))).collect()
    }

    /// One message from one connection. `now` is milliseconds since the epoch; `rand` gives
    /// unpredictable numbers (meeting numbers and passcodes come from it).
    pub fn handle(&mut self, conn: ConnId, msg: ClientMsg, now: u64, rand: &mut dyn FnMut() -> u64) -> Vec<Out> {
        match msg {
            ClientMsg::Ping => vec![(conn, ServerMsg::Pong)],
            ClientMsg::Create { name, topic, passcode, waiting_room, meeting } => {
                self.create(conn, &name, &topic, &passcode, waiting_room, &meeting, now, rand)
            }
            ClientMsg::Join { meeting, passcode, name } => self.join(conn, &meeting, &passcode, &name, now),
            ClientMsg::Leave => self.leave(conn, LeftReason::Left),
            // Media is the host's business; it answers offers itself.
            ClientMsg::Offer { .. } | ClientMsg::Watch { .. } => err(conn, ErrorCode::Media, "This server carries no media."),
            other => self.in_meeting(conn, other, now),
        }
    }

    /// A connection closed.
    pub fn disconnect(&mut self, conn: ConnId) -> Vec<Out> {
        let out = self.leave(conn, LeftReason::Disconnected);
        out.into_iter().filter(|(c, _)| *c != conn).collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn create(
        &mut self,
        conn: ConnId,
        name: &str,
        topic: &str,
        passcode: &str,
        waiting_room: bool,
        wanted: &str,
        now: u64,
        rand: &mut dyn FnMut() -> u64,
    ) -> Vec<Out> {
        if self.seats.contains_key(&conn) {
            return err(conn, ErrorCode::AlreadyInMeeting, "Leave the meeting you are in first.");
        }
        let Some(name) = clean_name(name) else { return err(conn, ErrorCode::BadName, "A name is needed.") };
        if self.rooms.len() >= self.limits.max_meetings {
            return err(conn, ErrorCode::TooMany, "This server has no room for another meeting.");
        }
        let mut id = String::new();
        if !wanted.trim().is_empty() {
            // A number of one's own: ten digits, free now, and never without a passcode (a
            // number that is known ahead must not be enough to get in).
            let Some(n) = normalize_meeting_id(wanted).filter(|n| n.len() == 10 && !n.starts_with('0')) else {
                return err(conn, ErrorCode::BadMessage, "A meeting number is ten digits.");
            };
            if passcode.chars().filter(char::is_ascii_alphanumeric).count() < 6 {
                return err(conn, ErrorCode::BadMessage, "A meeting with a number of its own needs a passcode of six characters or more.");
            }
            if self.rooms.contains_key(&n) {
                return err(conn, ErrorCode::InUse, "A meeting with that number is going on.");
            }
            id = n;
        }
        for _ in 0..if id.is_empty() { 64 } else { 0 } {
            // Ten digits, the first never zero.
            let n = 1_000_000_000 + rand() % 9_000_000_000;
            if !self.rooms.contains_key(&n.to_string()) {
                id = n.to_string();
                break;
            }
        }
        if id.is_empty() {
            return err(conn, ErrorCode::TooMany, "No meeting number is free.");
        }
        let passcode: String = if passcode.is_empty() {
            const LETTERS: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
            (0..8).filter_map(|_| LETTERS.get((rand() % LETTERS.len() as u64) as usize).map(|b| *b as char)).collect()
        } else {
            passcode.chars().filter(char::is_ascii_alphanumeric).take(32).collect()
        };
        let topic = if topic.trim().is_empty() {
            format!("{name}'s meeting")
        } else {
            clean_text(topic, MAX_TOPIC_CHARS * 4).chars().take(MAX_TOPIC_CHARS).collect()
        };
        let host = Participant { id: 1, name, role: Role::Host, muted: false, video: false, hand: false, sharing: false, joined_at: now };
        let meeting = Meeting {
            id: id.clone(),
            topic,
            locked: false,
            waiting_room,
            started_at: now,
            participants: vec![host],
            chat: Vec::new(),
            waiting: Vec::new(),
        };
        let mut room = Room { meeting, passcode: passcode.clone(), next_participant: 2, next_chat: 1, conns: BTreeMap::new(), waiting: Vec::new() };
        room.conns.insert(1, conn);
        let view = room.view_for(1);
        self.rooms.insert(id.clone(), room);
        self.seats.insert(conn, Seat { meeting: id, id: 1, place: Place::In });
        vec![(conn, ServerMsg::Joined { you: 1, passcode, meeting: view })]
    }

    fn join(&mut self, conn: ConnId, meeting: &str, passcode: &str, name: &str, now: u64) -> Vec<Out> {
        if self.seats.contains_key(&conn) {
            return err(conn, ErrorCode::AlreadyInMeeting, "Leave the meeting you are in first.");
        }
        let Some(name) = clean_name(name) else { return err(conn, ErrorCode::BadName, "A name is needed.") };
        let Some(id) = normalize_meeting_id(meeting) else { return err(conn, ErrorCode::NoSuchMeeting, "That is not a meeting number.") };
        let limits = self.limits;
        let Some(room) = self.rooms.get_mut(&id) else { return err(conn, ErrorCode::NoSuchMeeting, "No such meeting on this server.") };
        // The same answer in the same time whatever is wrong with the passcode.
        if !same_bytes(room.passcode.as_bytes(), passcode.as_bytes()) {
            return err(conn, ErrorCode::WrongPasscode, "The passcode is not right.");
        }
        if room.meeting.locked {
            return err(conn, ErrorCode::Locked, "The meeting is locked.");
        }
        let pid = room.next_participant;
        if room.meeting.waiting_room {
            if room.waiting.len() >= limits.max_waiting {
                return err(conn, ErrorCode::Full, "The waiting room is full.");
            }
            room.next_participant = pid.saturating_add(1);
            room.waiting.push(WaitingPerson { id: pid, name });
            room.conns.insert(pid, conn);
            let mut out = vec![(conn, ServerMsg::Waiting { topic: room.meeting.topic.clone() })];
            room.waiting_changed(&mut out);
            self.seats.insert(conn, Seat { meeting: id, id: pid, place: Place::Waiting });
            return out;
        }
        if room.meeting.participants.len() >= limits.max_participants {
            return err(conn, ErrorCode::Full, "The meeting is full.");
        }
        room.next_participant = pid.saturating_add(1);
        let out = enter(room, conn, pid, name, now);
        self.seats.insert(conn, Seat { meeting: id, id: pid, place: Place::In });
        out
    }

    fn leave(&mut self, conn: ConnId, reason: LeftReason) -> Vec<Out> {
        let Some(seat) = self.seats.remove(&conn) else { return err(conn, ErrorCode::NotInMeeting, "You are not in a meeting.") };
        let Some(room) = self.rooms.get_mut(&seat.meeting) else { return Vec::new() };
        room.conns.remove(&seat.id);
        let mut out = Vec::new();
        if seat.place == Place::Waiting {
            room.waiting.retain(|w| w.id != seat.id);
            room.waiting_changed(&mut out);
            return out;
        }
        let was_host = room.meeting.participant(seat.id).is_some_and(|p| p.role == Role::Host);
        room.meeting.participants.retain(|p| p.id != seat.id);
        if room.meeting.participants.is_empty() {
            // The last one out: the meeting is over, and nobody waits for it any longer.
            let waiting: Vec<ConnId> = room.waiting.iter().filter_map(|w| room.conn(w.id)).collect();
            self.rooms.remove(&seat.meeting);
            for c in waiting {
                self.seats.remove(&c);
                out.push((c, ServerMsg::Ended));
            }
            return out;
        }
        room.to_all(&mut out, ServerMsg::ParticipantLeft { id: seat.id, reason });
        if was_host {
            // Hosting passes to a co-host, else to whoever has been in longest.
            let next = room.meeting.participants.iter().find(|p| p.role == Role::CoHost).or_else(|| room.meeting.participants.first()).map(|p| p.id);
            if let Some(p) = next.and_then(|id| room.meeting.participant_mut(id)) {
                p.role = Role::Host;
                let p = p.clone();
                let view_conn = room.conn(p.id);
                room.to_all(&mut out, ServerMsg::ParticipantChanged { participant: p });
                if let Some(c) = view_conn {
                    out.push((c, ServerMsg::WaitingRoom { waiting: room.waiting.clone() }));
                }
            }
        }
        out
    }

    fn in_meeting(&mut self, conn: ConnId, msg: ClientMsg, now: u64) -> Vec<Out> {
        let Some(seat) = self.seats.get(&conn).filter(|s| s.place == Place::In).cloned() else {
            return err(conn, ErrorCode::NotInMeeting, "You are not in a meeting.");
        };
        let Some(room) = self.rooms.get_mut(&seat.meeting) else { return err(conn, ErrorCode::NotInMeeting, "You are not in a meeting.") };
        let me = seat.id;
        let Some(my_role) = room.meeting.participant(me).map(|p| p.role) else {
            return err(conn, ErrorCode::NotInMeeting, "You are not in a meeting.");
        };
        let mut out = Vec::new();
        // One's own state.
        let change_me = |room: &mut Room, out: &mut Vec<Out>, f: &dyn Fn(&mut Participant)| {
            if let Some(p) = room.meeting.participant_mut(me) {
                let before = p.clone();
                f(p);
                if *p != before {
                    let p = p.clone();
                    room.to_all(out, ServerMsg::ParticipantChanged { participant: p });
                }
            }
        };
        match msg {
            ClientMsg::SetMuted { muted } => change_me(room, &mut out, &|p| p.muted = muted),
            ClientMsg::SetVideo { on } => change_me(room, &mut out, &|p| p.video = on),
            ClientMsg::SetHand { raised } => change_me(room, &mut out, &|p| p.hand = raised),
            ClientMsg::SetSharing { on } => {
                if on && room.meeting.participants.iter().any(|p| p.sharing && p.id != me) {
                    return err(conn, ErrorCode::NotAllowed, "Someone else is sharing.");
                }
                change_me(room, &mut out, &|p| p.sharing = on);
            }
            ClientMsg::Rename { name } => {
                let Some(name) = clean_name(&name) else { return err(conn, ErrorCode::BadName, "A name is needed.") };
                change_me(room, &mut out, &|p| p.name = name.clone());
            }
            ClientMsg::React { emoji } => {
                let emoji: String = emoji.chars().filter(|c| !c.is_control()).take(8).collect();
                if !emoji.is_empty() {
                    room.to_all(&mut out, ServerMsg::Reaction { from: me, emoji });
                }
            }
            ClientMsg::Chat { to, text } => {
                let text = clean_text(&text, MAX_CHAT_BYTES);
                if text.is_empty() {
                    return err(conn, ErrorCode::BadMessage, "An empty message.");
                }
                let from_name = room.meeting.participant(me).map(|p| p.name.clone()).unwrap_or_default();
                let message = ChatMessage { id: room.next_chat, from: me, from_name, to, text, at: now };
                room.next_chat = room.next_chat.saturating_add(1);
                match to {
                    None => room.to_all(&mut out, ServerMsg::Chat { message: message.clone() }),
                    Some(other) => {
                        if room.meeting.participant(other).is_none() || other == me {
                            return err(conn, ErrorCode::NoSuchPerson, "Nobody by that number is here.");
                        }
                        out.push((conn, ServerMsg::Chat { message: message.clone() }));
                        if let Some(c) = room.conn(other) {
                            out.push((c, ServerMsg::Chat { message: message.clone() }));
                        }
                    }
                }
                room.meeting.chat.push(message);
                if room.meeting.chat.len() > MAX_CHAT_MESSAGES {
                    let extra = room.meeting.chat.len() - MAX_CHAT_MESSAGES;
                    room.meeting.chat.drain(..extra);
                }
            }
            ClientMsg::Control { to, action } => {
                // Carried only to whoever is in the same meeting; never back to oneself.
                match room.conn(to).filter(|_| to != me && room.meeting.participant(to).is_some()) {
                    Some(c) => out.push((c, ServerMsg::Control { from: me, action })),
                    None => return err(conn, ErrorCode::NoSuchPerson, "Nobody by that number is here."),
                }
            }
            // From here on: those who manage.
            _ if !my_role.can_manage() => return err(conn, ErrorCode::NotAllowed, "Only the host or a co-host can do that."),
            ClientMsg::MuteAll => {
                let ids: Vec<ParticipantId> = room.meeting.participants.iter().filter(|p| p.id != me && !p.muted).map(|p| p.id).collect();
                for id in ids {
                    mute(room, id, &mut out);
                }
            }
            ClientMsg::Mute { who } => {
                if room.meeting.participant(who).is_none() {
                    return err(conn, ErrorCode::NoSuchPerson, "Nobody by that number is here.");
                }
                mute(room, who, &mut out);
            }
            ClientMsg::AskUnmute { who } => match room.conn(who).filter(|_| room.meeting.participant(who).is_some()) {
                Some(c) => out.push((c, ServerMsg::AskedToUnmute { by: me })),
                None => return err(conn, ErrorCode::NoSuchPerson, "Nobody by that number is here."),
            },
            ClientMsg::LowerHand { who } => {
                let Some(p) = room.meeting.participant_mut(who) else { return err(conn, ErrorCode::NoSuchPerson, "Nobody by that number is here.") };
                if p.hand {
                    p.hand = false;
                    let p = p.clone();
                    room.to_all(&mut out, ServerMsg::ParticipantChanged { participant: p });
                }
            }
            ClientMsg::Remove { who } => {
                let Some(target) = room.meeting.participant(who).cloned() else {
                    return err(conn, ErrorCode::NoSuchPerson, "Nobody by that number is here.");
                };
                if target.role == Role::Host || who == me {
                    return err(conn, ErrorCode::NotAllowed, "The host can't be removed.");
                }
                let target_conn = room.conn(who);
                room.meeting.participants.retain(|p| p.id != who);
                room.conns.remove(&who);
                if let Some(c) = target_conn {
                    self.seats.remove(&c);
                    out.push((c, ServerMsg::Removed));
                }
                room.to_all(&mut out, ServerMsg::ParticipantLeft { id: who, reason: LeftReason::Removed });
            }
            ClientMsg::Lock { locked } => {
                room.meeting.locked = locked;
                meeting_changed(room, &mut out);
            }
            ClientMsg::SetWaitingRoom { on } => {
                room.meeting.waiting_room = on;
                meeting_changed(room, &mut out);
            }
            ClientMsg::SetTopic { topic } => {
                let topic: String = clean_text(&topic, MAX_TOPIC_CHARS * 4).chars().take(MAX_TOPIC_CHARS).collect();
                if topic.is_empty() {
                    return err(conn, ErrorCode::BadMessage, "A topic is needed.");
                }
                room.meeting.topic = topic;
                meeting_changed(room, &mut out);
            }
            ClientMsg::Admit { who } => {
                let Some(i) = room.waiting.iter().position(|w| w.id == who) else {
                    return err(conn, ErrorCode::NoSuchPerson, "Nobody by that number is waiting.");
                };
                if room.meeting.participants.len() >= self.limits.max_participants {
                    return err(conn, ErrorCode::Full, "The meeting is full.");
                }
                let person = room.waiting.remove(i);
                if let Some(c) = room.conn(who) {
                    out.extend(enter(room, c, who, person.name, now));
                    if let Some(s) = self.seats.get_mut(&c) {
                        s.place = Place::In;
                    }
                }
                room.waiting_changed(&mut out);
            }
            ClientMsg::Deny { who } => {
                let Some(i) = room.waiting.iter().position(|w| w.id == who) else {
                    return err(conn, ErrorCode::NoSuchPerson, "Nobody by that number is waiting.");
                };
                room.waiting.remove(i);
                if let Some(c) = room.conns.remove(&who) {
                    self.seats.remove(&c);
                    out.push((c, ServerMsg::Denied));
                }
                room.waiting_changed(&mut out);
            }
            ClientMsg::SetRole { who, role } => {
                if my_role != Role::Host {
                    return err(conn, ErrorCode::NotAllowed, "Only the host can do that.");
                }
                if who == me || room.meeting.participant(who).is_none() {
                    return err(conn, ErrorCode::NoSuchPerson, "Nobody else by that number is here.");
                }
                let mut changed = Vec::new();
                if role == Role::Host {
                    // Handing over: the old host stays on as a co-host.
                    if let Some(p) = room.meeting.participant_mut(me) {
                        p.role = Role::CoHost;
                        changed.push(p.clone());
                    }
                }
                if let Some(p) = room.meeting.participant_mut(who) {
                    p.role = role;
                    changed.push(p.clone());
                }
                for p in changed {
                    room.to_all(&mut out, ServerMsg::ParticipantChanged { participant: p });
                }
                // Whoever manages now sees who is waiting; whoever no longer does, sees nobody.
                if let Some(c) = room.conn(who) {
                    let waiting = if role.can_manage() { room.waiting.clone() } else { Vec::new() };
                    out.push((c, ServerMsg::WaitingRoom { waiting }));
                }
            }
            ClientMsg::End => {
                if my_role != Role::Host {
                    return err(conn, ErrorCode::NotAllowed, "Only the host can end the meeting for everyone.");
                }
                let conns: Vec<ConnId> = room.conns.values().copied().collect();
                self.rooms.remove(&seat.meeting);
                for c in conns {
                    self.seats.remove(&c);
                    out.push((c, ServerMsg::Ended));
                }
            }
            ClientMsg::Ping
            | ClientMsg::Create { .. }
            | ClientMsg::Join { .. }
            | ClientMsg::Leave
            | ClientMsg::Offer { .. }
            | ClientMsg::Watch { .. } => {}
        }
        out
    }
}

/// Someone comes into the meeting itself: they get the whole of it, the others get them.
fn enter(room: &mut Room, conn: ConnId, pid: ParticipantId, name: String, now: u64) -> Vec<Out> {
    let p = Participant { id: pid, name, role: Role::Attendee, muted: true, video: false, hand: false, sharing: false, joined_at: now };
    let mut out = Vec::new();
    room.to_all(&mut out, ServerMsg::ParticipantJoined { participant: p.clone() });
    room.meeting.participants.push(p);
    room.conns.insert(pid, conn);
    out.push((conn, ServerMsg::Joined { you: pid, passcode: room.passcode.clone(), meeting: room.view_for(pid) }));
    out
}

fn mute(room: &mut Room, who: ParticipantId, out: &mut Vec<Out>) {
    if let Some(p) = room.meeting.participant_mut(who)
        && !p.muted
    {
        p.muted = true;
        let p = p.clone();
        if let Some(c) = room.conn(who) {
            out.push((c, ServerMsg::MutedByHost));
        }
        room.to_all(out, ServerMsg::ParticipantChanged { participant: p });
    }
}

fn meeting_changed(room: &Room, out: &mut Vec<Out>) {
    room.to_all(
        out,
        ServerMsg::MeetingChanged { topic: room.meeting.topic.clone(), locked: room.meeting.locked, waiting_room: room.meeting.waiting_room },
    );
}

/// Compare without stopping at the first difference.
fn same_bytes(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        diff |= usize::from(a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0));
    }
    diff == 0
}
