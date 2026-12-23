// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Every colour the window uses; widgets never hard-code colours.

use egui::Color32;

const fn c(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

#[derive(Clone, Copy, Debug)]
pub struct Tokens {
    pub dark: bool,
    pub canvas: Color32,
    pub panel: Color32,
    pub surface: Color32,
    pub border: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub hover: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub on_accent: Color32,
    pub warm: Color32,
    pub danger: Color32,
    pub ok: Color32,
    /// The stage a meeting plays on is dark in both appearances.
    pub stage: Color32,
    pub tile: Color32,
    pub tile_edge: Color32,
    pub stage_bar: Color32,
    pub stage_text: Color32,
    pub stage_dim: Color32,
    pub stage_hover: Color32,
}

impl Tokens {
    pub const fn light() -> Self {
        Tokens {
            dark: false,
            canvas: c(0xF2, 0xF4, 0xF7),
            panel: c(0xF8, 0xF9, 0xFB),
            surface: Color32::WHITE,
            border: c(0xDD, 0xE2, 0xEA),
            text: c(0x1D, 0x23, 0x30),
            text_dim: c(0x5A, 0x62, 0x73),
            hover: c(0xE8, 0xEC, 0xF2),
            accent: c(0x12, 0x7A, 0x6B),
            accent_soft: c(0xDD, 0xF3, 0xEE),
            on_accent: Color32::WHITE,
            warm: c(0xE0, 0x6A, 0x1B),
            danger: c(0xD1, 0x34, 0x38),
            ok: c(0x1E, 0x9E, 0x5A),
            stage: c(0x14, 0x17, 0x1C),
            tile: c(0x23, 0x28, 0x30),
            tile_edge: c(0x34, 0x3B, 0x47),
            stage_bar: c(0x1B, 0x1F, 0x26),
            stage_text: c(0xEE, 0xF1, 0xF5),
            stage_dim: c(0x9A, 0xA4, 0xB2),
            stage_hover: c(0x2C, 0x33, 0x3D),
        }
    }

    pub const fn dark() -> Self {
        Tokens {
            dark: true,
            canvas: c(0x16, 0x19, 0x1E),
            panel: c(0x1C, 0x20, 0x27),
            surface: c(0x22, 0x27, 0x2F),
            border: c(0x36, 0x3D, 0x49),
            text: c(0xEE, 0xF1, 0xF5),
            text_dim: c(0x9A, 0xA4, 0xB2),
            hover: c(0x2C, 0x33, 0x3D),
            accent: c(0x3F, 0xC1, 0xA9),
            accent_soft: c(0x1B, 0x3A, 0x36),
            on_accent: c(0x06, 0x1F, 0x1B),
            warm: c(0xF0, 0x8A, 0x45),
            danger: c(0xEF, 0x5B, 0x5F),
            ok: c(0x4C, 0xC9, 0x84),
            ..Tokens::light()
        }
    }

    pub fn of(dark: bool) -> Self {
        if dark { Tokens::dark() } else { Tokens::light() }
    }

    /// A steady colour for someone's tile, from their name.
    pub fn avatar(&self, name: &str) -> Color32 {
        const HUES: [Color32; 8] = [
            c(0x2F, 0x7D, 0xD1),
            c(0x12, 0x7A, 0x6B),
            c(0xB3, 0x5C, 0x1E),
            c(0x8E, 0x4E, 0xC6),
            c(0xC2, 0x3B, 0x6E),
            c(0x4B, 0x7F, 0x2A),
            c(0x3A, 0x5B, 0xC7),
            c(0xA1, 0x6B, 0x0A),
        ];
        let mut h: u32 = 2_166_136_261;
        for b in name.bytes() {
            h = (h ^ u32::from(b)).wrapping_mul(16_777_619);
        }
        HUES[(h % HUES.len() as u32) as usize]
    }

    pub fn apply(&self, ctx: &egui::Context) {
        let mut v = if self.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
        v.panel_fill = self.canvas;
        v.window_fill = self.surface;
        v.extreme_bg_color = self.surface;
        v.override_text_color = Some(self.text);
        v.selection.bg_fill = self.accent_soft;
        v.selection.stroke = egui::Stroke::new(1.0, self.accent);
        v.hyperlink_color = self.accent;
        v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, self.border);
        v.widgets.inactive.bg_fill = self.hover;
        v.widgets.inactive.weak_bg_fill = self.hover;
        v.widgets.hovered.weak_bg_fill = self.border;
        v.window_stroke = egui::Stroke::new(1.0, self.border);
        ctx.set_visuals(v);
    }
}
