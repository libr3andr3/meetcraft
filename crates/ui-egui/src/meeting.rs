// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! In a meeting: the stage with everyone's tile, the bar under it, and the panes beside it.

use crate::theme::Tokens;
use crate::widgets::{self, Icon};
use crate::{Dialog, MeetUi};
use egui::{Align, Align2, Color32, FontId, Frame, Layout, Margin, Rect, RichText, Stroke, StrokeKind, pos2, vec2};
use meetcraft_engine::Session;
use meetcraft_model::{Meeting, Participant, format_meeting_id};
use serde_json::json;

pub fn show(app: &mut MeetUi, ui: &mut egui::Ui, session: &mut Session) {
    let t = app.tokens();
    let Some(meeting) = session.meeting.clone() else { return };
    let me = session.me.unwrap_or(0);
    let mine = meeting.participant(me).cloned();
    let manage = session.can_manage();

    egui::Panel::top("meeting-top")
        .exact_size(40.0)
        .resizable(false)
        .show_separator_line(false)
        .frame(Frame::new().fill(t.stage_bar).inner_margin(Margin::symmetric(14, 0)))
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.label(RichText::new(&meeting.topic).color(t.stage_text).strong());
                ui.label(RichText::new(format!("ID {}", format_meeting_id(&meeting.id))).color(t.stage_dim).size(12.5));
                if meeting.locked {
                    let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), egui::Sense::hover());
                    widgets::icon(ui, r, Icon::Lock, t.warm, false);
                    ui.label(RichText::new("Locked").color(t.warm).size(12.5));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let secs = (app.clock.now.saturating_mul(1000)).saturating_sub(meeting.started_at) / 1000;
                    ui.label(RichText::new(format!("{:02}:{:02}", secs / 60, secs % 60)).color(t.stage_dim).monospace());
                });
            });
        });

    egui::Panel::bottom("meeting-bar")
        .exact_size(68.0)
        .resizable(false)
        .show_separator_line(false)
        .frame(Frame::new().fill(t.stage_bar).inner_margin(Margin::symmetric(10, 6)))
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let muted = mine.as_ref().is_none_or(|p| p.muted);
                let video = mine.as_ref().is_some_and(|p| p.video);
                let hand = mine.as_ref().is_some_and(|p| p.hand);
                let sharing = mine.as_ref().is_some_and(|p| p.sharing);
                if widgets::tool(ui, &t, Icon::Mic, if muted { "Unmute" } else { "Mute" }, muted, false, None).clicked() {
                    app.run(session, "audio.toggle", json!({}));
                }
                // Which microphone and which speakers.
                let caret = widgets::caret(ui, &t);
                if caret.clicked() {
                    app.want_devices = true;
                }
                egui::Popup::menu(&caret).show(|ui| {
                    ui.set_min_width(280.0);
                    let level = app.mic_level.map_or(0.0, |l| (1.0 - f32::from(l) / 70.0).clamp(0.0, 1.0));
                    ui.label(RichText::new("Microphone").strong());
                    ui.add(egui::ProgressBar::new(if muted { 0.0 } else { level }).desired_height(6.0).desired_width(260.0));
                    device_choices(app, ui, session, "microphone");
                    ui.separator();
                    ui.label(RichText::new("Speakers").strong());
                    device_choices(app, ui, session, "speaker");
                });
                if widgets::tool(ui, &t, Icon::Camera, if video { "Stop video" } else { "Start video" }, !video, false, None).clicked() {
                    app.run(session, "video.toggle", json!({}));
                }
                let caret = widgets::caret(ui, &t);
                if caret.clicked() {
                    app.want_devices = true;
                }
                egui::Popup::menu(&caret).show(|ui| {
                    ui.set_min_width(280.0);
                    ui.label(RichText::new("Camera").strong());
                    device_choices(app, ui, session, "camera");
                });
                ui.add_space(((ui.available_width() - 6.0 * 86.0 - 100.0) * 0.5).max(8.0));
                let waiting = meeting.waiting.len();
                if widgets::tool(
                    ui,
                    &t,
                    Icon::People,
                    "Participants",
                    false,
                    app.show_people,
                    Some(if waiting > 0 { format!("{}+{waiting}", meeting.participants.len()) } else { meeting.participants.len().to_string() }),
                )
                .clicked()
                {
                    app.show_people = !app.show_people;
                }
                if widgets::tool(
                    ui,
                    &t,
                    Icon::Chat,
                    "Chat",
                    false,
                    app.show_chat,
                    (session.unread_chat > 0 && !app.show_chat).then(|| session.unread_chat.to_string()),
                )
                .clicked()
                {
                    app.show_chat = !app.show_chat;
                }
                if widgets::tool(ui, &t, Icon::Share, if sharing { "Stop share" } else { "Share" }, false, sharing, None).clicked() {
                    if sharing {
                        app.run(session, "share.stop", json!({}));
                    } else {
                        // What to share is chosen first.
                        app.want_devices = true;
                        app.dialog = Some(Dialog::Share);
                    }
                }
                if widgets::tool(ui, &t, Icon::Hand, if hand { "Lower hand" } else { "Raise hand" }, false, hand, None).clicked() {
                    app.run(session, "hand.toggle", json!({}));
                }
                let react = widgets::tool(ui, &t, Icon::Smile, "React", false, false, None);
                egui::Popup::menu(&react).show(|ui| {
                    ui.horizontal(|ui| {
                        for e in ["👍", "👏", "❤", "😂", "🎉"] {
                            if ui.button(RichText::new(e).size(20.0)).clicked() {
                                app.run(session, "reaction.send", json!({"emoji": e}));
                                ui.close();
                            }
                        }
                    });
                });
                let invite = widgets::tool(ui, &t, Icon::Plus, "Invite", false, false, None);
                if invite.clicked() {
                    app.dialog = Some(Dialog::Invite);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let leave = widgets::pill(ui, "Leave", t.danger, Color32::WHITE);
                    if session.enabled("meeting.end") {
                        egui::Popup::menu(&leave).show(|ui| {
                            if ui.button("Leave meeting").clicked() {
                                app.run(session, "meeting.leave", json!({}));
                                ui.close();
                            }
                            if ui.button(RichText::new("End meeting for all").color(t.danger)).clicked() {
                                app.run(session, "meeting.end", json!({}));
                                ui.close();
                            }
                        });
                    } else if leave.clicked() {
                        app.run(session, "meeting.leave", json!({}));
                    }
                });
            });
        });

    if app.show_people || app.show_chat {
        egui::Panel::right("meeting-side")
            .exact_size(320.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().fill(t.panel).inner_margin(Margin::same(12)))
            .show(ui, |ui| {
                let both = app.show_people && app.show_chat;
                let full = ui.available_height();
                if app.show_people {
                    ui.scope_builder(egui::UiBuilder::new().id_salt("people"), |ui| {
                        ui.set_height(if both { full * 0.45 } else { full });
                        people(app, ui, session, &meeting, me, manage);
                    });
                }
                if both {
                    ui.separator();
                }
                if app.show_chat {
                    chat(app, ui, session, &meeting, me);
                }
            });
    }

    egui::CentralPanel::default().frame(Frame::new().fill(t.stage).inner_margin(Margin::same(10))).show(ui, |ui| {
        stage(app, ui, &t, session, &meeting, me);
        control_notes(app, ui, session, &meeting);
        if let Some(by) = session.asked_to_unmute {
            let name = meeting.participant(by).map(|p| p.name.clone()).unwrap_or_else(|| "The host".into());
            egui::Window::new("Unmute?").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, [0.0, 0.0]).show(ui.ctx(), |ui| {
                ui.label(format!("{name} asks you to unmute."));
                ui.horizontal(|ui| {
                    if ui.button("Unmute").clicked() {
                        app.run(session, "audio.unmute", json!({}));
                    }
                    if ui.button("Stay muted").clicked() {
                        session.asked_to_unmute = None;
                    }
                });
            });
        }
    });
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
}

/// The choices for one kind of device, the chosen one marked; choosing runs `settings.set`.
fn device_choices(app: &mut MeetUi, ui: &mut egui::Ui, session: &mut Session, kind: &str) {
    let (names, chosen) = match kind {
        "microphone" => (app.devices.microphones.clone(), session.settings.microphone.clone()),
        "speaker" => (app.devices.speakers.clone(), session.settings.speaker.clone()),
        _ => (app.devices.cameras.clone(), session.settings.camera.clone()),
    };
    let mut pick = None;
    if ui.radio(chosen.is_empty() || !names.contains(&chosen), "System default").clicked() {
        pick = Some(String::new());
    }
    for name in &names {
        if ui.radio(*name == chosen, name).clicked() {
            pick = Some(name.clone());
        }
    }
    if names.is_empty() {
        ui.label(RichText::new("None found.").weak());
    }
    if let Some(name) = pick {
        app.run(session, "settings.set", json!({kind: name}));
        ui.close();
    }
}

/// Requests for control and who controls what, with the ways out.
fn control_notes(app: &mut MeetUi, ui: &mut egui::Ui, session: &mut Session, meeting: &Meeting) {
    let name = |id: u32| meeting.participant(id).map(|p| p.name.clone()).unwrap_or_else(|| "Someone".into());
    if let Some(by) = session.control_asked_by {
        egui::Window::new("Remote control").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, [0.0, -60.0]).show(ui.ctx(), |ui| {
            ui.label(format!("{} asks to control your screen with their pointer and keys.", name(by)));
            ui.label(RichText::new("They will be able to do anything you can do in what you share.").weak());
            ui.horizontal(|ui| {
                if ui.button("Allow").clicked() {
                    app.run(session, "control.answer", json!({"allow": true}));
                }
                if ui.button("Don't allow").clicked() {
                    app.run(session, "control.answer", json!({"allow": false}));
                }
            });
        });
    }
    let note = match (session.controlled_by, session.controlling) {
        (Some(by), _) => Some(format!("{} controls your screen", name(by))),
        (_, Some(of)) => Some(format!("You control {}'s screen", name(of))),
        _ => None,
    };
    if let Some(text) = note {
        let t = app.tokens();
        egui::Area::new(egui::Id::unique("control-note")).anchor(Align2::CENTER_TOP, [0.0, 46.0]).order(egui::Order::Foreground).show(
            ui.ctx(),
            |ui| {
                Frame::new().fill(t.warm).corner_radius(8).inner_margin(Margin::symmetric(12, 6)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(text).color(Color32::WHITE));
                        if ui.button("Stop").clicked() {
                            app.run(session, "control.stop", json!({}));
                        }
                    });
                });
            },
        );
    }
}

/// The largest rectangle of a picture's shape that fits in `area`, centred.
fn fit(area: Rect, size: egui::Vec2) -> Rect {
    let scale = (area.width() / size.x.max(1.0)).min(area.height() / size.y.max(1.0));
    Rect::from_center_size(area.center(), size * scale)
}

/// The stage: everyone's tile, laid out as evenly as it allows; when someone shares, what they
/// share takes the stage and the tiles line up above it.
fn stage(app: &mut MeetUi, ui: &mut egui::Ui, t: &Tokens, session: &mut Session, meeting: &Meeting, me: u32) {
    let mut area = ui.available_rect_before_wrap();
    ui.allocate_rect(area, egui::Sense::hover());
    let gap = 8.0;
    // The shared screen someone else shows; one's own share is not shown back large.
    let sharer = meeting.participants.iter().find(|p| p.sharing && p.id != me && app.video.iter().any(|f| f.who == p.id && f.screen)).cloned();
    if let Some(sharer) = &sharer {
        let strip_h = 112.0;
        let strip = Rect::from_min_size(area.min, vec2(area.width(), strip_h));
        let tile = vec2(strip_h * 16.0 / 9.0, strip_h);
        let n = meeting.participants.len();
        let shown = (((strip.width() + gap) / (tile.x + gap)).floor() as usize).clamp(1, n.max(1));
        let left = strip.center().x - (shown as f32 * tile.x + (shown as f32 - 1.0) * gap) * 0.5;
        for (i, p) in meeting.participants.iter().take(shown).enumerate() {
            let rect = Rect::from_min_size(pos2(left + i as f32 * (tile.x + gap), strip.top()), tile);
            draw_tile(app, ui, t, session, rect, p, p.id == me);
        }
        area.min.y += strip_h + gap;
        ui.painter().rect_filled(area, 10, Color32::BLACK);
        if let Some((tex, size)) = app.picture(ui.ctx(), sharer.id, true) {
            let picture = fit(area, size);
            ui.painter().image(tex, picture, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            let label = format!("{} is sharing", sharer.name);
            let galley = ui.painter().layout_no_wrap(label, FontId::proportional(12.5), t.stage_text);
            let plate = Rect::from_min_size(area.left_top() + vec2(8.0, 8.0), galley.size() + vec2(16.0, 8.0));
            ui.painter().rect_filled(plate, 6, Color32::from_black_alpha(160));
            ui.painter().galley(plate.left_top() + vec2(8.0, 4.0), galley, t.stage_text);
            if session.controlling == Some(sharer.id) {
                crate::control::drive(app, ui, session, picture);
            } else {
                let at = Rect::from_min_size(pos2(area.right() - 168.0, area.top() + 8.0), vec2(160.0, 28.0));
                if ui.put(at, egui::Button::new("Request control")).clicked() {
                    app.run(session, "control.request", json!({"who": sharer.id}));
                    session.notice(meetcraft_engine::NoticeKind::Info, format!("Asked {} for control.", sharer.name));
                }
            }
        }
        return;
    }
    let n = meeting.participants.len().max(1);
    // The grid whose tiles, at 16:9, come out largest.
    let mut best = (1usize, 0.0f32);
    for cols in 1..=n {
        let rows = n.div_ceil(cols);
        let w = (area.width() - gap * (cols as f32 - 1.0)) / cols as f32;
        let h = (area.height() - gap * (rows as f32 - 1.0)) / rows as f32;
        let tile_w = w.min(h * 16.0 / 9.0);
        if tile_w > best.1 {
            best = (cols, tile_w);
        }
    }
    let (cols, tile_w) = best;
    let rows = n.div_ceil(cols);
    let tile = vec2(tile_w, tile_w * 9.0 / 16.0);
    let total_h = rows as f32 * tile.y + gap * (rows as f32 - 1.0);
    let top = area.top() + (area.height() - total_h) * 0.5;
    for (i, p) in meeting.participants.iter().enumerate() {
        let (row, col) = (i / cols, i % cols);
        let in_row = if row + 1 == rows { n - row * cols } else { cols };
        let row_w = in_row as f32 * tile.x + gap * (in_row as f32 - 1.0);
        let left = area.left() + (area.width() - row_w) * 0.5;
        let rect = Rect::from_min_size(pos2(left + col as f32 * (tile.x + gap), top + row as f32 * (tile.y + gap)), tile);
        draw_tile(app, ui, t, session, rect, p, p.id == me);
    }
}

fn draw_tile(app: &mut MeetUi, ui: &egui::Ui, t: &Tokens, session: &Session, rect: Rect, p: &Participant, is_me: bool) {
    let reaction = session.reactions.iter().rev().find(|r| r.from == p.id).map(|r| r.emoji.clone());
    // One's own tile shows what one sends: the shared screen while sharing, else the camera.
    let picture = if is_me && p.sharing { app.picture(ui.ctx(), p.id, true) } else { None }
        .or_else(|| if p.video { app.picture(ui.ctx(), p.id, false) } else { None });
    let painter = ui.painter();
    let small = rect.height() < 140.0;
    painter.rect_filled(rect, 10, if picture.is_some() { Color32::BLACK } else { t.tile });
    match picture {
        Some((tex, size)) => {
            painter.image(tex, fit(rect.shrink(1.0), size), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
        None => {
            let radius = (rect.height() * 0.24).clamp(12.0, 72.0);
            widgets::avatar(ui, t, rect.center() - vec2(0.0, rect.height() * 0.04), radius, &p.name);
            if (p.video || p.sharing) && !small {
                let note = if p.video { "Starting video…" } else { "Sharing their screen" };
                painter.text(rect.center() + vec2(0.0, radius + 14.0), Align2::CENTER_CENTER, note, FontId::proportional(12.0), t.stage_dim);
            }
        }
    }
    painter.rect_stroke(rect, 10, Stroke::new(if p.hand { 2.0 } else { 1.0 }, if p.hand { t.warm } else { t.tile_edge }), StrokeKind::Inside);
    // The name plate, bottom left.
    let mut label = if small { p.name.split_whitespace().next().unwrap_or("").to_string() } else { p.name.clone() };
    if is_me {
        label.push_str(" (you)");
    }
    if !p.role.label().is_empty() && !small {
        label.push_str(&format!(" · {}", p.role.label()));
    }
    let galley = painter.layout_no_wrap(label, FontId::proportional(if small { 11.5 } else { 13.0 }), t.stage_text);
    let mic = 16.0;
    let plate = Rect::from_min_size(rect.left_bottom() + vec2(6.0, -28.0), vec2(galley.size().x + mic + 20.0, 22.0));
    painter.rect_filled(plate, 6, Color32::from_black_alpha(150));
    widgets::icon(
        ui,
        Rect::from_min_size(plate.left_top() + vec2(5.0, 3.0), vec2(mic, mic)),
        Icon::Mic,
        if p.muted { t.stage_dim } else { t.ok },
        p.muted,
    );
    painter.galley(plate.left_top() + vec2(mic + 11.0, (22.0 - galley.size().y) * 0.5), galley, t.stage_text);
    if p.hand {
        let r = Rect::from_min_size(rect.left_top() + vec2(8.0, 8.0), vec2(26.0, 26.0));
        painter.rect_filled(r, 13, t.warm);
        widgets::icon(ui, r.shrink(5.0), Icon::Hand, Color32::WHITE, false);
    }
    if let Some(e) = reaction {
        painter.text(rect.right_top() + vec2(-14.0, 12.0), Align2::RIGHT_TOP, e, FontId::proportional(if small { 20.0 } else { 30.0 }), t.stage_text);
    }
}

fn people(app: &mut MeetUi, ui: &mut egui::Ui, session: &mut Session, meeting: &Meeting, me: u32, manage: bool) {
    let t = app.tokens();
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("Participants ({})", meeting.participants.len())).strong());
        if manage {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.menu_button("Host tools", |ui| {
                    if ui.button("Mute all").clicked() {
                        app.run(session, "host.muteAll", json!({}));
                        ui.close();
                    }
                    if ui.button(if meeting.locked { "Unlock meeting" } else { "Lock meeting" }).clicked() {
                        app.run(session, if meeting.locked { "meeting.unlock" } else { "meeting.lock" }, json!({}));
                        ui.close();
                    }
                    if ui.button(if meeting.waiting_room { "Turn waiting room off" } else { "Turn waiting room on" }).clicked() {
                        app.run(session, "meeting.waitingRoom", json!({"on": !meeting.waiting_room}));
                        ui.close();
                    }
                });
            });
        }
    });
    ui.add_space(4.0);
    egui::ScrollArea::vertical().id_salt("people-list").auto_shrink([false, false]).show(ui, |ui| {
        if !meeting.waiting.is_empty() {
            ui.label(RichText::new("Waiting room").color(t.warm).size(12.5));
            for w in &meeting.waiting {
                ui.horizontal(|ui| {
                    ui.label(&w.name);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("Deny").clicked() {
                            app.run(session, "host.deny", json!({"who": w.id}));
                        }
                        if ui.small_button("Admit").clicked() {
                            app.run(session, "host.admit", json!({"who": w.id}));
                        }
                    });
                });
            }
            ui.separator();
        }
        for p in &meeting.participants {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(26.0, 26.0), egui::Sense::hover());
                widgets::avatar(ui, &t, r.center(), 13.0, &p.name);
                let mut name = p.name.clone();
                if p.id == me {
                    name.push_str(" (you)");
                }
                ui.label(name);
                if !p.role.label().is_empty() {
                    ui.label(RichText::new(p.role.label()).color(t.text_dim).size(12.0));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if manage && p.id != me {
                        ui.menu_button("More", |ui| {
                            let who = json!({"who": p.id});
                            let items: [(&str, &str); 6] = [
                                (if p.muted { "host.askUnmute" } else { "host.mute" }, if p.muted { "Ask to unmute" } else { "Mute" }),
                                ("host.lowerHand", "Lower hand"),
                                ("host.makeCoHost", "Make co-host"),
                                ("host.makeAttendee", "Withdraw co-host"),
                                ("host.makeHost", "Make host"),
                                ("host.remove", "Remove"),
                            ];
                            for (id, label) in items {
                                let relevant = match id {
                                    "host.lowerHand" => p.hand,
                                    "host.makeCoHost" => p.role == meetcraft_model::Role::Attendee,
                                    "host.makeAttendee" => p.role == meetcraft_model::Role::CoHost,
                                    _ => true,
                                };
                                if relevant && session.enabled(id) && ui.button(label).clicked() {
                                    app.run(session, id, who.clone());
                                    ui.close();
                                }
                            }
                        });
                    }
                    let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), egui::Sense::hover());
                    widgets::icon(ui, r, Icon::Mic, if p.muted { t.text_dim } else { t.ok }, p.muted);
                    if p.hand {
                        let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), egui::Sense::hover());
                        widgets::icon(ui, r, Icon::Hand, t.warm, false);
                    }
                });
            });
        }
    });
}

fn chat(app: &mut MeetUi, ui: &mut egui::Ui, session: &mut Session, meeting: &Meeting, me: u32) {
    let t = app.tokens();
    session.unread_chat = 0;
    ui.label(RichText::new("Chat").strong());
    ui.add_space(4.0);
    let input_h = 34.0;
    let list_h = (ui.available_height() - input_h - 8.0).max(40.0);
    egui::ScrollArea::vertical().id_salt("chat-list").max_height(list_h).auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
        if meeting.chat.is_empty() {
            ui.label(RichText::new("No messages yet.").color(t.text_dim));
        }
        for m in &meeting.chat {
            let mine = m.from == me;
            let whom = match m.to {
                Some(to) => format!(
                    " to {} (private)",
                    if to == me { "you".to_string() } else { meeting.participant(to).map(|p| p.name.clone()).unwrap_or_default() }
                ),
                None => String::new(),
            };
            ui.label(
                RichText::new(format!("{}{whom}", if mine { "You" } else { &m.from_name }))
                    .color(if mine { t.accent } else { t.text_dim })
                    .size(12.0),
            );
            Frame::new().fill(if mine { t.accent_soft } else { t.surface }).corner_radius(8).inner_margin(Margin::symmetric(9, 6)).show(ui, |ui| {
                ui.add(egui::Label::new(&m.text).wrap());
            });
            ui.add_space(4.0);
        }
    });
    ui.horizontal(|ui| {
        let edit = ui.add(egui::TextEdit::singleline(&mut app.fields.chat).desired_width(ui.available_width() - 62.0).hint_text("Message everyone"));
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if (ui.button("Send").clicked() || enter) && !app.fields.chat.trim().is_empty() {
            let text = std::mem::take(&mut app.fields.chat);
            app.run(session, "chat.send", json!({"text": text}));
            edit.request_focus();
        }
    });
}
