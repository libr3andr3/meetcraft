// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Pictures: the forms they come in, and what is on show.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use vp8_decoder::Picture;

/// A picture as the codec wants it: planar YUV 4:2:0, both sides even.
#[derive(Clone)]
pub struct I420 {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl I420 {
    pub fn picture(&self) -> Option<Picture<'_>> {
        Picture::from_i420(&self.data, self.width, self.height)
    }
}

fn luma(r: i32, g: i32, b: i32) -> u8 {
    ((66 * r + 129 * g + 25 * b + 128) >> 8).saturating_add(16).clamp(0, 255) as u8
}

/// Packed pixels (3 or 4 bytes each, red first or blue first) to I420, shrunk by whole steps so
/// that the result fits in `max_w` by `max_h`. Rows are `stride` bytes apart.
#[allow(clippy::too_many_arguments)]
pub fn packed_to_i420(
    src: &[u8],
    width: u32,
    height: u32,
    stride: usize,
    bytes_per_pixel: usize,
    blue_first: bool,
    max_w: u32,
    max_h: u32,
) -> Option<I420> {
    if width < 2 || height < 2 || bytes_per_pixel < 3 || max_w < 2 || max_h < 2 {
        return None;
    }
    let step = width.div_ceil(max_w).max(height.div_ceil(max_h)).max(1) as usize;
    let (w, h) = ((width as usize / step) & !1, (height as usize / step) & !1);
    if w < 2 || h < 2 || src.len() < stride * (height as usize - 1) + width as usize * bytes_per_pixel {
        return None;
    }
    let (ri, bi) = if blue_first { (2, 0) } else { (0, 2) };
    let mut data = vec![0u8; w * h * 3 / 2];
    let (ys, uvs) = data.split_at_mut(w * h);
    let (us, vs) = uvs.split_at_mut(w * h / 4);
    let px = |x: usize, y: usize| -> (i32, i32, i32) {
        let o = y * step * stride + x * step * bytes_per_pixel;
        (i32::from(src[o + ri]), i32::from(src[o + 1]), i32::from(src[o + bi]))
    };
    for y in 0..h {
        for x in 0..w {
            let (r, g, b) = px(x, y);
            ys[y * w + x] = luma(r, g, b);
            if y % 2 == 0 && x % 2 == 0 {
                let i = (y / 2) * (w / 2) + x / 2;
                us[i] = (((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128).clamp(0, 255) as u8;
                vs[i] = (((112 * r - 94 * g - 18 * b + 128) >> 8) + 128).clamp(0, 255) as u8;
            }
        }
    }
    Some(I420 { width: w as u32, height: h as u32, data })
}

/// A camera's YUYV (4:2:2, packed) to I420.
pub fn yuyv_to_i420(src: &[u8], width: u32, height: u32) -> Option<I420> {
    let (w, h) = ((width as usize) & !1, (height as usize) & !1);
    if w < 2 || h < 2 || src.len() < width as usize * 2 * h {
        return None;
    }
    let row = width as usize * 2;
    let mut data = vec![0u8; w * h * 3 / 2];
    let (ys, uvs) = data.split_at_mut(w * h);
    let (us, vs) = uvs.split_at_mut(w * h / 4);
    for y in 0..h {
        let line = &src[y * row..y * row + w * 2];
        for (x, p) in line.as_chunks::<4>().0.iter().enumerate() {
            ys[y * w + x * 2] = p[0];
            ys[y * w + x * 2 + 1] = p[2];
            if y % 2 == 0 {
                us[(y / 2) * (w / 2) + x] = p[1];
                vs[(y / 2) * (w / 2) + x] = p[3];
            }
        }
    }
    Some(I420 { width: w as u32, height: h as u32, data })
}

/// A decoded picture as the window draws it: four bytes a pixel, red first, opaque.
pub fn to_rgba(p: &Picture<'_>) -> Vec<u8> {
    let (w, h) = (p.width as usize, p.height as usize);
    let mut out = vec![255u8; w * h * 4];
    for y in 0..h {
        let yrow = p.y.get(y * p.y_stride..).unwrap_or(&[]);
        let urow = p.u.get((y / 2) * p.uv_stride..).unwrap_or(&[]);
        let vrow = p.v.get((y / 2) * p.uv_stride..).unwrap_or(&[]);
        let orow = &mut out[y * w * 4..(y + 1) * w * 4];
        for (x, o) in orow.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let c = 298 * (i32::from(yrow.get(x).copied().unwrap_or(16)) - 16);
            let d = i32::from(urow.get(x / 2).copied().unwrap_or(128)) - 128;
            let e = i32::from(vrow.get(x / 2).copied().unwrap_or(128)) - 128;
            o[0] = ((c + 409 * e + 128) >> 8).clamp(0, 255) as u8;
            o[1] = ((c - 100 * d - 208 * e + 128) >> 8).clamp(0, 255) as u8;
            o[2] = ((c + 516 * d + 128) >> 8).clamp(0, 255) as u8;
        }
    }
    out
}

/// A picture ready for the window.
#[derive(Clone)]
pub struct RgbaFrame {
    pub width: u32,
    pub height: u32,
    /// Goes up with every new picture of the same stream.
    pub seq: u64,
    pub at: Instant,
    pub data: Arc<Vec<u8>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VideoKey {
    /// What this person sends: the camera, or the shared screen.
    Mine { screen: bool },
    /// What arrives on a video line.
    Line(usize),
}

/// The latest picture of every stream.
#[derive(Clone, Default)]
pub struct FrameStore(Arc<Mutex<HashMap<VideoKey, RgbaFrame>>>, Arc<Mutex<Option<Waker>>>);

/// Called whenever a new picture is in the store, so that a window draws it at once.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

impl FrameStore {
    pub fn put(&self, key: VideoKey, width: u32, height: u32, data: Vec<u8>) {
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let seq = map.get(&key).map_or(1, |f| f.seq + 1);
        map.insert(key, RgbaFrame { width, height, seq, at: Instant::now(), data: Arc::new(data) });
        drop(map);
        if let Some(wake) = self.1.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            wake();
        }
    }
    pub fn set_waker(&self, waker: Option<Waker>) {
        *self.1.lock().unwrap_or_else(|e| e.into_inner()) = waker;
    }
    pub fn get(&self, key: VideoKey) -> Option<RgbaFrame> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).get(&key).cloned()
    }
    pub fn remove(&self, key: VideoKey) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
    }
    pub fn clear(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}
