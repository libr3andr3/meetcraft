// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! MeetCraft's window, drawn with egui. It reads a `Session` and runs commands on it; it does no
//! I/O of its own: what needs the system (another app opened, a file written) is asked of the
//! host through `MeetUi::outward`.

mod control;
mod dialogs;
mod home;
mod meeting;
pub mod theme;
mod widgets;

use meetcraft_engine::{NoticeKind, Session, Stage};
use serde_json::{Value, json};
use theme::Tokens;

/// One of the suite's other apps, as found on this computer by the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuiteApp {
    pub name: String,
    pub tagline: String,
    /// The program to start.
    pub program: String,
}

/// What the window needs done outside itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outward {
    /// Start another app of the suite, with these arguments.
    Launch { program: String, args: Vec<String> },
    /// Write a calendar file where invitations are kept and hand it to the mail app.
    InviteToCalendar { file_name: String, ics: String },
}

/// The clock, given by the host every frame.
#[derive(Debug, Clone, Copy, Default)]
pub struct Clock {
    /// Seconds since the Unix epoch.
    pub now: u64,
    /// The local zone, seconds east of UTC.
    pub offset: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Home,
    Apps,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dialog {
    Join,
    Schedule,
    Invite,
    Share,
}

/// A picture to show, given by the host: someone's camera, or the screen they share.
#[derive(Clone)]
pub struct UiFrame {
    pub who: u32,
    pub screen: bool,
    pub width: u32,
    pub height: u32,
    /// Goes up with every new picture of the same stream.
    pub seq: u64,
    /// Four bytes a pixel, red first.
    pub data: std::sync::Arc<Vec<u8>>,
}

/// The devices of this computer, by name, as the host found them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UiDevices {
    pub microphones: Vec<String>,
    pub speakers: Vec<String>,
    pub cameras: Vec<String>,
    /// Windows that can be shared: `(id, title)`.
    pub windows: Vec<(u32, String)>,
}

#[derive(Default)]
pub(crate) struct Fields {
    pub join_target: String,
    pub join_passcode: String,
    pub topic: String,
    pub date: String,
    pub time: String,
    pub minutes: String,
    pub attendees: String,
    pub chat: String,
    pub settings_name: String,
    pub settings_server: String,
    pub scheduled: Option<Value>,
}

pub struct MeetUi {
    pub dark: bool,
    pub page: Page,
    pub clock: Clock,
    pub suite: Vec<SuiteApp>,
    pub outward: Vec<Outward>,
    /// An unpredictable number from the host, for the numbers of scheduled meetings.
    pub seed: u64,
    /// The pictures there are now; the host fills it every frame.
    pub video: Vec<UiFrame>,
    pub devices: UiDevices,
    /// Set when the window is about to show devices: the host looks again and clears it.
    pub want_devices: bool,
    /// How loud the microphone is (dB below full scale), while in a meeting.
    pub mic_level: Option<u8>,
    pub(crate) textures: std::collections::HashMap<(u32, bool), (u64, egui::TextureHandle)>,
    pub(crate) control: control::ControlState,
    pub(crate) dialog: Option<Dialog>,
    pub(crate) show_people: bool,
    pub(crate) show_chat: bool,
    pub(crate) fields: Fields,
    seen_notices: usize,
    toast: Option<(String, NoticeKind, f64)>,
}

impl Default for MeetUi {
    fn default() -> Self {
        MeetUi {
            dark: false,
            page: Page::Home,
            clock: Clock::default(),
            suite: Vec::new(),
            outward: Vec::new(),
            seed: 0,
            video: Vec::new(),
            devices: UiDevices::default(),
            want_devices: true,
            mic_level: None,
            textures: std::collections::HashMap::new(),
            control: control::ControlState::default(),
            dialog: None,
            show_people: false,
            show_chat: false,
            fields: Fields { minutes: "60".into(), ..Fields::default() },
            seen_notices: 0,
            toast: None,
        }
    }
}

impl MeetUi {
    pub fn new() -> Self {
        MeetUi::default()
    }

    pub fn tokens(&self) -> Tokens {
        Tokens::of(self.dark)
    }

    /// Open the side panes (for pictures of the window and for tests).
    pub fn open_panes(&mut self, people: bool, chat: bool) {
        self.show_people = people;
        self.show_chat = chat;
    }

    /// The picture of someone's camera or shared screen as a texture, when there is one.
    pub(crate) fn picture(&mut self, ctx: &egui::Context, who: u32, screen: bool) -> Option<(egui::TextureId, egui::Vec2)> {
        let f = self.video.iter().find(|f| f.who == who && f.screen == screen)?;
        let (w, h) = (f.width as usize, f.height as usize);
        if w == 0 || h == 0 || f.data.len() != w * h * 4 {
            return None;
        }
        let key = (who, screen);
        let fresh = self.textures.get(&key).is_none_or(|(seq, _)| *seq != f.seq);
        if fresh {
            let image = egui::ColorImage::from_rgba_unmultiplied([w, h], &f.data);
            match self.textures.get_mut(&key) {
                Some((seq, tex)) => {
                    tex.set(image, egui::TextureOptions::LINEAR);
                    *seq = f.seq;
                }
                None => {
                    let tex = ctx.load_texture(format!("video-{who}-{screen}"), image, egui::TextureOptions::LINEAR);
                    self.textures.insert(key, (f.seq, tex));
                }
            }
        }
        self.textures.get(&key).map(|(_, t)| (t.id(), egui::vec2(w as f32, h as f32)))
    }

    /// Run a command; what goes wrong is told as a notice, like anything else worth telling.
    pub(crate) fn run(&mut self, session: &mut Session, id: &str, params: Value) -> Option<Value> {
        match session.run(id, &params) {
            Ok(v) => Some(v),
            Err(e) => {
                session.notice(NoticeKind::Error, e.to_string());
                None
            }
        }
    }

    /// Draw the whole window.
    pub fn show(&mut self, ui: &mut egui::Ui, session: &mut Session) {
        let t = self.tokens();
        t.apply(ui.ctx());
        let now = ui.input(|i| i.time);
        // The newest notice becomes a toast.
        if session.notices.len() < self.seen_notices {
            self.seen_notices = 0;
        }
        if let Some(n) = session.notices.get(self.seen_notices..).and_then(|new| new.last()) {
            self.toast = Some((n.text.clone(), n.kind, now));
        }
        self.seen_notices = session.notices.len();
        // Pictures that are no longer sent take their textures with them.
        let video = &self.video;
        self.textures.retain(|(who, screen), _| video.iter().any(|f| f.who == *who && f.screen == *screen));
        self.shortcuts(ui, session);
        match session.stage.clone() {
            Stage::Idle => home::show(self, ui, session),
            Stage::Connecting => self.holding(ui, session, "Connecting…", ""),
            Stage::Waiting { topic } => self.holding(ui, session, "Waiting for the host to let you in", &topic),
            Stage::InMeeting => meeting::show(self, ui, session),
        }
        dialogs::show(self, ui, session);
        self.show_toast(ui, now);
    }

    fn shortcuts(&mut self, ui: &mut egui::Ui, session: &mut Session) {
        use egui::{Key, Modifiers};
        if ui.ctx().egui_wants_keyboard_input() {
            return;
        }
        let keys: [(Modifiers, Key, &str); 7] = [
            (Modifiers::ALT, Key::A, "audio.toggle"),
            (Modifiers::ALT, Key::V, "video.toggle"),
            (Modifiers::ALT, Key::Y, "hand.toggle"),
            (Modifiers::ALT, Key::M, "host.muteAll"),
            (Modifiers::ALT, Key::I, "meeting.invite"),
            (Modifiers::ALT, Key::U, "ui.people"),
            (Modifiers::ALT, Key::H, "ui.chat"),
        ];
        for (mods, key, id) in keys {
            if ui.input_mut(|i| i.consume_key(mods, key)) {
                match id {
                    "ui.people" => self.show_people = !self.show_people,
                    "ui.chat" => self.show_chat = !self.show_chat,
                    "meeting.invite" if session.in_meeting() => self.dialog = Some(Dialog::Invite),
                    _ if session.enabled(id) => {
                        self.run(session, id, json!({}));
                    }
                    _ => {}
                }
            }
        }
    }

    /// A quiet screen with one way out: connecting, or held in the waiting room.
    fn holding(&mut self, ui: &mut egui::Ui, session: &mut Session, title: &str, detail: &str) {
        let t = self.tokens();
        egui::CentralPanel::default().frame(egui::Frame::new().fill(t.stage)).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.36);
                ui.label(egui::RichText::new(title).size(24.0).color(t.stage_text));
                if !detail.is_empty() {
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(detail).size(15.0).color(t.stage_dim));
                }
                ui.add_space(22.0);
                if widgets::pill(ui, "Leave", t.danger, Tokens::light().on_accent).clicked() {
                    self.run(session, "meeting.leave", json!({}));
                }
            });
        });
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    }

    fn show_toast(&mut self, ui: &mut egui::Ui, now: f64) {
        let Some((text, kind, at)) = self.toast.clone() else { return };
        if now - at > 4.0 {
            self.toast = None;
            return;
        }
        let t = self.tokens();
        let fill = match kind {
            NoticeKind::Error => t.danger,
            NoticeKind::Warning => t.warm,
            NoticeKind::Info | NoticeKind::Chat => egui::Color32::from_rgb(0x2C, 0x33, 0x3D),
        };
        let shown: String = if text.chars().count() > 120 { text.chars().take(119).chain(['…']).collect() } else { text };
        egui::Area::new(egui::Id::unique("toast"))
            .anchor(egui::Align2::CENTER_TOP, [0.0, 56.0])
            .order(egui::Order::Foreground)
            .interactable(false)
            .show(ui.ctx(), |ui| {
                egui::Frame::new().fill(fill).corner_radius(8).inner_margin(egui::Margin::symmetric(14, 8)).show(ui, |ui| {
                    ui.label(egui::RichText::new(shown).color(egui::Color32::WHITE).size(14.0));
                });
            });
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
    }
}

/// `HH:MM`, and the day as people say it, for a moment in the local zone.
pub(crate) fn clock_text(clock: Clock, at: u64) -> (String, String) {
    const DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
    const MONTHS: [&str; 12] =
        ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let (_, m, d, h, min, wd) = meetcraft_model::civil(at as i64 + clock.offset);
    let (h12, half) = match h {
        0 => (12, "AM"),
        1..=11 => (h, "AM"),
        12 => (12, "PM"),
        _ => (h - 12, "PM"),
    };
    let day = DAYS.get(wd as usize).copied().unwrap_or("");
    let month = MONTHS.get(m.saturating_sub(1) as usize).copied().unwrap_or("");
    (format!("{h12}:{min:02} {half}"), format!("{day}, {month} {d}"))
}
