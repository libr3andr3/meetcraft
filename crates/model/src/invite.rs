// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Join links, the invitation people paste into a message, and a scheduled meeting as an
//! iCalendar file that any calendar (MailCraft's first) takes in.

use crate::meeting::{format_meeting_id, normalize_meeting_id};
use serde::{Deserialize, Serialize};

/// Links to someone's meeting through the neighbour network: `yaya://ana.yaya.tech/j/<id>?pwd=…`.
pub const NEIGHBOUR_SCHEME: &str = "yaya://";

/// Where a meeting is and how to get in: `meetcraft://host:port/j/1234567890?pwd=abc123`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinLink {
    /// `host` or `host:port`.
    pub server: String,
    pub meeting: String,
    pub passcode: String,
    /// `meetcraft` (plain) or `meetcrafts` (TLS).
    pub secure: bool,
}

impl JoinLink {
    pub fn to_url(&self) -> String {
        let scheme = if self.secure { "meetcrafts" } else { "meetcraft" };
        if self.passcode.is_empty() {
            format!("{scheme}://{}/j/{}", self.server, self.meeting)
        } else {
            format!("{scheme}://{}/j/{}?pwd={}", self.server, self.meeting, self.passcode)
        }
    }
    /// The page a browser joins on, given the server's web address (`https://host:port`).
    pub fn web_url(&self, web_base: &str) -> String {
        let base = web_base.trim_end_matches('/');
        if self.passcode.is_empty() { format!("{base}/j/{}", self.meeting) } else { format!("{base}/j/{}?pwd={}", self.meeting, self.passcode) }
    }

    /// The address the signalling connection is opened on.
    pub fn ws_url(&self) -> String {
        format!("{}://{}/ws", if self.secure { "wss" } else { "ws" }, self.server)
    }
}

/// Read a join link. Takes `meetcraft://`, `meetcrafts://`, and `http(s)://host/j/<id>` as a browser
/// shows it; anything else is `None`.
pub fn parse_join_link(raw: &str) -> Option<JoinLink> {
    let raw = raw.trim();
    let (scheme, rest) = raw.split_once("://")?;
    let secure = match scheme.to_ascii_lowercase().as_str() {
        "meetcraft" | "http" | "ws" => false,
        "meetcrafts" | "https" | "wss" => true,
        _ => return None,
    };
    let (server, path) = rest.split_once('/')?;
    if server.is_empty() || server.len() > 255 || !server.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']')) {
        return None;
    }
    let path = path.strip_prefix("j/")?;
    let (id, query) = match path.split_once('?') {
        Some((id, q)) => (id, q),
        None => (path, ""),
    };
    let meeting = normalize_meeting_id(id)?;
    let passcode =
        query.split('&').find_map(|kv| kv.strip_prefix("pwd=")).unwrap_or("").chars().filter(|c| c.is_ascii_alphanumeric()).take(32).collect();
    Some(JoinLink { server: server.to_string(), meeting, passcode, secure })
}

/// The lines someone pastes into a message to invite others.
pub fn invite_text(host_name: &str, topic: &str, link: &JoinLink, web: Option<&str>) -> String {
    let mut s = format!("{host_name} is inviting you to a MeetCraft meeting.\n\nTopic: {topic}\n\n");
    // The link a browser opens comes first: it is the one a mail program makes clickable. When
    // browsers join somewhere else than the app does, the app's address is a private one, of no
    // use to whoever is invited.
    let host = |a: &str| a.rsplit_once(':').filter(|(_, p)| p.parse::<u16>().is_ok()).map_or(a, |(h, _)| h).to_ascii_lowercase();
    let elsewhere = web.is_some_and(|w| host(w.trim_start_matches("https://").trim_end_matches('/')) != host(&link.server));
    if let Some(web) = web.filter(|w| w.starts_with(NEIGHBOUR_SCHEME)) {
        s.push_str(&format!("Join through the neighbour network, with MeetCraft:\nmeetcraft-node join '{}'\n\n", link.web_url(web)));
    } else if let Some(web) = web.filter(|_| elsewhere) {
        s.push_str(&format!("Join from your browser (nothing to install):\n{}\n\n", link.web_url(web)));
    } else if let Some(web) = web {
        s.push_str(&format!("Join from your browser (nothing to install):\n{}\n\nWith the MeetCraft app:\n{}\n\n", link.web_url(web), link.to_url()));
    } else {
        s.push_str(&format!("Join: {}\n\n", link.to_url()));
    }
    s.push_str(&format!("Meeting ID: {}\n", format_meeting_id(&link.meeting)));
    if !link.passcode.is_empty() {
        s.push_str(&format!("Passcode: {}\n", link.passcode));
    }
    if !elsewhere {
        s.push_str(&format!("Server: {}\n", link.server));
    }
    s
}

/// A meeting put on the calendar ahead of time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledMeeting {
    pub topic: String,
    /// Start, seconds since the Unix epoch (UTC).
    pub start: u64,
    pub minutes: u32,
    pub link: JoinLink,
    pub organizer_name: String,
    #[serde(default)]
    pub organizer_email: String,
    #[serde(default)]
    pub attendees: Vec<String>,
    /// Where browsers join the server's meetings, when it is known.
    #[serde(default)]
    pub web: Option<String>,
}

impl ScheduledMeeting {
    /// The link to give people: the browser's when there is one, else the app's.
    pub fn join_url(&self) -> String {
        self.web.as_deref().map_or_else(|| self.link.to_url(), |w| self.link.web_url(w))
    }

    /// The meeting as an iCalendar file (RFC 5545), a `REQUEST` when it names attendees.
    /// `stamp` is the moment it is written, seconds since the epoch.
    pub fn to_ics(&self, stamp: u64) -> String {
        let end = self.start.saturating_add(u64::from(self.minutes) * 60);
        let url = self.join_url();
        let mut lines: Vec<String> = vec![
            "BEGIN:VCALENDAR".into(),
            "VERSION:2.0".into(),
            "PRODID:-//MeetCraft//MeetCraft//EN".into(),
            format!("METHOD:{}", if self.attendees.is_empty() { "PUBLISH" } else { "REQUEST" }),
            "BEGIN:VEVENT".into(),
            format!("UID:{}-{}@meetcraft", self.link.meeting, self.start),
            format!("DTSTAMP:{}", ics_utc(stamp)),
            format!("DTSTART:{}", ics_utc(self.start)),
            format!("DTEND:{}", ics_utc(end)),
            format!("SUMMARY:{}", ics_escape(&self.topic)),
            format!("LOCATION:{}", ics_escape(&url)),
            format!("URL:{url}"),
            format!("DESCRIPTION:{}", ics_escape(&invite_text(&self.organizer_name, &self.topic, &self.link, self.web.as_deref()))),
        ];
        if !self.organizer_email.is_empty() {
            lines.push(format!("ORGANIZER;CN={}:mailto:{}", ics_param(&self.organizer_name), ics_addr(&self.organizer_email)));
        }
        for a in &self.attendees {
            lines.push(format!("ATTENDEE;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:{}", ics_addr(a)));
        }
        lines.extend(["BEGIN:VALARM".into(), "ACTION:DISPLAY".into(), "DESCRIPTION:Meeting".into(), "TRIGGER:-PT10M".into(), "END:VALARM".into()]);
        lines.extend(["END:VEVENT".into(), "END:VCALENDAR".into()]);
        let mut out = String::new();
        for l in lines {
            fold_into(&mut out, &l);
        }
        out
    }
}

/// Text as an iCalendar TEXT value.
pub fn ics_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

fn ics_param(s: &str) -> String {
    let clean: String = s.chars().filter(|c| !c.is_control() && *c != '"').collect();
    format!("\"{clean}\"")
}

fn ics_addr(s: &str) -> String {
    s.chars().filter(|c| !c.is_control() && !c.is_whitespace() && !matches!(c, ';' | ',' | ':' | '"')).collect()
}

/// Lines of at most 75 bytes, continued with a space (RFC 5545 §3.1), ending CRLF.
fn fold_into(out: &mut String, line: &str) {
    let mut used = 0;
    for c in line.chars() {
        if used + c.len_utf8() > 75 {
            out.push_str("\r\n ");
            used = 1;
        }
        out.push(c);
        used += c.len_utf8();
    }
    out.push_str("\r\n");
}

/// Seconds since the epoch as `YYYYMMDDTHHMMSSZ`.
fn ics_utc(secs: u64) -> String {
    let days = secs / 86_400;
    let rem = secs % 86_400;
    let (y, m, d) = civil_from_days(days as i64);
    format!("{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z", rem / 3600, (rem % 3600) / 60, rem % 60)
}

/// A moment as a date and a time of day: `(year, month, day, hour, minute, weekday)`, the weekday
/// counted from Monday = 0. `secs` is seconds since the epoch, already moved to the zone wanted.
pub fn civil(secs: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    (y, m, d, (rem / 3600) as u32, ((rem % 3600) / 60) as u32, (days + 3).rem_euclid(7) as u32)
}

/// Days since 1970-01-01 to a date in the Gregorian calendar.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}
