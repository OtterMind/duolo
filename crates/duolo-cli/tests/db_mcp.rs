use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::{json, Value};

#[test]
fn mcp_recovers_from_bad_messages_and_unavailable_broker() {
    let home = tempfile::tempdir().unwrap();
    let mut worker = Command::new(env!("CARGO_BIN_EXE_duolo"))
        .args(["db", "mcp"])
        .env("DUOLO_HOME", home.path())
        .env_remove("DUOLO_DB_SESSION")
        .env_remove("DUOLO_DB_PORT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = worker.stdin.take().unwrap();
    writeln!(input, "{{").unwrap();
    writeln!(input, "[]").unwrap();
    let frames = [
        json!({"method":"initialize","id":1,"params":{"protocolVersion":"2025-06-18"}}),
        json!({"method":"notifications/initialized"}),
        json!({"method":"tools/list","id":2}),
        json!({"method":"tools/call","id":3,"params":{"name":"db_list_connections","arguments":{}}}),
        json!({"method":"missing","id":4}),
        json!({"method":"ping","id":5}),
    ];
    for mut frame in frames {
        frame["jsonrpc"] = json!("2.0");
        writeln!(input, "{frame}").unwrap();
    }
    drop(input);
    let result = worker.wait_with_output().unwrap();
    assert!(result.status.success());
    let replies: Vec<Value> =
        String::from_utf8(result.stdout).unwrap().lines().map(|s| serde_json::from_str(s).unwrap()).collect();
    assert_eq!(replies.len(), 7);
    assert_eq!(replies[0]["error"]["code"], -32700);
    assert_eq!(replies[1]["error"]["code"], -32600);
    assert_eq!(replies[2]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(replies[3]["result"]["tools"].as_array().unwrap().len(), 4);
    assert_eq!(replies[4]["result"]["isError"], true);
    assert_eq!(replies[5]["error"]["code"], -32601);
    assert_eq!(replies[6], json!({"jsonrpc":"2.0","id":5,"result":{}}));
}

#[test]
fn disabling_database_hides_tools_in_an_existing_session_and_blocks_cli() {
    use std::io::{BufRead, BufReader};

    let home = tempfile::tempdir().unwrap();
    let cli = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_duolo")).args(args).env("DUOLO_HOME", home.path()).output().unwrap()
    };
    let mut worker = Command::new(env!("CARGO_BIN_EXE_duolo"))
        .args(["db", "mcp"])
        .env("DUOLO_HOME", home.path())
        .env_remove("DUOLO_DB_SESSION")
        .env_remove("DUOLO_DB_PORT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = worker.stdin.take().unwrap();
    let mut output = BufReader::new(worker.stdout.take().unwrap());
    let mut request = |method: &str, params: Value| {
        let frame = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
        writeln!(input, "{frame}").unwrap();
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).unwrap()["result"].clone()
    };
    assert_eq!(request("tools/list", json!({}))["tools"].as_array().unwrap().len(), 4);
    assert!(cli(&["plugin", "disable", "duolo.database"]).status.success());
    assert_eq!(request("tools/list", json!({}))["tools"], json!([]));
    let denied = request("tools/call", json!({"name":"db_list_connections","arguments":{}}));
    assert_eq!(denied["isError"], true);
    assert!(denied["content"][0]["text"].as_str().unwrap().contains("duolo.database"));
    let list = cli(&["db", "list"]);
    assert!(!list.status.success());
    assert!(String::from_utf8(list.stderr).unwrap().contains("duolo.database"));
    assert!(cli(&["plugin", "enable", "duolo.database"]).status.success());
    assert_eq!(request("tools/list", json!({}))["tools"].as_array().unwrap().len(), 4);
    drop(input);
    assert!(worker.wait().unwrap().success());
}
