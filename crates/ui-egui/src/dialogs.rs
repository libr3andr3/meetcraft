// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Dialogs. A dialog only collects what a command needs, then runs the command.

use crate::{Dialog, MeetUi, Outward, widgets};
use egui::{Align2, RichText};
use meetcraft_engine::Session;
use serde_json::json;

pub fn show(app: &mut MeetUi, ui: &mut egui::Ui, session: &mut Session) {
    let Some(dialog) = app.dialog else { return };
    let t = app.tokens();
    let mut open = true;
    let title = match dialog {
        Dialog::Join => "Join a meeting",
        Dialog::Schedule => "Schedule a meeting",
        Dialog::Invite => "Invite people",
        Dialog::Share => "Share your screen",
    };
    egui::Window::new(title).open(&mut open).collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, [0.0, 0.0]).show(ui.ctx(), |ui| {
        ui.set_width(380.0);
        ui.spacing_mut().item_spacing.y = 8.0;
        match dialog {
            Dialog::Join => {
                ui.label("Meeting link or number");
                ui.add(
                    egui::TextEdit::singleline(&mut app.fields.join_target).desired_width(f32::INFINITY).hint_text("meetcraft://… or 123 456 7890"),
                );
                let is_link = app.fields.join_target.contains("://");
                if !is_link {
                    ui.label("Passcode");
                    ui.add(egui::TextEdit::singleline(&mut app.fields.join_passcode).desired_width(f32::INFINITY));
                }
                ui.add_space(4.0);
                if widgets::pill(ui, "Join", t.accent, t.on_accent).clicked() {
                    let target = app.fields.join_target.trim().to_string();
                    let params =
                        if is_link { json!({"link": target}) } else { json!({"meeting": target, "passcode": app.fields.join_passcode.trim()}) };
                    if app.run(session, "meeting.join", params).is_some() {
                        app.dialog = None;
                    }
                }
            }
            Dialog::Schedule => schedule(app, ui, session),
            Dialog::Share => {
                ui.label("Everyone in the meeting will see what you choose.");
                let mut target = None;
                if widgets::pill(ui, "Entire screen", t.accent, t.on_accent).clicked() {
                    target = Some("screen".to_string());
                }
                ui.add_space(4.0);
                ui.label(egui::RichText::new("Or one window").strong());
                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    if app.devices.windows.is_empty() {
                        ui.label(egui::RichText::new("No windows were found.").weak());
                    }
                    for (id, title) in &app.devices.windows {
                        if ui.add(egui::Button::new(title).min_size(egui::vec2(ui.available_width(), 28.0))).clicked() {
                            target = Some(format!("window:{id}"));
                        }
                    }
                });
                if let Some(target) = target
                    && app.run(session, "share.start", json!({"target": target})).is_some()
                {
                    app.dialog = None;
                }
            }
            Dialog::Invite => {
                let invite = session.run("meeting.invite", &json!({})).ok();
                let text = invite.as_ref().and_then(|v| v["text"].as_str()).unwrap_or("").to_string();
                // The link a browser opens when the server has a door for browsers, the app's own otherwise.
                let link = invite.as_ref().and_then(|v| v["web_link"].as_str().or(v["link"].as_str())).unwrap_or("").to_string();
                ui.add(egui::Label::new(RichText::new(&text).monospace().size(12.5)).wrap());
                ui.horizontal(|ui| {
                    if widgets::pill(ui, "Copy invitation", t.accent, t.on_accent).clicked() {
                        ui.ctx().copy_text(text.clone());
                        session.notice(meetcraft_engine::NoticeKind::Info, "Invitation copied.");
                    }
                    if ui.button("Copy link").clicked() {
                        ui.ctx().copy_text(link.clone());
                        session.notice(meetcraft_engine::NoticeKind::Info, "Link copied.");
                    }
                    if app.suite.iter().any(|a| a.program == "mailcraft") && ui.button("Send with MailCraft").clicked() {
                        let topic = session.meeting.as_ref().map(|m| m.topic.clone()).unwrap_or_default();
                        app.outward.push(Outward::Launch {
                            program: "mailcraft".into(),
                            args: vec![format!("mailto:?subject={}&body={}", percent(&format!("Invitation: {topic}")), percent(&text))],
                        });
                    }
                });
            }
        }
    });
    if !open {
        app.dialog = None;
    }
}

fn schedule(app: &mut MeetUi, ui: &mut egui::Ui, session: &mut Session) {
    let t = app.tokens();
    if let Some(done) = app.fields.scheduled.clone() {
        let link = done["web_link"].as_str().or(done["link"].as_str()).unwrap_or("");
        ui.label(RichText::new(done["topic"].as_str().unwrap_or("")).strong());
        ui.label(format!("Meeting ID {}   Passcode {}", done["meeting"].as_str().unwrap_or(""), done["passcode"].as_str().unwrap_or("")));
        ui.add(egui::Label::new(RichText::new(link).monospace().size(12.5)).wrap());
        ui.horizontal(|ui| {
            let has_mail = app.suite.iter().any(|a| a.program == "mailcraft");
            if has_mail && widgets::pill(ui, "Add to MailCraft calendar", t.accent, t.on_accent).clicked() {
                app.outward.push(Outward::InviteToCalendar {
                    file_name: format!("meetcraft-{}.ics", done["meeting"].as_str().unwrap_or("meeting").replace(' ', "")),
                    ics: done["ics"].as_str().unwrap_or("").to_string(),
                });
            }
            if ui.button("Copy link").clicked() {
                ui.ctx().copy_text(link.to_string());
            }
            if ui.button("Done").clicked() {
                app.dialog = None;
            }
        });
        return;
    }
    ui.label("Topic");
    ui.add(egui::TextEdit::singleline(&mut app.fields.topic).desired_width(f32::INFINITY).hint_text("What the meeting is about"));
    ui.horizontal(|ui| {
        ui.label("Date");
        ui.add(egui::TextEdit::singleline(&mut app.fields.date).desired_width(100.0).hint_text("2027-01-15"));
        ui.label("Time");
        ui.add(egui::TextEdit::singleline(&mut app.fields.time).desired_width(60.0).hint_text("15:00"));
        ui.label("Minutes");
        ui.add(egui::TextEdit::singleline(&mut app.fields.minutes).desired_width(44.0));
    });
    ui.label("Invite (email addresses, separated by commas)");
    ui.add(egui::TextEdit::singleline(&mut app.fields.attendees).desired_width(f32::INFINITY));
    ui.add_space(4.0);
    if widgets::pill(ui, "Schedule", t.accent, t.on_accent).clicked() {
        let off = app.clock.offset;
        let zone = format!("{}{:02}:{:02}", if off < 0 { '-' } else { '+' }, off.abs() / 3600, (off.abs() % 3600) / 60);
        let attendees: Vec<String> =
            app.fields.attendees.split([',', ';', ' ']).map(str::trim).filter(|a| a.contains('@')).map(str::to_string).collect();
        let params = json!({
            "start": format!("{}T{}{zone}", app.fields.date.trim(), app.fields.time.trim()),
            "minutes": app.fields.minutes.trim().parse::<u64>().unwrap_or(60),
            "topic": app.fields.topic.trim(), "attendees": attendees, "seed": app.seed, "now": app.clock.now,
        });
        if let Some(done) = app.run(session, "meeting.schedule", params) {
            app.fields.scheduled = Some(done);
            // The next one gets a number of its own.
            app.seed = app.seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        }
    }
}

/// Text as it goes into a `mailto:` link.
fn percent(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
