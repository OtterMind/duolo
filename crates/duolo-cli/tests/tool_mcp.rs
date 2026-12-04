//! Duolo's MCP bridge (`duolo tool mcp <plugin>`) and `duolo tool`, against a stand-in for the desktop app's
//! tool port.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

/// Answers tool requests like the desktop app: lists one tool, runs it, refuses an unknown session. Keeps
/// what it was asked.
fn broker() -> (u16, Arc<Mutex<Vec<Value>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for socket in listener.incoming().map_while(Result::ok) {
            let mut line = String::new();
            BufReader::new(&socket).read_line(&mut line).unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            log.lock().unwrap().push(req.clone());
            let reply = if req["session"] != "s1" {
                json!({ "error": "Only the agent of a Duolo task can use plugin tools." })
            } else if req["tool"].is_null() {
                json!({ "data": [{ "plugin": "acme.keys", "name": "keys_get", "description": "Read a key.",
                    "inputSchema": { "type": "object" } }] })
            } else if req["arguments"]["key"] == "a" {
                json!({ "data": { "value": 1 } })
            } else {
                json!({ "error": "This task may not read b." })
            };
            writeln!(&socket, "{reply}").unwrap();
        }
    });
    (port, seen)
}

fn duolo(port: Option<u16>, session: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_duolo"));
    cmd.env_remove("DUOLO_TOOLS_PORT").env("DUOLO_TOOLS_SESSION", session);
    if let Some(port) = port {
        cmd.env("DUOLO_TOOLS_PORT", port.to_string());
    }
    cmd
}

fn exchange(mut cmd: Command, lines: &[String]) -> Vec<Value> {
    let mut worker =
        cmd.args(["tool", "mcp", "acme.keys"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = worker.stdin.take().unwrap();
    for line in lines {
        writeln!(input, "{line}").unwrap();
    }
    drop(input);
    let result = worker.wait_with_output().unwrap();
    assert!(result.status.success());
    String::from_utf8(result.stdout).unwrap().lines().map(|s| serde_json::from_str(s).unwrap()).collect()
}

fn frame(mut message: Value) -> String {
    message["jsonrpc"] = json!("2.0");
    message.to_string()
}

#[test]
fn mcp_recovers_from_bad_messages_and_a_missing_app() {
    let lines = [
        "{".to_string(),
        "[]".to_string(),
        frame(json!({"method":"initialize","id":1,"params":{"protocolVersion":"2025-06-18"}})),
        frame(json!({"method":"notifications/initialized"})),
        frame(json!({"method":"tools/list","id":2})),
        frame(json!({"method":"tools/call","id":3,"params":{"name":"keys_get","arguments":{}}})),
        frame(json!({"method":"missing","id":4})),
        frame(json!({"method":"ping","id":5})),
    ];
    let replies = exchange(duolo(None, "s1"), &lines);
    assert_eq!(replies.len(), 7);
    assert_eq!(replies[0]["error"]["code"], -32700);
    assert_eq!(replies[1]["error"]["code"], -32600);
    assert_eq!(replies[2]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(replies[2]["result"]["serverInfo"]["name"], "acme_keys");
    assert_eq!(replies[3]["result"]["tools"], json!([]), "no app, no tools, but a working server");
    assert_eq!(replies[4]["result"]["isError"], true);
    assert_eq!(replies[5]["error"]["code"], -32601);
    assert_eq!(replies[6], json!({"jsonrpc":"2.0","id":5,"result":{}}));
}

#[test]
fn mcp_lists_and_calls_through_the_app() {
    let (port, seen) = broker();
    let lines = [
        frame(json!({"method":"tools/list","id":1})),
        frame(json!({"method":"tools/call","id":2,"params":{"name":"keys_get","arguments":{"key":"a"}}})),
        frame(json!({"method":"tools/call","id":3,"params":{"name":"keys_get","arguments":{"key":"b"}}})),
    ];
    let replies = exchange(duolo(Some(port), "s1"), &lines);
    let tools = &replies[0]["result"]["tools"];
    assert_eq!(
        tools,
        &json!([{ "name": "keys_get", "description": "Read a key.", "inputSchema": { "type": "object" } }])
    );
    assert_eq!(replies[1]["result"], json!({"isError": false, "content": [{"type": "text", "text": "{\"value\":1}"}]}));
    assert_eq!(replies[2]["result"]["isError"], true);
    assert_eq!(replies[2]["result"]["content"][0]["text"], "This task may not read b.");
    let seen = seen.lock().unwrap();
    assert!(seen.iter().all(|req| req["session"] == "s1" && req["plugin"] == "acme.keys"), "{seen:?}");
    assert_eq!(seen[1]["tool"], "keys_get");
}

#[test]
fn the_command_line_reaches_the_same_tools() {
    let (port, _) = broker();
    let ls = duolo(Some(port), "s1").args(["tool", "ls"]).output().unwrap();
    assert!(ls.status.success());
    assert!(String::from_utf8(ls.stdout).unwrap().contains("keys_get"));
    let call = duolo(Some(port), "s1").args(["tool", "call", "keys_get", r#"{"key":"a"}"#]).output().unwrap();
    assert!(call.status.success());
    assert_eq!(serde_json::from_slice::<Value>(&call.stdout).unwrap(), json!({ "value": 1 }));
    let refused = duolo(Some(port), "stale").args(["tool", "ls"]).output().unwrap();
    assert!(!refused.status.success());
    assert!(String::from_utf8(refused.stderr).unwrap().contains("Only the agent of a Duolo task"));
    let outside = duolo(None, "s1").args(["tool", "ls"]).output().unwrap();
    assert!(!outside.status.success(), "outside a task there is no port");
}
