// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The control channel: JSON lines on a localhost port, each running one command in the open
//! window: `{"key":"…","command":"chat.send","params":{"text":"hello"}}`. Every request needs
//! the key written to `<config>/meetcraft/control-key.<port>` (readable by its owner only), so
//! that another user of this computer can't drive the window.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::mpsc::{Receiver, Sender, channel};

pub struct Request {
    pub command: String,
    pub params: Value,
    pub reply: Sender<Value>,
}

/// Listen on `127.0.0.1:port`; requests arrive on the returned channel.
pub fn start(port: u16, config_dir: &std::path::Path, ctx_wake: impl Fn() + Send + 'static) -> Result<Receiver<Request>, String> {
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("control port {port}: {e}"))?;
    let key = format!("{:016x}{:016x}", meetcraft_net::random_u64(), meetcraft_net::random_u64());
    std::fs::create_dir_all(config_dir).map_err(|e| e.to_string())?;
    let path = config_dir.join(format!("control-key.{port}"));
    {
        use std::os::unix::fs::OpenOptionsExt;
        let _ = std::fs::remove_file(&path);
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path).map_err(|e| e.to_string())?;
        f.write_all(key.as_bytes()).map_err(|e| e.to_string())?;
    }
    let (tx, rx) = channel::<Request>();
    std::thread::Builder::new()
        .name("meetcraft-control".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let Ok(mut out) = stream.try_clone() else { continue };
                let reader = BufReader::new(stream);
                for line in reader.lines() {
                    let Ok(line) = line else { break };
                    if line.len() > 64 * 1024 {
                        break;
                    }
                    let answer = match serde_json::from_str::<Value>(&line) {
                        Ok(v) if v.get("key").and_then(Value::as_str) == Some(key.as_str()) => match v.get("command").and_then(Value::as_str) {
                            Some(command) => {
                                let (reply, got) = channel();
                                if tx
                                    .send(Request { command: command.to_string(), params: v.get("params").cloned().unwrap_or(json!({})), reply })
                                    .is_err()
                                {
                                    return;
                                }
                                ctx_wake();
                                got.recv_timeout(std::time::Duration::from_secs(5)).unwrap_or(json!({"error": "The window didn't answer."}))
                            }
                            None => json!({"error": "`command` is needed."}),
                        },
                        Ok(_) => json!({"error": "The key is missing or wrong."}),
                        Err(_) => json!({"error": "Not JSON."}),
                    };
                    if writeln!(out, "{answer}").is_err() {
                        break;
                    }
                }
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(rx)
}
