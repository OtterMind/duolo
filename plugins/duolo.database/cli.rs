//! CLI and stdio MCP clients use the same authorized task session.
use std::io::{BufRead, Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::time::Duration;

use anyhow::{Context, Result};
use clap::Subcommand;
use duolo_core::database::{Action, AgentRequest, Operation, Reply, PLUGIN_ID};
use duolo_core::{t, Paths, UserError};
use serde_json::{json, Value};

#[derive(Debug, Subcommand)]
pub(crate) enum DbCommand {
    List,
    Schema {
        connection: String,
        table: Option<String>,
        #[arg(long)]
        schema: Option<String>,
    },
    Query {
        connection: String,
        sql: String,
        #[arg(long, default_value = "[]")]
        params: String,
    },
    Execute {
        connection: String,
        sql: String,
        #[arg(long, default_value = "[]")]
        params: String,
    },
    Mcp,
}

pub(crate) fn help(cmd: clap::Command) -> clap::Command {
    cmd.about(t("db.title"))
        .mut_subcommand("list", |c| c.about(t("db.connections")))
        .mut_subcommand("schema", |c| c.about(t("db.schema")))
        .mut_subcommand("query", |c| c.about(t("db.query")))
        .mut_subcommand("execute", |c| c.about(t("db.execute")))
        .mut_subcommand("mcp", |c| c.about("MCP (stdio)"))
}

fn request(connection: Option<String>, operation: Option<Operation>) -> Result<Value> {
    let port =
        std::env::var("DUOLO_DB_PORT").ok().and_then(|p| p.parse::<u16>().ok()).ok_or(UserError::DatabaseAccess)?;
    let session = std::env::var("DUOLO_DB_SESSION").map_err(|_| UserError::DatabaseAccess)?;
    let mut socket = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), Duration::from_secs(3))?;
    socket.set_read_timeout(Some(Duration::from_secs(45)))?;
    serde_json::to_writer(&socket, &AgentRequest { session, connection, operation })?;
    socket.write_all(b"\n")?;
    match serde_json::from_reader(socket.take(8 * 1024 * 1024))? {
        Reply::Data(data) => Ok(data),
        Reply::Error(message) => Err(super::Plain(message).into()),
    }
}

fn require_plugin(paths: &Paths) -> Result<()> {
    if !duolo_plugin_host::Registry::load_safe(paths).bundled_enabled(PLUGIN_ID) {
        return Err(UserError::PluginUnavailable { plugin: PLUGIN_ID.into() }.into());
    }
    Ok(())
}

pub(crate) fn run(paths: &Paths, cmd: DbCommand) -> Result<()> {
    if !matches!(cmd, DbCommand::Mcp) {
        require_plugin(paths)?;
    }
    let data = match cmd {
        DbCommand::Mcp => return mcp(paths),
        DbCommand::List => request(None, None)?,
        DbCommand::Schema { connection, table, schema } => request(
            Some(connection),
            Some(Operation { action: Action::Schema, sql: String::new(), params: vec![], table, schema }),
        )?,
        DbCommand::Query { connection, sql, params } => sql_command(Action::Query, connection, sql, params)?,
        DbCommand::Execute { connection, sql, params } => sql_command(Action::Execute, connection, sql, params)?,
    };
    println!("{}", serde_json::to_string_pretty(&data)?);
    Ok(())
}

fn sql_command(action: Action, connection: String, sql: String, params: String) -> Result<Value> {
    request(
        Some(connection),
        Some(Operation { action, sql, params: serde_json::from_str(&params)?, table: None, schema: None }),
    )
}

fn tools() -> Value {
    let string = json!({"type":"string"});
    let sql = json!({"type":"object","properties":{"connection":string,"sql":string,"params":{"type":"array","items":{}}},"required":["connection","sql"]});
    json!({"tools":[
        {"name":"db_list_connections","description":"List connections and permissions granted to this Duolo task.","inputSchema":{"type":"object","properties":{}}},
        {"name":"db_describe","description":"List tables, or describe a table in a schema.","inputSchema":{"type":"object","properties":{"connection":string,"table":string,"schema":string},"required":["connection"]}},
        {"name":"db_query","description":"Run one read-only SQL statement. Use the connection ID and its native SQL dialect.","inputSchema":sql},
        {"name":"db_execute","description":"Execute one SQL statement with write access granted by the user.","inputSchema":sql}
    ]})
}

fn call(params: &Value) -> Result<Value> {
    let args = &params["arguments"];
    let action = match params["name"].as_str() {
        Some("db_list_connections") => return request(None, None),
        Some("db_describe") => Action::Schema,
        Some("db_query") => Action::Query,
        Some("db_execute") => Action::Execute,
        _ => anyhow::bail!("Unknown database tool"),
    };
    let connection = args["connection"].as_str().context("Missing connection ID")?.to_owned();
    let mut args = args.clone();
    args["action"] = serde_json::to_value(action)?;
    request(Some(connection), Some(serde_json::from_value(args)?))
}

fn mcp(paths: &Paths) -> Result<()> {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let req: Value = match serde_json::from_str::<Value>(&line?) {
            Ok(req) if req["jsonrpc"] == "2.0" && req["method"].is_string() => req,
            parsed => {
                let (code, message) =
                    if parsed.is_err() { (-32700, "Parse error") } else { (-32600, "Invalid Request") };
                writeln!(stdout, "{}", json!({"jsonrpc":"2.0","id":null,"error":{"code":code,"message":message}}))?;
                stdout.flush()?;
                continue;
            }
        };
        let Some(id) = req.get("id") else { continue };
        let result = match req["method"].as_str() {
            Some("initialize") => {
                let version = req["params"]["protocolVersion"]
                    .as_str()
                    .filter(|v| matches!(*v, "2024-11-05" | "2025-03-26" | "2025-06-18"))
                    .unwrap_or("2025-11-25");
                json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":"duolo-db","version":env!("CARGO_PKG_VERSION")}})
            }
            Some("ping") => json!({}),
            Some("tools/list") if require_plugin(paths).is_err() => json!({"tools":[]}),
            Some("tools/list") => tools(),
            Some("tools/call") => {
                let (error, text) = match require_plugin(paths).and_then(|()| call(&req["params"])) {
                    Ok(data) => (false, data.to_string()),
                    Err(e) => (true, e.downcast_ref::<UserError>().map_or_else(|| e.to_string(), UserError::localized)),
                };
                json!({"isError":error,"content":[{"type":"text","text":text}]})
            }
            _ => {
                writeln!(
                    stdout,
                    "{}",
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}})
                )?;
                stdout.flush()?;
                continue;
            }
        };
        writeln!(stdout, "{}", json!({"jsonrpc":"2.0","id":id,"result":result}))?;
        stdout.flush()?;
    }
    Ok(())
}
