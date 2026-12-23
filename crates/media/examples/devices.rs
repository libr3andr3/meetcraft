// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What this computer has, and whether the camera and the screen give pictures.
//! `cargo run -p meetcraft-media --example devices -- [camera.ppm] [screen.ppm]`
use meetcraft_media::{DeviceList, I420, VideoIn, probe, to_rgba};

fn save(path: Option<&String>, f: &I420) {
    let (Some(path), Some(p)) = (path, f.picture()) else { return };
    let rgba = to_rgba(&p);
    let mut out = format!("P6\n{} {}\n255\n", f.width, f.height).into_bytes();
    out.extend(rgba.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]));
    let _ = std::fs::write(path, out);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let d = DeviceList::look();
    println!("microphones: {:?}\nspeakers: {:?}\ncameras: {:?}\nwindows: {}", d.microphones, d.speakers, d.cameras, d.windows.len());
    for (label, input, path) in [("camera", VideoIn::Camera(String::new()), args.first()), ("screen", VideoIn::Screen("screen".into()), args.get(1))]
    {
        let t = std::time::Instant::now();
        match probe(&input, 8) {
            Ok(f) => {
                let mean = f.data.iter().take((f.width * f.height) as usize).map(|v| u64::from(*v)).sum::<u64>() / u64::from(f.width * f.height);
                println!("{label}: {}x{}, mean brightness {mean}, 8 pictures in {:?}", f.width, f.height, t.elapsed());
                save(path, &f);
            }
            Err(e) => println!("{label}: {e}"),
        }
    }
}
