// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! MeetCraft desktop app.
//!
//! Usage: `meetcraft [--name NAME] [--server HOST:PORT] [--new | --join LINK] [--dark] [--no-audio] [--sample] [link]`
//!
//! Settings live in `<config>/meetcraft/settings.json`. `--sample` shows a meeting with made-up
//! people and keeps nothing (for pictures of the window and for trying the interface without a
//! server). A `meetcraft://` link on the command line is joined.

mod control;
mod suite;

use meetcraft_engine::{Session, Settings};
use meetcraft_media::{DeviceList, MediaLink};
use meetcraft_net::{Host, random_u64};
use meetcraft_ui_egui::{Clock, MeetUi, Outward, UiDevices, UiFrame};
use serde_json::json;
use std::path::PathBuf;

struct App {
    session: Session,
    host: Host,
    media: Option<MediaLink>,
    control: Option<std::sync::mpsc::Receiver<control::Request>>,
    control_port: Option<u16>,
    woken: bool,
    ui: MeetUi,
    sample: bool,
    saved: Option<(Settings, bool)>,
}

fn config_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("meetcraft")
}

fn data_dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("meetcraft")
}

fn load_settings() -> (Settings, bool) {
    let mut s = Settings::default();
    let mut dark = false;
    if let Ok(text) = std::fs::read_to_string(config_dir().join("settings.json"))
        && let Ok(v) = serde_json::from_str::<serde_json::Value>(&text)
    {
        // Read through the command, so that what is on disk is checked like anything typed.
        let mut probe = Session::new(Settings::default());
        if probe.run("settings.set", &v).is_ok() {
            s = probe.settings;
        }
        dark = v.get("dark").and_then(serde_json::Value::as_bool).unwrap_or(false);
    }
    if s.name.is_empty() {
        s.name = std::env::var("USER").ok().filter(|u| !u.is_empty()).unwrap_or_else(|| "Guest".into());
    }
    (s, dark)
}

impl App {
    fn save_settings(&mut self) {
        let now = (self.session.settings.clone(), self.ui.dark);
        if self.sample || self.saved.as_ref() == Some(&now) {
            return;
        }
        let mut v = json!(now.0);
        v["dark"] = json!(now.1);
        let dir = config_dir();
        if std::fs::create_dir_all(&dir).is_ok() {
            let _ = std::fs::write(dir.join("settings.json"), serde_json::to_string_pretty(&v).unwrap_or_default());
        }
        self.saved = Some(now);
    }

    fn outward(&mut self) {
        for req in std::mem::take(&mut self.ui.outward) {
            let done = match req {
                Outward::Launch { program, args } => suite::launch(&program, &args),
                Outward::InviteToCalendar { file_name, ics } => {
                    let dir = data_dir().join("invitations");
                    let safe: String = file_name.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.')).collect();
                    std::fs::create_dir_all(&dir)
                        .and_then(|_| std::fs::write(dir.join(&safe), ics))
                        .map_err(|e| e.to_string())
                        .and_then(|_| suite::launch("mailcraft", &[dir.join(&safe).to_string_lossy().into_owned()]))
                }
            };
            match done {
                Ok(what) => self.session.notice(meetcraft_engine::NoticeKind::Info, what),
                Err(e) => self.session.notice(meetcraft_engine::NoticeKind::Error, e),
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if !self.woken {
            // A picture is drawn the moment it is decoded, not at the window's next tick.
            self.woken = true;
            let ctx = ui.ctx().clone();
            if let Some(m) = &mut self.media {
                m.on_picture(move || ctx.request_repaint());
            }
        }
        if !self.sample {
            self.host.pump(&mut self.session);
            if let Some(media) = &mut self.media {
                media.pump(&mut self.session);
                self.host.pump(&mut self.session);
            }
        }
        // Commands from the control channel run like any other.
        if self.control.is_none()
            && let Some(port) = self.control_port.take()
        {
            let ctx = ui.ctx().clone();
            match control::start(port, &config_dir(), move || ctx.request_repaint()) {
                Ok(rx) => self.control = Some(rx),
                Err(e) => self.session.notice(meetcraft_engine::NoticeKind::Error, e),
            }
        }
        if let Some(rx) = &self.control {
            while let Ok(req) = rx.try_recv() {
                let answer = match self.session.run(&req.command, &req.params) {
                    Ok(v) => json!({"result": v}),
                    Err(e) => json!({"error": e.to_string()}),
                };
                let _ = req.reply.send(answer);
            }
        }
        // What the window shows of the media: pictures, the microphone's level, the devices.
        self.ui.video = match &self.media {
            Some(m) => m
                .frames(&self.session)
                .into_iter()
                .map(|f| UiFrame { who: f.who, screen: f.screen, width: f.frame.width, height: f.frame.height, seq: f.frame.seq, data: f.frame.data })
                .collect(),
            None => Vec::new(),
        };
        self.ui.mic_level = self.media.as_ref().and_then(MediaLink::mic_level);
        if std::mem::take(&mut self.ui.want_devices) {
            let d = DeviceList::look();
            self.ui.devices = UiDevices { microphones: d.microphones, speakers: d.speakers, cameras: d.cameras, windows: d.windows };
        }
        self.session.tick();
        let now = chrono::Local::now();
        self.ui.clock = Clock { now: now.timestamp().max(0) as u64, offset: i64::from(now.offset().local_minus_utc()) };
        self.ui.show(ui, &mut self.session);
        if self.sample {
            // Nobody answers in the sample: what would be sent is dropped.
            self.session.requests.clear();
        }
        self.outward();
        self.save_settings();
        // The server speaks whenever it likes; look again soon.
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(if self.session.stage == meetcraft_engine::Stage::Idle { 500 } else { 33 }));
    }
}

fn sample(session: &mut Session) {
    use meetcraft_model::{ChatMessage, Meeting, Participant, Role, WaitingPerson};
    let now = meetcraft_net::now_ms();
    let person =
        |id, name: &str, role, muted, hand, video| Participant { id, name: name.into(), role, muted, video, hand, sharing: false, joined_at: now };
    let participants = vec![
        person(1, "Ada Lovelace", Role::Host, false, false, false),
        person(2, "Grace Hopper", Role::CoHost, true, false, false),
        person(3, "Katherine Johnson", Role::Attendee, true, true, false),
        person(4, "Alan Turing", Role::Attendee, false, false, false),
        person(5, "Hedy Lamarr", Role::Attendee, true, false, false),
    ];
    let chat = vec![
        ChatMessage { id: 1, from: 2, from_name: "Grace Hopper".into(), to: None, text: "The agenda is in the shared document.".into(), at: now },
        ChatMessage { id: 2, from: 1, from_name: "Ada Lovelace".into(), to: None, text: "Thanks. Let's start with the numbers.".into(), at: now },
        ChatMessage { id: 3, from: 4, from_name: "Alan Turing".into(), to: Some(1), text: "I can present after Katherine.".into(), at: now },
    ];
    session.link = meetcraft_model::parse_join_link("meetcraft://meet.example.org:7400/j/4825550137");
    session.settings.join_muted = false;
    session.apply(meetcraft_proto::ServerMsg::Joined {
        you: 1,
        passcode: "k7m2pq9x".into(),
        meeting: Meeting {
            id: "4825550137".into(),
            topic: "Weekly planning".into(),
            locked: false,
            waiting_room: true,
            started_at: now.saturating_sub(754_000),
            participants,
            chat,
            waiting: vec![WaitingPerson { id: 6, name: "Emmy Noether".into() }],
        },
    });
    session.requests.clear();
    session.notices.clear();
}

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (mut settings, mut dark) = load_settings();
    let (mut first, mut is_sample, mut panes, mut audio) = (None, false, false, true);
    let mut control_port = std::env::var("MEETCRAFT_CONTROL_PORT").ok().and_then(|p| p.parse::<u16>().ok());
    let mut i = 0;
    while i < args.len() {
        let value = args.get(i + 1).cloned();
        match (args[i].as_str(), value) {
            ("--name", Some(v)) => settings.name = v,
            ("--control", Some(v)) => control_port = v.parse().ok(),
            ("--server", Some(v)) => settings.server = v,
            ("--join", Some(v)) => first = Some(("meeting.join", json!({"link": v}))),
            ("--new", _) => {
                first = Some(("meeting.new", json!({})));
                i += 1;
                continue;
            }
            ("--dark", _) => {
                dark = true;
                i += 1;
                continue;
            }
            ("--sample", _) => {
                is_sample = true;
                i += 1;
                continue;
            }
            ("--no-audio", _) => {
                audio = false;
                i += 1;
                continue;
            }
            ("--panes", _) => {
                panes = true;
                i += 1;
                continue;
            }
            ("-h" | "--help", _) => {
                println!(
                    "meetcraft [--name NAME] [--server HOST:PORT] [--new | --join LINK] [--dark] [--no-audio] [--control PORT] [--sample [--panes]] [meetcraft://… link]"
                );
                return Ok(());
            }
            (link, _) if link.contains("://") => {
                first = Some(("meeting.join", json!({"link": link})));
                i += 1;
                continue;
            }
            (other, _) => {
                eprintln!("meetcraft: don't know `{other}` (see --help)");
                std::process::exit(2);
            }
        }
        i += 2;
    }
    let mut session = Session::new(settings);
    // A room of one's own, made once: its number and passcode stay, so a link sent keeps working.
    if session.settings.personal_meeting.is_empty() && !is_sample {
        const LETTERS: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
        let number = 1_000_000_000 + random_u64() % 9_000_000_000;
        let passcode: String = (0..10).filter_map(|_| LETTERS.get((random_u64() % LETTERS.len() as u64) as usize).map(|b| *b as char)).collect();
        let _ = session.run("settings.set", &json!({"personal_meeting": number.to_string(), "personal_passcode": passcode}));
    }
    let mut ui = MeetUi::new();
    ui.dark = dark;
    ui.seed = random_u64();
    ui.suite = suite::installed();
    if is_sample {
        sample(&mut session);
        ui.open_panes(panes, panes);
    } else if let Some((id, params)) = first
        && let Err(e) = session.run(id, &params)
    {
        session.notice(meetcraft_engine::NoticeKind::Error, e.to_string());
    }
    let media = (audio && !is_sample).then(MediaLink::with_devices);
    let app = App { session, host: Host::new(), media, control: None, control_port, woken: false, ui, sample: is_sample, saved: None };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("MeetCraft")
            .with_app_id("tech.yaya.meetcraft")
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([760.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native("MeetCraft", options, Box::new(|_cc| Ok(Box::new(app))))
}
