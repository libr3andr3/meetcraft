// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use meetcraft_model::Role;
use meetcraft_proto::*;

struct T {
    hub: Hub,
    seed: u64,
    now: u64,
}

impl T {
    fn new() -> T {
        T { hub: Hub::new("test", Limits::default()), seed: 7, now: 1000 }
    }
    fn say(&mut self, conn: ConnId, msg: ClientMsg) -> Vec<Out> {
        self.now += 1;
        let mut seed = self.seed;
        let out = self.hub.handle(conn, msg, self.now, &mut || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            seed >> 11
        });
        self.seed = seed;
        out
    }
    /// A meeting with a host on connection 1; its number and passcode.
    fn start(&mut self, waiting_room: bool) -> (String, String) {
        let out = self
            .say(1, ClientMsg::Create { name: "Ada".into(), topic: String::new(), passcode: String::new(), waiting_room, meeting: String::new() });
        match &out[..] {
            [(1, ServerMsg::Joined { you: 1, passcode, meeting })] => {
                assert_eq!(meeting.topic, "Ada's meeting");
                assert_eq!(meeting.id.len(), 10);
                assert_eq!(passcode.len(), 8);
                (meeting.id.clone(), passcode.clone())
            }
            other => panic!("{other:?}"),
        }
    }
    fn join(&mut self, conn: ConnId, id: &str, pass: &str, name: &str) -> Vec<Out> {
        self.say(conn, ClientMsg::Join { meeting: id.into(), passcode: pass.into(), name: name.into() })
    }
}

fn error_of(out: &[Out]) -> Option<ErrorCode> {
    match out {
        [(_, ServerMsg::Error { code, .. })] => Some(*code),
        _ => None,
    }
}

fn to(out: &[Out], conn: ConnId) -> Vec<&ServerMsg> {
    out.iter().filter(|(c, _)| *c == conn).map(|(_, m)| m).collect()
}

#[test]
fn people_join_talk_and_leave() {
    let mut t = T::new();
    let (id, pass) = t.start(false);
    assert_eq!(error_of(&t.join(2, &id, "wrong", "Bob")), Some(ErrorCode::WrongPasscode));
    assert_eq!(error_of(&t.join(2, "9999999999", &pass, "Bob")), Some(ErrorCode::NoSuchMeeting));
    assert_eq!(error_of(&t.join(2, &id, &pass, "  ")), Some(ErrorCode::BadName));
    let out = t.join(2, &id, &pass, "Bob");
    assert!(matches!(to(&out, 1)[..], [ServerMsg::ParticipantJoined { participant }] if participant.name == "Bob" && participant.muted));
    assert!(matches!(to(&out, 2)[..], [ServerMsg::Joined { you: 2, meeting, .. }] if meeting.participants.len() == 2));
    t.join(3, &id, &pass, "Cy");

    // Chat to everyone reaches everyone; a private one reaches two.
    let out = t.say(2, ClientMsg::Chat { to: None, text: "hello\u{0} all".into() });
    assert_eq!(out.len(), 3);
    assert!(matches!(&out[0].1, ServerMsg::Chat { message } if message.text == "hello all" && message.from_name == "Bob"));
    let out = t.say(2, ClientMsg::Chat { to: Some(1), text: "psst".into() });
    assert_eq!(out.iter().map(|(c, _)| *c).collect::<Vec<_>>(), vec![2, 1]);
    assert_eq!(error_of(&t.say(2, ClientMsg::Chat { to: Some(9), text: "x".into() })), Some(ErrorCode::NoSuchPerson));
    // Someone who joins later doesn't see the private message.
    let out = t.join(4, &id, &pass, "Di");
    assert!(matches!(to(&out, 4)[..], [ServerMsg::Joined { meeting, .. }] if meeting.chat.len() == 1));

    let out = t.say(3, ClientMsg::SetHand { raised: true });
    assert_eq!(out.len(), 4);
    assert!(t.say(3, ClientMsg::SetHand { raised: true }).is_empty(), "no change, nothing said");

    let out = t.say(2, ClientMsg::Leave);
    assert!(out.iter().all(|(c, m)| *c != 2 && matches!(m, ServerMsg::ParticipantLeft { id: 2, reason: LeftReason::Left })));
    assert_eq!(error_of(&t.say(2, ClientMsg::SetMuted { muted: true })), Some(ErrorCode::NotInMeeting));
}

#[test]
fn only_those_who_manage_can_manage() {
    let mut t = T::new();
    let (id, pass) = t.start(false);
    t.join(2, &id, &pass, "Bob");
    t.join(3, &id, &pass, "Cy");
    t.say(2, ClientMsg::SetMuted { muted: false });
    for msg in [
        ClientMsg::MuteAll,
        ClientMsg::Remove { who: 3 },
        ClientMsg::Lock { locked: true },
        ClientMsg::End,
        ClientMsg::SetRole { who: 2, role: Role::Host },
    ] {
        assert_eq!(error_of(&t.say(2, msg)), Some(ErrorCode::NotAllowed));
    }
    let out = t.say(1, ClientMsg::MuteAll);
    assert!(matches!(to(&out, 2)[..], [ServerMsg::MutedByHost, ServerMsg::ParticipantChanged { participant }] if participant.muted));
    assert!(to(&out, 3).len() == 1, "Cy was muted already: told of Bob only");

    // A co-host manages, but doesn't end the meeting or remove the host.
    t.say(1, ClientMsg::SetRole { who: 2, role: Role::CoHost });
    assert_eq!(error_of(&t.say(2, ClientMsg::Remove { who: 1 })), Some(ErrorCode::NotAllowed));
    assert_eq!(error_of(&t.say(2, ClientMsg::End)), Some(ErrorCode::NotAllowed));
    let out = t.say(2, ClientMsg::Remove { who: 3 });
    assert!(matches!(to(&out, 3)[..], [ServerMsg::Removed]));
    assert_eq!(error_of(&t.say(3, ClientMsg::Chat { to: None, text: "still here?".into() })), Some(ErrorCode::NotInMeeting));

    t.say(1, ClientMsg::Lock { locked: true });
    assert_eq!(error_of(&t.join(3, &id, &pass, "Cy")), Some(ErrorCode::Locked));

    // The host leaves: the co-host hosts.
    let out = t.say(1, ClientMsg::Leave);
    assert!(to(&out, 2).iter().any(|m| matches!(m, ServerMsg::ParticipantChanged { participant } if participant.role == Role::Host)));
    let out = t.say(2, ClientMsg::End);
    assert!(matches!(to(&out, 2)[..], [ServerMsg::Ended]));
    assert_eq!(t.hub.meeting_count(), 0);
}

#[test]
fn the_waiting_room_holds_people_until_admitted() {
    let mut t = T::new();
    let (id, pass) = t.start(true);
    let out = t.join(2, &id, &pass, "Bob");
    assert!(matches!(to(&out, 2)[..], [ServerMsg::Waiting { .. }]));
    assert!(matches!(to(&out, 1)[..], [ServerMsg::WaitingRoom { waiting }] if waiting.len() == 1 && waiting[0].name == "Bob"));
    assert_eq!(error_of(&t.say(2, ClientMsg::Chat { to: None, text: "let me in".into() })), Some(ErrorCode::NotInMeeting));
    let who = 2;
    let out = t.say(1, ClientMsg::Admit { who });
    assert!(matches!(to(&out, 2)[..], [ServerMsg::Joined { you: 2, .. }]));
    assert!(to(&out, 1).iter().any(|m| matches!(m, ServerMsg::WaitingRoom { waiting } if waiting.is_empty())));
    assert_eq!(t.say(2, ClientMsg::Chat { to: None, text: "thanks".into() }).len(), 2);

    let out = t.join(3, &id, &pass, "Cy");
    assert!(matches!(to(&out, 3)[..], [ServerMsg::Waiting { .. }]));
    let out = t.say(1, ClientMsg::Deny { who: 3 });
    assert!(matches!(to(&out, 3)[..], [ServerMsg::Denied]));
    // Denied, Cy may knock again.
    assert!(matches!(to(&t.join(3, &id, &pass, "Cy"), 3)[..], [ServerMsg::Waiting { .. }]));
    // Everyone gone: whoever still waits is told it is over.
    t.say(2, ClientMsg::Leave);
    let out = t.hub.disconnect(1);
    assert!(matches!(to(&out, 3)[..], [ServerMsg::Ended]));
    assert_eq!(t.hub.meeting_count(), 0);
}

#[test]
fn junk_never_panics() {
    let mut t = T::new();
    let (id, pass) = t.start(false);
    t.join(2, &id, &pass, "Bob");
    let huge = "x".repeat(100_000);
    let msgs = [
        ClientMsg::Chat { to: Some(u32::MAX), text: huge.clone() },
        ClientMsg::Chat { to: None, text: huge.clone() },
        ClientMsg::Rename { name: huge.clone() },
        ClientMsg::React { emoji: huge.clone() },
        ClientMsg::Remove { who: u32::MAX },
        ClientMsg::Admit { who: 0 },
        ClientMsg::SetTopic { topic: huge.clone() },
        ClientMsg::Join { meeting: huge.clone(), passcode: huge.clone(), name: huge.clone() },
        ClientMsg::Create { name: huge.clone(), topic: huge.clone(), passcode: huge.clone(), waiting_room: true, meeting: huge },
    ];
    for conn in [1, 2, 77] {
        for m in &msgs {
            t.say(conn, m.clone());
        }
    }
    assert!(decode_client("{\"type\":\"nope\"}").is_none());
    assert!(decode_client("[1,2").is_none());
    assert_eq!(decode_client("{\"type\":\"set_muted\",\"muted\":true}"), Some(ClientMsg::SetMuted { muted: true }));
}

#[test]
fn a_room_of_ones_own_keeps_its_number() {
    let mut t = T::new();
    let room = |pass: &str| ClientMsg::Create {
        name: "Ada".into(),
        topic: String::new(),
        passcode: pass.into(),
        waiting_room: false,
        meeting: "482 555 0137".into(),
    };
    assert_eq!(error_of(&t.say(1, room(""))), Some(ErrorCode::BadMessage), "a known number needs a passcode");
    let out = t.say(1, room("secret12"));
    assert!(matches!(&out[..], [(1, ServerMsg::Joined { passcode, meeting, .. })] if passcode == "secret12" && meeting.id == "4825550137"));
    assert_eq!(error_of(&t.say(2, room("secret12"))), Some(ErrorCode::InUse));
    assert!(matches!(to(&t.join(2, "4825550137", "secret12", "Bob"), 2)[..], [ServerMsg::Joined { .. }]));
    // Over, the number is free again for its owner.
    t.say(1, ClientMsg::End);
    assert!(matches!(&t.say(1, room("secret12"))[..], [(1, ServerMsg::Joined { .. })]));
}
