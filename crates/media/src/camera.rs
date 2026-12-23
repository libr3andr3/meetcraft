// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! This computer's cameras (Video4Linux).

use crate::video::{I420, packed_to_i420, yuyv_to_i420};
use crate::vsend::FrameSource;
use kodecs_v4l::buffer::Type;
use kodecs_v4l::io::mmap::Stream;
use kodecs_v4l::io::mmap::stream::Streaming;
use kodecs_v4l::video::Capture;
use kodecs_v4l::video::capture::Parameters;
use kodecs_v4l::{Device, Format, FourCC, Fraction};
use std::path::PathBuf;

/// The nodes that give pictures (a camera often has a second node that only describes them).
fn nodes() -> Vec<(PathBuf, String)> {
    let mut found: Vec<(usize, PathBuf, String)> = kodecs_v4l::context::enum_devices()
        .into_iter()
        .filter_map(|n| {
            let dev = Device::with_path(n.path()).ok()?;
            let formats = dev.enum_formats().ok()?;
            (!formats.is_empty()).then(|| (n.index(), n.path().to_path_buf(), n.name().unwrap_or_else(|| n.path().display().to_string())))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, p, n)| (p, n)).collect()
}

/// The cameras there are, by name.
pub fn list() -> Vec<String> {
    let mut names: Vec<String> = nodes().into_iter().map(|(_, n)| n).collect();
    names.dedup();
    names
}

struct Camera {
    stream: Stream<Streaming>,
    format: Format,
    mjpeg: bool,
}

pub(crate) fn open(name: &str) -> Result<Box<dyn FrameSource>, String> {
    let all = nodes();
    let (path, _) = all.iter().find(|(_, n)| n == name).or_else(|| all.first()).ok_or("No camera is connected.")?;
    let dev = Device::with_path(path).map_err(|e| format!("The camera can't be opened: {e}"))?;
    // A compressed stream at 720p when the camera has one (sharper, and the only form some
    // capture devices give properly); raw pictures otherwise.
    let yuyv = FourCC::new(b"YUYV");
    let mjpg = FourCC::new(b"MJPG");
    let offers = dev.enum_formats().map_err(|e| e.to_string())?;
    let has = |f: FourCC| offers.iter().any(|o| o.fourcc == f);
    let format = if has(mjpg) {
        dev.set_format(&Format::new(1280, 720, mjpg))
    } else if has(yuyv) {
        dev.set_format(&Format::new(640, 480, yuyv))
    } else {
        return Err("The camera gives pictures in a form MeetCraft doesn't read yet.".into());
    }
    .map_err(|e| format!("The camera refused the picture size: {e}"))?;
    if format.fourcc != yuyv && format.fourcc != mjpg {
        return Err("The camera gives pictures in a form MeetCraft doesn't read yet.".into());
    }
    let _ = dev.set_params(&Parameters::new(Fraction::new(1, 30)));
    let stream = Stream::with_buffers(&dev, Type::VideoCapture, 4).map_err(|e| format!("The camera is busy or gone: {e}"))?;
    let mut stream = stream.start().map_err(|(e, _)| format!("The camera didn't start: {e}"))?;
    stream.set_timeout(std::time::Duration::from_secs(3));
    Ok(Box::new(Camera { stream, mjpeg: format.fourcc == mjpg, format }))
}

impl FrameSource for Camera {
    fn next(&mut self) -> Result<I420, String> {
        // A bad picture now and then is skipped; a camera that only gives bad ones is given up on.
        for _ in 0..30 {
            let (w, h) = (self.format.width, self.format.height);
            let (data, _) = self.stream.next_frame().map_err(|e| format!("The camera stopped: {e}"))?;
            let frame = if self.mjpeg { decode_jpeg(data) } else { yuyv_to_i420(data, w, h).filter(|f| f.width <= 640) };
            if let Some(f) = frame {
                return Ok(f);
            }
        }
        Err("The camera gives no pictures that can be read.".into())
    }
}

fn decode_jpeg(data: &[u8]) -> Option<I420> {
    use zune_jpeg::JpegDecoder;
    use zune_jpeg::zune_core::bytestream::ZCursor;
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB).set_max_width(4096).set_max_height(4096);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(data), options);
    let rgb = decoder.decode().ok()?;
    let info = decoder.info()?;
    let (w, h) = (u32::from(info.width), u32::from(info.height));
    packed_to_i420(&rgb, w, h, w as usize * 3, 3, false, 640, 480)
}
