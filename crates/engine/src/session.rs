// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! One person's side of a meeting.

use meetcraft_model::{ChatMessage, JoinLink, Meeting, Participant, ParticipantId, ScheduledMeeting};
use meetcraft_proto::{ClientMsg, ControlAction, ErrorCode, LeftReason, ServerMsg};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// The name carried into meetings.
    pub name: String,
    /// `host:port` of the server new meetings are started on.
    pub server: String,
    pub secure: bool,
    /// Join with the microphone muted / the camera off.
    pub join_muted: bool,
    pub join_video: bool,
    /// The devices chosen, by the names the system gives them; empty: the system's default.
    #[serde(default)]
    pub microphone: String,
    #[serde(default)]
    pub speaker: String,
    #[serde(default)]
    pub camera: String,
    /// This person's own room: a meeting number and passcode that stay the same, so that a
    /// link sent once keeps working. Empty: every meeting gets a new number.
    #[serde(default)]
    pub personal_meeting: String,
    #[serde(default)]
    pub personal_passcode: String,
    /// Where browsers join `server`'s meetings, as it last said: a meeting is scheduled without
    /// being connected, and its link has to work all the same.
    #[serde(default)]
    pub web: String,
}

/// A web address a server gives for its meetings, when it is one.
pub(crate) fn web_address(w: &str) -> Option<String> {
    // A name in the neighbour network, and nothing that could mean more: it ends up in a command
    // people paste.
    if let Some(name) = w.strip_prefix(meetcraft_model::NEIGHBOUR_SCHEME) {
        let fine = !name.is_empty() && name.len() < 100 && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'));
        return fine.then(|| w.to_string());
    }
    (w.starts_with("https://") && w.len() < 300 && !w.chars().any(|c| c.is_whitespace() || c.is_control())).then(|| w.to_string())
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            name: String::new(),
            server: "127.0.0.1:7400".into(),
            secure: false,
            join_muted: true,
            join_video: false,
            microphone: String::new(),
            speaker: String::new(),
            camera: String::new(),
            personal_meeting: String::new(),
            personal_passcode: String::new(),
            web: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub enum Stage {
    /// The home screen.
    Idle,
    Connecting,
    /// In the waiting room.
    Waiting {
        topic: String,
    },
    InMeeting,
}

/// What the engine needs done that it can't do itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostRequest {
    /// Open the signalling connection.
    Connect {
        url: String,
    },
    Send(ClientMsg),
    Disconnect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeKind {
    Info,
    Chat,
    Warning,
    Error,
}

/// Something worth telling the person (and, as JSON lines, whoever drives the command line).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Notice {
    pub kind: NoticeKind,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reaction {
    pub from: ParticipantId,
    pub emoji: String,
    /// The count of `Session::tick` when it came; the window fades it after a while.
    pub at_tick: u64,
}

pub struct Session {
    pub settings: Settings,
    pub stage: Stage,
    pub me: Option<ParticipantId>,
    pub meeting: Option<Meeting>,
    pub link: Option<JoinLink>,
    pub requests: Vec<HostRequest>,
    pub notices: Vec<Notice>,
    pub reactions: Vec<Reaction>,
    pub scheduled: Vec<ScheduledMeeting>,
    pub unread_chat: usize,
    /// Set when someone who manages the meeting asks this person to unmute.
    pub asked_to_unmute: Option<ParticipantId>,
    /// The latest answer of the server's media unit, for the host to take.
    pub media_answer: Option<String>,
    /// Where a browser joins meetings of the server this session is connected to.
    pub web_base: Option<String>,
    /// What is shared when sharing starts: `screen`, or `window:<id>`.
    pub share_target: String,
    /// Someone who watches this person's shared screen asks to control it.
    pub control_asked_by: Option<ParticipantId>,
    /// Who this person lets control their shared screen.
    pub controlled_by: Option<ParticipantId>,
    /// Whose shared screen this person controls.
    pub controlling: Option<ParticipantId>,
    /// Pointer and key steps from whoever controls, for the host to carry out.
    pub control_inbox: Vec<ControlAction>,
    /// Sent as soon as the connection is open.
    pub(crate) pending: Option<ClientMsg>,
    pub(crate) ticks: u64,
    /// Changes whenever anything a window shows changed.
    pub revision: u64,
}

impl Default for Session {
    fn default() -> Self {
        Session::new(Settings::default())
    }
}

impl Session {
    pub fn new(settings: Settings) -> Self {
        Session {
            settings,
            stage: Stage::Idle,
            me: None,
            meeting: None,
            link: None,
            requests: Vec::new(),
            notices: Vec::new(),
            reactions: Vec::new(),
            scheduled: Vec::new(),
            unread_chat: 0,
            asked_to_unmute: None,
            media_answer: None,
            web_base: None,
            share_target: "screen".into(),
            control_asked_by: None,
            controlled_by: None,
            controlling: None,
            control_inbox: Vec::new(),
            pending: None,
            ticks: 0,
            revision: 0,
        }
    }

    pub fn in_meeting(&self) -> bool {
        self.stage == Stage::InMeeting
    }

    pub fn my(&self) -> Option<&Participant> {
        self.meeting.as_ref()?.participant(self.me?)
    }

    pub fn can_manage(&self) -> bool {
        self.my().is_some_and(|p| p.role.can_manage())
    }

    pub fn notice(&mut self, kind: NoticeKind, text: impl Into<String>) {
        self.notices.push(Notice { kind, text: text.into() });
        if self.notices.len() > 200 {
            self.notices.remove(0);
        }
        self.revision += 1;
    }

    pub(crate) fn send(&mut self, msg: ClientMsg) {
        self.requests.push(HostRequest::Send(msg));
    }

    /// The host's clock: called now and then, it lets passing things (reactions) pass.
    pub fn tick(&mut self) {
        self.ticks += 1;
        let now = self.ticks;
        let before = self.reactions.len();
        self.reactions.retain(|r| now.saturating_sub(r.at_tick) < 90);
        if self.reactions.len() != before {
            self.revision += 1;
        }
    }

    /// The host opened the connection.
    pub fn connected(&mut self) {
        if let Some(msg) = self.pending.take() {
            self.send(msg);
        }
    }

    /// The connection closed or could not be opened.
    pub fn disconnected(&mut self, why: &str) {
        let was = std::mem::replace(&mut self.stage, Stage::Idle);
        self.pending = None;
        self.clear_meeting();
        if was != Stage::Idle {
            self.notice(
                NoticeKind::Error,
                if why.is_empty() { "The connection to the server was lost.".to_string() } else { format!("Not connected: {why}") },
            );
        }
    }

    fn clear_meeting(&mut self) {
        self.me = None;
        self.meeting = None;
        self.unread_chat = 0;
        self.asked_to_unmute = None;
        self.media_answer = None;
        self.control_asked_by = None;
        self.controlled_by = None;
        self.controlling = None;
        self.control_inbox.clear();
        self.reactions.clear();
        self.revision += 1;
    }

    /// Back to the home screen, closing the connection.
    pub(crate) fn go_home(&mut self, why: Option<(NoticeKind, &str)>) {
        self.stage = Stage::Idle;
        self.clear_meeting();
        self.requests.push(HostRequest::Disconnect);
        if let Some((kind, text)) = why {
            self.notice(kind, text);
        }
    }

    /// Something the server said.
    pub fn apply(&mut self, msg: ServerMsg) {
        self.revision += 1;
        match msg {
            ServerMsg::Welcome { web, .. } => {
                self.web_base = web.as_deref().and_then(web_address);
                if self.link.as_ref().is_some_and(|l| l.server == self.settings.server) {
                    self.settings.web = self.web_base.clone().unwrap_or_default();
                }
            }
            ServerMsg::Pong => {}
            ServerMsg::Joined { you, passcode, meeting } => {
                if let Some(link) = &mut self.link {
                    link.meeting = meeting.id.clone();
                    link.passcode = passcode;
                }
                self.me = Some(you);
                self.stage = Stage::InMeeting;
                // What the person chose for joining, said once in.
                let (muted, video) = (self.settings.join_muted, self.settings.join_video);
                if let Some(p) = meeting.participant(you) {
                    if p.muted != muted {
                        self.send(ClientMsg::SetMuted { muted });
                    }
                    if p.video != video {
                        self.send(ClientMsg::SetVideo { on: video });
                    }
                }
                self.notice(NoticeKind::Info, format!("You joined “{}”.", meeting.topic));
                // What was just asked for is taken as done, so that a command right after
                // joining (unmute) sees the state it is about to be in, not the one it left.
                let mut meeting = meeting;
                if let Some(p) = meeting.participant_mut(you) {
                    p.muted = muted;
                    p.video = video;
                }
                self.meeting = Some(meeting);
            }
            ServerMsg::Waiting { topic } => {
                self.notice(NoticeKind::Info, "Waiting for the host to let you in.");
                self.stage = Stage::Waiting { topic };
            }
            ServerMsg::Denied => self.go_home(Some((NoticeKind::Warning, "The host didn't let you in."))),
            ServerMsg::Removed => self.go_home(Some((NoticeKind::Warning, "The host removed you from the meeting."))),
            ServerMsg::Ended => self.go_home(Some((NoticeKind::Info, "The meeting has ended."))),
            ServerMsg::ParticipantJoined { participant } => {
                self.notice(NoticeKind::Info, format!("{} joined.", participant.name));
                if let Some(m) = &mut self.meeting
                    && m.participant(participant.id).is_none()
                {
                    m.participants.push(participant);
                }
            }
            ServerMsg::ParticipantLeft { id, reason } => {
                if self.controlled_by == Some(id) {
                    self.controlled_by = None;
                }
                if self.control_asked_by == Some(id) {
                    self.control_asked_by = None;
                }
                if self.controlling == Some(id) {
                    self.controlling = None;
                }
                if let Some(m) = &mut self.meeting
                    && let Some(i) = m.participants.iter().position(|p| p.id == id)
                {
                    let p = m.participants.remove(i);
                    let text = match reason {
                        LeftReason::Left => format!("{} left.", p.name),
                        LeftReason::Removed => format!("{} was removed.", p.name),
                        LeftReason::Disconnected => format!("{} lost their connection.", p.name),
                    };
                    self.notice(NoticeKind::Info, text);
                }
            }
            ServerMsg::ParticipantChanged { participant } => {
                let me = self.me;
                let mut raised = None;
                if let Some(m) = &mut self.meeting
                    && let Some(p) = m.participant_mut(participant.id)
                {
                    if participant.hand && !p.hand && Some(p.id) != me {
                        raised = Some(participant.name.clone());
                    }
                    let stopped_sharing = p.sharing && !participant.sharing;
                    let id = p.id;
                    *p = participant;
                    if stopped_sharing {
                        // Control ends with the sharing it belonged to.
                        if Some(id) == me {
                            self.controlled_by = None;
                            self.control_asked_by = None;
                            self.control_inbox.clear();
                        } else if self.controlling == Some(id) {
                            self.controlling = None;
                        }
                    }
                }
                if let Some(name) = raised {
                    self.notice(NoticeKind::Info, format!("{name} raised a hand."));
                }
            }
            ServerMsg::Chat { message } => self.take_chat(message),
            ServerMsg::MeetingChanged { topic, locked, waiting_room } => {
                if let Some(m) = &mut self.meeting {
                    if m.locked != locked {
                        let text = if locked { "The meeting is locked: nobody else can join." } else { "The meeting is unlocked." };
                        self.notices.push(Notice { kind: NoticeKind::Info, text: text.to_string() });
                    }
                    m.topic = topic;
                    m.locked = locked;
                    m.waiting_room = waiting_room;
                }
            }
            ServerMsg::WaitingRoom { waiting } => {
                if let Some(m) = &mut self.meeting {
                    let new: Vec<String> = waiting.iter().filter(|w| !m.waiting.iter().any(|o| o.id == w.id)).map(|w| w.name.clone()).collect();
                    m.waiting = waiting;
                    for name in new {
                        self.notices.push(Notice { kind: NoticeKind::Info, text: format!("{name} is in the waiting room.") });
                    }
                }
            }
            ServerMsg::Reaction { from, emoji } => {
                self.reactions.push(Reaction { from, emoji, at_tick: self.ticks });
                if self.reactions.len() > 64 {
                    self.reactions.remove(0);
                }
            }
            ServerMsg::MutedByHost => self.notice(NoticeKind::Warning, "The host muted you."),
            ServerMsg::AskedToUnmute { by } => {
                self.asked_to_unmute = Some(by);
                self.notice(NoticeKind::Info, "The host asks you to unmute.");
            }
            ServerMsg::Answer { sdp } => self.media_answer = Some(sdp),
            ServerMsg::Control { from, action } => self.take_control(from, action),
            ServerMsg::Error { code, message } => {
                // An error before being in: back to the home screen with the reason.
                if matches!(self.stage, Stage::Connecting)
                    || matches!(code, ErrorCode::NoSuchMeeting | ErrorCode::WrongPasscode | ErrorCode::Locked | ErrorCode::Full)
                {
                    self.go_home(None);
                }
                self.notice(NoticeKind::Error, message);
            }
        }
    }

    fn take_control(&mut self, from: ParticipantId, action: ControlAction) {
        let name = self.meeting.as_ref().and_then(|m| m.participant(from)).map(|p| p.name.clone()).unwrap_or_default();
        let sharing = self.my().is_some_and(|p| p.sharing);
        match action {
            // Asked: only someone who shares can be asked, and they answer themselves.
            ControlAction::Request if sharing => {
                self.control_asked_by = Some(from);
                self.notice(NoticeKind::Info, format!("{name} asks to control your screen."));
            }
            ControlAction::Request => {}
            ControlAction::Grant => {
                if self.meeting.as_ref().and_then(|m| m.participant(from)).is_some_and(|p| p.sharing) {
                    self.controlling = Some(from);
                    self.notice(NoticeKind::Info, format!("You control {name}'s screen."));
                }
            }
            ControlAction::Deny | ControlAction::Revoke => {
                if self.controlling == Some(from) || action == ControlAction::Deny {
                    self.controlling = None;
                    self.notice(
                        NoticeKind::Info,
                        if action == ControlAction::Deny { format!("{name} didn't give control.") } else { format!("{name} took control back.") },
                    );
                }
            }
            ControlAction::Release => {
                if self.controlled_by == Some(from) {
                    self.controlled_by = None;
                    self.notice(NoticeKind::Info, format!("{name} gave control back."));
                }
            }
            // Steps count only from whoever was given control, and only while sharing.
            ControlAction::Move { .. } | ControlAction::Button { .. } | ControlAction::Scroll { .. } | ControlAction::Key { .. } => {
                if sharing && self.controlled_by == Some(from) && self.control_inbox.len() < 2000 {
                    self.control_inbox.push(action);
                }
            }
        }
    }

    fn take_chat(&mut self, message: ChatMessage) {
        let mine = Some(message.from) == self.me;
        if !mine {
            self.unread_chat += 1;
            let whom = if message.to.is_some() { " (to you)" } else { "" };
            self.notice(NoticeKind::Chat, format!("{}{whom}: {}", message.from_name, message.text));
        }
        if let Some(m) = &mut self.meeting {
            m.chat.push(message);
        }
    }
}
