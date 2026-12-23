// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! MeetCraft from the command line: the command list, a scheduled meeting as a calendar file, and
//! a live session driven by JSON lines (a person at a terminal, a script, or an agent).

use meetcraft_engine::{Session, Settings, Stage, commands};
use meetcraft_media::{AudioIn, AudioOut, MediaLink, VideoIn};
use meetcraft_net::{Host, random_u64};
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

const HELP: &str = "meetcraft-cli — MeetCraft from the command line

USAGE:
  meetcraft-cli commands [--json]          every command: id, label, parameters
  meetcraft-cli schedule --start WHEN [--minutes N] [--topic T] [--name N] [--email E]
                         [--attendee E]... [--server HOST:PORT] [--ics FILE]
                                           a meeting for later: its link, and a calendar file
                                           (.ics) that MailCraft or any calendar takes in
  meetcraft-cli session [--name N] [--server HOST:PORT] [--new | --join LINK] [--quiet]
                        [--audio off|mic|tone|listen] [--video camera|pattern]
                                           a live session. Each line on stdin is a command:
                                             chat.send {\"text\": \"hello\"}
                                             {\"command\": \"audio.toggle\"}
                                           each line on stdout is JSON: {\"result\": …}, {\"error\": …}
                                           or {\"notice\": …}. Ends when stdin ends (after leaving).
                                           --audio mic: this computer's microphone and speakers;
                                           tone: a 440 Hz tone instead of a microphone (default off).
  meetcraft-cli mcp [--name N] [--server HOST:PORT] [--audio off|mic|tone]
                                           an MCP server on stdin/stdout: an agent starts, joins
                                           and takes part in meetings (tools: commands, execute, state)
  meetcraft-cli help

WHEN is seconds since 1970, or 2027-01-15T15:00-05:00.";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        Some("commands") => list_commands(args.iter().any(|a| a == "--json")),
        Some("schedule") => schedule(&args[1..]),
        Some("session") => session(&args[1..], false),
        Some("mcp") => session(&args[1..], true),
        Some("help" | "-h" | "--help") | None => {
            println!("{HELP}");
            0
        }
        Some(other) => {
            eprintln!("meetcraft-cli: don't know `{other}` (see `meetcraft-cli help`)");
            2
        }
    };
    std::process::exit(code);
}

fn list_commands(as_json: bool) -> i32 {
    if as_json {
        let list: Vec<Value> =
            commands().iter().map(|c| json!({"id": c.id, "label": c.label, "group": c.group, "shortcut": c.shortcut, "params": c.params})).collect();
        println!("{}", serde_json::to_string_pretty(&list).unwrap_or_default());
    } else {
        for c in commands() {
            println!("{:<22} {:<26} {}", c.id, c.label, c.params);
        }
    }
    0
}

/// `--key value` pairs; a key given twice keeps every value.
fn options(args: &[String]) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let key = args[i].strip_prefix("--").ok_or_else(|| format!("don't know `{}`", args[i]))?;
        if matches!(key, "new" | "quiet") {
            out.push((key.to_string(), String::new()));
            i += 1;
        } else {
            let value = args.get(i + 1).ok_or_else(|| format!("--{key} needs a value"))?;
            out.push((key.to_string(), value.clone()));
            i += 2;
        }
    }
    Ok(out)
}

fn get<'a>(opts: &'a [(String, String)], key: &str) -> Option<&'a str> {
    opts.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

fn schedule(args: &[String]) -> i32 {
    let opts = match options(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("meetcraft-cli: {e}");
            return 2;
        }
    };
    let mut s = Session::new(Settings::default());
    let attendees: Vec<&str> = opts.iter().filter(|(k, _)| k == "attendee").map(|(_, v)| v.as_str()).collect();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let params = json!({
        "start": get(&opts, "start"), "minutes": get(&opts, "minutes").and_then(|m| m.parse::<u64>().ok()), "topic": get(&opts, "topic"),
        "name": get(&opts, "name").unwrap_or("MeetCraft"), "email": get(&opts, "email"), "server": get(&opts, "server"),
        "attendees": attendees, "seed": random_u64(), "now": now,
    });
    match s.run("meeting.schedule", &params) {
        Ok(mut out) => {
            if let Some(path) = get(&opts, "ics") {
                let ics = out["ics"].as_str().unwrap_or("").to_string();
                if let Err(e) = std::fs::write(path, ics) {
                    eprintln!("meetcraft-cli: {path}: {e}");
                    return 1;
                }
                out["ics"] = json!(path);
            }
            println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
            0
        }
        Err(e) => {
            eprintln!("meetcraft-cli: {e}");
            1
        }
    }
}

fn say(v: Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{v}");
    let _ = out.flush();
}

/// A line of stdin: `id {json}`, `id`, or `{"command": id, "params": {…}}`.
fn parse_line(line: &str) -> Result<(String, Value), String> {
    let line = line.trim();
    if line.starts_with('{') {
        let v: Value = serde_json::from_str(line).map_err(|e| format!("not JSON: {e}"))?;
        let id = v.get("command").and_then(Value::as_str).ok_or("`command` is needed")?.to_string();
        return Ok((id, v.get("params").cloned().unwrap_or(json!({}))));
    }
    match line.split_once(char::is_whitespace) {
        Some((id, rest)) => Ok((id.to_string(), serde_json::from_str(rest.trim()).map_err(|e| format!("parameters are not JSON: {e}"))?)),
        None => Ok((line.to_string(), json!({}))),
    }
}

fn session(args: &[String], mcp: bool) -> i32 {
    let opts = match options(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("meetcraft-cli: {e}");
            return 2;
        }
    };
    let mut settings = Settings { name: get(&opts, "name").unwrap_or("Guest").to_string(), ..Settings::default() };
    if let Some(server) = get(&opts, "server") {
        settings.server = server.to_string();
    }
    let quiet = get(&opts, "quiet").is_some() || mcp;
    let mut mcp_state = meetcraft_mcp::McpState::default();
    let mut s = Session::new(settings);
    let mut host = Host::new();
    let heard = std::sync::Arc::new(std::sync::Mutex::new(Vec::<f32>::new()));
    let mut media = match get(&opts, "audio").unwrap_or("off") {
        "off" => None,
        "mic" => Some(MediaLink::with_devices()),
        "tone" => Some(MediaLink::new(AudioIn::Tone(440.0), AudioOut::Null)),
        "listen" => Some(MediaLink::new(AudioIn::Silence, AudioOut::Capture(heard.clone()))),
        other => {
            eprintln!("meetcraft-cli: --audio is off, mic, tone or listen, not `{other}`");
            return 2;
        }
    };
    // A bot's face: colour bars instead of a camera (`video.start` turns it on).
    match (get(&opts, "video"), &mut media) {
        (Some("pattern"), Some(m)) => m.camera_override = Some(VideoIn::Pattern),
        (Some("pattern"), None) => {
            let mut m = MediaLink::new(AudioIn::Silence, AudioOut::Null);
            m.camera_override = Some(VideoIn::Pattern);
            media = Some(m);
        }
        (Some("camera"), None) => media = Some(MediaLink::new(AudioIn::Silence, AudioOut::Null)),
        _ => {}
    }
    let first = if get(&opts, "new").is_some() {
        Some(("meeting.new", json!({})))
    } else {
        get(&opts, "join").map(|link| ("meeting.join", json!({"link": link})))
    };
    if let Some((id, params)) = first
        && let Err(e) = s.run(id, &params)
    {
        say(json!({"error": e.to_string(), "command": id}));
        return 1;
    }
    let lines = stdin_lines();
    let mut seen_notices = 0;
    let mut input_open = true;
    let mut queue: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    let mut ended_at: Option<Instant> = None;
    loop {
        host.pump(&mut s);
        if let Some(m) = &mut media {
            m.pump(&mut s);
            host.pump(&mut s);
        }
        s.tick();
        if !quiet {
            for n in s.notices.iter().skip(seen_notices) {
                say(json!({"notice": n}));
            }
        }
        seen_notices = s.notices.len();
        loop {
            match lines.try_recv() {
                Ok(l) => queue.push_back(l),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    input_open = false;
                    break;
                }
            }
        }
        if mcp {
            // An agent's requests are answered at once; it follows the meeting through `state`.
            while let Some(line) = queue.pop_front() {
                if let Some(answer) = meetcraft_mcp::handle(&mut s, &mut mcp_state, &line) {
                    let mut out = std::io::stdout().lock();
                    let _ = writeln!(out, "{answer}");
                    let _ = out.flush();
                }
                host.pump(&mut s);
            }
        }
        // While connecting or waiting to be let in, commands wait too (but leaving goes through).
        let settled = !matches!(s.stage, Stage::Connecting) && s.requests.is_empty();
        while settled && let Some(line) = queue.pop_front() {
            if line.trim().is_empty() || line.trim_start().starts_with('#') {
                continue;
            }
            match parse_line(&line) {
                Ok((id, _)) if id == "wait" => {
                    // `wait`: give the others a moment (scripts use it between steps).
                    let until = Instant::now() + Duration::from_millis(300);
                    while Instant::now() < until {
                        host.pump(&mut s);
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
                Ok((id, _)) if id == "video.seen" => {
                    // The host's own: the pictures arriving now.
                    let frames: Vec<Value> = media
                        .as_ref()
                        .map(|m| m.frames(&s))
                        .unwrap_or_default()
                        .iter()
                        .map(|f| json!({"who": f.who, "screen": f.screen, "width": f.frame.width, "height": f.frame.height, "pictures": f.frame.seq}))
                        .collect();
                    say(json!({"result": frames, "command": id}));
                }
                Ok((id, _)) if id == "audio.heard" => {
                    // The host's own (with --audio listen): how loud the last second was, 0 to 1.
                    let pcm = heard.lock().unwrap_or_else(|e| e.into_inner());
                    let last = pcm.get(pcm.len().saturating_sub(48_000)..).unwrap_or(&[]);
                    let rms = if last.is_empty() { 0.0 } else { (last.iter().map(|x| x * x).sum::<f32>() / last.len() as f32).sqrt() };
                    say(json!({"result": {"rms": rms, "samples": last.len()}, "command": id}));
                }
                Ok((id, _)) if id == "audio.level" => {
                    // The host's own: how loud the microphone is (dB below full scale; 127 is silence).
                    say(
                        json!({"result": {"mic_level": media.as_ref().and_then(MediaLink::mic_level), "connected": media.as_ref().is_some_and(|m| m.connected)}, "command": id}),
                    );
                }
                Ok((id, params)) => match s.run(&id, &params) {
                    Ok(result) => say(json!({"result": result, "command": id})),
                    Err(e) => say(json!({"error": e.to_string(), "command": id})),
                },
                Err(e) => say(json!({"error": e})),
            }
            host.pump(&mut s);
            if matches!(s.stage, Stage::Connecting) {
                break;
            }
        }
        if !input_open && queue.is_empty() {
            // Stdin ended: leave politely, give the goodbye a moment to go out, and stop.
            match ended_at {
                None => {
                    if s.stage != Stage::Idle {
                        let _ = s.run("meeting.leave", &json!({}));
                    }
                    ended_at = Some(Instant::now());
                }
                Some(t) if t.elapsed() > Duration::from_millis(250) => return 0,
                Some(_) => {}
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn stdin_lines() -> Receiver<String> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(l) = line else { break };
            if tx.send(l).is_err() {
                break;
            }
        }
    });
    rx
}
