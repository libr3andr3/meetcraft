// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The few widgets of MeetCraft's own.

use crate::theme::Tokens;
use egui::{Align2, Color32, CornerRadius, FontId, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

/// The pictures on buttons, drawn in code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Mic,
    Camera,
    People,
    Chat,
    Share,
    Hand,
    Smile,
    Lock,
    Plus,
    Calendar,
    Home,
    Apps,
    Gear,
}

/// Draw `icon` centred in `rect` with strokes of `ink`; `off` strikes it through.
pub fn icon(ui: &Ui, rect: Rect, icon: Icon, ink: Color32, off: bool) {
    let p = ui.painter();
    let c = rect.center();
    let s = rect.width().min(rect.height());
    let u = s / 24.0; // a 24-unit grid
    let st = Stroke::new((1.8 * u).max(1.2), ink);
    let at = |x: f32, y: f32| pos2(c.x + (x - 12.0) * u, c.y + (y - 12.0) * u);
    match icon {
        Icon::Mic => {
            p.rect(Rect::from_min_max(at(9.0, 3.0), at(15.0, 14.0)), CornerRadius::same((3.0 * u) as u8), ink, Stroke::NONE, StrokeKind::Inside);
            let arc: Vec<egui::Pos2> = (0..=12)
                .map(|i| {
                    let a = std::f32::consts::PI * i as f32 / 12.0;
                    at(12.0 - 6.0 * a.cos(), 11.0 + 6.0 * a.sin())
                })
                .collect();
            p.add(egui::Shape::line(arc, st));
            p.line_segment([at(12.0, 17.0), at(12.0, 21.0)], st);
            p.line_segment([at(8.5, 21.0), at(15.5, 21.0)], st);
        }
        Icon::Camera => {
            p.rect(Rect::from_min_max(at(2.5, 6.5), at(15.5, 17.5)), CornerRadius::same((2.5 * u) as u8), ink, Stroke::NONE, StrokeKind::Inside);
            p.add(egui::Shape::convex_polygon(vec![at(16.5, 12.0), at(21.5, 7.5), at(21.5, 16.5)], ink, Stroke::NONE));
        }
        Icon::People => {
            p.circle_filled(at(9.0, 8.5), 3.4 * u, ink);
            p.rect(
                Rect::from_min_max(at(3.0, 14.0), at(15.0, 20.0)),
                CornerRadius { nw: (5.0 * u) as u8, ne: (5.0 * u) as u8, sw: 0, se: 0 },
                ink,
                Stroke::NONE,
                StrokeKind::Inside,
            );
            p.circle_stroke(at(17.5, 9.5), 2.6 * u, st);
            p.line_segment([at(17.5, 15.0), at(21.0, 17.0)], st);
            p.line_segment([at(21.0, 17.0), at(21.0, 20.0)], st);
        }
        Icon::Chat => {
            p.rect(
                Rect::from_min_max(at(3.0, 4.5), at(21.0, 16.5)),
                CornerRadius::same((3.5 * u) as u8),
                Color32::TRANSPARENT,
                st,
                StrokeKind::Inside,
            );
            p.add(egui::Shape::convex_polygon(vec![at(7.0, 16.0), at(7.0, 20.5), at(12.0, 16.0)], ink, Stroke::NONE));
            for x in [8.0, 12.0, 16.0] {
                p.circle_filled(at(x, 10.5), 1.1 * u, ink);
            }
        }
        Icon::Share => {
            p.rect(
                Rect::from_min_max(at(2.5, 4.5), at(21.5, 17.5)),
                CornerRadius::same((2.5 * u) as u8),
                Color32::TRANSPARENT,
                st,
                StrokeKind::Inside,
            );
            p.line_segment([at(12.0, 14.5), at(12.0, 8.0)], st);
            p.line_segment([at(9.0, 10.5), at(12.0, 7.5)], st);
            p.line_segment([at(15.0, 10.5), at(12.0, 7.5)], st);
            p.line_segment([at(8.0, 20.5), at(16.0, 20.5)], st);
        }
        Icon::Hand => {
            for (i, top) in [7.0, 4.5, 4.0, 5.5].iter().enumerate() {
                let x = 8.0 + 2.6 * i as f32;
                p.line_segment([at(x, *top), at(x, 13.0)], Stroke::new(2.1 * u, ink));
            }
            p.rect(Rect::from_min_max(at(6.9, 11.0), at(16.9, 20.5)), CornerRadius::same((4.0 * u) as u8), ink, Stroke::NONE, StrokeKind::Inside);
            p.line_segment([at(7.0, 16.0), at(4.0, 12.0)], Stroke::new(2.1 * u, ink));
        }
        Icon::Smile => {
            p.circle_stroke(at(12.0, 12.0), 8.5 * u, st);
            p.circle_filled(at(9.0, 10.0), 1.2 * u, ink);
            p.circle_filled(at(15.0, 10.0), 1.2 * u, ink);
            let arc: Vec<egui::Pos2> = (0..=10)
                .map(|i| {
                    let a = std::f32::consts::PI * (0.15 + 0.7 * i as f32 / 10.0);
                    at(12.0 - 4.6 * a.cos(), 12.0 + 4.6 * a.sin())
                })
                .collect();
            p.add(egui::Shape::line(arc, st));
        }
        Icon::Lock => {
            p.rect(Rect::from_min_max(at(5.5, 11.0), at(18.5, 20.5)), CornerRadius::same((2.0 * u) as u8), ink, Stroke::NONE, StrokeKind::Inside);
            let arc: Vec<egui::Pos2> = (0..=12)
                .map(|i| {
                    let a = std::f32::consts::PI * i as f32 / 12.0;
                    at(12.0 - 4.0 * a.cos(), 8.5 - 4.5 * a.sin())
                })
                .collect();
            p.add(egui::Shape::line(arc, st));
            p.line_segment([at(8.0, 8.5), at(8.0, 11.5)], st);
            p.line_segment([at(16.0, 8.5), at(16.0, 11.5)], st);
        }
        Icon::Plus => {
            p.line_segment([at(12.0, 5.0), at(12.0, 19.0)], Stroke::new(2.4 * u, ink));
            p.line_segment([at(5.0, 12.0), at(19.0, 12.0)], Stroke::new(2.4 * u, ink));
        }
        Icon::Calendar => {
            p.rect(
                Rect::from_min_max(at(3.5, 5.5), at(20.5, 20.5)),
                CornerRadius::same((2.5 * u) as u8),
                Color32::TRANSPARENT,
                st,
                StrokeKind::Inside,
            );
            p.line_segment([at(3.5, 10.0), at(20.5, 10.0)], st);
            p.line_segment([at(8.0, 3.0), at(8.0, 7.0)], st);
            p.line_segment([at(16.0, 3.0), at(16.0, 7.0)], st);
            for (x, y) in [(8.0, 13.5), (12.0, 13.5), (16.0, 13.5), (8.0, 17.0), (12.0, 17.0)] {
                p.circle_filled(at(x, y), 1.0 * u, ink);
            }
        }
        Icon::Home => {
            p.add(egui::Shape::line(vec![at(3.5, 11.5), at(12.0, 4.0), at(20.5, 11.5)], st));
            p.rect(
                Rect::from_min_max(at(6.0, 10.5), at(18.0, 20.0)),
                CornerRadius::same((1.5 * u) as u8),
                Color32::TRANSPARENT,
                st,
                StrokeKind::Inside,
            );
        }
        Icon::Apps => {
            for (x, y) in [(5.0, 5.0), (13.5, 5.0), (5.0, 13.5), (13.5, 13.5)] {
                p.rect(
                    Rect::from_min_max(at(x, y), at(x + 5.5, y + 5.5)),
                    CornerRadius::same((1.5 * u) as u8),
                    ink,
                    Stroke::NONE,
                    StrokeKind::Inside,
                );
            }
        }
        Icon::Gear => {
            p.circle_stroke(at(12.0, 12.0), 3.2 * u, st);
            for i in 0..8 {
                let a = std::f32::consts::TAU * i as f32 / 8.0;
                p.line_segment(
                    [at(12.0 + 6.0 * a.cos(), 12.0 + 6.0 * a.sin()), at(12.0 + 8.8 * a.cos(), 12.0 + 8.8 * a.sin())],
                    Stroke::new(2.4 * u, ink),
                );
            }
            p.circle_stroke(at(12.0, 12.0), 6.2 * u, st);
        }
    }
    if off {
        p.line_segment([at(4.0, 3.0), at(20.0, 21.0)], Stroke::new(2.2 * u, Tokens::light().danger));
    }
}

/// A button of the meeting's bar: a picture over a word.
pub fn tool(ui: &mut Ui, t: &Tokens, which: Icon, label: &str, off: bool, lit: bool, badge: Option<String>) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(84.0, 56.0), Sense::click());
    let enabled = ui.is_enabled();
    if enabled && (resp.hovered() || lit) {
        ui.painter().rect_filled(rect, 8, if lit { t.tile_edge } else { t.stage_hover });
    }
    let ink = if !enabled {
        t.stage_dim.gamma_multiply(0.5)
    } else if lit {
        t.ok
    } else {
        t.stage_text
    };
    icon(ui, Rect::from_center_size(rect.center() - vec2(0.0, 9.0), Vec2::splat(24.0)), which, ink, off);
    ui.painter().text(
        rect.center() + vec2(0.0, 17.0),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(11.5),
        if enabled { t.stage_dim } else { t.stage_dim.gamma_multiply(0.5) },
    );
    if let Some(b) = badge {
        let at = rect.center() + vec2(15.0, -17.0);
        let w = 9.0 + 6.0 * b.len() as f32;
        ui.painter().rect_filled(Rect::from_center_size(at, vec2(w.max(16.0), 16.0)), 8, t.danger);
        ui.painter().text(at, Align2::CENTER_CENTER, b, FontId::proportional(10.5), Color32::WHITE);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The small arrow beside a button of the bar that opens its choices.
pub fn caret(ui: &mut Ui, t: &Tokens) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(20.0, 56.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 6, t.stage_hover);
    }
    let c = rect.center() - vec2(0.0, 9.0);
    let st = Stroke::new(1.6, t.stage_dim);
    ui.painter().line_segment([c + vec2(-4.0, 2.0), c + vec2(0.0, -2.0)], st);
    ui.painter().line_segment([c + vec2(4.0, 2.0), c + vec2(0.0, -2.0)], st);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A filled, rounded button.
pub fn pill(ui: &mut Ui, label: &str, fill: Color32, ink: Color32) -> Response {
    ui.add(egui::Button::new(egui::RichText::new(label).color(ink).size(14.0)).fill(fill).corner_radius(8).min_size(vec2(88.0, 34.0)))
}

/// One of the big actions of the home screen.
pub fn big_action(ui: &mut Ui, t: &Tokens, which: Icon, label: &str, fill: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(132.0, 132.0), Sense::click());
    let square = Rect::from_center_size(rect.center() - vec2(0.0, 12.0), Vec2::splat(if resp.hovered() { 92.0 } else { 88.0 }));
    ui.painter().rect_filled(square, 24, if resp.is_pointer_button_down_on() { fill.gamma_multiply(0.85) } else { fill });
    icon(ui, Rect::from_center_size(square.center(), Vec2::splat(40.0)), which, Color32::WHITE, false);
    ui.painter().text(rect.center() + vec2(0.0, 52.0), Align2::CENTER_CENTER, label, FontId::proportional(14.0), t.text);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// An entry of the rail down the left edge.
pub fn rail(ui: &mut Ui, t: &Tokens, which: Icon, label: &str, chosen: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(64.0, 56.0), Sense::click());
    if chosen || resp.hovered() {
        ui.painter().rect_filled(rect, 10, if chosen { t.surface } else { t.hover });
    }
    icon(ui, Rect::from_center_size(rect.center() - vec2(0.0, 8.0), Vec2::splat(22.0)), which, if chosen { t.accent } else { t.text_dim }, false);
    ui.painter().text(
        rect.center() + vec2(0.0, 17.0),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(11.0),
        if chosen { t.text } else { t.text_dim },
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A round face with someone's initials.
pub fn avatar(ui: &Ui, t: &Tokens, center: egui::Pos2, radius: f32, name: &str) {
    ui.painter().circle_filled(center, radius, t.avatar(name));
    ui.painter().text(center, Align2::CENTER_CENTER, meetcraft_model::initials(name), FontId::proportional(radius * 0.8), Color32::WHITE);
}
