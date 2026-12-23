//! Two real writer sessions on the same tool listener, with a small test plugin.
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

use duolo_core::tools::{PORT_ENV, SESSION_ENV};
use duolo_core::{AgentKind, AgentRole, Command, CommandResult, Paths, Settings, TaskEvent, TaskId};
use duolo_engine::{Engine, TaskOptions};
use duolo_host::{tools, Runtime};
use duolo_plugin_api::protocol::{ErrorCode, InitializeResult, ToolCallParams};
use duolo_plugin_api::{HostApi, NativeEntry, NativePlugin, Overview, PluginError};
use duolo_plugin_host::{Desk, Host, HostOptions};
use serde_json::{json, Value};

struct Keys;

impl Desk for Keys {
    fn overview(&self) -> Overview {
        Overview::default()
    }
    fn events_since(&self, _: TaskId, _: u64) -> Vec<TaskEvent> {
        vec![]
    }
    fn execute(&self, _: &str, _: Command) -> CommandResult {
        unreachable!()
    }
    fn notify(&self, _: &str, _: &str, _: Option<TaskId>) {}
}

impl NativePlugin for Keys {
    fn activate(&mut self, _: Arc<dyn HostApi>) -> Result<InitializeResult, PluginError> {
        Ok(InitializeResult::default())
    }

    fn tool(&mut self, params: ToolCallParams) -> Result<Value, PluginError> {
        if !params.grants.contains_key("c1") {
            return Err(PluginError::new(ErrorCode::CommandFailed, "No grant"));
        }
        Ok(json!({"task":params.task, "key":params.arguments["key"]}))
    }
}

const MANIFEST: &str = r#"schema = 1
id = "acme.keys"
name = "Keys"
version = "1.0.0"
execution = "program"
capabilities = ["grants:own"]
[[contributes.agent_tools]]
name = "keys_get"
description = "Read a key."
input_schema = { type = "object" }
[[contributes.grants]]
kind = "connection"
levels = ["read"]
"#;

/// Run this test binary as the agent, so the test gets only credentials passed to a live writer.
#[test]
fn writer() {
    if std::env::var_os("DUOLO_TEST_WRITER").is_none() {
        return;
    }
    let env = |key| std::env::var(key).unwrap();
    let port = env(PORT_ENV);
    if std::env::var("DUOLO_MCP_STDIO").as_deref() != Ok("1") {
        let url = json!(format!("http://127.0.0.1:{port}/mcp/acme.keys")).to_string();
        assert!(std::env::args().any(|arg| arg == url));
    }
    #[cfg(unix)]
    std::io::stdout().write_all(b"\x1b[?2004hReady> \x1b]7501;state=idle\x1b\\").unwrap();
    let file = std::path::PathBuf::from(env("DUOLO_TASK_ID"));
    let pending = file.with_extension("tmp");
    fs::write(&pending, format!("{port} {}", env(SESSION_ENV))).unwrap();
    fs::rename(pending, file).unwrap();
    std::thread::sleep(Duration::from_secs(60));
}

fn exchange(port: u16, request: &str) -> String {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
    socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    socket.write_all(request.as_bytes()).unwrap();
    let mut reply = String::new();
    socket.read_to_string(&mut reply).unwrap();
    reply
}

#[test]
fn shared_mcp_checks_the_live_writer_and_current_grants_on_every_request() {
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::at(temp.path().join("home"));
    let fake = paths.root().join("agents/fake");
    fs::create_dir_all(&fake).unwrap();
    let exe = std::env::current_exe().unwrap();
    fs::write(
        fake.join("agent.toml"),
        format!(
            r#"schema = 1
id = "fake"
name = "Fake"
command = {:?}
[start]
args = ["writer", "--exact"]
mcp_http_args = ["--skip", "{{url_json}}"]
env = {{ DUOLO_TEST_WRITER = "1" }}
"#,
            exe.display().to_string()
        ),
    )
    .unwrap();
    let entry = NativeEntry {
        id: "acme.keys".into(),
        manifest: Some(MANIFEST),
        make: Arc::new(|| Box::new(Keys)),
        own_process: false,
    };
    let options = HostOptions { schedules: false, natives: vec![entry], ..HostOptions::default() };
    let mut engine = Engine::open(paths.clone()).unwrap();
    let folder = temp.path().join("project");
    fs::create_dir(&folder).unwrap();
    let project = engine.add_project(&folder).unwrap();
    engine.set_hook_program(exe);
    engine.set_tool_plugins(|| vec!["acme.keys".into()]);
    let runtime = Arc::new(Runtime::new(engine, &Settings::default()));
    let host = Host::start(paths, Arc::new(Keys), options);
    runtime.plugins.set(host.clone()).unwrap();
    tools::listen(&runtime).unwrap();

    let start = || {
        let mut engine = runtime.engine();
        let opts = TaskOptions { writer: Some(AgentKind("fake".into())), ..Default::default() };
        let id = engine.create_task_with(&project, "", &opts).unwrap();
        let task = engine.state().task(id).unwrap();
        let key = task.key(task.agent_with_role(AgentRole::Writer).unwrap().id);
        engine.start_agent(key).unwrap();
        drop(engine);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(s) = fs::read_to_string(folder.join(id.to_string())) {
                if let Some((port, token)) = s.split_once(' ') {
                    return (key, port.parse::<u16>().unwrap(), token.to_owned());
                }
            }
            assert!(Instant::now() < deadline, "writer did not start");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let (a, port, first) = start();
    let (b, other, second) = start();
    assert_eq!(port, other);
    assert_ne!(first, second);
    let endpoint = |server: &str, auth: &str, extra: &str, body: Value| {
        let body = body.to_string();
        let request = format!(
            "POST /mcp/{server} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: {auth}\r\n\
             {extra}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let reply = exchange(port, &request);
        let (head, data) = reply.split_once("\r\n\r\n").unwrap();
        let status = head.split_whitespace().nth(1).unwrap().parse::<u16>().unwrap();
        (status, if data.is_empty() { Value::Null } else { serde_json::from_str(data).unwrap() })
    };
    let with_auth = |auth: &str, extra: &str, body: Value| endpoint("acme.keys", auth, extra, body);
    let post = |token: &str, extra: &str, body: Value| with_auth(&format!("Bearer {token}"), extra, body);
    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize"});
    let raw = |method: &str, path: &str| {
        exchange(
            port,
            &format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\n\r\n"),
        )
    };
    assert!(raw("GET", "/mcp/acme.keys").starts_with("HTTP/1.1 405"));
    assert!(raw("POST", "/mcp/../keys").starts_with("HTTP/1.1 404"));
    assert!(raw("POST", "/mcp/acme.keys").starts_with("HTTP/1.1 401"));
    assert_eq!(post("unknown", "", init.clone()).0, 401);
    let changed = first.to_ascii_uppercase();
    if changed != first {
        assert_eq!(post(&changed, "", init.clone()).0, 401);
    }
    for scheme in ["bearer", "BEARER", "BeArEr  "] {
        assert_eq!(with_auth(&format!("{scheme} {first}"), "", init.clone()).0, 200, "{scheme}");
    }
    for auth in
        ["Bearer".to_owned(), format!("Basic {first}"), format!("Bearer{first}"), format!("Bearer {first} extra")]
    {
        assert_eq!(with_auth(&auth, "", init.clone()).0, 401);
    }
    assert_eq!(post(&first, "Host: example.org\r\n", init.clone()).0, 400);
    assert_eq!(post(&first, "Transfer-Encoding: chunked\r\n", init.clone()).0, 400);
    assert_eq!(post(&first, "Origin: https://example.org\r\n", init.clone()).0, 403);
    assert_eq!(post(&first, "Content-Length: 0\r\n", init.clone()).0, 400);
    assert_eq!(post(&first, "", init).1["result"]["serverInfo"]["name"], "acme_keys");
    assert_eq!(post(&first, "", json!({"jsonrpc":"2.0","method":"notifications/initialized"})), (202, Value::Null));
    let list = json!({"jsonrpc":"2.0","id":2,"method":"tools/list"});
    assert_eq!(post(&first, "", list.clone()).1["result"]["tools"][0]["name"], "keys_get");
    let call = |token: &str| {
        let params = json!({"name":"keys_get","arguments":{"key":"k"}});
        let (status, reply) = post(token, "", json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":params}));
        assert_eq!(status, 200);
        reply["result"].clone()
    };
    #[cfg(unix)]
    {
        let session = runtime.engine().session_id(a).unwrap();
        let value = json!({"alias":"file:example.txt\r\n","data":{"file":"never-echo-this"}});
        assert!(runtime.engine().insert_context(a, session + 1, vec![value.clone()]).is_err());
        let deadline = Instant::now() + Duration::from_secs(5);
        while runtime.engine().insert_context(a, session, vec![value.clone()]).is_err() {
            assert!(Instant::now() < deadline, "writer never became ready");
            std::thread::sleep(Duration::from_millis(30));
        }
        let token = loop {
            let screen = runtime.engine().session(a).unwrap().with_screen(|s| s.contents());
            assert!(!screen.contains("never-echo-this"));
            if let Some((_, suffix)) = screen.split_once("@file:example.txt~") {
                let id = suffix.chars().take_while(|c| c.is_ascii_hexdigit()).collect::<String>();
                if id.len() == 20 {
                    break format!("@file:example.txt~{id}");
                }
            }
            assert!(Instant::now() < deadline, "no token: {screen:?}");
            std::thread::sleep(Duration::from_millis(20));
        };
        let read = |session: &str| {
            let params = json!({"name":"resolve_context","arguments":{"reference":token}});
            endpoint(
                "duolo_context",
                &format!("Bearer {session}"),
                "",
                json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":params}),
            )
            .1
        };
        assert_eq!(read(&second)["result"]["isError"], true);
        assert_eq!(read(&first)["result"]["content"][0]["text"], value.to_string());
        let request = json!({"session":first,"tool":"resolve_context","arguments":{"reference":token}});
        let reply: Value = serde_json::from_str(&exchange(port, &format!("{request}\n"))).unwrap();
        assert_eq!(reply["data"], value);
    }
    let grant =
        |task, level| runtime.engine().set_plugin_grant("acme.keys", &project, Some(task), "c1", level).unwrap();
    grant(a.task, Some("read".into()));
    std::thread::scope(|scope| {
        let allowed = scope.spawn(|| call(&first));
        let denied = call(&second);
        assert_eq!(denied["isError"], true);
        assert_eq!(denied["content"][0]["text"], "No grant");
        assert_eq!(allowed.join().unwrap()["content"][0]["text"], json!({"task":a.task,"key":"k"}).to_string());
    });
    grant(a.task, None);
    assert_eq!(call(&first)["isError"], true);
    grant(b.task, Some("read".into()));
    runtime.engine().stop_agent(a);
    assert_eq!(post(&first, "", list).0, 401);
    assert_eq!(call(&second)["isError"], false);
    let raw = json!({"session":second,"plugin":"acme.keys"});
    let reply: Value = serde_json::from_str(&exchange(port, &format!("{raw}\n"))).unwrap();
    assert_eq!(reply["data"][0]["name"], "keys_get");
    runtime.engine().stop_agent(b);
    host.shutdown();
}
