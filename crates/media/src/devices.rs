// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! This computer's microphones and speakers, by the names the system gives them.

use crate::audio::{Mixer, RATE, Resampler};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

/// The sound server when there is one (it knows devices by the names people know them by),
/// the system's plain sound layer otherwise.
fn host() -> cpal::Host {
    cpal::available_hosts()
        .into_iter()
        .find(|id| format!("{id:?}") == "PulseAudio")
        .and_then(|id| cpal::host_from_id(id).ok())
        .unwrap_or_else(cpal::default_host)
}

fn name_of(d: &cpal::Device) -> Option<String> {
    d.description().ok().map(|x| x.name().to_string())
}

/// The microphones and the speakers there are: `(microphones, speakers)`.
pub fn list() -> (Vec<String>, Vec<String>) {
    let host = host();
    let mut inputs: Vec<String> = host.input_devices().map(|d| d.filter_map(|d| name_of(&d)).collect()).unwrap_or_default();
    // What plays on a speaker, offered as if it were a microphone, is not one.
    inputs.retain(|n| !n.starts_with("Monitor of "));
    let mut outputs: Vec<String> = host.output_devices().map(|d| d.filter_map(|d| name_of(&d)).collect()).unwrap_or_default();
    inputs.dedup();
    outputs.dedup();
    (inputs, outputs)
}

fn pick(host: &cpal::Host, name: &str, input: bool) -> Result<cpal::Device, String> {
    if !name.is_empty() {
        let found = if input {
            host.input_devices().ok().and_then(|mut d| d.find(|d| name_of(d).as_deref() == Some(name)))
        } else {
            host.output_devices().ok().and_then(|mut d| d.find(|d| name_of(d).as_deref() == Some(name)))
        };
        if let Some(d) = found {
            return Ok(d);
        }
        log::warn!("{name} is not connected; using the default device");
    }
    if input { host.default_input_device() } else { host.default_output_device() }.ok_or_else(|| "none found".to_string())
}

/// The device's own format with a buffer of ten milliseconds: the sound server's own choice is
/// a buffer of a second or two, which is fine for music and far too late for talking.
fn low_latency(config: &cpal::SupportedStreamConfig) -> cpal::StreamConfig {
    let mut c = config.config();
    let frames = (config.sample_rate() / 100).max(64);
    c.buffer_size = match config.buffer_size() {
        cpal::SupportedBufferSize::Range { min, max } => cpal::BufferSize::Fixed(frames.clamp(*min, *max)),
        cpal::SupportedBufferSize::Unknown => cpal::BufferSize::Fixed(frames),
    };
    c
}

/// A microphone, as mono samples at our rate pushed onto `queue` (at most a second).
pub fn microphone(name: &str, queue: Arc<Mutex<VecDeque<f32>>>) -> Result<cpal::Stream, String> {
    let device = pick(&host(), name, true)?;
    let config = device.default_input_config().map_err(|e| e.to_string())?;
    let channels = usize::from(config.channels()).max(1);
    let mut resampler = Resampler::new(config.sample_rate(), RATE);
    let mut mono: Vec<f32> = Vec::new();
    let stream = device
        .build_input_stream(
            low_latency(&config),
            move |data: &[f32], _: &cpal::InputCallbackInfo| {
                mono.clear();
                mono.extend(data.chunks(channels).map(|f| f.iter().sum::<f32>() / channels as f32));
                let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
                resampler.run(&mono, &mut *q);
                // What couldn't be sent in a fifth of a second is late for good: let it go.
                let most = RATE as usize / 5;
                if q.len() > most {
                    let extra = q.len() - most;
                    q.drain(..extra);
                }
            },
            |e| log::warn!("microphone: {e}"),
            None,
        )
        .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

/// Speakers, playing what `mixer` holds.
pub fn speakers(name: &str, mixer: Arc<Mutex<Mixer>>) -> Result<cpal::Stream, String> {
    let device = pick(&host(), name, false)?;
    let config = device.default_output_config().map_err(|e| e.to_string())?;
    let channels = usize::from(config.channels()).max(1);
    let mut resampler = Resampler::new(RATE, config.sample_rate());
    let mut ready: VecDeque<f32> = VecDeque::new();
    let mut ours: Vec<f32> = Vec::new();
    let step = f64::from(RATE) / f64::from(config.sample_rate().max(1));
    let stream = device
        .build_output_stream(
            low_latency(&config),
            move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                let frames = data.len() / channels;
                if ready.len() < frames {
                    // As many of our samples as make the missing ones at the device's rate.
                    let need = (((frames - ready.len()) as f64) * step).ceil() as usize + 2;
                    ours.resize(need, 0.0);
                    mixer.lock().unwrap_or_else(|e| e.into_inner()).pull(&mut ours);
                    resampler.run(&ours, &mut ready);
                }
                for frame in data.chunks_mut(channels) {
                    let s = ready.pop_front().unwrap_or(0.0);
                    frame.fill(s);
                }
            },
            |e| log::warn!("speakers: {e}"),
            None,
        )
        .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}
