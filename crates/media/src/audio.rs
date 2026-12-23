// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Samples: mixing what several people say, changing rates, measuring loudness.

use std::collections::VecDeque;

/// Everything inside MeetCraft is mono at this rate.
pub const RATE: u32 = 48_000;
/// Samples in one packet: 20 ms.
pub const FRAME: usize = 960;

/// What is heard: one queue per line, summed. A line waits for a little audio before it starts
/// (so that jitter doesn't chop it), and when more has piled up than that cushion needs it is
/// played a touch faster until the delay is gone: sound must never fall behind the picture.
pub struct Mixer {
    lines: Vec<VecDeque<f32>>,
    primed: Vec<bool>,
}

/// The cushion a line starts with: 40 ms.
const PRIME: usize = FRAME * 2;
/// Above this (80 ms) a line is played 5% faster; below, at its own speed.
const HURRY: usize = FRAME * 4;
/// Above this (300 ms) something stalled: the old sound is thrown away, down to the cushion.
const MOST: usize = RATE as usize * 3 / 10;

impl Mixer {
    pub fn new(lines: usize) -> Self {
        Mixer { lines: (0..lines).map(|_| VecDeque::new()).collect(), primed: vec![false; lines] }
    }

    pub fn push(&mut self, line: usize, pcm: &[f32]) {
        let Some(q) = self.lines.get_mut(line) else { return };
        q.extend(pcm.iter().copied());
        if q.len() > MOST {
            let extra = q.len() - PRIME;
            q.drain(..extra);
        }
    }

    /// How much sound waits on the fullest line, in samples.
    pub fn waiting(&self) -> usize {
        self.lines.iter().map(VecDeque::len).max().unwrap_or(0)
    }

    /// Fill `out` with the next samples of every line that has some, silence otherwise.
    pub fn pull(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        for (q, primed) in self.lines.iter_mut().zip(self.primed.iter_mut()) {
            if !*primed {
                if q.len() < PRIME {
                    continue;
                }
                *primed = true;
            }
            for (i, o) in out.iter_mut().enumerate() {
                // Catching up: one sample in twenty is passed over (a twentieth faster, too
                // little to hear as a change of pitch).
                if i % 20 == 19 && q.len() > HURRY {
                    q.pop_front();
                }
                match q.pop_front() {
                    Some(s) => *o += s,
                    None => {
                        *primed = false;
                        break;
                    }
                }
            }
        }
        for o in out.iter_mut() {
            *o = o.clamp(-1.0, 1.0);
        }
    }
}

/// From one sampling rate to another, by straight lines between samples. Enough for speech
/// between a device's rate and ours.
pub struct Resampler {
    step: f64,
    pos: f64,
    last: f32,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        Resampler { step: f64::from(from.max(1)) / f64::from(to.max(1)), pos: 0.0, last: 0.0 }
    }

    pub fn run(&mut self, input: &[f32], out: &mut impl Extend<f32>) {
        if (self.step - 1.0).abs() < 1e-9 {
            out.extend(input.iter().copied());
            return;
        }
        // `pos` counts input samples from the one before `input[0]` (`last`).
        let n = input.len() as f64;
        let at = |i: usize, last: f32| if i == 0 { last } else { input.get(i - 1).copied().unwrap_or(last) };
        let mut made = Vec::new();
        while self.pos < n {
            let i = self.pos.floor() as usize;
            let frac = (self.pos - i as f64) as f32;
            let (a, b) = (at(i, self.last), at(i + 1, self.last));
            made.push(a + (b - a) * frac);
            self.pos += self.step;
        }
        self.pos -= n;
        if let Some(l) = input.last() {
            self.last = *l;
        }
        out.extend(made);
    }
}

/// How loud a frame is, in decibels below full scale: 0 (as loud as can be) to 127 (silence).
pub fn level_dbov(pcm: &[f32]) -> u8 {
    if pcm.is_empty() {
        return 127;
    }
    let mean: f32 = pcm.iter().map(|s| s * s).sum::<f32>() / pcm.len() as f32;
    if mean <= 1e-13 {
        return 127;
    }
    (-10.0 * mean.log10()).clamp(0.0, 127.0) as u8
}
