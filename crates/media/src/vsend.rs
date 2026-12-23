// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Sending pictures: a thread per stream takes them from a source, shows them to their owner,
//! and encodes them as VP8.

use crate::video::{FrameStore, I420, VideoKey, to_rgba};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};
use vp8_encoder::{Encoder, EncoderConfig};

/// Where pictures come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VideoIn {
    /// A camera by the name the system gives it; empty: the first one.
    Camera(String),
    /// `screen`, or `window:<id>`.
    Screen(String),
    /// Moving colour bars (tests, and bots with a face).
    Pattern,
}

pub(crate) enum VideoEvent {
    Frame { screen: bool, data: Vec<u8>, rtp_time: u64 },
    Failed { screen: bool, why: String },
}

/// Something that gives one picture after another, at its own pace.
pub(crate) trait FrameSource {
    fn next(&mut self) -> Result<I420, String>;
}

struct Pattern {
    started: Instant,
    made: u64,
}

impl FrameSource for Pattern {
    fn next(&mut self) -> Result<I420, String> {
        // Ten pictures a second.
        let due = self.started + Duration::from_millis(100 * self.made);
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
        let (w, h) = (320usize, 180usize);
        let shift = (self.made * 4) as usize;
        self.made += 1;
        let mut rgb = vec![0u8; w * h * 3];
        const BARS: [[u8; 3]; 4] = [[220, 40, 40], [40, 200, 60], [40, 70, 220], [230, 210, 50]];
        for y in 0..h {
            for x in 0..w {
                let c = BARS[((x + shift) / 80) % 4];
                rgb[(y * w + x) * 3..(y * w + x) * 3 + 3].copy_from_slice(&c);
            }
        }
        crate::video::packed_to_i420(&rgb, w as u32, h as u32, w * 3, 3, false, 320, 180).ok_or_else(|| "no pattern".to_string())
    }
}

/// A running stream; dropping it stops it.
pub(crate) struct VideoSender {
    stop: Arc<AtomicBool>,
    pub keyframe: Arc<AtomicBool>,
}

impl Drop for VideoSender {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn open(input: &VideoIn) -> Result<Box<dyn FrameSource>, String> {
    match input {
        VideoIn::Pattern => Ok(Box::new(Pattern { started: Instant::now(), made: 0 })),
        #[cfg(feature = "devices")]
        VideoIn::Camera(name) => crate::camera::open(name),
        #[cfg(feature = "devices")]
        VideoIn::Screen(target) => crate::screen::open(target),
        #[cfg(not(feature = "devices"))]
        _ => Err("This build has no cameras or screens.".into()),
    }
}

pub(crate) fn start(screen: bool, input: VideoIn, store: FrameStore, tx: Sender<VideoEvent>) -> VideoSender {
    let stop = Arc::new(AtomicBool::new(false));
    let keyframe = Arc::new(AtomicBool::new(true));
    let (s, k) = (stop.clone(), keyframe.clone());
    let spawned = std::thread::Builder::new().name(if screen { "meetcraft-share" } else { "meetcraft-camera" }.into()).spawn(move || {
        let key = VideoKey::Mine { screen };
        if let Err(why) = run(screen, &input, &store, &tx, &s, &k) {
            let _ = tx.send(VideoEvent::Failed { screen, why });
        }
        store.remove(key);
    });
    if spawned.is_err() {
        stop.store(true, Ordering::SeqCst);
    }
    VideoSender { stop, keyframe }
}

fn run(screen: bool, input: &VideoIn, store: &FrameStore, tx: &Sender<VideoEvent>, stop: &AtomicBool, keyframe: &AtomicBool) -> Result<(), String> {
    let mut source = open(input)?;
    // A screen is sharp and slow, a face is soft and quick.
    let (fps, bitrate) = if screen { (12, 1_800_000) } else { (30, 1_000_000) };
    let mut encoder: Option<Encoder> = None;
    let started = Instant::now();
    let mut last_key = Instant::now();
    while !stop.load(Ordering::SeqCst) {
        let frame = source.next()?;
        let Some(picture) = frame.picture() else { continue };
        store.put(VideoKey::Mine { screen }, frame.width, frame.height, to_rgba(&picture));
        // The size changed (a window was resized): the stream starts over at the new size.
        if encoder.as_ref().is_none_or(|e| e.config().width != frame.width || e.config().height != frame.height) {
            encoder = Some(Encoder::new(EncoderConfig::new(frame.width, frame.height, fps, bitrate)).map_err(|e| e.to_string())?);
            keyframe.store(true, Ordering::SeqCst);
        }
        let Some(enc) = encoder.as_mut() else { continue };
        // A keyframe when asked for, and every ten seconds whatever happens, so that someone
        // who missed one is never stuck for long.
        let force = keyframe.swap(false, Ordering::SeqCst) || last_key.elapsed() > Duration::from_secs(10);
        if force {
            last_key = Instant::now();
        }
        if let Some(out) = enc.encode(&picture, force).map_err(|e| e.to_string())? {
            let rtp_time = started.elapsed().as_micros() as u64 * 90 / 1000;
            if tx.send(VideoEvent::Frame { screen, data: out.data, rtp_time }).is_err() {
                return Ok(());
            }
        }
    }
    Ok(())
}

/// Open a source, take a few pictures and give the last one (to check that a camera or a
/// screen works without being in a meeting).
pub fn probe(input: &VideoIn, pictures: usize) -> Result<I420, String> {
    let mut source = open(input)?;
    let mut last = source.next()?;
    for _ in 1..pictures {
        last = source.next()?;
    }
    Ok(last)
}
