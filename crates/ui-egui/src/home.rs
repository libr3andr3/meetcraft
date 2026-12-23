// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The home screen: start, join, schedule; what is coming up; the suite's other apps; settings.

use crate::widgets::{self, Icon};
use crate::{Dialog, MeetUi, Outward, Page, clock_text};
use egui::{Frame, Margin, RichText, vec2};
use meetcraft_engine::Session;
use meetcraft_model::format_meeting_id;
use serde_json::json;

pub fn show(app: &mut MeetUi, ui: &mut egui::Ui, session: &mut Session) {
    let t = app.tokens();
    egui::Panel::left("rail")
        .exact_size(84.0)
        .resizable(false)
        .show_separator_line(false)
        .frame(Frame::new().fill(t.canvas).inner_margin(Margin::symmetric(10, 12)))
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("Meet").size(15.0).strong().color(t.accent));
                ui.label(RichText::new("Craft").size(11.0).color(t.text_dim));
                ui.add_space(14.0);
                for (page, icon, label) in
                    [(Page::Home, Icon::Home, "Home"), (Page::Apps, Icon::Apps, "Apps"), (Page::Settings, Icon::Gear, "Settings")]
                {
                    if widgets::rail(ui, &t, icon, label, app.page == page).clicked() {
                        app.page = page;
                        if page == Page::Settings {
                            app.want_devices = true;
                            app.fields.settings_name = session.settings.name.clone();
                            app.fields.settings_server = session.settings.server.clone();
                        }
                    }
                    ui.add_space(4.0);
                }
            });
        });
    if app.page == Page::Home {
        egui::Panel::right("upcoming")
            .exact_size(330.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().fill(t.canvas).inner_margin(Margin { left: 0, right: 12, top: 12, bottom: 12 }))
            .show(ui, |ui| upcoming(app, ui, session));
    }
    egui::CentralPanel::default().frame(Frame::new().fill(t.canvas).inner_margin(Margin { left: 0, right: 12, top: 12, bottom: 12 })).show(
        ui,
        |ui| {
            Frame::new().fill(t.surface).corner_radius(12).inner_margin(Margin::same(24)).show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                match app.page {
                    Page::Home => actions(app, ui, session),
                    Page::Apps => apps(app, ui),
                    Page::Settings => settings(app, ui, session),
                }
            });
        },
    );
}

fn actions(app: &mut MeetUi, ui: &mut egui::Ui, session: &mut Session) {
    let t = app.tokens();
    let grid = vec2(2.0 * 132.0 + 28.0, 2.0 * 132.0 + 20.0);
    let avail = ui.available_size();
    ui.add_space(((avail.y - grid.y) * 0.42).max(0.0));
    ui.horizontal(|ui| {
        ui.add_space(((avail.x - grid.x) * 0.5).max(0.0));
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = vec2(28.0, 20.0);
            ui.horizontal(|ui| {
                if widgets::big_action(ui, &t, Icon::Camera, "New meeting", t.warm).clicked() {
                    app.run(session, "meeting.new", json!({}));
                }
                if widgets::big_action(ui, &t, Icon::Plus, "Join", t.accent).clicked() {
                    app.dialog = Some(Dialog::Join);
                }
            });
            ui.horizontal(|ui| {
                if widgets::big_action(ui, &t, Icon::Calendar, "Schedule", t.accent).clicked() {
                    let (y, m, d, h, _, _) = meetcraft_model::civil(app.clock.now as i64 + app.clock.offset + 3600);
                    app.fields.date = format!("{y:04}-{m:02}-{d:02}");
                    app.fields.time = format!("{h:02}:00");
                    app.fields.scheduled = None;
                    app.dialog = Some(Dialog::Schedule);
                }
                if widgets::big_action(ui, &t, Icon::Share, "Share screen", t.accent).clicked() {
                    // Sharing happens in a meeting: start one, then share.
                    app.run(session, "meeting.new", json!({}));
                }
            });
        });
    });
    if session.settings.name.trim().is_empty() {
        ui.add_space(18.0);
        ui.vertical_centered(|ui| ui.label(RichText::new("Set your name in Settings before your first meeting.").color(t.text_dim)));
    }
}

fn upcoming(app: &mut MeetUi, ui: &mut egui::Ui, session: &mut Session) {
    let t = app.tokens();
    let (time, day) = clock_text(app.clock, app.clock.now);
    Frame::new().fill(t.accent).corner_radius(12).inner_margin(Margin::symmetric(18, 20)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(time).size(34.0).strong().color(t.on_accent));
            ui.label(RichText::new(day).size(15.0).color(t.on_accent));
        });
    });
    ui.add_space(10.0);
    Frame::new().fill(t.surface).corner_radius(12).inner_margin(Margin::same(14)).show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        ui.label(RichText::new("Upcoming").size(15.0).strong());
        ui.add_space(6.0);
        let coming: Vec<_> = session.scheduled.iter().filter(|m| m.start + u64::from(m.minutes) * 60 >= app.clock.now).cloned().collect();
        if coming.is_empty() {
            ui.label(RichText::new("Nothing scheduled. Schedule a meeting and it appears here, and in your calendar.").color(t.text_dim));
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            for m in coming {
                Frame::new().fill(t.panel).stroke(egui::Stroke::new(1.0, t.border)).corner_radius(10).inner_margin(Margin::same(10)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(&m.topic).strong());
                    let (from, day) = clock_text(app.clock, m.start);
                    let (to, _) = clock_text(app.clock, m.start + u64::from(m.minutes) * 60);
                    ui.label(RichText::new(format!("{day} · {from} – {to}")).color(t.text_dim).size(12.5));
                    ui.label(RichText::new(format!("ID {}", format_meeting_id(&m.link.meeting))).color(t.text_dim).size(12.5));
                    if ui.button("Start").clicked() {
                        app.run(
                            session,
                            "meeting.new",
                            json!({"topic": m.topic, "meeting": m.link.meeting, "passcode": m.link.passcode, "server": m.link.server}),
                        );
                    }
                });
                ui.add_space(6.0);
            }
        });
    });
}

fn apps(app: &mut MeetUi, ui: &mut egui::Ui) {
    let t = app.tokens();
    ui.label(RichText::new("The suite").size(20.0).strong());
    ui.label(
        RichText::new("The other Craft apps on this computer. MeetCraft hands invitations to the mail app and opens the rest beside a meeting.")
            .color(t.text_dim),
    );
    ui.add_space(12.0);
    if app.suite.is_empty() {
        ui.label(RichText::new("No other Craft app was found on this computer.").color(t.text_dim));
    }
    let mut launch = None;
    egui::ScrollArea::vertical().show(ui, |ui| {
        for a in &app.suite {
            let row =
                Frame::new().fill(t.panel).stroke(egui::Stroke::new(1.0, t.border)).corner_radius(10).inner_margin(Margin::symmetric(14, 10)).show(
                    ui,
                    |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let (rect, _) = ui.allocate_exact_size(vec2(36.0, 36.0), egui::Sense::hover());
                            widgets::avatar(ui, &t, rect.center(), 18.0, &a.name);
                            ui.vertical(|ui| {
                                ui.label(RichText::new(&a.name).strong());
                                ui.label(RichText::new(&a.tagline).color(t.text_dim).size(12.5));
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("Open").clicked() {
                                    launch = Some(a.program.clone());
                                }
                            });
                        });
                    },
                );
            // The whole row opens the app, not only the button at its end.
            let row = ui.interact(row.response.rect, ui.scope_id().with(("suite", &a.program)), egui::Sense::click());
            if row.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                launch = Some(a.program.clone());
            }
            ui.add_space(6.0);
        }
    });
    if let Some(program) = launch {
        app.outward.push(Outward::Launch { program, args: Vec::new() });
    }
}

fn settings(app: &mut MeetUi, ui: &mut egui::Ui, session: &mut Session) {
    let t = app.tokens();
    ui.label(RichText::new("Settings").size(20.0).strong());
    ui.add_space(12.0);
    egui::Grid::new("settings").num_columns(2).spacing([16.0, 12.0]).show(ui, |ui| {
        ui.label("Your name");
        ui.add(egui::TextEdit::singleline(&mut app.fields.settings_name).desired_width(280.0).hint_text("As others see you"));
        ui.end_row();
        ui.label("Server");
        ui.add(egui::TextEdit::singleline(&mut app.fields.settings_server).desired_width(280.0).hint_text("host:port"));
        ui.end_row();
        for (label, kind) in [("Microphone", "microphone"), ("Speakers", "speaker"), ("Camera", "camera")] {
            ui.label(label);
            let (names, chosen) = match kind {
                "microphone" => (&app.devices.microphones, session.settings.microphone.clone()),
                "speaker" => (&app.devices.speakers, session.settings.speaker.clone()),
                _ => (&app.devices.cameras, session.settings.camera.clone()),
            };
            let shown = if chosen.is_empty() {
                "System default".to_string()
            } else if names.contains(&chosen) {
                chosen.clone()
            } else {
                format!("{chosen} (not connected)")
            };
            let mut pick = None;
            egui::ComboBox::from_id_salt(kind).width(280.0).selected_text(shown).show_ui(ui, |ui| {
                if ui.selectable_label(chosen.is_empty(), "System default").clicked() {
                    pick = Some(String::new());
                }
                for name in names {
                    if ui.selectable_label(*name == chosen, name).clicked() {
                        pick = Some(name.clone());
                    }
                }
            });
            if let Some(name) = pick {
                let _ = session.run("settings.set", &json!({kind: name}));
            }
            ui.end_row();
        }
        ui.label("When joining");
        ui.vertical(|ui| {
            ui.checkbox(&mut session.settings.join_muted, "Mute my microphone");
            ui.checkbox(&mut session.settings.join_video, "Turn my camera on");
        });
        ui.end_row();
        ui.label("Appearance");
        ui.horizontal(|ui| {
            ui.selectable_value(&mut app.dark, false, "Light");
            ui.selectable_value(&mut app.dark, true, "Dark");
        });
        ui.end_row();
    });
    ui.add_space(14.0);
    if widgets::pill(ui, "Save", t.accent, t.on_accent).clicked() {
        let (name, server) = (app.fields.settings_name.clone(), app.fields.settings_server.clone());
        if app.run(session, "settings.set", json!({"name": name, "server": server})).is_some() {
            session.notice(meetcraft_engine::NoticeKind::Info, "Saved.");
        }
    }
}
