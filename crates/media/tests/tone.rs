// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Sound from one person to another, through everything: signalling, ICE, DTLS, SRTP, Opus and
//! the server's forwarding unit, on loopback.
use meetcraft_engine::{Session, Settings};
use meetcraft_media::{AudioIn, AudioOut, MediaLink, RATE, Sfu};
use meetcraft_net::{Host, serve};
use meetcraft_proto::Limits;
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct Person {
    s: Session,
    h: Host,
    m: MediaLink,
}

fn until(people: &mut [Person], secs: u64, what: &str, done: impl Fn(&[Person]) -> bool) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(secs) {
        for p in people.iter_mut() {
            p.h.pump(&mut p.s);
            p.m.pump(&mut p.s);
        }
        if done(people) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let notices: Vec<Vec<String>> = people.iter().map(|p| p.s.notices.iter().map(|n| n.text.clone()).collect()).collect();
    panic!("timed out waiting for: {what}; notices: {notices:?}");
}

/// How much of `pcm` is a tone of `hz` (Goertzel), as power per sample.
fn power_at(pcm: &[f32], hz: f32) -> f32 {
    let w = std::f32::consts::TAU * hz / RATE as f32;
    let coeff = 2.0 * w.cos();
    let (mut s1, mut s2) = (0.0f32, 0.0f32);
    for x in pcm {
        let s0 = x + coeff * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    (s1 * s1 + s2 * s2 - coeff * s1 * s2) / (pcm.len() as f32).powi(2)
}

#[test]
fn a_tone_crosses_the_meeting() {
    let sfu = Arc::new(Sfu::start("127.0.0.1:0", "127.0.0.1".parse().unwrap()).unwrap());
    let server = serve("127.0.0.1:0", "test", Limits::default(), sfu).unwrap();
    let addr = server.addr.to_string();
    let heard = Arc::new(Mutex::new(Vec::new()));
    let person = |name: &str, input, output| Person {
        s: Session::new(Settings { name: name.into(), server: addr.clone(), join_muted: false, ..Settings::default() }),
        h: Host::new(),
        m: MediaLink::new(input, output),
    };
    let mut people = vec![person("Ada", AudioIn::Tone(440.0), AudioOut::Null), person("Bob", AudioIn::Silence, AudioOut::Capture(heard.clone()))];
    people[0].s.run("meeting.new", &json!({})).unwrap();
    until(&mut people, 10, "Ada in", |p| p[0].s.in_meeting());
    let link = people[0].s.run("meeting.info", &json!({})).unwrap()["link"].as_str().unwrap().to_string();
    people[1].s.run("meeting.join", &json!({"link": link})).unwrap();
    until(&mut people, 20, "audio connected on both sides", |p| p[0].m.connected && p[1].m.connected);

    // Two seconds of meeting, then listen to the last one.
    heard.lock().unwrap().clear();
    let start = Instant::now();
    until(&mut people, 10, "two seconds pass", |_| start.elapsed() > Duration::from_secs(2));
    let pcm = heard.lock().unwrap().clone();
    assert!(pcm.len() > RATE as usize, "only {} samples were heard", pcm.len());
    let last = &pcm[pcm.len() - RATE as usize..];
    let (tone, other) = (power_at(last, 440.0), power_at(last, 1000.0));
    assert!(tone > 0.002 && tone > other * 100.0, "440 Hz power {tone}, 1000 Hz power {other}");

    // Muted, Ada is not heard any more.
    people[0].s.run("audio.mute", &json!({})).unwrap();
    let start = Instant::now();
    until(&mut people, 10, "a second and a half pass", |_| start.elapsed() > Duration::from_millis(1500));
    heard.lock().unwrap().clear();
    let start = Instant::now();
    until(&mut people, 10, "another second passes", |_| start.elapsed() > Duration::from_secs(1));
    let pcm = heard.lock().unwrap().clone();
    let quiet = power_at(&pcm, 440.0);
    assert!(quiet < tone / 1000.0, "still heard after muting: {quiet}");
    server.stop();
}

#[test]
fn a_picture_crosses_the_meeting() {
    let sfu = Arc::new(Sfu::start("127.0.0.1:0", "127.0.0.1".parse().unwrap()).unwrap());
    let server = serve("127.0.0.1:0", "test", Limits::default(), sfu).unwrap();
    let addr = server.addr.to_string();
    let person = |name: &str| {
        let mut m = MediaLink::new(AudioIn::Silence, AudioOut::Null);
        m.camera_override = Some(meetcraft_media::VideoIn::Pattern);
        Person { s: Session::new(Settings { name: name.into(), server: addr.clone(), ..Settings::default() }), h: Host::new(), m }
    };
    let mut people = vec![person("Ada"), person("Bob")];
    people[0].s.run("meeting.new", &json!({})).unwrap();
    until(&mut people, 10, "Ada in", |p| p[0].s.in_meeting());
    let link = people[0].s.run("meeting.info", &json!({})).unwrap()["link"].as_str().unwrap().to_string();
    people[1].s.run("meeting.join", &json!({"link": link})).unwrap();
    until(&mut people, 20, "media connected on both sides", |p| p[0].m.connected && p[1].m.connected);

    // Ada turns her camera on: she sees herself, and Bob sees her.
    people[0].s.run("video.start", &json!({})).unwrap();
    until(&mut people, 15, "Bob sees Ada", |p| p[1].m.frames(&p[1].s).iter().any(|f| f.who == 1 && !f.screen));
    let own = people[0].m.frames(&people[0].s);
    assert!(own.iter().any(|f| f.who == 1 && !f.screen), "Ada sees her own picture");
    let seen = people[1].m.frames(&people[1].s);
    let f = &seen.iter().find(|f| f.who == 1).unwrap().frame;
    assert_eq!((f.width, f.height), (320, 180));
    // The bars are strong colours: the picture is neither grey nor black.
    let px = |x: usize, y: usize| -> [u8; 3] { [f.data[(y * 320 + x) * 4], f.data[(y * 320 + x) * 4 + 1], f.data[(y * 320 + x) * 4 + 2]] };
    let strong = (0..4)
        .filter(|i| {
            let c = px(40 + i * 80, 90);
            c.iter().max().unwrap() - c.iter().min().unwrap() > 80
        })
        .count();
    assert!(strong >= 3, "colours came through: {:?}", (0..4).map(|i| px(40 + i * 80, 90)).collect::<Vec<_>>());
    // It keeps moving.
    let first = f.seq;
    until(&mut people, 10, "more pictures arrive", |p| p[1].m.frames(&p[1].s).iter().any(|f| f.who == 1 && f.frame.seq > first + 5));

    // Bob joins in; a third person who comes later sees both at once (a keyframe is asked for).
    people[1].s.run("video.start", &json!({})).unwrap();
    people.push(person("Cy"));
    people[2].s.run("meeting.join", &json!({"link": link})).unwrap();
    until(&mut people, 25, "Cy sees Ada and Bob", |p| {
        let f = p[2].m.frames(&p[2].s);
        f.iter().any(|f| f.who == 1) && f.iter().any(|f| f.who == 2)
    });

    // Camera off: the picture goes away for the others.
    people[0].s.run("video.stop", &json!({})).unwrap();
    until(&mut people, 10, "Ada's picture is gone", |p| !p[1].m.frames(&p[1].s).iter().any(|f| f.who == 1));
    server.stop();
}

#[test]
fn sound_that_piled_up_is_caught_up_with() {
    use meetcraft_media::{FRAME, Mixer};
    let mut m = Mixer::new(1);
    // A stall: a quarter of a second arrives at once, then sound comes as fast as it is played.
    m.push(0, &vec![0.1; FRAME * 12]);
    let mut out = vec![0.0; FRAME];
    for _ in 0..150 {
        m.push(0, &[0.1; FRAME]);
        m.pull(&mut out);
    }
    assert!(m.waiting() <= FRAME * 5, "after three seconds {} ms still wait", m.waiting() / 48);
    // And it doesn't run dry doing so.
    assert!(m.waiting() >= FRAME, "{} ms wait", m.waiting() / 48);
    // Far too much at once is not played late: it is let go.
    m.push(0, &vec![0.1; 48_000]);
    assert!(m.waiting() <= FRAME * 3);
}

#[test]
fn sound_arrives_soon() {
    let sfu = Arc::new(Sfu::start("127.0.0.1:0", "127.0.0.1".parse().unwrap()).unwrap());
    let server = serve("127.0.0.1:0", "test", Limits::default(), sfu).unwrap();
    let addr = server.addr.to_string();
    let heard = Arc::new(Mutex::new(Vec::new()));
    let person = |name: &str, input, output| Person {
        s: Session::new(Settings { name: name.into(), server: addr.clone(), join_muted: true, ..Settings::default() }),
        h: Host::new(),
        m: MediaLink::new(input, output),
    };
    let mut people = vec![person("Ada", AudioIn::Tone(440.0), AudioOut::Null), person("Bob", AudioIn::Silence, AudioOut::Capture(heard.clone()))];
    people[0].s.run("meeting.new", &json!({})).unwrap();
    until(&mut people, 10, "Ada in", |p| p[0].s.in_meeting());
    let link = people[0].s.run("meeting.info", &json!({})).unwrap()["link"].as_str().unwrap().to_string();
    people[1].s.run("meeting.join", &json!({"link": link})).unwrap();
    until(&mut people, 20, "connected", |p| p[0].m.connected && p[1].m.connected);
    let start = Instant::now();
    until(&mut people, 5, "a quiet second", |_| start.elapsed() > Duration::from_secs(1));
    heard.lock().unwrap().clear();
    // Ada unmutes: how long until Bob's speakers would sound?
    let unmuted = Instant::now();
    people[0].s.run("audio.unmute", &json!({})).unwrap();
    until(&mut people, 5, "Bob hears something", |_| heard.lock().unwrap().iter().any(|s| s.abs() > 0.02));
    let delay = unmuted.elapsed();
    println!("mouth to ear on loopback (without the devices' own buffers): {delay:?}");
    assert!(delay < Duration::from_millis(200), "{delay:?}");
    server.stop();
}
