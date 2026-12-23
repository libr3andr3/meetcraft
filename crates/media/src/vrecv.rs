// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Receiving pictures: one thread decodes every video line, so that a heavy picture never
//! holds up the sound.

use crate::video::{FrameStore, VideoKey, to_rgba};
use std::sync::mpsc::{Receiver, Sender};
use vp8_decoder::{Decoder, frame_info};

pub(crate) struct Incoming {
    pub line: usize,
    pub data: std::sync::Arc<[u8]>,
    /// False when something was lost before this frame.
    pub contiguous: bool,
}

struct Line {
    decoder: Decoder,
    /// Nothing can be shown until the next keyframe.
    need_key: bool,
}

/// Decode what arrives until the sender is gone. A line number sent on `ask_key` means: ask
/// that line's sender for a keyframe.
pub(crate) fn run(lines: usize, rx: &Receiver<Incoming>, store: &FrameStore, ask_key: &Sender<usize>) {
    let mut state: Vec<Line> = (0..lines).map(|_| Line { decoder: Decoder::new(), need_key: true }).collect();
    for l in &mut state {
        // Nobody sends pictures larger than a big screen; anything else is refused.
        l.decoder.set_max_pixels(3840 * 2160);
    }
    while let Ok(frame) = rx.recv() {
        let Some(line) = state.get_mut(frame.line) else { continue };
        let is_key = frame_info(&frame.data).is_ok_and(|i| i.keyframe);
        if !frame.contiguous && !is_key {
            line.need_key = true;
        }
        if line.need_key {
            if !is_key {
                let _ = ask_key.send(frame.line);
                continue;
            }
            line.decoder.reset();
            line.need_key = false;
        }
        match line.decoder.decode(&frame.data) {
            Ok(Some(picture)) => store.put(VideoKey::Line(frame.line), picture.width, picture.height, to_rgba(&picture)),
            Ok(None) => {}
            Err(_) => {
                line.need_key = true;
                let _ = ask_key.send(frame.line);
            }
        }
    }
}
