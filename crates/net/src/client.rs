// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A client's signalling connection, on a thread of its own.

use meetcraft_engine::{HostRequest, Session};
use meetcraft_proto::{ClientMsg, ServerMsg, decode_server, encode};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};
use tungstenite::Message;

enum Up {
    Open,
    Msg(ServerMsg),
    Closed(String),
}

struct Link {
    tx: Sender<ClientMsg>,
    rx: Receiver<Up>,
}

/// Does a session's I/O. Call `pump` often (every frame, or every few milliseconds).
#[derive(Default)]
pub struct Host {
    link: Option<Link>,
    last_ping: Option<Instant>,
}

impl Host {
    pub fn new() -> Self {
        Host::default()
    }

    pub fn connected(&self) -> bool {
        self.link.is_some()
    }

    /// Carry out what the session asked for and tell it what arrived. True when anything happened.
    pub fn pump(&mut self, session: &mut Session) -> bool {
        let mut moved = false;
        for req in std::mem::take(&mut session.requests) {
            moved = true;
            match req {
                HostRequest::Connect { url } => self.link = Some(open(url)),
                HostRequest::Send(msg) => {
                    if let Some(l) = &self.link {
                        let _ = l.tx.send(msg);
                    }
                }
                // Dropping the sender lets the thread flush what is queued, then close.
                HostRequest::Disconnect => self.link = None,
            }
        }
        let mut closed = None;
        if let Some(l) = &self.link {
            loop {
                match l.rx.try_recv() {
                    Ok(Up::Open) => session.connected(),
                    Ok(Up::Msg(m)) => session.apply(m),
                    Ok(Up::Closed(why)) => {
                        closed = Some(why);
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        closed = Some(String::new());
                        break;
                    }
                }
                moved = true;
            }
            // Keep the connection alive through middle boxes.
            if self.last_ping.is_none_or(|t| t.elapsed() > Duration::from_secs(20)) {
                self.last_ping = Some(Instant::now());
                let _ = l.tx.send(ClientMsg::Ping);
            }
        }
        if let Some(why) = closed {
            self.link = None;
            session.disconnected(&why);
            moved = true;
        }
        // Requests made while applying (the first message after the connection opened).
        if !session.requests.is_empty() {
            moved |= self.pump(session);
        }
        moved
    }
}

fn open(url: String) -> Link {
    let (tx, from_session) = channel::<ClientMsg>();
    let (to_session, rx) = channel::<Up>();
    std::thread::Builder::new()
        .name("meetcraft-signalling".into())
        .spawn(move || {
            let why = run(&url, &from_session, &to_session).err().unwrap_or_default();
            let _ = to_session.send(Up::Closed(why));
        })
        .ok();
    Link { tx, rx }
}

fn run(url: &str, from_session: &Receiver<ClientMsg>, to_session: &Sender<Up>) -> Result<(), String> {
    let rest = url.strip_prefix("ws://").ok_or("Secure connections (wss) are not built yet; use a plain server on a private network.")?;
    let authority = rest.split('/').next().unwrap_or("");
    let with_port = if authority.rsplit(':').next().is_some_and(|p| p.parse::<u16>().is_ok()) && authority.contains(':') {
        authority.to_string()
    } else {
        format!("{authority}:80")
    };
    let addr = with_port.to_socket_addrs().map_err(|e| format!("{authority}: {e}"))?.next().ok_or_else(|| format!("{authority}: no address"))?;
    let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(8)).map_err(|e| format!("{authority}: {e}"))?;
    stream.set_nodelay(true).ok();
    let (mut ws, _) = tungstenite::client(url, stream).map_err(|e| format!("{authority}: {e}"))?;
    ws.get_ref().set_read_timeout(Some(Duration::from_millis(10))).map_err(|e| e.to_string())?;
    let _ = to_session.send(Up::Open);
    loop {
        // Out first, then a short wait for what comes in.
        loop {
            match from_session.try_recv() {
                Ok(msg) => ws.send(Message::text(encode(&msg))).map_err(|e| e.to_string())?,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    let _ = ws.close(None);
                    let _ = ws.flush();
                    return Ok(());
                }
            }
        }
        match ws.read() {
            Ok(Message::Text(t)) => {
                if let Some(m) = decode_server(t.as_str())
                    && to_session.send(Up::Msg(m)).is_err()
                {
                    return Ok(());
                }
            }
            Ok(Message::Close(_)) => return Err("The server closed the connection.".into()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(e) => return Err(e.to_string()),
        }
    }
}
