// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The MeetCraft server: meetings for whoever can reach it. Self-hosted; it keeps nothing on disk.

use meetcraft_media::Sfu;
use meetcraft_net::{MediaHook, NoMedia, Web, WebTls, self_signed, serve_with_web};
use meetcraft_proto::Limits;
use std::sync::Arc;

struct Stderr;

impl log::Log for Stderr {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, record: &log::Record) {
        eprintln!("[{}] {}", record.level(), record.args());
    }
    fn flush(&self) {}
}

static LOGGER: Stderr = Stderr;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut bind = "127.0.0.1:7400".to_string();
    let mut name = "MeetCraft".to_string();
    let mut limits = Limits::default();
    let (mut media_port, mut public_ip, mut no_media) = (7401u16, None::<std::net::IpAddr>, false);
    let mut web_port = 7443u16;
    let mut public_url = None::<String>;
    let (mut neighbour_name, mut neighbour_port) = (None::<String>, 7402u16);
    let mut i = 0;
    while i < args.len() {
        let value = args.get(i + 1).cloned();
        match (args[i].as_str(), value) {
            ("--bind", Some(v)) => bind = v,
            ("--name", Some(v)) => name = v,
            ("--max-meetings", Some(v)) => limits.max_meetings = v.parse().unwrap_or(limits.max_meetings),
            ("--max-participants", Some(v)) => limits.max_participants = v.parse().unwrap_or(limits.max_participants),
            ("--web-port", Some(v)) => web_port = v.parse().unwrap_or(web_port),
            ("--public-url", Some(v)) => {
                let v = v.trim_end_matches('/').to_string();
                let host = v.strip_prefix("https://").unwrap_or("");
                if host.is_empty() || !host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':')) {
                    eprintln!("meetcraft-server: `{v}` is not an address like https://meet.example.org");
                    std::process::exit(2);
                }
                public_url = Some(v);
            }
            ("--neighbour-name", Some(v)) if v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-')) => neighbour_name = Some(v),
            ("--neighbour-port", Some(v)) => neighbour_port = v.parse().unwrap_or(neighbour_port),
            ("--media-port", Some(v)) => media_port = v.parse().unwrap_or(media_port),
            ("--public-ip", Some(v)) => match v.parse() {
                Ok(ip) => public_ip = Some(ip),
                Err(_) => {
                    eprintln!("meetcraft-server: `{v}` is not an IP address");
                    std::process::exit(2);
                }
            },
            ("--no-media", _) => {
                no_media = true;
                i += 1;
                continue;
            }
            ("-h" | "--help", _) => {
                println!(
                    "meetcraft-server — meetings for whoever can reach it\n\nUSAGE:\n  meetcraft-server [--bind ADDR:PORT] [--media-port PORT] [--web-port PORT] [--public-ip IP] [--public-url URL] [--no-media]\n                   [--name NAME] [--max-meetings N] [--max-participants N]\n\nBy default it listens on 127.0.0.1:7400 (signalling, TCP) and on UDP 7401 of the same address\n(audio, encrypted end to server by WebRTC). --public-ip is the address clients reach the media\nport at, when it is not the one bound. Browsers join on https port 7443 (--web-port, 0 to turn\nit off) with a certificate the server signs for itself: they warn about it once. \n\nOn the internet: --public-url https://meet.example.org --public-ip IP, with a TLS proxy for that\nname passing on to the signalling port (it must set X-Forwarded-For) and UDP --media-port of that\nIP relayed here. People from outside join meetings and can't start them; whoever comes straight\nto the signalling port can do both, unencrypted: keep that port on a private network.\n\n--neighbour-name NAME opens a door (--neighbour-port, 7402) for calls through the neighbour network,\nwhose people join meetings and can't start them. `meetcraft-node host` sets this up by itself."
                );
                return;
            }
            (other, _) => {
                eprintln!("meetcraft-server: don't know `{other}` (see --help)");
                std::process::exit(2);
            }
        }
        i += 2;
    }
    let _ = log::set_logger(&LOGGER);
    log::set_max_level(log::LevelFilter::Info);
    let bind_ip = bind.rsplit_once(':').map(|(ip, _)| ip.trim_matches(['[', ']'])).and_then(|ip| ip.parse::<std::net::IpAddr>().ok());
    let media: Arc<dyn MediaHook> = if no_media {
        Arc::new(NoMedia)
    } else {
        // The address clients send audio to: the one given, else the one bound, else (bound to
        // every address) the one this computer reaches the world from.
        let ip = public_ip.or(bind_ip.filter(|ip| !ip.is_unspecified())).or_else(|| {
            let probe = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
            probe.connect("192.0.2.1:9").ok()?;
            probe.local_addr().ok().map(|a| a.ip())
        });
        let Some(ip) = ip else {
            eprintln!("meetcraft-server: can't tell which address clients reach; pass --public-ip");
            std::process::exit(1);
        };
        let media_bind = std::net::SocketAddr::new(bind_ip.unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED)), media_port);
        match Sfu::start(&media_bind.to_string(), ip) {
            Ok(sfu) => {
                println!("Media (UDP) on {}", sfu.addr);
                Arc::new(sfu)
            }
            Err(e) => {
                eprintln!("meetcraft-server: {e}");
                std::process::exit(1);
            }
        }
    };
    // The door for browsers, on the address people reach this server at.
    let reach = public_ip.or(bind_ip.filter(|ip| !ip.is_unspecified())).or_else(|| {
        let probe = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
        probe.connect("192.0.2.1:9").ok()?;
        probe.local_addr().ok().map(|a| a.ip())
    });
    if public_url.is_some() && public_ip.is_none() && !no_media {
        eprintln!("meetcraft-server: --public-url needs --public-ip, the address media is sent to from outside");
        std::process::exit(2);
    }
    let page = include_str!("../web/guest.html");
    let web = match (web_port, reach) {
        _ if public_url.is_some() => public_url.map(|base_url| Web { base_url, page, tls: WebTls::Proxy }),
        (0, _) | (_, None) => None,
        (port, Some(ip)) => match certificate(ip) {
            Ok((cert_der, key_der)) => {
                let host = if ip.is_ipv6() { format!("[{ip}]") } else { ip.to_string() };
                let web_bind = std::net::SocketAddr::new(bind_ip.unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED)), port);
                Some(Web { base_url: format!("https://{host}:{port}"), page, tls: WebTls::Own { bind: web_bind.to_string(), cert_der, key_der } })
            }
            Err(e) => {
                eprintln!("meetcraft-server: no certificate, so no door for browsers: {e}");
                None
            }
        },
    };
    if let Some(w) = &web {
        println!("Browsers join at {}", w.base_url);
    }
    match serve_with_web(&bind, &name, limits, media, web) {
        Ok(handle) => {
            println!("MeetCraft server “{name}” on {}", handle.addr);
            if let Some(n) = neighbour_name {
                let door = std::net::SocketAddr::new(handle.addr.ip(), neighbour_port);
                match handle.open_to_neighbours(&door.to_string(), &format!("yaya://{n}")) {
                    Ok(a) => println!("Neighbours come in at {a}"),
                    Err(e) => {
                        eprintln!("meetcraft-server: {e}");
                        std::process::exit(1);
                    }
                }
            }
            loop {
                std::thread::park();
            }
        }
        Err(e) => {
            eprintln!("meetcraft-server: {e}");
            std::process::exit(1);
        }
    }
}

/// The certificate for `ip`, kept between runs so that a browser's "trust it" keeps holding:
/// `<state>/meetcraft/server-<ip>.{cert,key}.der`, made when missing.
fn certificate(ip: std::net::IpAddr) -> Result<(Vec<u8>, Vec<u8>), String> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join("meetcraft");
    let name: String = ip.to_string().chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' { c } else { '-' }).collect();
    let (cert_path, key_path) = (base.join(format!("server-{name}.cert.der")), base.join(format!("server-{name}.key.der")));
    if let (Ok(cert), Ok(key)) = (std::fs::read(&cert_path), std::fs::read(&key_path)) {
        return Ok((cert, key));
    }
    let (cert, key) = self_signed(vec![ip.to_string(), "localhost".to_string()])?;
    std::fs::create_dir_all(&base).map_err(|e| e.to_string())?;
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let _ = std::fs::remove_file(&key_path);
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&key_path).map_err(|e| e.to_string())?;
        f.write_all(&key).map_err(|e| e.to_string())?;
    }
    std::fs::write(&cert_path, &cert).map_err(|e| e.to_string())?;
    Ok((cert, key))
}
