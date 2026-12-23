// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use meetcraft_engine::{Session, Settings};
use meetcraft_mcp::{McpState, handle};
use serde_json::{Value, json};

fn ask(s: &mut Session, st: &mut McpState, req: Value) -> Value {
    serde_json::from_str(&handle(s, st, &req.to_string()).expect("an answer")).unwrap()
}

fn tool_text(v: &Value) -> Value {
    serde_json::from_str(v["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[test]
fn an_agent_finds_and_runs_commands() {
    let mut s = Session::new(Settings { name: "Agent".into(), ..Settings::default() });
    let mut st = McpState::default();
    let init = ask(&mut s, &mut st, json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}));
    assert_eq!(init["result"]["serverInfo"]["name"], "meetcraft");
    assert!(handle(&mut s, &mut st, &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string()).is_none());
    let tools = ask(&mut s, &mut st, json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
    assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 3);

    let list =
        tool_text(&ask(&mut s, &mut st, json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "commands", "arguments": {}}})));
    let find = |id: &str| list.as_array().unwrap().iter().find(|c| c["id"] == id).unwrap().clone();
    assert_eq!(find("meeting.new")["available"], true);
    assert_eq!(find("chat.send")["available"], false);

    let run = ask(
        &mut s,
        &mut st,
        json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "execute", "arguments": {"command": "meeting.new", "params": {"topic": "Stand-up"}}}}),
    );
    assert_eq!(run["result"]["isError"], false);
    assert_eq!(s.requests.len(), 1, "the host is asked to connect");
    let state = tool_text(&ask(&mut s, &mut st, json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "state"}})));
    assert_eq!(state["stage"]["stage"], "connecting");

    let bad = ask(
        &mut s,
        &mut st,
        json!({"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {"name": "execute", "arguments": {"command": "chat.send", "params": {"text": "hi"}}}}),
    );
    assert_eq!(bad["result"]["isError"], true);
    assert_eq!(ask(&mut s, &mut st, json!({"jsonrpc": "2.0", "id": 7, "method": "nope"}))["error"]["code"], -32601);
    assert_eq!(serde_json::from_str::<Value>(&handle(&mut s, &mut st, "{not json").unwrap()).unwrap()["error"]["code"], -32700);
}
