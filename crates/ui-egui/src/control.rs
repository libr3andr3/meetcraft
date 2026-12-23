// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Remote control, the controlling side: what the pointer and the keys do over someone's shared
//! screen becomes `control.input` commands.

use crate::MeetUi;
use egui::{Key, Rect};
use meetcraft_engine::Session;
use serde_json::json;

#[derive(Default)]
pub(crate) struct ControlState {
    last_move: Option<(u16, u16)>,
    last_move_at: f64,
    mods: (bool, bool, bool),
}

/// The X11 keysym of a key, as its unshifted symbol (whoever is controlled applies Shift).
fn keysym(key: Key) -> Option<u32> {
    let name = key.name();
    // Letters and digits are their own (lower-case) Latin-1 code.
    if name.len() == 1 {
        let c = name.chars().next()?;
        if c.is_ascii_alphanumeric() {
            return Some(c.to_ascii_lowercase() as u32);
        }
    }
    Some(match key {
        Key::Enter => 0xff0d,
        Key::Tab => 0xff09,
        Key::Backspace => 0xff08,
        Key::Escape => 0xff1b,
        Key::Space => 0x20,
        Key::Delete => 0xffff,
        Key::Insert => 0xff63,
        Key::Home => 0xff50,
        Key::End => 0xff57,
        Key::PageUp => 0xff55,
        Key::PageDown => 0xff56,
        Key::ArrowLeft => 0xff51,
        Key::ArrowUp => 0xff52,
        Key::ArrowRight => 0xff53,
        Key::ArrowDown => 0xff54,
        Key::Minus => 0x2d,
        Key::Equals => 0x3d,
        Key::Comma => 0x2c,
        Key::Period => 0x2e,
        Key::Slash => 0x2f,
        Key::Semicolon => 0x3b,
        Key::Quote => 0x27,
        Key::Backtick => 0x60,
        Key::Backslash => 0x5c,
        Key::OpenBracket => 0x5b,
        Key::CloseBracket => 0x5d,
        Key::F1 => 0xffbe,
        Key::F2 => 0xffbf,
        Key::F3 => 0xffc0,
        Key::F4 => 0xffc1,
        Key::F5 => 0xffc2,
        Key::F6 => 0xffc3,
        Key::F7 => 0xffc4,
        Key::F8 => 0xffc5,
        Key::F9 => 0xffc6,
        Key::F10 => 0xffc7,
        Key::F11 => 0xffc8,
        Key::F12 => 0xffc9,
        _ => return None,
    })
}

/// While this person controls a shared screen drawn in `picture`: send what the pointer and
/// the keys do there. Keys go only while the pointer is over the picture.
pub(crate) fn drive(app: &mut MeetUi, ui: &egui::Ui, session: &mut Session, picture: Rect) {
    let (pos, pressed, released, scroll, now, mods, events) = ui.input(|i| {
        let buttons = [egui::PointerButton::Primary, egui::PointerButton::Middle, egui::PointerButton::Secondary];
        (
            i.pointer.hover_pos(),
            buttons.map(|b| i.pointer.button_pressed(b)),
            buttons.map(|b| i.pointer.button_released(b)),
            i.smooth_scroll_delta,
            i.time,
            (i.modifiers.shift, i.modifiers.ctrl, i.modifiers.alt),
            i.events.clone(),
        )
    });
    let Some(pos) = pos.filter(|p| picture.contains(*p)) else { return };
    let mut send = |params: serde_json::Value| {
        let _ = session.run("control.input", &params);
    };
    let x = (((pos.x - picture.left()) / picture.width().max(1.0)) * 65535.0).clamp(0.0, 65535.0) as u16;
    let y = (((pos.y - picture.top()) / picture.height().max(1.0)) * 65535.0).clamp(0.0, 65535.0) as u16;
    let st = &mut app.control;
    let clicking = pressed.iter().chain(released.iter()).any(|b| *b);
    // The pointer: thirty times a second at most, and always right before a click.
    if st.last_move != Some((x, y)) && (clicking || now - st.last_move_at > 0.033) {
        st.last_move = Some((x, y));
        st.last_move_at = now;
        send(json!({"kind": "move", "x": x, "y": y}));
    }
    for (i, button) in [1, 2, 3].into_iter().enumerate() {
        if pressed[i] {
            send(json!({"kind": "button", "button": button, "down": true}));
        }
        if released[i] {
            send(json!({"kind": "button", "button": button, "down": false}));
        }
    }
    if scroll.y.abs() >= 20.0 || scroll.x.abs() >= 20.0 {
        send(json!({"kind": "scroll", "dx": (scroll.x / 40.0).round() as i64, "dy": (scroll.y / 40.0).round() as i64}));
    }
    // Shift, Control and Alt as keys of their own, when they go down or up.
    for (was, is, sym) in [(st.mods.0, mods.0, 0xffe1u32), (st.mods.1, mods.1, 0xffe3), (st.mods.2, mods.2, 0xffe9)] {
        if was != is {
            send(json!({"kind": "key", "keysym": sym, "down": is}));
        }
    }
    st.mods = mods;
    for e in events {
        if let egui::Event::Key { key, pressed, .. } = e
            && let Some(sym) = keysym(key)
        {
            send(json!({"kind": "key", "keysym": sym, "down": pressed}));
        }
    }
}
