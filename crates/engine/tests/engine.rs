// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Two sessions and a hub in one process: commands in, messages across, state out.
use meetcraft_engine::*;
use meetcraft_proto::{ConnId, Hub, Limits, ServerMsg};
use serde_json::{Value, json};

struct World {
    hub: Hub,
    people: Vec<Session>,
    seed: u64,
}

impl World {
    fn new(names: &[&str]) -> World {
        let people = names.iter().map(|n| Session::new(Settings { name: n.to_string(), join_muted: false, ..Settings::default() })).collect();
        World { hub: Hub::new("test", Limits::default()), people, seed: 3 }
    }
    /// Carry requests to the hub and answers back until nothing moves.
    fn settle(&mut self) {
        for _ in 0..50 {
            let mut moved = false;
            for i in 0..self.people.len() {
                for req in std::mem::take(&mut self.people[i].requests) {
                    moved = true;
                    let conn = i as ConnId;
                    let out = match req {
                        HostRequest::Connect { .. } => {
                            self.people[i].apply(self.hub.welcome());
                            self.people[i].connected();
                            Vec::new()
                        }
                        HostRequest::Send(msg) => {
                            let mut seed = self.seed;
                            let out = self.hub.handle(conn, msg, 1000, &mut || {
                                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                                seed >> 11
                            });
                            self.seed = seed;
                            out
                        }
                        HostRequest::Disconnect => self.hub.disconnect(conn),
                    };
                    for (to, msg) in out {
                        self.people[to as usize].apply(msg);
                    }
                }
            }
            if !moved {
                return;
            }
        }
        panic!("never settled");
    }
    fn run(&mut self, who: usize, id: &str, params: Value) -> Value {
        let out = self.people[who].run(id, &params).unwrap_or_else(|e| panic!("{id}: {e}"));
        self.settle();
        out
    }
}

#[test]
fn a_meeting_from_start_to_end() {
    let mut w = World::new(&["Ada", "Bob", "Cy"]);
    w.run(0, "meeting.new", json!({"topic": "Planning"}));
    assert!(w.people[0].in_meeting());
    let info = w.run(0, "meeting.info", json!({}));
    let link = info["link"].as_str().unwrap().to_string();
    assert!(link.starts_with("meetcraft://127.0.0.1:7400/j/"), "{link}");
    assert!(w.run(0, "meeting.invite", json!({}))["text"].as_str().unwrap().contains("Passcode: "));

    w.run(1, "meeting.join", json!({"link": link}));
    w.run(2, "meeting.join", json!({"meeting": info["meeting"]["shown_id"], "passcode": info["passcode"]}));
    for p in &w.people {
        assert_eq!(p.meeting.as_ref().unwrap().participants.len(), 3);
    }

    w.run(1, "chat.send", json!({"text": "hello"}));
    w.run(2, "chat.send", json!({"text": "just for Ada", "who": "ada"}));
    assert_eq!(w.people[0].meeting.as_ref().unwrap().chat.len(), 2);
    assert_eq!(w.people[1].meeting.as_ref().unwrap().chat.len(), 1);
    assert_eq!(w.people[0].unread_chat, 2);
    assert_eq!(w.run(0, "chat.list", json!({})).as_array().unwrap().len(), 2);
    assert_eq!(w.people[0].unread_chat, 0);

    w.run(1, "hand.raise", json!({}));
    assert!(w.people[0].meeting.as_ref().unwrap().find("Bob").unwrap().hand);
    assert!(w.people[0].notices.iter().any(|n| n.text == "Bob raised a hand."));
    w.run(0, "host.lowerHand", json!({"who": "Bob"}));
    assert!(!w.people[1].my().unwrap().hand);

    // Bob can't manage; the command says so and sends nothing.
    assert!(w.people[1].run("host.muteAll", &json!({})).is_err());
    assert!(w.people[1].requests.is_empty());
    w.run(0, "host.muteAll", json!({}));
    assert!(w.people[1].my().unwrap().muted && w.people[2].my().unwrap().muted && !w.people[0].my().unwrap().muted);
    w.run(0, "host.askUnmute", json!({"who": 2}));
    assert_eq!(w.people[1].asked_to_unmute, Some(1));
    w.run(1, "audio.unmute", json!({}));
    assert!(!w.people[1].my().unwrap().muted && w.people[1].asked_to_unmute.is_none());

    w.run(0, "host.remove", json!({"who": "Cy"}));
    assert_eq!(w.people[2].stage, Stage::Idle);
    assert_eq!(w.people[1].meeting.as_ref().unwrap().participants.len(), 2);

    w.run(0, "meeting.end", json!({}));
    assert!(w.people.iter().all(|p| p.stage == Stage::Idle && p.meeting.is_none()));
    assert_eq!(w.hub.meeting_count(), 0);
}

#[test]
fn the_waiting_room_through_commands() {
    let mut w = World::new(&["Ada", "Bob"]);
    w.run(0, "meeting.new", json!({"waiting_room": true, "passcode": "secret1"}));
    let link = w.run(0, "meeting.info", json!({}))["link"].as_str().unwrap().to_string();
    assert!(link.ends_with("?pwd=secret1"));
    w.run(1, "meeting.join", json!({"link": link}));
    assert!(matches!(w.people[1].stage, Stage::Waiting { .. }));
    assert_eq!(w.people[0].meeting.as_ref().unwrap().waiting.len(), 1);
    w.run(0, "host.admit", json!({"who": "bob"}));
    assert!(w.people[1].in_meeting());
    assert!(w.people[0].meeting.as_ref().unwrap().waiting.is_empty());
}

#[test]
fn a_wrong_passcode_goes_home_with_the_reason() {
    let mut w = World::new(&["Ada", "Bob"]);
    w.run(0, "meeting.new", json!({}));
    let id = w.run(0, "meeting.info", json!({}))["meeting"]["id"].as_str().unwrap().to_string();
    w.run(1, "meeting.join", json!({"meeting": id, "passcode": "nope"}));
    assert_eq!(w.people[1].stage, Stage::Idle);
    assert!(w.people[1].notices.iter().any(|n| n.kind == NoticeKind::Error && n.text.contains("passcode")));
}

#[test]
fn scheduling_gives_a_link_and_a_calendar_file() {
    let mut s = Session::new(Settings { name: "Ada".into(), server: "meet.example.org:7400".into(), ..Settings::default() });
    let out = s.run("meeting.schedule", &json!({"start": "2027-01-15T15:00-05:00", "minutes": 30, "topic": "Budget", "attendees": ["bob@example.org"], "seed": 123456789012345u64})).unwrap();
    assert_eq!(out["start"], 1_800_043_200u64);
    let ics = out["ics"].as_str().unwrap();
    assert!(ics.contains("DTSTART:20270115T200000Z"), "{ics}");
    assert!(ics.contains("SUMMARY:Budget"));
    assert!(out["link"].as_str().unwrap().starts_with("meetcraft://meet.example.org:7400/j/"));
    assert_eq!(s.scheduled.len(), 1);
    assert_eq!(parse_when("2027-01-15 20:00"), Some(1_800_043_200));
    assert_eq!(parse_when("yesterday"), None);
}

#[test]
fn hostile_params_never_panic() {
    let junk = [
        json!(null),
        json!([]),
        json!({"who": -1}),
        json!({"who": {"a": 1}}),
        json!({"text": 5, "who": "zzz"}),
        json!({"link": "x".repeat(100_000)}),
        json!({"start": "9999-99-99T99:99", "seed": 1}),
        json!({"name": "", "server": "::::"}),
        json!({"on": "yes", "emoji": 7, "topic": []}),
    ];
    let mut w = World::new(&["Ada", "Bob"]);
    for round in 0..2 {
        for spec in commands() {
            for j in &junk {
                for who in 0..2 {
                    let _ = w.people[who].run(spec.id, j);
                    w.settle();
                }
            }
        }
        if round == 0 {
            // Second round from inside a meeting.
            for p in &mut w.people {
                p.stage = Stage::Idle;
            }
            let _ = w.people[0].run("meeting.new", &json!({"name": "Ada"}));
            w.settle();
        }
    }
    let ids: std::collections::BTreeSet<&str> = commands().iter().map(|c| c.id).collect();
    assert_eq!(ids.len(), commands().len(), "command ids are unique");
    let _ = ServerMsg::Pong;
}

#[test]
fn remote_control_needs_the_sharer_to_say_yes() {
    use meetcraft_proto::{ClientMsg, ControlAction};
    let mut w = World::new(&["Ada", "Bob", "Cy"]);
    w.run(0, "meeting.new", json!({}));
    let link = w.run(0, "meeting.info", json!({}))["link"].as_str().unwrap().to_string();
    w.run(1, "meeting.join", json!({"link": link}));
    w.run(2, "meeting.join", json!({"link": link}));

    // Nobody shares: nothing to control.
    assert!(w.people[1].run("control.request", &json!({"who": "Ada"})).is_err());
    assert!(w.people[0].run("share.start", &json!({"target": "rm -rf"})).is_err());
    w.run(0, "share.start", json!({"target": "window:4194311"}));
    assert_eq!(w.people[0].share_target, "window:4194311");

    w.run(1, "control.request", json!({"who": "Ada"}));
    assert_eq!(w.people[0].control_asked_by, Some(2));
    assert!(w.people[1].run("control.input", &json!({"kind": "move", "x": 1, "y": 1})).is_err(), "asked is not given");

    // Cy was never asked about, and sends steps anyway, straight past the commands: ignored.
    w.people[2].requests.push(HostRequest::Send(ClientMsg::Control { to: 1, action: ControlAction::Move { x: 5, y: 5 } }));
    w.people[2].requests.push(HostRequest::Send(ClientMsg::Control { to: 1, action: ControlAction::Grant }));
    w.settle();
    assert!(w.people[0].control_inbox.is_empty());
    assert_eq!(w.people[0].controlled_by, None);

    w.run(0, "control.answer", json!({"allow": true}));
    assert_eq!(w.people[1].controlling, Some(1));
    w.run(1, "control.input", json!({"kind": "move", "x": 70000, "y": -4}));
    w.run(1, "control.input", json!({"kind": "key", "keysym": 97, "down": true}));
    assert_eq!(w.people[0].control_inbox, vec![ControlAction::Move { x: 65535, y: 0 }, ControlAction::Key { keysym: 97, down: true }]);
    // Still nothing from Cy.
    w.people[2].requests.push(HostRequest::Send(ClientMsg::Control { to: 1, action: ControlAction::Button { button: 1, down: true } }));
    w.settle();
    assert_eq!(w.people[0].control_inbox.len(), 2);

    // Sharing stops: control stops with it, on both sides.
    w.run(0, "share.stop", json!({}));
    assert_eq!(w.people[0].controlled_by, None);
    assert!(w.people[0].control_inbox.is_empty());
    assert_eq!(w.people[1].controlling, None);
    assert!(w.people[1].run("control.input", &json!({"kind": "move", "x": 1, "y": 1})).is_err());
}

#[test]
fn devices_are_chosen_by_name() {
    let mut s = Session::new(Settings::default());
    s.run("settings.set", &json!({"microphone": "Blue Microphones Analog Stereo", "camera": "USB2 Video: USB2 Video"})).unwrap();
    assert_eq!(s.settings.microphone, "Blue Microphones Analog Stereo");
    assert_eq!(s.settings.speaker, "");
    s.run("settings.set", &json!({"microphone": ""})).unwrap();
    assert_eq!(s.settings.microphone, "");
    assert_eq!(s.settings.camera, "USB2 Video: USB2 Video");
}
