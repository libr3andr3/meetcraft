// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A real server on a loopback port and real connections to it.
use meetcraft_engine::{Session, Settings, Stage};
use meetcraft_net::{Host, NoMedia, serve};
use meetcraft_proto::Limits;
use serde_json::json;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Person {
    s: Session,
    h: Host,
}

fn until(people: &mut [Person], what: &str, done: impl Fn(&[Person]) -> bool) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        for p in people.iter_mut() {
            p.h.pump(&mut p.s);
        }
        if done(people) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("timed out waiting for: {what}");
}

#[test]
fn two_people_meet_over_sockets() {
    let server = serve("127.0.0.1:0", "test", Limits::default(), Arc::new(NoMedia)).unwrap();
    let addr = server.addr.to_string();
    let mut people: Vec<Person> = ["Ada", "Bob"]
        .iter()
        .map(|n| Person { s: Session::new(Settings { name: n.to_string(), server: addr.clone(), ..Settings::default() }), h: Host::new() })
        .collect();
    people[0].s.run("meeting.new", &json!({"topic": "Over the wire"})).unwrap();
    until(&mut people, "Ada in", |p| p[0].s.in_meeting());
    let link = people[0].s.run("meeting.info", &json!({})).unwrap()["link"].as_str().unwrap().to_string();
    people[1].s.run("meeting.join", &json!({"link": link})).unwrap();
    until(&mut people, "both in", |p| p[1].s.in_meeting() && p[0].s.meeting.as_ref().is_some_and(|m| m.participants.len() == 2));
    people[1].s.run("chat.send", &json!({"text": "hello over a socket"})).unwrap();
    until(&mut people, "chat arrives", |p| p[0].s.meeting.as_ref().is_some_and(|m| m.chat.len() == 1));
    assert_eq!(server.meetings(), 1);
    // Bob's connection drops without a word: Ada sees him go.
    people.pop();
    until(&mut people, "Bob gone", |p| p[0].s.meeting.as_ref().is_some_and(|m| m.participants.len() == 1));
    people[0].s.run("meeting.end", &json!({})).unwrap();
    until(&mut people, "ended", |p| p[0].s.stage == Stage::Idle);
    assert_eq!(server.meetings(), 0);
    server.stop();
}

#[test]
fn no_server_is_said_plainly() {
    let mut p =
        vec![Person { s: Session::new(Settings { name: "Ada".into(), server: "127.0.0.1:9".into(), ..Settings::default() }), h: Host::new() }];
    p[0].s.run("meeting.new", &json!({})).unwrap();
    until(&mut p, "back home", |p| p[0].s.stage == Stage::Idle);
    assert!(p[0].s.notices.iter().any(|n| n.text.starts_with("Not connected")));
}

#[test]
fn a_browser_at_the_plain_door_is_sent_to_the_secure_one() {
    use std::io::{Read, Write};
    let (cert_der, key_der) = meetcraft_net::self_signed(vec!["127.0.0.1".into()]).unwrap();
    let web = meetcraft_net::Web {
        base_url: "https://meet.example:7443".into(),
        page: "<p>page</p>",
        tls: meetcraft_net::WebTls::Own { bind: "127.0.0.1:0".into(), cert_der, key_der },
    };
    let server = meetcraft_net::serve_with_web("127.0.0.1:0", "test", Limits::default(), Arc::new(NoMedia), Some(web)).unwrap();
    let ask = |target: &str| {
        let mut s = std::net::TcpStream::connect(server.addr).unwrap();
        write!(s, "GET {target} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    };
    let r = ask("/j/482-555-0137?pwd=ab12CD&next=//evil.example");
    assert!(r.starts_with("HTTP/1.1 302 "), "{r}");
    assert!(r.contains("Location: https://meet.example:7443/j/4825550137?pwd=ab12CD\r\n"), "{r}");
    // Anything else goes to the front page, never somewhere a link names.
    let r = ask("//evil.example/%0d%0aSet-Cookie:x");
    assert!(r.contains("Location: https://meet.example:7443/\r\n") && !r.contains("evil"), "{r}");
    // The app still gets its welcome on the same door.
    let mut p =
        vec![Person { s: Session::new(Settings { name: "Ada".into(), server: server.addr.to_string(), ..Settings::default() }), h: Host::new() }];
    p[0].s.run("meeting.new", &json!({})).unwrap();
    until(&mut p, "Ada in", |p| p[0].s.in_meeting());
    assert_eq!(p[0].s.web_base.as_deref(), Some("https://meet.example:7443"));
    let invite = p[0].s.run("meeting.invite", &json!({})).unwrap();
    assert!(invite["web_link"].as_str().unwrap().starts_with("https://meet.example:7443/j/"));
    assert!(invite["text"].as_str().unwrap().contains("Join from your browser"));
    server.stop();
}

#[test]
fn people_from_outside_join_and_dont_start_meetings() {
    use std::io::{Read, Write};
    use tungstenite::Message;
    let web = meetcraft_net::Web { base_url: "https://meet.example".into(), page: "<p>page</p>", tls: meetcraft_net::WebTls::Proxy };
    let server = meetcraft_net::serve_with_web("127.0.0.1:0", "test", Limits::default(), Arc::new(NoMedia), Some(web)).unwrap();
    let ask = |extra: &str| {
        let mut s = std::net::TcpStream::connect(server.addr).unwrap();
        write!(s, "GET /j/4825550137 HTTP/1.1\r\nHost: meet.example\r\n{extra}\r\n").unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    };
    // Through the proxy, the page; straight here, on to the public address.
    assert!(ask("X-Forwarded-For: 203.0.113.7\r\n").contains("<p>page</p>"));
    assert!(ask("").contains("Location: https://meet.example/j/4825550137\r\n"));

    // Inside, a meeting starts, and its invitation is the public link.
    let mut p =
        vec![Person { s: Session::new(Settings { name: "Ada".into(), server: server.addr.to_string(), ..Settings::default() }), h: Host::new() }];
    p[0].s.run("meeting.new", &json!({})).unwrap();
    until(&mut p, "Ada in", |p| p[0].s.in_meeting());
    let invite = p[0].s.run("meeting.invite", &json!({})).unwrap();
    assert!(invite["web_link"].as_str().unwrap().starts_with("https://meet.example/j/"));
    assert_eq!(p[0].s.settings.web, "https://meet.example");
    let (id, pwd) = p[0].s.link.as_ref().map(|l| (l.meeting.clone(), l.passcode.clone())).unwrap();

    // Outside: starting one is refused, joining works.
    use tungstenite::client::IntoClientRequest;
    let mut req = format!("ws://{}/ws", server.addr).into_client_request().unwrap();
    req.headers_mut().insert("x-forwarded-for", "203.0.113.7".parse().unwrap());
    let (mut ws, _) = tungstenite::client(req, std::net::TcpStream::connect(server.addr).unwrap()).unwrap();
    ws.get_ref().set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut say = |msg: serde_json::Value| {
        ws.send(Message::text(msg.to_string())).unwrap();
        ws.read().unwrap().to_string()
    };
    assert!(say(json!({"type": "ping"})).contains("welcome"));
    assert!(say(json!({"type": "ping"})).contains("pong"));
    assert!(say(json!({"type": "create", "name": "Eve", "topic": "", "passcode": "", "waiting_room": false, "meeting": ""})).contains("pong"));
    assert!(say(json!({"type": "join", "meeting": id, "passcode": pwd, "name": "Bob"})).contains("not_allowed"));
    assert!(ws.read().unwrap().to_string().contains("joined"));
    assert_eq!(server.meetings(), 1);
    server.stop();
}

fn raw_client(addr: std::net::SocketAddr) -> tungstenite::WebSocket<std::net::TcpStream> {
    // With little room of its own, so that someone who stops reading is felt at once.
    let s = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None).unwrap();
    s.set_recv_buffer_size(16 * 1024).unwrap();
    s.connect(&addr.into()).unwrap();
    let s = std::net::TcpStream::from(s);
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    tungstenite::client(format!("ws://{addr}/ws"), s).unwrap().0
}

fn says(ws: &mut tungstenite::WebSocket<std::net::TcpStream>, msg: serde_json::Value) -> String {
    ws.send(tungstenite::Message::text(msg.to_string())).unwrap();
    ws.read().unwrap().into_text().unwrap().to_string()
}

#[test]
fn guessing_a_passcode_is_cut_short() {
    let server = serve("127.0.0.1:0", "test", Limits::default(), Arc::new(NoMedia)).unwrap();
    let mut host = raw_client(server.addr);
    host.read().unwrap(); // the welcome
    says(&mut host, json!({"type": "create", "name": "Ada", "passcode": "abcdef", "meeting": "4825550137"}));
    let mut thief = raw_client(server.addr);
    thief.read().unwrap();
    let guess = |p: &str| json!({"type": "join", "name": "Eve", "meeting": "4825550137", "passcode": p});
    for i in 0..10 {
        assert!(says(&mut thief, guess(&format!("wrong{i}"))).contains("wrong_passcode"));
    }
    // From here on not even the right one is looked at.
    assert!(says(&mut thief, guess("abcdef")).contains("too_many"));
    server.stop();
}

#[test]
fn someone_who_never_reads_is_let_go() {
    let server = serve("127.0.0.1:0", "test", Limits::default(), Arc::new(NoMedia)).unwrap();
    let mut people: Vec<Person> =
        vec![Person { s: Session::new(Settings { name: "Ada".into(), server: server.addr.to_string(), ..Settings::default() }), h: Host::new() }];
    people[0].s.run("meeting.new", &json!({"meeting": "4825550137", "passcode": "abcdef"})).unwrap();
    until(&mut people, "Ada in", |p| p[0].s.in_meeting());
    let mut deaf = raw_client(server.addr);
    deaf.read().unwrap();
    says(&mut deaf, json!({"type": "join", "name": "Deaf", "meeting": "4825550137", "passcode": "abcdef"}));
    until(&mut people, "both in", |p| p[0].s.meeting.as_ref().is_some_and(|m| m.participants.len() == 2));
    // Ada talks a lot; the other never reads again. The server drops them and Ada stays in.
    let text = "x".repeat(8000);
    let start = Instant::now();
    while people[0].s.meeting.as_ref().is_some_and(|m| m.participants.len() == 2) {
        assert!(start.elapsed() < Duration::from_secs(50), "still held");
        let _ = people[0].s.run("chat.send", &json!({"text": text}));
        let p = &mut people[0];
        p.h.pump(&mut p.s);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(people[0].s.in_meeting());
    server.stop();
}

#[test]
fn a_connection_that_drips_is_not_waited_for() {
    use std::io::{Read, Write};
    let server = serve("127.0.0.1:0", "test", Limits::default(), Arc::new(NoMedia)).unwrap();
    let mut s = std::net::TcpStream::connect(server.addr).unwrap();
    s.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
    let start = Instant::now();
    s.write_all(b"GET / HTTP/1.1\r\n").unwrap();
    let mut buf = [0u8; 64];
    loop {
        assert!(start.elapsed() < Duration::from_secs(14), "still open");
        let _ = s.write_all(b"X");
        match s.read(&mut buf) {
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            _ => break,
        }
    }
    assert!(start.elapsed() > Duration::from_secs(8));
    server.stop();
}
