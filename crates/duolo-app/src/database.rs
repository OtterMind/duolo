//! 桌面端持有凭据和执行权限。数据库 I/O 与本机工具的网络 I/O 均在引擎锁外执行。
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{ensure, Context, Result};
use duolo_core::database::{Access, Action, AgentRequest, Connection, Operation, Reply, Target};
use duolo_core::{ProjectId, TaskId, UserError};
use duolo_db::Output;
use duolo_engine::Engine;
use serde::Serialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::AppState;

#[derive(Debug, Clone, Serialize)]
pub struct Record {
    task: Option<TaskId>,
    action: Action,
    sql: String,
    success: bool,
    time: u64,
}

#[derive(Debug, Default)]
pub struct History(Mutex<VecDeque<(String, Record)>>);
impl History {
    pub fn for_connection(&self, id: &str) -> Vec<Record> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .rev()
            .filter(|(c, _)| c == id)
            .map(|(_, r)| r.clone())
            .collect()
    }
}

fn entry(c: &Connection) -> Result<keyring::Entry> {
    // 把目标地址及 TLS 设置也绑定在凭据上；手改连接文件不能把原密码转发到其它主机。
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(serde_json::to_vec(&c.target)?);
    Ok(keyring::Entry::new("io.duolo.database", &format!("{}-{hash:x}", c.id))?)
}

fn password(c: &Connection) -> Result<String> {
    if !c.target.needs_password() {
        return Ok(String::new());
    }
    Ok(entry(c)?.get_password()?)
}

pub fn add(state: &AppState, project: ProjectId, name: String, target: Target, password: String) -> Result<String> {
    state.engine().require_bundled_plugin(duolo_core::database::PLUGIN_ID)?;
    let name = match name.trim() {
        "" => default_name(&target),
        name => name.to_owned(),
    };
    let id = uuid::Uuid::new_v4().to_string();
    let c = Connection { default_access: None, id: id.clone(), name, target };
    // 验证真实连接后才保存，保存失败时回收刚写入的密码。
    let probe = match c.target {
        Target::Sqlite { .. } => "SELECT count(*) FROM sqlite_schema",
        _ => "SELECT 1",
    };
    duolo_db::run(
        &c,
        &password,
        &Operation { action: Action::Query, sql: probe.into(), params: vec![], table: None, schema: None },
        Access::Read,
    )?;
    let secret = c.target.needs_password().then(|| entry(&c)).transpose()?;
    if let Some(secret) = &secret {
        secret.set_password(&password)?;
    }
    if let Err(err) = state.engine().save_database(&project, c) {
        if let Some(secret) = secret {
            let _ = secret.delete_credential();
        }
        return Err(err);
    }
    Ok(id)
}

/// 没起名字时用库名（SQLite 用文件名），都没有时用主机。
fn default_name(target: &Target) -> String {
    match target {
        Target::Sqlite { path } => path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
        Target::Postgres { host, database, .. }
        | Target::Mysql { host, database, .. }
        | Target::Mariadb { host, database, .. } => {
            if database.is_empty() {
                host.clone()
            } else {
                database.clone()
            }
        }
    }
}

/// 项目的 `.env` 里写着的数据库地址（添加连接时一点就填好）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Found {
    /// 哪个文件，例如 `.env.local`。
    pub file: String,
    /// 哪个变量，例如 `DATABASE_URL`。
    pub key: String,
    pub url: String,
}

/// 只看项目根目录下常见的几个 `.env` 文件，找值是 postgres / mysql / mariadb / sqlite 地址的变量。
pub fn detect(root: &std::path::Path) -> Vec<Found> {
    const FILES: &[&str] = &[".env", ".env.local", ".env.development", ".env.development.local"];
    const SCHEMES: &[&str] = &["postgres://", "postgresql://", "mysql://", "mariadb://", "sqlite:"];
    let mut found = Vec::new();
    for file in FILES {
        let Ok(text) = std::fs::read_to_string(root.join(file)) else { continue };
        for line in text.lines() {
            let line = line.trim();
            let line = line.strip_prefix("export ").unwrap_or(line);
            let Some((key, value)) = line.split_once('=') else { continue };
            let url = value.trim().trim_matches(|c| c == '"' || c == '\'');
            if !key.trim_start().starts_with('#') && SCHEMES.iter().any(|s| url.starts_with(s)) {
                let entry = Found { file: (*file).into(), key: key.trim().into(), url: url.into() };
                // 几个文件写着同一个地址时只列一次。
                if !found.iter().any(|f: &Found| f.url == entry.url) {
                    found.push(entry);
                }
            }
        }
    }
    found
}

pub fn connection(state: &AppState, project: &ProjectId, id: &str) -> Result<Connection> {
    state.engine().database_list(project)?.iter().find(|c| c.id == id).cloned().ok_or(UserError::DatabaseAccess.into())
}

pub fn remove(state: &AppState, project: ProjectId, id: String) -> Result<()> {
    let c = connection(state, &project, &id)?;
    state.engine().remove_database(&project, &id)?;
    forget_password(&c)
}

pub fn forget_password(c: &Connection) -> Result<()> {
    if c.target.needs_password() {
        match entry(c)?.delete_credential() {
            Err(keyring::Error::NoEntry) | Ok(()) => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

pub fn execute(
    history: &History,
    c: &Connection,
    task: Option<TaskId>,
    op: &Operation,
    access: Access,
) -> Result<Output> {
    let result = password(c).and_then(|secret| duolo_db::run(c, &secret, op, access));
    let record = Record {
        task,
        action: op.action,
        sql: op.sql.chars().take(2048).collect(),
        success: result.is_ok(),
        time: duolo_core::text::now_secs(),
    };
    let mut records = history.0.lock().unwrap_or_else(|e| e.into_inner());
    records.push_back((c.id.clone(), record));
    if records.len() > 100 {
        records.pop_front();
    }
    result
}

fn agent_request(engine: &Mutex<Engine>, history: &History, req: AgentRequest) -> Result<Value> {
    let mut engine = engine.lock().unwrap_or_else(|e| e.into_inner());
    engine.sync();
    let task = engine.database_task(&req.session)?;
    let project = &engine.state().task(task).ok_or(UserError::TaskNotFound)?.project;
    let connections = engine.database_list(project)?;
    let Some(op) = req.operation else {
        return Ok(Value::Array(
            connections
                .iter()
                .filter_map(|c| {
                    let access = engine.database_access(task, &c.id)?;
                    let driver = c.target.driver();
                    Some(json!({"id":c.id,"name":c.name,"kind":driver.kind,"parameter":driver.parameter,"access":access}))
                })
                .collect(),
        ));
    };
    let c =
        connections.iter().find(|c| Some(&c.id) == req.connection.as_ref()).ok_or(UserError::DatabaseAccess)?.clone();
    let access = engine.database_access(task, &c.id).ok_or(UserError::DatabaseAccess)?;
    drop(engine);
    Ok(serde_json::to_value(execute(history, &c, Some(task), &op, access)?)?)
}

fn serve(engine: &Mutex<Engine>, history: &History, mut socket: TcpStream) -> Result<()> {
    socket.set_read_timeout(Some(Duration::from_secs(3)))?;
    socket.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut body = Vec::new();
    BufReader::new((&socket).take(256 * 1024)).read_until(b'\n', &mut body)?;
    ensure!(body.last() == Some(&b'\n'), "Incomplete database request");
    let req = serde_json::from_slice(&body)?;
    let reply = match agent_request(engine, history, req) {
        Ok(data) => Reply::Data(data),
        Err(e) => Reply::Error(duolo_core::error::describe(&e)),
    };
    serde_json::to_writer(&mut socket, &reply)?;
    socket.flush()?;
    Ok(())
}

pub fn listen(app: &AppHandle) -> Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).context("database listener")?;
    app.state::<AppState>().engine().enable_database_agent(listener.local_addr()?.port());
    let listener = Arc::new(listener);
    // 固定数量的工作线程，慢连接不会无限创建线程。
    for _ in 0..4 {
        let app = app.clone();
        let listener = listener.clone();
        std::thread::spawn(move || {
            for socket in listener.incoming().map_while(Result::ok) {
                let state = app.state::<AppState>();
                let _ = serve(&state.engine, &state.database_history, socket);
            }
        });
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use duolo_core::Paths;
    use std::fs;
    use std::thread;

    #[test]
    fn finds_database_urls_in_env_files() {
        let root = tempfile::tempdir().unwrap();
        fs::write(
            root.path().join(".env"),
            "PORT=3000\nDATABASE_URL=\"postgres://app:secret@localhost:5432/shop\"\n# OLD_URL=mysql://x@y/z\n",
        )
        .unwrap();
        fs::write(
            root.path().join(".env.local"),
            "export CACHE_DB='sqlite:./data/cache.db'\nDATABASE_URL=postgres://app:secret@localhost:5432/shop\n",
        )
        .unwrap();
        let found = detect(root.path());
        let keys: Vec<_> = found.iter().map(|f| (f.file.as_str(), f.key.as_str(), f.url.as_str())).collect();
        assert_eq!(
            keys,
            [
                (".env", "DATABASE_URL", "postgres://app:secret@localhost:5432/shop"),
                (".env.local", "CACHE_DB", "sqlite:./data/cache.db"),
            ]
        );
    }

    #[test]
    #[ignore = "requires an isolated system credential store and a PostgreSQL test server"]
    fn desktop_connection_round_trip_with_native_credentials() {
        let home = tempfile::tempdir().unwrap();
        let repo = home.path().join("repo");
        fs::create_dir(&repo).unwrap();
        let paths = Paths::at(home.path().join("duolo"));
        let mut engine = Engine::open(paths.clone()).unwrap();
        let project = engine.add_project(&repo).unwrap();
        let state = AppState::new(engine, None);
        let target = Target::Postgres {
            host: std::env::var("DUOLO_TEST_PG_TLS_HOST").unwrap(),
            port: std::env::var("DUOLO_TEST_PG_PORT").unwrap().parse().unwrap(),
            user: "postgres".into(),
            database: "duolo_test".into(),
            tls: true,
        };
        let secret = std::env::var("DUOLO_TEST_PG_PASSWORD").unwrap();
        assert!(add(&state, project.clone(), "Bad password".into(), target.clone(), "wrong_password".into()).is_err());
        assert!(state.engine().database_list(&project).unwrap().is_empty());
        let id = add(&state, project.clone(), "Test DB".into(), target, secret.clone()).unwrap();
        drop(state);
        let state = AppState::new(Engine::open(paths.clone()).unwrap(), None);
        let c = connection(&state, &project, &id).unwrap();
        assert!(!fs::read_to_string(paths.state_file()).unwrap().contains(&secret));
        assert!(password(&c).unwrap() == secret);
        let mut other_target = c.clone();
        if let Target::Postgres { tls, .. } = &mut other_target.target {
            *tls = false;
        }
        assert!(matches!(entry(&other_target).unwrap().get_password(), Err(keyring::Error::NoEntry)));
        let op =
            Operation { action: Action::Query, sql: "SELECT 42".into(), params: vec![], schema: None, table: None };
        assert_eq!(execute(&state.database_history, &c, None, &op, Access::Read).unwrap().rows, [[Some("42".into())]]);
        remove(&state, project.clone(), id).unwrap();
        assert!(state.engine().database_list(&project).unwrap().is_empty());
        assert!(matches!(entry(&c).unwrap().get_password(), Err(keyring::Error::NoEntry)));
    }

    // 用临时项目的实际 Agent 进程取到自己收到的令牌；请求走和生产相同的回环协议。
    #[test]
    fn agent_queries_only_while_granted() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let home = dir.path().join("home");
        fs::create_dir(&repo).unwrap();
        fs::create_dir(&home).unwrap();
        let config = r#"
[agents.claude]
command = "sh"
args = ["-c", 'printf %s "$DUOLO_DB_SESSION" > session; exec cat', "agent"]
[agents.codex]
command = "sh"
args = ["-c", 'printf %s "$DUOLO_DB_SESSION" > session; exec cat', "agent"]
"#;
        fs::write(home.join("config.toml"), config).unwrap();
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        let project = engine.add_project(&repo).unwrap();
        let task = engine.create_task(&project, "Inspect data").unwrap();
        let path = dir.path().join("data.db");
        fs::File::create(&path).unwrap();
        let id = "local".to_owned();
        engine
            .save_database(
                &project,
                Connection {
                    default_access: None,
                    id: id.clone(),
                    name: "Local".into(),
                    target: Target::Sqlite { path },
                },
            )
            .unwrap();
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = socket.local_addr().unwrap();
        engine.enable_database_agent(address.port());
        let model = engine.state().task(task).unwrap();
        let key = model.key(model.agent_with_role(duolo_core::AgentRole::Writer).unwrap().id);
        engine.start_agent(key).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let token = loop {
            if let Ok(value) = fs::read_to_string(repo.join("session")) {
                if !value.is_empty() {
                    break value;
                }
            }
            assert!(std::time::Instant::now() < deadline, "test agent did not start");
            thread::sleep(Duration::from_millis(10));
        };
        let engine = Mutex::new(engine);
        let history = History::default();
        let request = |op: Option<Operation>| {
            thread::scope(|scope| {
                let server = scope.spawn(|| serve(&engine, &history, socket.accept().unwrap().0).unwrap());
                let mut client = TcpStream::connect(address).unwrap();
                serde_json::to_writer(
                    &client,
                    &AgentRequest { session: token.clone(), connection: Some(id.clone()), operation: op },
                )
                .unwrap();
                client.write_all(b"\n").unwrap();
                let res: Reply = serde_json::from_reader(client).unwrap();
                server.join().unwrap();
                res
            })
        };
        let query = Operation {
            action: Action::Query,
            sql: "SELECT ?1".into(),
            params: vec![json!("value")],
            table: None,
            schema: None,
        };
        assert!(matches!(request(None), Reply::Data(v) if v == json!([])));
        assert!(matches!(request(Some(query.clone())), Reply::Error(_)));
        engine.lock().unwrap().database_grant(&project, task, id.clone(), Some(Access::Read)).unwrap();
        assert!(matches!(request(None), Reply::Data(v) if v[0]["kind"] == "sqlite" && v[0].get("target").is_none()));
        assert!(matches!(request(Some(query.clone())), Reply::Data(v) if v["rows"] == json!([["value"]])));
        let write = Operation {
            action: Action::Execute,
            sql: "CREATE TABLE example (id INTEGER)".into(),
            params: vec![],
            ..query.clone()
        };
        assert!(matches!(request(Some(write.clone())), Reply::Error(_)));
        engine.lock().unwrap().database_grant(&project, task, id.clone(), Some(Access::Write)).unwrap();
        assert!(matches!(request(Some(write)), Reply::Data(_)));
        engine.lock().unwrap().database_grant(&project, task, id.clone(), None).unwrap();
        assert!(matches!(request(Some(query)), Reply::Error(_)));
        assert_eq!(history.for_connection(&id).len(), 3);
        engine.lock().unwrap().database_grant(&project, task, id.clone(), Some(Access::Read)).unwrap();
        let mut reopened = Engine::open(Paths::at(&home)).unwrap();
        assert_eq!(reopened.database_list(&project).unwrap()[0].id, id);
        // 权限记在 state.json 里，重启后还在；访问令牌不保存，旧的作废。
        assert_eq!(reopened.database_access(task, &id), Some(Access::Read));
        assert!(reopened.database_task(&token).is_err());
        assert!(!fs::read_to_string(home.join("state.json")).unwrap().contains(&token));
        // 可传入打好的桌面程序，验证实际随包分发的 MCP 入口经过本机协议读到 SQLite 的数据。
        if let Some(exe) = std::env::var_os("DUOLO_TEST_DESKTOP_EXE") {
            use std::process::Stdio;
            let mut child = duolo_core::process::command(exe)
                .args(["__cli", "db", "mcp"])
                .env("DUOLO_HOME", &home)
                .env("DUOLO_DB_PORT", address.port().to_string())
                .env("DUOLO_DB_SESSION", &token)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let arguments = json!({"connection":id,"sql":"SELECT ?1 FROM example UNION ALL SELECT ?2","params":[0,42]});
            let frame = json!({"jsonrpc":"2.0","method":"tools/call","id":17,"params":{"name":"db_query","arguments":arguments}});
            writeln!(child.stdin.take().unwrap(), "{frame}").unwrap();
            socket.set_nonblocking(true).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(8);
            let peer = loop {
                match socket.accept() {
                    Ok((peer, _)) => break peer,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && std::time::Instant::now() < deadline => {
                        thread::sleep(Duration::from_millis(10))
                    }
                    Err(e) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        panic!("MCP process did not connect: {e}");
                    }
                }
            };
            serve(&engine, &history, peer).unwrap();
            let output = child.wait_with_output().unwrap();
            assert!(output.status.success());
            let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(reply["result"]["isError"], false);
            let data: Value = serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(data["rows"], json!([["42"]]));
        }
        engine.lock().unwrap().set_bundled_plugins(|id| id != duolo_core::database::PLUGIN_ID);
        assert!(matches!(request(None), Reply::Error(message) if message.contains(duolo_core::database::PLUGIN_ID)));
        assert!(engine.lock().unwrap().remove_database(&project, &id).is_err());
        assert!(engine.lock().unwrap().database_default(&project, &id, Some(Access::Write)).is_err());
        engine.lock().unwrap().set_bundled_plugins(|_| true);
        assert!(matches!(request(None), Reply::Data(v) if v[0]["id"] == id && v[0]["access"] == "read"));
        engine.lock().unwrap().stop_agent(key);
    }
}
