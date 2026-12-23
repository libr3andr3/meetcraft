// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! MeetCraft as an MCP server (Model Context Protocol, JSON-RPC 2.0 over lines). An agent sees
//! three tools: `commands` (what can be done), `execute` (do it) and `state` (where things
//! stand, and what happened since it last asked). The host owns stdin, stdout and the meeting's
//! connection; `handle` only turns one request into one answer.

use meetcraft_engine::{Session, commands};
use serde_json::{Value, json};

pub const PROTOCOL: &str = "2025-06-18";

/// What an agent has already been told.
#[derive(Default)]
pub struct McpState {
    seen_notices: usize,
}

fn tools() -> Value {
    json!([
        {
            "name": "commands",
            "description": "List every MeetCraft command: id, label, group, parameters, and whether it is available right now.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        },
        {
            "name": "execute",
            "description": "Run one MeetCraft command by id (see `commands`), e.g. meeting.new, meeting.join {link}, chat.send {text}, audio.toggle, hand.raise, host.muteAll, meeting.leave. Joining and starting take a moment: call `state` to see when you are in.",
            "inputSchema": {"type": "object", "properties": {"command": {"type": "string"}, "params": {"type": "object"}}, "required": ["command"], "additionalProperties": false}
        },
        {
            "name": "state",
            "description": "Where things stand: the stage (idle, connecting, waiting, in_meeting), the meeting, its participants, and what happened since the last call (people joining and leaving, chat, the host's requests).",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        }
    ])
}

fn text_result(value: &Value, is_error: bool) -> Value {
    json!({"content": [{"type": "text", "text": value.to_string()}], "isError": is_error})
}

fn call(session: &mut Session, state: &mut McpState, name: &str, args: &Value) -> Value {
    match name {
        "commands" => {
            let list: Vec<Value> = commands()
                .iter()
                .map(|c| json!({"id": c.id, "label": c.label, "group": c.group, "params": c.params, "available": (c.enabled)(session)}))
                .collect();
            text_result(&json!(list), false)
        }
        "execute" => {
            let Some(id) = args.get("command").and_then(Value::as_str) else { return text_result(&json!({"error": "`command` is needed"}), true) };
            match session.run(id, args.get("params").unwrap_or(&json!({}))) {
                Ok(v) => text_result(&json!({"ok": true, "result": v}), false),
                Err(e) => text_result(&json!({"error": e.to_string()}), true),
            }
        }
        "state" => {
            if session.notices.len() < state.seen_notices {
                state.seen_notices = 0;
            }
            let news: Vec<&meetcraft_engine::Notice> = session.notices.iter().skip(state.seen_notices).collect();
            let out = json!({
                "stage": session.stage,
                "me": session.me,
                "meeting": session.meeting.as_ref().map(|m| json!({"id": m.id, "topic": m.topic, "locked": m.locked, "waiting_room": m.waiting_room, "participants": m.participants, "waiting": m.waiting, "chat_messages": m.chat.len()})),
                "link": session.link.as_ref().filter(|_| session.meeting.is_some()).map(|l| l.to_url()),
                "asked_to_unmute": session.asked_to_unmute.is_some(),
                "since_last_call": news,
            });
            state.seen_notices = session.notices.len();
            text_result(&out, false)
        }
        _ => text_result(&json!({"error": format!("no such tool: {name}")}), true),
    }
}

/// One line from the agent; the line to answer with, when the request wants an answer.
pub fn handle(session: &mut Session, state: &mut McpState, line: &str) -> Option<String> {
    let Ok(req) = serde_json::from_str::<Value>(line) else {
        return Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "Parse error"}}).to_string());
    };
    let id = req.get("id").cloned();
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or(json!({}));
    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": PROTOCOL,
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "meetcraft", "version": env!("CARGO_PKG_VERSION")},
            "instructions": "MeetCraft: meetings. Use `commands` to see what can be done, `execute` to do it, `state` to follow the meeting."
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools()})),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            Ok(call(session, state, name, params.get("arguments").unwrap_or(&json!({}))))
        }
        _ => Err(json!({"code": -32601, "message": format!("Method not found: {method}")})),
    };
    // A notification has no id and gets no answer.
    let id = id?;
    Some(
        match result {
            Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
            Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": e}),
        }
        .to_string(),
    )
}
