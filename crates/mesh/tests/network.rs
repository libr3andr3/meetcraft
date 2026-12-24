// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A whole network on loopback: a directory, neighbours, and a meeting through them.
use meetcraft_engine::{Session, Settings};
use meetcraft_media::{AudioIn, AudioOut, MediaLink, RATE, Sfu};
use meetcraft_mesh::{Contacts, Directory, Doors, HostHandle, Identity, Net, Place, Policy, Relay, RelayHandle, call, host, service_ip};
use meetcraft_net::{Host, serve};
use meetcraft_proto::Limits;
use serde_json::json;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct Town {
    directory: RelayHandle,
    place: Place,
    relays: Vec<RelayHandle>,
    dir: std::path::PathBuf,
}

impl Town {
    fn new(relays: usize) -> Town {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("yaya-net-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&dir);
        let directory = Relay {
            me: Identity::new().unwrap(),
            bind: "127.0.0.1:0".into(),
            public: None,
            directory: None,
            be_directory: Some(Directory::open(&dir, true).unwrap()),
        }
        .start()
        .unwrap();
        let place = Place { key: directory.key, addr: directory.addr };
        let mut town = Town { directory, place, relays: vec![], dir };
        for _ in 0..relays {
            let r = town.relay();
            town.directory.directory().unwrap().allow(&r.key, "a test").unwrap();
            r.announce(r.addr).unwrap();
            town.relays.push(r);
        }
        town
    }
    fn relay(&self) -> RelayHandle {
        let me = Identity::new().unwrap();
        Relay { me, bind: "127.0.0.1:0".into(), public: None, directory: Some(self.place), be_directory: None }.start().unwrap()
    }
    fn net(&self) -> Arc<Net> {
        Arc::new(Net::new(self.place, None))
    }
    fn host(&self, me: Identity, name: &str, policy: Policy, doors: Doors) -> HostHandle {
        let h = host(me, self.net(), name, policy, Contacts::in_memory(), doors).unwrap();
        wait("the host is reachable", || h.ready());
        h
    }
}

impl Drop for Town {
    fn drop(&mut self) {
        self.relays.iter().for_each(RelayHandle::stop);
        self.directory.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(40), "timed out waiting for: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A server that says everything back.
fn echo() -> Doors {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let signalling = l.local_addr().unwrap();
    std::thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                while let Ok(n @ 1..) = s.read(&mut buf) {
                    if s.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
            });
        }
    });
    // The caller listens on this port too, so not one that only an administrator may open.
    Doors { signalling, media: "127.0.0.1:20009".parse().unwrap() }
}

#[test]
fn a_meeting_through_three_neighbours() {
    let town = Town::new(5);
    let ana = Identity::new().unwrap();
    // Ana's own server. It names her service address as the place for sound, as on her computer;
    // here, where both live on one computer, Bob's end of the call listens there.
    let sfu = Arc::new(Sfu::start("127.0.0.1:0", service_ip(&ana.id()).into()).unwrap());
    let media = std::net::SocketAddr::new("127.0.0.1".parse().unwrap(), sfu.addr.port());
    let server = serve("127.0.0.1:0", "ana", Limits::default(), sfu).unwrap();
    let door = server.open_to_neighbours("127.0.0.1:0", "yaya://ana.yaya.tech").unwrap();
    let hosting = town.host(ana, "ana", Policy::Anyone, Doors { signalling: door, media });

    let heard = Arc::new(Mutex::new(Vec::new()));
    struct Person {
        s: Session,
        h: Host,
        m: MediaLink,
    }
    let person = |name: &str, input, output| Person {
        s: Session::new(Settings { name: name.into(), server: server.addr.to_string(), join_muted: false, ..Settings::default() }),
        h: Host::new(),
        m: MediaLink::new(input, output),
    };
    let mut people = vec![person("Ana", AudioIn::Silence, AudioOut::Capture(heard.clone()))];
    let pump = |people: &mut Vec<Person>| {
        for p in people.iter_mut() {
            p.h.pump(&mut p.s);
            p.m.pump(&mut p.s);
        }
    };
    people[0].s.run("meeting.new", &json!({})).unwrap();
    wait("Ana in", || {
        pump(&mut people);
        people[0].s.in_meeting()
    });
    // The link she sends names her and no address.
    let invite = people[0].s.run("meeting.invite", &json!({})).unwrap();
    let link = invite["web_link"].as_str().unwrap().to_string();
    assert!(link.starts_with("yaya://ana.yaya.tech/j/"), "{link}");
    assert!(!invite["text"].as_str().unwrap().contains("127."));

    let bob = Identity::new().unwrap();
    let on = call(&bob, None, &town.net(), &Contacts::in_memory(), "ana.yaya.tech").unwrap();
    // Not even the app may start a meeting at someone else's.
    let mut stranger = person("Eve", AudioIn::Silence, AudioOut::Null);
    stranger.s.run("meeting.new", &json!({"server": on.signalling.to_string()})).unwrap();
    let mut one = vec![stranger];
    wait("Eve refused", || {
        pump(&mut one);
        one[0].s.notices.iter().any(|n| n.text.contains("can't be started from outside"))
    });
    drop(one);

    people.push(person("Bob", AudioIn::Tone(440.0), AudioOut::Null));
    let local = link.replace("yaya://ana.yaya.tech", &format!("meetcraft://{}", on.signalling));
    people[1].s.run("meeting.join", &json!({"link": local})).unwrap();
    wait("sound on both sides", || {
        pump(&mut people);
        people.iter().all(|p| p.m.connected)
    });
    heard.lock().unwrap().clear();
    let start = Instant::now();
    wait("two seconds", || {
        pump(&mut people);
        start.elapsed() > Duration::from_secs(2)
    });
    let pcm = heard.lock().unwrap().clone();
    let loud = pcm.iter().map(|s| s * s).sum::<f32>() / pcm.len().max(1) as f32;
    assert!(pcm.len() > RATE as usize && loud > 0.01, "{} samples, power {loud}", pcm.len());

    // Bob hangs up: Ana sees him go.
    on.stop();
    wait("Bob gone", || {
        let p = &mut people[0];
        p.h.pump(&mut p.s);
        people[0].s.meeting.as_ref().is_some_and(|m| m.participants.len() == 1)
    });
    hosting.stop();
    server.stop();
}

#[test]
fn only_those_let_in_and_only_as_themselves() {
    let town = Town::new(4);
    let nobody = Doors { signalling: "127.0.0.1:9".parse().unwrap(), media: "127.0.0.1:9".parse().unwrap() };
    let (ana_seed, bob_seed) = ([1; 32], [2; 32]);
    let _ana = town.host(Identity::from_seed(ana_seed), "ana", Policy::Only(vec!["bob".into()]), echo());
    let _bob = town.host(Identity::from_seed(bob_seed), "bob", Policy::Anyone, nobody);
    let (bob, eve, net, known) = (Identity::from_seed(bob_seed), Identity::new().unwrap(), town.net(), Contacts::in_memory());

    let on = call(&bob, Some("bob"), &net, &known, "ana").unwrap();
    let mut s = std::net::TcpStream::connect(on.signalling).unwrap();
    // More than fits in one frame, and it comes back whole.
    let sent: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    let (mut w, all) = (s.try_clone().unwrap(), sent.clone());
    std::thread::spawn(move || w.write_all(&all).unwrap());
    let mut got = vec![0; sent.len()];
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    s.read_exact(&mut got).unwrap();
    assert_eq!(got, sent);
    drop(on);

    for (who, name) in [(&bob, None), (&eve, None), (&eve, Some("bob")), (&eve, Some("eve-herself"))] {
        let e = call(who, name, &net, &known, "ana").err().expect("turned away");
        assert!(e.contains("not taking"), "{e}");
    }
    // The key asked for has to be the one there is.
    let right = Identity::from_seed(ana_seed).fingerprint();
    assert!(call(&eve, None, &net, &known, &format!("ana.yaya.tech#{}", eve.fingerprint())).err().unwrap().contains("not who"));
    assert!(call(&bob, Some("bob"), &net, &known, &format!("ana.yaya.tech#{right}")).is_ok());
    assert!(call(&bob, None, &net, &known, "nobody-here").err().unwrap().contains("Nobody has that name"));
}

#[test]
fn never_fewer_neighbours_than_promised() {
    let town = Town::new(2);
    let e = town.net().lookup("ana");
    // Two and the directory make three: enough to ask, and there is nobody by that name.
    assert!(e.unwrap_err().contains("Nobody has that name"));
    let town = Town::new(1);
    assert!(town.net().lookup("ana").unwrap_err().contains("not enough neighbours"));
}

#[test]
fn a_neighbour_is_let_in_first_and_leads_nowhere_else() {
    let town = Town::new(3);
    let new = town.relay();
    assert!(new.announce(new.addr).unwrap_err().contains("not been let in"));
    assert_eq!(town.net().relays().unwrap().len(), 3);
    town.directory.directory().unwrap().allow(&new.key, "").unwrap();
    // Not at an address where someone else answers.
    assert!(new.announce(town.relays[0].addr).is_err());
    new.announce(new.addr).unwrap();
    assert_eq!(town.net().relays().unwrap().len(), 4);
    new.stop();
}

#[test]
fn junk_is_only_hung_up_on() {
    let town = Town::new(3);
    for junk in [&b"GET / HTTP/1.1\r\n\r\n"[..], &[0, 0], &[255; 70_000], &[0, 48, 1, 2, 3]] {
        let mut s = std::net::TcpStream::connect(town.relays[0].addr).unwrap();
        let _ = s.write_all(junk);
        let _ = s.shutdown(std::net::Shutdown::Write);
        let mut out = Vec::new();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let _ = s.read_to_end(&mut out);
        assert!(out.is_empty());
    }
    wait("the lines are given back", || town.relays[0].lines() == 0);
    assert!(town.net().lookup("ana").unwrap_err().contains("Nobody"));
}
