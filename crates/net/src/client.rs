// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A client's signalling connection, on a thread of its own.

use meetcraft_engine::{HostRequest, Session};
use meetcraft_proto::{ClientMsg, ServerMsg, decode_server, encode};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};
use tungstenite::Message;
use tungstenite::protocol::WebSocketConfig;

/// The biggest message taken from a server (`decode_server` takes no more either).
const MAX_FROM_SERVER: usize = 16 * 1024 * 1024;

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
            let why = run(&url, public_roots(), &from_session, &to_session).err().unwrap_or_default();
            let _ = to_session.send(Up::Closed(why));
        })
        .ok();
    Link { tx, rx }
}

trait Stream: Read + Write {}
impl<T: Read + Write> Stream for T {}

/// TLS towards `host`, which must show a certificate that one of `roots` vouches for.
fn secure(host: &str, tcp: TcpStream, roots: rustls::RootCertStore) -> Result<impl Stream + use<>, String> {
    let name = rustls::pki_types::ServerName::try_from(host.trim_matches(['[', ']']).to_string()).map_err(|e| format!("{host}: {e}"))?;
    // Marked deprecated only for lacking post-quantum key exchange.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let conn = rustls::ClientConnection::new(Arc::new(config), name).map_err(|e| format!("{host}: {e}"))?;
    Ok(rustls::StreamOwned::new(conn, tcp))
}

fn public_roots() -> rustls::RootCertStore {
    rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() }
}

fn run(url: &str, roots: rustls::RootCertStore, from_session: &Receiver<ClientMsg>, to_session: &Sender<Up>) -> Result<(), String> {
    let (tls, rest) = match (url.strip_prefix("wss://"), url.strip_prefix("ws://")) {
        (Some(rest), _) => (true, rest),
        (_, Some(rest)) => (false, rest),
        _ => return Err("That is not a server address.".into()),
    };
    let authority = rest.split('/').next().unwrap_or("");
    let with_port = if authority.rsplit(':').next().is_some_and(|p| p.parse::<u16>().is_ok()) && authority.contains(':') {
        authority.to_string()
    } else {
        format!("{authority}:{}", if tls { 443 } else { 80 })
    };
    // A name may have several addresses, not all of them reachable from here (IPv6, often).
    let mut why = "no address".to_string();
    let mut reached = None;
    for addr in with_port.to_socket_addrs().map_err(|e| format!("{authority}: {e}"))?.take(8) {
        match TcpStream::connect_timeout(&addr, Duration::from_secs(8)) {
            Ok(s) => {
                reached = Some(s);
                break;
            }
            Err(e) => why = e.to_string(),
        }
    }
    let stream = reached.ok_or_else(|| format!("{authority}: {why}"))?;
    stream.set_nodelay(true).ok();
    // A server that says nothing doesn't keep us waiting for ever.
    stream.set_read_timeout(Some(Duration::from_secs(10))).map_err(|e| e.to_string())?;
    stream.set_write_timeout(Some(Duration::from_secs(10))).map_err(|e| e.to_string())?;
    let raw = stream.try_clone().map_err(|e| e.to_string())?;
    let host = with_port.rsplit_once(':').map_or(authority, |(h, _)| h);
    let stream: Box<dyn Stream> = if tls { Box::new(secure(host, stream, roots)?) } else { Box::new(stream) };
    let config = WebSocketConfig::default().max_message_size(Some(MAX_FROM_SERVER)).max_frame_size(Some(MAX_FROM_SERVER));
    let (mut ws, _) = tungstenite::client::client_with_config(url, stream, Some(config)).map_err(|e| format!("{authority}: {e}"))?;
    raw.set_read_timeout(Some(Duration::from_millis(10))).map_err(|e| e.to_string())?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NoMedia, Web, WebTls, self_signed, serve_with_web};
    use std::net::TcpListener;

    fn first_word(port: u16, roots: rustls::RootCertStore) -> Result<Up, String> {
        let (tx, from_session) = channel::<ClientMsg>();
        let (to_session, rx) = channel::<Up>();
        let t = std::thread::spawn(move || run(&format!("wss://localhost:{port}/ws"), roots, &from_session, &to_session));
        let got = rx.iter().find(|u| matches!(u, Up::Msg(_)));
        drop(tx);
        match got {
            Some(u) => Ok(u),
            None => Err(t.join().unwrap().unwrap_err()),
        }
    }

    #[test]
    fn tls_is_spoken_and_the_certificate_checked() {
        let (cert_der, key_der) = self_signed(vec!["localhost".into()]).unwrap();
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let web = Web {
            base_url: format!("https://localhost:{port}"),
            page: "",
            tls: WebTls::Own { bind: format!("127.0.0.1:{port}"), cert_der: cert_der.clone(), key_der },
        };
        let server = serve_with_web("127.0.0.1:0", "test", Default::default(), Arc::new(NoMedia), Some(web)).unwrap();
        let mut known = rustls::RootCertStore::empty();
        known.add(cert_der.into()).unwrap();
        assert!(matches!(first_word(port, known), Ok(Up::Msg(ServerMsg::Welcome { .. }))));
        // One nobody vouches for is refused, never quietly taken.
        assert!(first_word(port, public_roots()).err().unwrap().contains("certificate"));
        server.stop();
    }
}
