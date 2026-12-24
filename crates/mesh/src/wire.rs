// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Frames, and Noise around them. A `Line` carries frames both ways over a socket; wrapping it in
//! a handshake gives another `Line`, so a circuit is a line in a line in a line.

use crate::identity::Key;
use crate::{Result, random};
use snow::params::NoiseParams;
use snow::{Builder, HandshakeState, StatelessTransportState};
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::Duration;

/// The biggest thing in one Noise message, and so in one frame.
const MAX_FRAME: usize = 65_535;
const TAG: usize = 16;

const HOP: &str = "Noise_NK_25519_ChaChaPoly_BLAKE2s";
const CALL: &str = "Noise_XK_25519_ChaChaPoly_BLAKE2s";

pub(crate) trait Tx: Send {
    fn send(&mut self, frame: &[u8]) -> Result<()>;
}
pub(crate) trait Rx: Send {
    fn recv(&mut self) -> Result<Vec<u8>>;
}

/// Closes the socket under a line and sets how long it waits, from any thread.
#[derive(Clone)]
pub(crate) struct Grip(Arc<TcpStream>);

impl Grip {
    pub fn close(&self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
    /// Silence longer than this ends the line.
    pub fn patience(&self, d: Duration) {
        let _ = self.0.set_read_timeout(Some(d));
        let _ = self.0.set_write_timeout(Some(d));
    }
}

pub(crate) struct Line {
    pub tx: Box<dyn Tx>,
    pub rx: Box<dyn Rx>,
    pub grip: Grip,
    /// The hash of the last handshake: names this very line.
    pub hash: Vec<u8>,
}

struct TcpTx(Arc<TcpStream>);
struct TcpRx(std::io::BufReader<ReadHalf>);
struct ReadHalf(Arc<TcpStream>);

impl Read for ReadHalf {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        (&*self.0).read(buf)
    }
}

impl Tx for TcpTx {
    fn send(&mut self, frame: &[u8]) -> Result<()> {
        let len = u16::try_from(frame.len()).map_err(|_| "Too long for a frame.")?;
        let mut whole = Vec::with_capacity(frame.len() + 2);
        whole.extend_from_slice(&len.to_be_bytes());
        whole.extend_from_slice(frame);
        (&*self.0).write_all(&whole).map_err(|e| e.to_string())
    }
}

impl Rx for TcpRx {
    fn recv(&mut self) -> Result<Vec<u8>> {
        let mut len = [0u8; 2];
        self.0.read_exact(&mut len).map_err(|e| e.to_string())?;
        let mut frame = vec![0u8; usize::from(u16::from_be_bytes(len))];
        self.0.read_exact(&mut frame).map_err(|e| e.to_string())?;
        Ok(frame)
    }
}

/// Frames straight over a socket.
pub(crate) fn plain(tcp: TcpStream, patience: Duration) -> Line {
    let _ = tcp.set_nodelay(true);
    let tcp = Arc::new(tcp);
    let grip = Grip(tcp.clone());
    grip.patience(patience);
    Line { tx: Box::new(TcpTx(tcp.clone())), rx: Box::new(TcpRx(std::io::BufReader::new(ReadHalf(tcp)))), grip, hash: Vec::new() }
}

pub(crate) fn dial(addr: SocketAddr, patience: Duration) -> Result<Line> {
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(8)).map_err(|e| e.to_string())?;
    Ok(plain(tcp, patience))
}

struct NoiseTx {
    inner: Box<dyn Tx>,
    state: Arc<StatelessTransportState>,
    n: u64,
    buf: Vec<u8>,
}
struct NoiseRx {
    inner: Box<dyn Rx>,
    state: Arc<StatelessTransportState>,
    n: u64,
}

impl Tx for NoiseTx {
    fn send(&mut self, frame: &[u8]) -> Result<()> {
        if frame.len() + TAG > MAX_FRAME {
            return Err("Too long for a frame.".into());
        }
        self.buf.resize(frame.len() + TAG, 0);
        let n = self.state.write_message(self.n, frame, &mut self.buf).map_err(|e| e.to_string())?;
        self.n = self.n.checked_add(1).ok_or("This line is worn out.")?;
        self.inner.send(self.buf.get(..n).unwrap_or(&[]))
    }
}

impl Rx for NoiseRx {
    fn recv(&mut self) -> Result<Vec<u8>> {
        let frame = self.inner.recv()?;
        let mut out = vec![0u8; frame.len()];
        // Counted, never read off the wire: a frame lost, repeated, moved or changed ends the line.
        let n = self.state.read_message(self.n, &frame, &mut out).map_err(|_| "What arrived was not what was sent.")?;
        self.n = self.n.checked_add(1).ok_or("This line is worn out.")?;
        out.truncate(n);
        Ok(out)
    }
}

fn builder<'a>(pattern: &str, prologue: &'a [u8]) -> Result<Builder<'a>> {
    let params: NoiseParams = pattern.parse().map_err(|e: snow::Error| e.to_string())?;
    Builder::new(params).prologue(prologue).map_err(|e| e.to_string())
}

fn say(hs: &mut HandshakeState, line: &mut Line, payload: &[u8]) -> Result<()> {
    let mut buf = vec![0u8; payload.len() + 256];
    let n = hs.write_message(payload, &mut buf).map_err(|e| e.to_string())?;
    line.tx.send(buf.get(..n).unwrap_or(&[]))
}

fn hear(hs: &mut HandshakeState, line: &mut Line) -> Result<Vec<u8>> {
    let frame = line.rx.recv()?;
    let mut buf = vec![0u8; frame.len()];
    let n = hs.read_message(&frame, &mut buf).map_err(|_| "The other side is not who it should be.")?;
    buf.truncate(n);
    Ok(buf)
}

fn wrapped(hs: HandshakeState, line: Line) -> Result<Line> {
    let hash = hs.get_handshake_hash().to_vec();
    let state = Arc::new(hs.into_stateless_transport_mode().map_err(|e| e.to_string())?);
    Ok(Line {
        tx: Box::new(NoiseTx { inner: line.tx, state: state.clone(), n: 0, buf: Vec::new() }),
        rx: Box::new(NoiseRx { inner: line.rx, state, n: 0 }),
        grip: line.grip,
        hash,
    })
}

const HOP_PROLOGUE: &[u8] = b"yaya-mesh/1 hop";
const CALL_PROLOGUE: &[u8] = b"yaya-mesh/1 call";

/// To a relay whose key is known, without saying who we are.
pub(crate) fn hop_out(mut line: Line, relay: &Key) -> Result<Line> {
    let mut hs = builder(HOP, HOP_PROLOGUE)?.remote_public_key(&relay.0).map_err(|e| e.to_string())?.build_initiator().map_err(|e| e.to_string())?;
    say(&mut hs, &mut line, &[])?;
    hear(&mut hs, &mut line)?;
    wrapped(hs, line)
}

pub(crate) fn hop_in(mut line: Line, secret: &[u8; 32]) -> Result<Line> {
    let mut hs = builder(HOP, HOP_PROLOGUE)?.local_private_key(secret).map_err(|e| e.to_string())?.build_responder().map_err(|e| e.to_string())?;
    hear(&mut hs, &mut line)?;
    say(&mut hs, &mut line, &[])?;
    wrapped(hs, line)
}

/// From one person to another, each proving their key; `hello` is told once the other has proved
/// theirs.
pub(crate) fn call_out(mut line: Line, secret: &[u8; 32], them: &Key, hello: &[u8]) -> Result<Line> {
    let mut hs = builder(CALL, CALL_PROLOGUE)?
        .local_private_key(secret)
        .and_then(|b| b.remote_public_key(&them.0))
        .and_then(|b| b.build_initiator())
        .map_err(|e| e.to_string())?;
    say(&mut hs, &mut line, &[])?;
    hear(&mut hs, &mut line)?;
    say(&mut hs, &mut line, &pad(hello)?)?;
    wrapped(hs, line)
}

/// The other end of `call_out`: the line, the caller's key and their hello.
pub(crate) fn call_in(mut line: Line, secret: &[u8; 32]) -> Result<(Line, Key, Vec<u8>)> {
    let mut hs = builder(CALL, CALL_PROLOGUE)?.local_private_key(secret).and_then(|b| b.build_responder()).map_err(|e| e.to_string())?;
    hear(&mut hs, &mut line)?;
    say(&mut hs, &mut line, &[])?;
    let hello = unpad(&hear(&mut hs, &mut line)?)?.to_vec();
    let them = hs.get_remote_static().and_then(|k| k.try_into().ok()).map(Key).ok_or("The caller gave no key.")?;
    Ok((wrapped(hs, line)?, them, hello))
}

/// The sizes things are filled up to, so that a length says little about what is inside.
const SIZES: [usize; 4] = [256, 704, 1424, 4096];

pub(crate) fn pad(data: &[u8]) -> Result<Vec<u8>> {
    let len = u16::try_from(data.len()).map_err(|_| "Too long for a frame.")?;
    let need = data.len() + 2;
    let size = SIZES.iter().copied().find(|s| *s >= need).unwrap_or(need.next_multiple_of(4096));
    if size + TAG > MAX_FRAME {
        return Err("Too long for a frame.".into());
    }
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(data);
    out.resize(size, 0);
    Ok(out)
}

pub(crate) fn unpad(frame: &[u8]) -> Result<&[u8]> {
    let bad = "A frame was not well formed.";
    let (len, rest) = frame.split_first_chunk::<2>().ok_or(bad)?;
    rest.get(..usize::from(u16::from_be_bytes(*len))).ok_or_else(|| bad.to_string())
}

impl Line {
    pub fn say<T: serde::Serialize>(&mut self, msg: &T) -> Result<()> {
        tell(&mut *self.tx, msg)
    }
    pub fn hear<T: serde::de::DeserializeOwned>(&mut self) -> Result<T> {
        serde_json::from_slice(unpad(&self.rx.recv()?)?).map_err(|_| "That was not understood.".into())
    }
}

pub(crate) fn tell<T: serde::Serialize>(tx: &mut dyn Tx, msg: &T) -> Result<()> {
    tx.send(&pad(&serde_json::to_vec(msg).map_err(|e| e.to_string())?)?)
}

/// Join two lines: what comes on one goes out on the other, until either ends.
pub(crate) fn join(a: Line, b: Line, patience: Duration) {
    a.grip.patience(patience);
    b.grip.patience(patience);
    let (ga, gb) = (a.grip, b.grip);
    let one_way = |mut rx: Box<dyn Rx>, mut tx: Box<dyn Tx>, ga: Grip, gb: Grip| {
        while let Ok(frame) = rx.recv() {
            if tx.send(&frame).is_err() {
                break;
            }
        }
        ga.close();
        gb.close();
    };
    let (a_rx, b_tx, g1, g2) = (a.rx, b.tx, ga.clone(), gb.clone());
    match std::thread::Builder::new().name("mesh-join".into()).spawn(move || one_way(a_rx, b_tx, g1, g2)) {
        Ok(other) => {
            one_way(b.rx, a.tx, ga, gb);
            let _ = other.join();
        }
        Err(_) => {
            ga.close();
            gb.close();
        }
    }
}

pub(crate) fn token() -> Result<Key> {
    random().map(Key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Identity;
    use std::net::TcpListener;

    fn pair() -> (Line, Line) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let a = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let p = Duration::from_secs(5);
        (plain(a, p), plain(l.accept().unwrap().0, p))
    }

    #[test]
    fn a_line_in_a_line() {
        let (relay, bob, ada) = (Identity::new().unwrap(), Identity::new().unwrap(), Identity::new().unwrap());
        let (a, b) = pair();
        let (relay_key, bob_key, ada_key) = (relay.noise(), bob.noise(), ada.noise());
        let t = std::thread::spawn(move || {
            let (mut line, who, hello) = call_in(hop_in(b, &relay.noise_secret).unwrap(), &bob.noise_secret).unwrap();
            assert_eq!((who, hello.as_slice()), (ada_key, b"ada".as_slice()));
            let got = line.rx.recv().unwrap();
            line.tx.send(&got).unwrap();
        });
        let mut line = call_out(hop_out(a, &relay_key).unwrap(), &ada.noise_secret, &bob_key, b"ada").unwrap();
        line.tx.send(b"hello").unwrap();
        assert_eq!(line.rx.recv().unwrap(), b"hello");
        t.join().unwrap();
    }

    #[test]
    fn the_wrong_key_is_noticed() {
        let (relay, other) = (Identity::new().unwrap(), Identity::new().unwrap());
        let (a, b) = pair();
        let t = std::thread::spawn(move || hop_in(b, &relay.noise_secret).is_err());
        assert!(hop_out(a, &other.noise()).is_err());
        assert!(t.join().unwrap());
    }

    #[test]
    fn frames_say_little_by_their_length() {
        assert_eq!(pad(b"a").unwrap().len(), pad(&[1; 200]).unwrap().len());
        for n in [0, 1, 254, 255, 5000, 60_000] {
            let data = vec![7u8; n];
            assert_eq!(unpad(&pad(&data).unwrap()).unwrap(), data);
        }
        assert!(pad(&[0; 65_530]).is_err());
        for junk in [&[][..], &[1], &[0, 9, 1], &[255, 255]] {
            assert!(unpad(junk).is_err());
        }
    }
}
