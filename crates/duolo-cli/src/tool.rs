//! `duolo tool`: plugins' tools for the agent of a Duolo task, and Duolo's MCP bridge (`duolo tool mcp <plugin>`)
//! that hands one plugin's tools to an agent as an MCP server. Both send the agent process's token to the
//! desktop app, which says which task is asking (docs/plugin-database.md).

use std::io::{BufRead, Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::time::Duration;

use anyhow::Result;
use clap::Subcommand;
use duolo_core::tools::{ToolInfo, ToolReply, ToolRequest, PORT_ENV, SESSION_ENV};
use duolo_core::{t, UserError};
use serde_json::{json, Value};

use crate::Plain;

/// How long a tool may take: a plugin gets 30 seconds to answer, plus starting it.
const REPLY_TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Debug, Subcommand)]
pub(crate) enum ToolCmd {
    Ls,
    Call {
        tool: String,
        /// JSON object.
        arguments: Option<String>,
        #[arg(long)]
        plugin: Option<String>,
    },
    /// The MCP bridge (stdio) for one plugin's tools; started by agents, not by people.
    #[command(hide = true)]
    Mcp {
        plugin: String,
    },
}

pub(crate) fn help(cmd: clap::Command) -> clap::Command {
    cmd.about(t("cli.help.tool")).mut_subcommand("ls", |c| c.about(t("cli.help.toolLs"))).mut_subcommand("call", |c| {
        c.about(t("cli.help.toolCall"))
            .mut_arg("tool", |a| a.help(t("cli.help.toolName")))
            .mut_arg("arguments", |a| a.help(t("cli.help.toolArguments")))
            .mut_arg("plugin", |a| a.help(t("cli.help.toolPlugin")))
    })
}

pub(crate) fn run(cmd: ToolCmd) -> Result<()> {
    let data = match cmd {
        ToolCmd::Mcp { plugin } => return mcp(&plugin),
        ToolCmd::Ls => request(None, None, Value::Null)?,
        ToolCmd::Call { tool, arguments, plugin } => {
            let arguments = match arguments {
                Some(text) => serde_json::from_str(&text).map_err(|e| Plain(e.to_string()))?,
                None => json!({}),
            };
            request(plugin, Some(tool), arguments)?
        }
    };
    println!("{}", serde_json::to_string_pretty(&data)?);
    Ok(())
}

fn request(plugin: Option<String>, tool: Option<String>, arguments: Value) -> Result<Value> {
    let port = std::env::var(PORT_ENV).ok().and_then(|p| p.parse::<u16>().ok()).ok_or(UserError::ToolAccess)?;
    let session = std::env::var(SESSION_ENV).map_err(|_| UserError::ToolAccess)?;
    let mut socket = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), Duration::from_secs(3))
        .map_err(|_| UserError::ToolAccess)?;
    socket.set_read_timeout(Some(REPLY_TIMEOUT))?;
    serde_json::to_writer(&socket, &ToolRequest { session, plugin, tool, arguments })?;
    socket.write_all(b"\n")?;
    match serde_json::from_reader(socket.take(8 * 1024 * 1024))? {
        ToolReply::Data(data) => Ok(data),
        ToolReply::Error(message) => Err(Plain(message).into()),
    }
}

/// The text an agent gets for an error: what the plugin or Duolo said, in the user's language.
fn error_text(err: &anyhow::Error) -> String {
    match (err.downcast_ref::<Plain>(), err.downcast_ref::<UserError>()) {
        (Some(Plain(message)), _) => message.clone(),
        (_, Some(user)) => user.localized(),
        _ => err.to_string(),
    }
}

fn mcp(plugin: &str) -> Result<()> {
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
                json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": duolo_core::tools::server_name(plugin), "version": env!("CARGO_PKG_VERSION")},
                })
            }
            Some("ping") => json!({}),
            // A plugin that is off or a task that may not ask has no tools, rather than a broken server.
            Some("tools/list") => {
                let tools = request(Some(plugin.into()), None, Value::Null).ok();
                let tools: Vec<ToolInfo> = tools.and_then(|t| serde_json::from_value(t).ok()).unwrap_or_default();
                let tools: Vec<Value> = tools
                    .into_iter()
                    .map(|t| json!({"name": t.name, "description": t.description, "inputSchema": t.input_schema}))
                    .collect();
                json!({ "tools": tools })
            }
            Some("tools/call") => {
                let params = &req["params"];
                let tool = params["name"].as_str().unwrap_or_default().to_string();
                let arguments = params.get("arguments").cloned().unwrap_or(json!({}));
                let (error, text) = match request(Some(plugin.into()), Some(tool), arguments) {
                    Ok(data) => (false, data.to_string()),
                    Err(e) => (true, error_text(&e)),
                };
                json!({"isError": error, "content": [{"type": "text", "text": text}]})
            }
            _ => {
                let error = json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}});
                writeln!(stdout, "{error}")?;
                stdout.flush()?;
                continue;
            }
        };
        writeln!(stdout, "{}", json!({"jsonrpc":"2.0","id":id,"result":result}))?;
        stdout.flush()?;
    }
    Ok(())
}
