// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The screen (X11): pictures of it or of one window, the windows there are, and the pointer
//! and keys moved by someone who was given control.

use crate::video::{I420, packed_to_i420};
use crate::vsend::FrameSource;
use meetcraft_proto::ControlAction;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, ImageFormat, Window};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

/// A rectangle of the screen, in its pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Region {
    x: i16,
    y: i16,
    w: u16,
    h: u16,
}

fn connect() -> Result<(RustConnection, Window, u16, u16), String> {
    let (conn, screen) = x11rb::connect(None).map_err(|e| format!("The screen can't be reached: {e}"))?;
    let s = conn.setup().roots.get(screen).ok_or("The screen can't be reached.")?;
    let (root, w, h) = (s.root, s.width_in_pixels, s.height_in_pixels);
    Ok((conn, root, w, h))
}

/// The part of the screen a target covers now: all of it, or where a window is (cut to what
/// is on the screen).
fn region(conn: &RustConnection, root: Window, sw: u16, sh: u16, target: &str) -> Result<Region, String> {
    let Some(id) = target.strip_prefix("window:") else { return Ok(Region { x: 0, y: 0, w: sw, h: sh }) };
    let window: Window = id.parse().map_err(|_| "That is not a window.".to_string())?;
    let gone = || "That window is gone.".to_string();
    let geo = conn.get_geometry(window).map_err(|_| gone())?.reply().map_err(|_| gone())?;
    let at = conn.translate_coordinates(window, root, 0, 0).map_err(|_| gone())?.reply().map_err(|_| gone())?;
    let (x0, y0) = (i32::from(at.dst_x).max(0), i32::from(at.dst_y).max(0));
    let (x1, y1) =
        ((i32::from(at.dst_x) + i32::from(geo.width)).min(i32::from(sw)), (i32::from(at.dst_y) + i32::from(geo.height)).min(i32::from(sh)));
    if x1 - x0 < 16 || y1 - y0 < 16 {
        return Err("That window is off the screen or minimized.".into());
    }
    Ok(Region { x: x0 as i16, y: y0 as i16, w: (x1 - x0) as u16, h: (y1 - y0) as u16 })
}

/// The windows that can be shared: `(id, title)`.
pub fn windows() -> Vec<(u32, String)> {
    let Ok((conn, root, _, _)) = connect() else { return Vec::new() };
    let atom = |name: &[u8]| conn.intern_atom(false, name).ok().and_then(|c| c.reply().ok()).map(|r| r.atom);
    let (Some(list), Some(net_name), Some(utf8)) = (atom(b"_NET_CLIENT_LIST"), atom(b"_NET_WM_NAME"), atom(b"UTF8_STRING")) else {
        return Vec::new();
    };
    let ids: Vec<u32> = conn
        .get_property(false, root, list, AtomEnum::WINDOW, 0, 4096)
        .ok()
        .and_then(|c| c.reply().ok())
        .and_then(|r| r.value32().map(|v| v.collect()))
        .unwrap_or_default();
    let mut out = Vec::new();
    for id in ids.into_iter().take(200) {
        let title = conn
            .get_property(false, id, net_name, utf8, 0, 256)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| String::from_utf8_lossy(&r.value).into_owned())
            .filter(|t| !t.is_empty())
            .or_else(|| {
                conn.get_property(false, id, AtomEnum::WM_NAME, AtomEnum::STRING, 0, 256)
                    .ok()
                    .and_then(|c| c.reply().ok())
                    .map(|r| String::from_utf8_lossy(&r.value).into_owned())
            });
        if let Some(t) = title.filter(|t| !t.trim().is_empty()) {
            out.push((id, t.chars().filter(|c| !c.is_control()).take(80).collect()));
        }
    }
    out
}

struct Screen {
    conn: RustConnection,
    root: Window,
    size: (u16, u16),
    target: String,
    next: Instant,
}

pub(crate) fn open(target: &str) -> Result<Box<dyn FrameSource>, String> {
    let (conn, root, w, h) = connect()?;
    region(&conn, root, w, h, target)?;
    Ok(Box::new(Screen { conn, root, size: (w, h), target: target.to_string(), next: Instant::now() }))
}

impl FrameSource for Screen {
    fn next(&mut self) -> Result<I420, String> {
        // Twelve pictures a second.
        std::thread::sleep(self.next.saturating_duration_since(Instant::now()));
        self.next = Instant::now() + Duration::from_millis(83);
        let r = region(&self.conn, self.root, self.size.0, self.size.1, &self.target)?;
        let lost = |_| "The screen can't be read any more.".to_string();
        let image = self
            .conn
            .get_image(ImageFormat::Z_PIXMAP, self.root, r.x, r.y, r.w, r.h, !0)
            .map_err(|e| lost(e.to_string()))?
            .reply()
            .map_err(|e| lost(e.to_string()))?;
        let bpp = image.data.len() / (usize::from(r.w) * usize::from(r.h)).max(1);
        if bpp < 3 {
            return Err("This screen's colours aren't read yet (fewer than 24 bits).".into());
        }
        packed_to_i420(&image.data, u32::from(r.w), u32::from(r.h), usize::from(r.w) * bpp, bpp, true, 1280, 720)
            .ok_or_else(|| "The shared area is too small.".to_string())
    }
}

/// Moves the pointer and presses keys for someone who was given control. Positions are fractions
/// of what is shared, so nothing outside it is ever pointed at.
pub struct Injector {
    conn: RustConnection,
    root: Window,
    size: (u16, u16),
    target: String,
    min_keycode: u8,
    per_keycode: usize,
    keysyms: Vec<u32>,
}

impl Injector {
    pub fn new(target: &str) -> Result<Injector, String> {
        let (conn, root, w, h) = connect()?;
        let (min, max) = (conn.setup().min_keycode, conn.setup().max_keycode);
        let map = conn
            .get_keyboard_mapping(min, max.saturating_sub(min).saturating_add(1))
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())?;
        // The extension that makes input: without it there is no remote control.
        conn.xtest_get_version(2, 2)
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|_| "This screen doesn't allow remote control (no XTest).".to_string())?;
        Ok(Injector {
            conn,
            root,
            size: (w, h),
            target: target.to_string(),
            min_keycode: min,
            per_keycode: usize::from(map.keysyms_per_keycode).max(1),
            keysyms: map.keysyms,
        })
    }

    fn keycode(&self, keysym: u32) -> Option<u8> {
        // The key that gives this symbol unshifted, else shifted (whoever controls holds Shift).
        for column in 0..2 {
            if let Some(i) = self.keysyms.chunks(self.per_keycode).position(|k| k.get(column) == Some(&keysym)) {
                return u8::try_from(i).ok().and_then(|i| self.min_keycode.checked_add(i));
            }
        }
        None
    }

    pub fn apply(&mut self, action: &ControlAction) {
        const KEY_PRESS: u8 = 2;
        const KEY_RELEASE: u8 = 3;
        const BUTTON_PRESS: u8 = 4;
        const BUTTON_RELEASE: u8 = 5;
        const MOTION: u8 = 6;
        let fake = |kind: u8, detail: u8, x: i16, y: i16| {
            let _ = self.conn.xtest_fake_input(kind, detail, 0, self.root, x, y, 0);
        };
        match *action {
            ControlAction::Move { x, y } => {
                let Ok(r) = region(&self.conn, self.root, self.size.0, self.size.1, &self.target) else { return };
                let px = i32::from(r.x) + (i32::from(x) * i32::from(r.w.saturating_sub(1)) / 65535);
                let py = i32::from(r.y) + (i32::from(y) * i32::from(r.h.saturating_sub(1)) / 65535);
                fake(MOTION, 0, px as i16, py as i16);
            }
            ControlAction::Button { button, down } if (1..=3).contains(&button) => {
                fake(if down { BUTTON_PRESS } else { BUTTON_RELEASE }, button, 0, 0)
            }
            ControlAction::Scroll { dx, dy } => {
                // The wheel is buttons 4 to 7, one click each.
                for (amount, minus, plus) in [(dy, 5u8, 4u8), (dx, 7, 6)] {
                    for _ in 0..amount.unsigned_abs().min(20) {
                        let b = if amount < 0 { minus } else { plus };
                        fake(BUTTON_PRESS, b, 0, 0);
                        fake(BUTTON_RELEASE, b, 0, 0);
                    }
                }
            }
            ControlAction::Key { keysym, down } => {
                if let Some(code) = self.keycode(keysym) {
                    fake(if down { KEY_PRESS } else { KEY_RELEASE }, code, 0, 0);
                }
            }
            _ => {}
        }
        let _ = self.conn.flush();
    }
}
