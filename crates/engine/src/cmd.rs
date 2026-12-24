// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The command registry: everything a person (or an agent) can do, by id.

use crate::session::{HostRequest, NoticeKind, Session, Stage};
use crate::when::parse_when;
use meetcraft_model::{
    JoinLink, NEIGHBOUR_SCHEME, ParticipantId, Role, ScheduledMeeting, clean_name, format_meeting_id, invite_text, normalize_meeting_id,
    parse_join_link,
};
use meetcraft_proto::{ClientMsg, ControlAction};
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CmdError(pub String);

impl std::fmt::Display for CmdError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

type Run = fn(&mut Session, &Value) -> Result<Value, CmdError>;

pub struct CommandSpec {
    pub id: &'static str,
    pub label: &'static str,
    /// Where it sits: `Home`, `Meeting`, `Audio`, `Video`, `Share`, `Chat`, `People`, `Host`, `Settings`.
    pub group: &'static str,
    pub shortcut: &'static str,
    /// The parameters, as a person reads them.
    pub params: &'static str,
    pub enabled: fn(&Session) -> bool,
    pub run: Run,
}

fn bad(msg: impl Into<String>) -> CmdError {
    CmdError(msg.into())
}

fn idle(s: &Session) -> bool {
    s.stage == Stage::Idle
}
fn busy(s: &Session) -> bool {
    s.stage != Stage::Idle
}
fn inm(s: &Session) -> bool {
    s.in_meeting()
}
fn manage(s: &Session) -> bool {
    s.can_manage()
}
fn host(s: &Session) -> bool {
    s.my().is_some_and(|p| p.role == Role::Host)
}
fn always(_: &Session) -> bool {
    true
}

fn text<'a>(p: &'a Value, key: &str) -> Option<&'a str> {
    p.get(key).and_then(Value::as_str).filter(|s| !s.trim().is_empty())
}

fn flag(p: &Value, key: &str) -> Option<bool> {
    p.get(key).and_then(Value::as_bool)
}

/// The person a command names: `who` as a number, or as a name (or its beginning).
fn who(s: &Session, p: &Value) -> Result<ParticipantId, CmdError> {
    let m = s.meeting.as_ref().ok_or_else(|| bad("Not in a meeting."))?;
    let found = match p.get("who") {
        Some(Value::Number(n)) => n.as_u64().and_then(|n| ParticipantId::try_from(n).ok()).and_then(|id| m.participant(id)),
        Some(Value::String(name)) => m.find(name),
        _ => return Err(bad("`who` is needed: a participant's number or name.")),
    };
    found.map(|p| p.id).ok_or_else(|| bad("Nobody by that number or name is in the meeting."))
}

fn waiting_who(s: &Session, p: &Value) -> Result<ParticipantId, CmdError> {
    let m = s.meeting.as_ref().ok_or_else(|| bad("Not in a meeting."))?;
    let found = match p.get("who") {
        Some(Value::Number(n)) => n.as_u64().and_then(|n| m.waiting.iter().find(|w| u64::from(w.id) == n)),
        Some(Value::String(name)) => {
            let want = name.trim().to_lowercase();
            m.waiting.iter().find(|w| w.id.to_string() == want || w.name.to_lowercase().starts_with(&want))
        }
        _ => return Err(bad("`who` is needed: the number or name of someone waiting.")),
    };
    found.map(|w| w.id).ok_or_else(|| bad("Nobody by that number or name is waiting."))
}

fn my_name(s: &Session, p: &Value) -> Result<String, CmdError> {
    clean_name(text(p, "name").unwrap_or(&s.settings.name)).ok_or_else(|| bad("A name is needed: pass `name`, or set one with settings.set."))
}

fn connect(s: &mut Session, link: JoinLink, first: ClientMsg) {
    s.requests.push(HostRequest::Connect { url: link.ws_url() });
    s.link = Some(link);
    s.pending = Some(first);
    s.stage = Stage::Connecting;
    s.revision += 1;
}

fn meeting_new(s: &mut Session, p: &Value) -> Result<Value, CmdError> {
    let name = my_name(s, p)?;
    let server = text(p, "server").unwrap_or(&s.settings.server).to_string();
    let link = parse_join_link(&format!("{}://{server}/j/0000000000", if s.settings.secure { "meetcrafts" } else { "meetcraft" }))
        .ok_or_else(|| bad("That is not a server address (host:port)."))?;
    // One's own room unless a one-off meeting is asked for (`personal: false`) or the caller
    // names a number or a passcode itself.
    let own = flag(p, "personal").unwrap_or(true)
        && text(p, "passcode").is_none()
        && text(p, "meeting").is_none()
        && !s.settings.personal_meeting.is_empty();
    let (meeting, passcode) = if own {
        (s.settings.personal_meeting.clone(), s.settings.personal_passcode.clone())
    } else {
        (text(p, "meeting").unwrap_or("").to_string(), text(p, "passcode").unwrap_or("").to_string())
    };
    let msg = ClientMsg::Create {
        name,
        topic: text(p, "topic").unwrap_or("").to_string(),
        passcode,
        waiting_room: flag(p, "waiting_room").unwrap_or(false),
        meeting,
    };
    connect(s, link, msg);
    Ok(json!({"connecting": server}))
}

fn meeting_join(s: &mut Session, p: &Value) -> Result<Value, CmdError> {
    let name = my_name(s, p)?;
    let link = match text(p, "link") {
        Some(l) if l.trim().starts_with(NEIGHBOUR_SCHEME) => {
            return Err(bad("That link goes through the neighbour network: open it with `meetcraft-node join`."));
        }
        Some(l) => parse_join_link(l).ok_or_else(|| bad("That is not a MeetCraft link."))?,
        None => {
            let meeting =
                text(p, "meeting").and_then(normalize_meeting_id).ok_or_else(|| bad("A link or a meeting number (`meeting`) is needed."))?;
            let server = text(p, "server").unwrap_or(&s.settings.server).to_string();
            let mut link =
                parse_join_link(&format!("meetcraft://{server}/j/{meeting}")).ok_or_else(|| bad("That is not a server address (host:port)."))?;
            link.secure = s.settings.secure;
            link
        }
    };
    let passcode = text(p, "passcode").map(str::to_string).unwrap_or_else(|| link.passcode.clone());
    let link = JoinLink { passcode: passcode.clone(), ..link };
    let msg = ClientMsg::Join { meeting: link.meeting.clone(), passcode, name };
    let shown = format_meeting_id(&link.meeting);
    connect(s, link, msg);
    Ok(json!({"joining": shown}))
}

fn meeting_leave(s: &mut Session, _: &Value) -> Result<Value, CmdError> {
    s.send(ClientMsg::Leave);
    s.go_home(Some((NoticeKind::Info, "You left the meeting.")));
    Ok(Value::Null)
}

fn meeting_end(s: &mut Session, _: &Value) -> Result<Value, CmdError> {
    s.send(ClientMsg::End);
    Ok(Value::Null)
}

fn meeting_info(s: &mut Session, _: &Value) -> Result<Value, CmdError> {
    let m = s.meeting.as_ref();
    Ok(json!({
        "stage": s.stage,
        "me": s.me,
        "meeting": m.map(|m| json!({
            "id": m.id, "shown_id": format_meeting_id(&m.id), "topic": m.topic, "locked": m.locked, "waiting_room": m.waiting_room,
            "participants": m.participants.len(), "waiting": m.waiting.len(), "chat_messages": m.chat.len(), "started_at": m.started_at,
        })),
        "link": s.link.as_ref().filter(|_| m.is_some()).map(JoinLink::to_url),
        "passcode": s.link.as_ref().filter(|_| m.is_some()).map(|l| l.passcode.clone()),
        "unread_chat": s.unread_chat,
    }))
}

fn meeting_invite(s: &mut Session, _: &Value) -> Result<Value, CmdError> {
    let (m, link) = s.meeting.as_ref().zip(s.link.as_ref()).ok_or_else(|| bad("Not in a meeting."))?;
    let host_name = m.host().map(|p| p.name.clone()).unwrap_or_default();
    let web = s.web_base.as_deref();
    Ok(json!({"text": invite_text(&host_name, &m.topic, link, web), "link": link.to_url(), "web_link": web.map(|w| link.web_url(w))}))
}

fn meeting_schedule(s: &mut Session, p: &Value) -> Result<Value, CmdError> {
    let start = match p.get("start") {
        Some(Value::Number(n)) => n.as_u64(),
        Some(Value::String(t)) => parse_when(t),
        _ => None,
    }
    .ok_or_else(|| bad("`start` is needed: seconds since 1970, or 2027-01-15T15:00-05:00."))?;
    let stamp = p.get("now").and_then(Value::as_u64).unwrap_or(start);
    let minutes = p.get("minutes").and_then(Value::as_u64).unwrap_or(60).clamp(1, 24 * 60) as u32;
    let organizer_name = my_name(s, p)?;
    let server = text(p, "server").unwrap_or(&s.settings.server).to_string();
    // A scheduled meeting has its own number and passcode, made by whoever schedules it and
    // carried in `seed` by the host (the engine has no randomness of its own).
    let seed = p.get("seed").and_then(Value::as_u64).ok_or_else(|| bad("`seed` is needed: the host passes an unpredictable number."))?;
    let meeting = (1_000_000_000 + seed % 9_000_000_000).to_string();
    const LETTERS: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut x = seed;
    let passcode: String = (0..8)
        .filter_map(|_| {
            x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            LETTERS.get(((x >> 33) % LETTERS.len() as u64) as usize).map(|b| *b as char)
        })
        .collect();
    let web = Some(s.settings.web.clone()).filter(|w| !w.is_empty() && server == s.settings.server);
    let link = JoinLink { server, meeting, passcode, secure: s.settings.secure };
    let attendees: Vec<String> = p
        .get("attendees")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).take(500).collect())
        .unwrap_or_default();
    let sm = ScheduledMeeting {
        topic: text(p, "topic").map(str::to_string).unwrap_or_else(|| format!("{organizer_name}'s meeting")),
        start,
        minutes,
        link,
        organizer_name,
        organizer_email: text(p, "email").unwrap_or("").to_string(),
        attendees,
        web,
    };
    let ics = sm.to_ics(stamp);
    let out = json!({"link": sm.link.to_url(), "web_link": sm.web.as_ref().map(|w| sm.link.web_url(w)), "meeting": format_meeting_id(&sm.link.meeting), "passcode": sm.link.passcode, "ics": ics, "start": start, "minutes": minutes, "topic": sm.topic});
    s.scheduled.push(sm);
    s.scheduled.sort_by_key(|m| m.start);
    s.revision += 1;
    Ok(out)
}

fn set_me(s: &mut Session, f: impl Fn(&meetcraft_model::Participant) -> Option<ClientMsg>) -> Result<Value, CmdError> {
    let me = s.my().ok_or_else(|| bad("Not in a meeting."))?;
    if let Some(msg) = f(me) {
        s.send(msg);
    }
    Ok(Value::Null)
}

fn chat_send(s: &mut Session, p: &Value) -> Result<Value, CmdError> {
    let body = text(p, "text").ok_or_else(|| bad("`text` is needed."))?.to_string();
    let to = if p.get("who").is_some() { Some(who(s, p)?) } else { None };
    s.send(ClientMsg::Chat { to, text: body });
    Ok(Value::Null)
}

fn chat_list(s: &mut Session, p: &Value) -> Result<Value, CmdError> {
    let m = s.meeting.as_ref().ok_or_else(|| bad("Not in a meeting."))?;
    let limit = p.get("limit").and_then(Value::as_u64).unwrap_or(100).min(5000) as usize;
    let from = m.chat.len().saturating_sub(limit);
    let list: Vec<&meetcraft_model::ChatMessage> = m.chat.iter().skip(from).collect();
    s.unread_chat = 0;
    s.revision += 1;
    Ok(json!(list))
}

fn people_list(s: &mut Session, _: &Value) -> Result<Value, CmdError> {
    let m = s.meeting.as_ref().ok_or_else(|| bad("Not in a meeting."))?;
    Ok(json!({"me": s.me, "participants": m.participants, "waiting": m.waiting}))
}

fn settings_set(s: &mut Session, p: &Value) -> Result<Value, CmdError> {
    if let Some(n) = p.get("name").and_then(Value::as_str) {
        s.settings.name = clean_name(n).ok_or_else(|| bad("A name can't be empty."))?;
    }
    if let Some(server) = text(p, "server") {
        parse_join_link(&format!("meetcraft://{server}/j/0000000000")).ok_or_else(|| bad("That is not a server address (host:port)."))?;
        if s.settings.server != server {
            s.settings.web.clear(); // another server's
        }
        s.settings.server = server.to_string();
    }
    if let Some(w) = p.get("web").and_then(Value::as_str) {
        s.settings.web = crate::session::web_address(w).unwrap_or_default();
    }
    if let Some(b) = flag(p, "secure") {
        s.settings.secure = b;
    }
    if let Some(b) = flag(p, "join_muted") {
        s.settings.join_muted = b;
    }
    if let Some(b) = flag(p, "join_video") {
        s.settings.join_video = b;
    }
    if let Some(n) = p.get("personal_meeting").and_then(Value::as_str) {
        let pass: String = p
            .get("personal_passcode")
            .and_then(Value::as_str)
            .unwrap_or(&s.settings.personal_passcode)
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(32)
            .collect();
        if n.is_empty() {
            s.settings.personal_meeting.clear();
            s.settings.personal_passcode.clear();
        } else {
            let number = normalize_meeting_id(n)
                .filter(|n| n.len() == 10 && !n.starts_with('0'))
                .ok_or_else(|| bad("A personal meeting number is ten digits."))?;
            if pass.len() < 6 {
                return Err(bad("A personal room needs a passcode of six characters or more."));
            }
            s.settings.personal_meeting = number;
            s.settings.personal_passcode = pass;
        }
    }
    for (key, field) in [("microphone", &mut s.settings.microphone), ("speaker", &mut s.settings.speaker), ("camera", &mut s.settings.camera)] {
        if let Some(name) = p.get(key).and_then(Value::as_str) {
            *field = name.chars().filter(|c| !c.is_control()).take(200).collect();
        }
    }
    s.revision += 1;
    Ok(json!(s.settings))
}

fn share_start(s: &mut Session, p: &Value) -> Result<Value, CmdError> {
    if let Some(target) = text(p, "target") {
        let ok = target == "screen"
            || target.strip_prefix("window:").is_some_and(|id| !id.is_empty() && id.len() <= 12 && id.chars().all(|c| c.is_ascii_digit()));
        if !ok {
            return Err(bad("`target` is `screen` or `window:<number>`."));
        }
        s.share_target = target.to_string();
    }
    set_me(s, |me| (!me.sharing).then_some(ClientMsg::SetSharing { on: true }))
}

fn share_stop(s: &mut Session, _: &Value) -> Result<Value, CmdError> {
    if let Some(who) = s.controlled_by.take() {
        s.send(ClientMsg::Control { to: who, action: ControlAction::Revoke });
    }
    s.control_asked_by = None;
    s.control_inbox.clear();
    set_me(s, |me| me.sharing.then_some(ClientMsg::SetSharing { on: false }))
}

fn control_request(s: &mut Session, p: &Value) -> Result<Value, CmdError> {
    let to = who(s, p)?;
    if !s.meeting.as_ref().and_then(|m| m.participant(to)).is_some_and(|p| p.sharing) || Some(to) == s.me {
        return Err(bad("Only the screen someone else shares can be controlled."));
    }
    s.send(ClientMsg::Control { to, action: ControlAction::Request });
    Ok(Value::Null)
}

fn control_answer(s: &mut Session, p: &Value) -> Result<Value, CmdError> {
    let to = s.control_asked_by.take().ok_or_else(|| bad("Nobody is asking for control."))?;
    let allow = flag(p, "allow").ok_or_else(|| bad("`allow` is needed: true or false."))?;
    if allow && !s.my().is_some_and(|p| p.sharing) {
        return Err(bad("Control can be given only while you share."));
    }
    if allow && let Some(old) = s.controlled_by.replace(to).filter(|old| *old != to) {
        s.send(ClientMsg::Control { to: old, action: ControlAction::Revoke });
    }
    s.send(ClientMsg::Control { to, action: if allow { ControlAction::Grant } else { ControlAction::Deny } });
    s.revision += 1;
    Ok(Value::Null)
}

fn control_stop(s: &mut Session, _: &Value) -> Result<Value, CmdError> {
    if let Some(to) = s.controlled_by.take() {
        s.send(ClientMsg::Control { to, action: ControlAction::Revoke });
        s.control_inbox.clear();
    }
    if let Some(to) = s.controlling.take() {
        s.send(ClientMsg::Control { to, action: ControlAction::Release });
    }
    s.revision += 1;
    Ok(Value::Null)
}

/// A pointer or key step toward the screen this person controls.
fn control_input(s: &mut Session, p: &Value) -> Result<Value, CmdError> {
    let to = s.controlling.ok_or_else(|| bad("You control nobody's screen."))?;
    let num = |key: &str| p.get(key).and_then(Value::as_i64);
    let action = match text(p, "kind") {
        Some("move") => ControlAction::Move { x: num("x").unwrap_or(0).clamp(0, 65535) as u16, y: num("y").unwrap_or(0).clamp(0, 65535) as u16 },
        Some("button") => ControlAction::Button { button: num("button").unwrap_or(1).clamp(1, 3) as u8, down: flag(p, "down").unwrap_or(false) },
        Some("scroll") => {
            ControlAction::Scroll { dx: num("dx").unwrap_or(0).clamp(-20, 20) as i16, dy: num("dy").unwrap_or(0).clamp(-20, 20) as i16 }
        }
        Some("key") => ControlAction::Key {
            keysym: num("keysym").and_then(|k| u32::try_from(k).ok()).ok_or_else(|| bad("`keysym` is needed."))?,
            down: flag(p, "down").unwrap_or(false),
        },
        _ => return Err(bad("`kind` is move, button, scroll or key.")),
    };
    s.send(ClientMsg::Control { to, action });
    Ok(Value::Null)
}

macro_rules! host_cmd {
    ($name:ident, $msg:expr) => {
        fn $name(s: &mut Session, p: &Value) -> Result<Value, CmdError> {
            let who = who(s, p)?;
            #[allow(clippy::redundant_closure_call)]
            s.send($msg(who));
            Ok(Value::Null)
        }
    };
}
host_cmd!(host_mute, |who| ClientMsg::Mute { who });
host_cmd!(host_ask_unmute, |who| ClientMsg::AskUnmute { who });
host_cmd!(host_lower_hand, |who| ClientMsg::LowerHand { who });
host_cmd!(host_remove, |who| ClientMsg::Remove { who });
host_cmd!(host_make_cohost, |who| ClientMsg::SetRole { who, role: Role::CoHost });
host_cmd!(host_make_attendee, |who| ClientMsg::SetRole { who, role: Role::Attendee });
host_cmd!(host_make_host, |who| ClientMsg::SetRole { who, role: Role::Host });

static COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        id: "meeting.new",
        label: "New meeting",
        group: "Home",
        shortcut: "Ctrl+N",
        params: "name?, topic?, personal?: bool (false: a one-off number), meeting? + passcode?, waiting_room?: bool, server?: host:port",
        enabled: idle,
        run: meeting_new,
    },
    CommandSpec {
        id: "meeting.join",
        label: "Join",
        group: "Home",
        shortcut: "Ctrl+J",
        params: "link, or meeting + passcode? + server?; name?",
        enabled: idle,
        run: meeting_join,
    },
    CommandSpec {
        id: "meeting.schedule",
        label: "Schedule",
        group: "Home",
        shortcut: "",
        params: "start: seconds or 2027-01-15T15:00-05:00, minutes?, topic?, attendees?: [email], email?, name?, server?, seed",
        enabled: always,
        run: meeting_schedule,
    },
    CommandSpec { id: "meeting.leave", label: "Leave", group: "Meeting", shortcut: "Ctrl+W", params: "", enabled: busy, run: meeting_leave },
    CommandSpec { id: "meeting.end", label: "End meeting for all", group: "Meeting", shortcut: "", params: "", enabled: host, run: meeting_end },
    CommandSpec { id: "meeting.info", label: "Meeting information", group: "Meeting", shortcut: "", params: "", enabled: always, run: meeting_info },
    CommandSpec {
        id: "meeting.invite",
        label: "Copy invitation",
        group: "Meeting",
        shortcut: "Alt+I",
        params: "",
        enabled: inm,
        run: meeting_invite,
    },
    CommandSpec {
        id: "meeting.lock",
        label: "Lock meeting",
        group: "Host",
        shortcut: "",
        params: "",
        enabled: manage,
        run: |s, _| {
            s.send(ClientMsg::Lock { locked: true });
            Ok(Value::Null)
        },
    },
    CommandSpec {
        id: "meeting.unlock",
        label: "Unlock meeting",
        group: "Host",
        shortcut: "",
        params: "",
        enabled: manage,
        run: |s, _| {
            s.send(ClientMsg::Lock { locked: false });
            Ok(Value::Null)
        },
    },
    CommandSpec {
        id: "meeting.waitingRoom",
        label: "Waiting room",
        group: "Host",
        shortcut: "",
        params: "on: bool",
        enabled: manage,
        run: |s, p| {
            let on = flag(p, "on").ok_or_else(|| bad("`on` is needed: true or false."))?;
            s.send(ClientMsg::SetWaitingRoom { on });
            Ok(Value::Null)
        },
    },
    CommandSpec {
        id: "meeting.setTopic",
        label: "Rename meeting",
        group: "Host",
        shortcut: "",
        params: "topic",
        enabled: manage,
        run: |s, p| {
            let topic = text(p, "topic").ok_or_else(|| bad("`topic` is needed."))?.to_string();
            s.send(ClientMsg::SetTopic { topic });
            Ok(Value::Null)
        },
    },
    CommandSpec {
        id: "audio.mute",
        label: "Mute",
        group: "Audio",
        shortcut: "",
        params: "",
        enabled: inm,
        run: |s, _| set_me(s, |me| (!me.muted).then_some(ClientMsg::SetMuted { muted: true })),
    },
    CommandSpec {
        id: "audio.unmute",
        label: "Unmute",
        group: "Audio",
        shortcut: "",
        params: "",
        enabled: inm,
        run: |s, _| {
            s.asked_to_unmute = None;
            set_me(s, |me| me.muted.then_some(ClientMsg::SetMuted { muted: false }))
        },
    },
    CommandSpec {
        id: "audio.toggle",
        label: "Mute / unmute",
        group: "Audio",
        shortcut: "Alt+A",
        params: "",
        enabled: inm,
        run: |s, _| {
            s.asked_to_unmute = None;
            set_me(s, |me| Some(ClientMsg::SetMuted { muted: !me.muted }))
        },
    },
    CommandSpec {
        id: "video.start",
        label: "Start video",
        group: "Video",
        shortcut: "",
        params: "",
        enabled: inm,
        run: |s, _| set_me(s, |me| (!me.video).then_some(ClientMsg::SetVideo { on: true })),
    },
    CommandSpec {
        id: "video.stop",
        label: "Stop video",
        group: "Video",
        shortcut: "",
        params: "",
        enabled: inm,
        run: |s, _| set_me(s, |me| me.video.then_some(ClientMsg::SetVideo { on: false })),
    },
    CommandSpec {
        id: "video.toggle",
        label: "Start / stop video",
        group: "Video",
        shortcut: "Alt+V",
        params: "",
        enabled: inm,
        run: |s, _| set_me(s, |me| Some(ClientMsg::SetVideo { on: !me.video })),
    },
    CommandSpec {
        id: "share.start",
        label: "Share screen",
        group: "Share",
        shortcut: "Alt+S",
        params: "target?: screen or window:<number>",
        enabled: inm,
        run: share_start,
    },
    CommandSpec { id: "share.stop", label: "Stop sharing", group: "Share", shortcut: "", params: "", enabled: inm, run: share_stop },
    CommandSpec {
        id: "control.request",
        label: "Request remote control",
        group: "Share",
        shortcut: "",
        params: "who: the person sharing",
        enabled: inm,
        run: control_request,
    },
    CommandSpec {
        id: "control.answer",
        label: "Answer a request for control",
        group: "Share",
        shortcut: "",
        params: "allow: bool",
        enabled: inm,
        run: control_answer,
    },
    CommandSpec { id: "control.stop", label: "Stop remote control", group: "Share", shortcut: "", params: "", enabled: inm, run: control_stop },
    CommandSpec {
        id: "control.input",
        label: "Remote control input",
        group: "Share",
        shortcut: "",
        params: "kind: move {x,y 0..65535} | button {button 1..3, down} | scroll {dx,dy} | key {keysym, down}",
        enabled: inm,
        run: control_input,
    },
    CommandSpec {
        id: "hand.raise",
        label: "Raise hand",
        group: "People",
        shortcut: "",
        params: "",
        enabled: inm,
        run: |s, _| set_me(s, |me| (!me.hand).then_some(ClientMsg::SetHand { raised: true })),
    },
    CommandSpec {
        id: "hand.lower",
        label: "Lower hand",
        group: "People",
        shortcut: "",
        params: "",
        enabled: inm,
        run: |s, _| set_me(s, |me| me.hand.then_some(ClientMsg::SetHand { raised: false })),
    },
    CommandSpec {
        id: "hand.toggle",
        label: "Raise / lower hand",
        group: "People",
        shortcut: "Alt+Y",
        params: "",
        enabled: inm,
        run: |s, _| set_me(s, |me| Some(ClientMsg::SetHand { raised: !me.hand })),
    },
    CommandSpec {
        id: "reaction.send",
        label: "React",
        group: "People",
        shortcut: "",
        params: "emoji",
        enabled: inm,
        run: |s, p| {
            let emoji = text(p, "emoji").ok_or_else(|| bad("`emoji` is needed."))?.to_string();
            s.send(ClientMsg::React { emoji });
            Ok(Value::Null)
        },
    },
    CommandSpec {
        id: "chat.send",
        label: "Send a chat message",
        group: "Chat",
        shortcut: "",
        params: "text, who?: number or name (a private message)",
        enabled: inm,
        run: chat_send,
    },
    CommandSpec { id: "chat.list", label: "Chat", group: "Chat", shortcut: "Alt+H", params: "limit?", enabled: inm, run: chat_list },
    CommandSpec { id: "participants.list", label: "Participants", group: "People", shortcut: "Alt+U", params: "", enabled: inm, run: people_list },
    CommandSpec {
        id: "participants.rename",
        label: "Rename yourself",
        group: "People",
        shortcut: "",
        params: "name",
        enabled: inm,
        run: |s, p| {
            let name = clean_name(text(p, "name").unwrap_or("")).ok_or_else(|| bad("`name` is needed."))?;
            s.send(ClientMsg::Rename { name });
            Ok(Value::Null)
        },
    },
    CommandSpec {
        id: "host.muteAll",
        label: "Mute all",
        group: "Host",
        shortcut: "Alt+M",
        params: "",
        enabled: manage,
        run: |s, _| {
            s.send(ClientMsg::MuteAll);
            Ok(Value::Null)
        },
    },
    CommandSpec { id: "host.mute", label: "Mute someone", group: "Host", shortcut: "", params: "who", enabled: manage, run: host_mute },
    CommandSpec { id: "host.askUnmute", label: "Ask to unmute", group: "Host", shortcut: "", params: "who", enabled: manage, run: host_ask_unmute },
    CommandSpec {
        id: "host.lowerHand",
        label: "Lower someone's hand",
        group: "Host",
        shortcut: "",
        params: "who",
        enabled: manage,
        run: host_lower_hand,
    },
    CommandSpec {
        id: "host.remove",
        label: "Remove from the meeting",
        group: "Host",
        shortcut: "",
        params: "who",
        enabled: manage,
        run: host_remove,
    },
    CommandSpec {
        id: "host.admit",
        label: "Admit",
        group: "Host",
        shortcut: "",
        params: "who",
        enabled: manage,
        run: |s, p| {
            let who = waiting_who(s, p)?;
            s.send(ClientMsg::Admit { who });
            Ok(Value::Null)
        },
    },
    CommandSpec {
        id: "host.admitAll",
        label: "Admit all",
        group: "Host",
        shortcut: "",
        params: "",
        enabled: manage,
        run: |s, _| {
            let ids: Vec<ParticipantId> = s.meeting.as_ref().map(|m| m.waiting.iter().map(|w| w.id).collect()).unwrap_or_default();
            for who in ids {
                s.send(ClientMsg::Admit { who });
            }
            Ok(Value::Null)
        },
    },
    CommandSpec {
        id: "host.deny",
        label: "Don't admit",
        group: "Host",
        shortcut: "",
        params: "who",
        enabled: manage,
        run: |s, p| {
            let who = waiting_who(s, p)?;
            s.send(ClientMsg::Deny { who });
            Ok(Value::Null)
        },
    },
    CommandSpec { id: "host.makeCoHost", label: "Make co-host", group: "Host", shortcut: "", params: "who", enabled: host, run: host_make_cohost },
    CommandSpec {
        id: "host.makeAttendee",
        label: "Withdraw co-host",
        group: "Host",
        shortcut: "",
        params: "who",
        enabled: host,
        run: host_make_attendee,
    },
    CommandSpec { id: "host.makeHost", label: "Make host", group: "Host", shortcut: "", params: "who", enabled: host, run: host_make_host },
    CommandSpec {
        id: "settings.set",
        label: "Settings",
        group: "Settings",
        shortcut: "",
        params: "name?, server?: host:port, web?: where browsers join it (learnt from the server), secure?: bool, join_muted?: bool, join_video?: bool, microphone?, speaker?, camera?: device names (empty: default), personal_meeting? + personal_passcode?",
        enabled: always,
        run: settings_set,
    },
];

pub fn commands() -> &'static [CommandSpec] {
    COMMANDS
}

pub fn command(id: &str) -> Option<&'static CommandSpec> {
    COMMANDS.iter().find(|c| c.id == id)
}

impl Session {
    /// Run a command by id. A command that isn't available now says why instead of half-running.
    pub fn run(&mut self, id: &str, params: &Value) -> Result<Value, CmdError> {
        let spec = command(id).ok_or_else(|| bad(format!("No such command: {id}")))?;
        if !(spec.enabled)(self) {
            return Err(bad(format!("“{}” isn't available right now.", spec.label)));
        }
        (spec.run)(self, params)
    }

    pub fn enabled(&self, id: &str) -> bool {
        command(id).is_some_and(|c| (c.enabled)(self))
    }
}
