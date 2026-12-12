//! Plugin tools for agents (docs/plugin-database.md): the local port where MCP clients, the stdio bridge and
//! `duolo tool` send their requests. The engine says which task holds the token, and the plugin host hands the
//! call to the plugin with that task's grants. No lock is held while the plugin works.

mod http;
mod mcp;
pub use mcp::mcp_reply;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{ensure, Context, Result};
use duolo_core::tools::{ToolReply, ToolRequest};
use duolo_core::{TaskId, UserError};
use duolo_plugin_api::protocol::ToolCallParams;
use duolo_plugin_host::{Host, HostError, PluginMessage};
use serde_json::Value;

use crate::Runtime;

/// Largest request; SQL statements and the like fit easily.
const MAX_REQUEST: u64 = 256 * 1024;

fn authorize(state: &Runtime, session: &str) -> Result<TaskId> {
    let mut engine = state.engine();
    engine.sync();
    engine.tool_task(session)
}

fn request(
    state: &Runtime,
    host: &Host,
    task: TaskId,
    plugin: Option<&str>,
    tool: Option<String>,
    arguments: Value,
) -> Result<Value> {
    let tools = host.agent_tools(plugin);
    let Some(name) = tool else { return Ok(serde_json::to_value(tools)?) };
    let tool = tools.into_iter().find(|t| t.name == name).ok_or(UserError::ToolNotFound { tool: name.clone() })?;
    let grants = state.engine().task_grants(task, &tool.plugin);
    let params = ToolCallParams { tool: name, task, grants, arguments };
    host.call_tool(&tool.plugin, params).map_err(|err| match err {
        // What the plugin said went wrong reaches the agent as the plugin wrote it.
        HostError::Refused { message, .. } => PluginMessage(message).into(),
        other => other.into_user_error().into(),
    })
}

fn message(err: anyhow::Error) -> String {
    match err.downcast_ref::<PluginMessage>() {
        Some(PluginMessage(message)) => message.clone(),
        None => duolo_core::error::describe(&err),
    }
}

fn serve(state: &Runtime, host: &Host, socket: TcpStream) -> Result<()> {
    socket.set_read_timeout(Some(Duration::from_secs(3)))?;
    socket.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(socket);
    // The CLI sends one newline-terminated JSON object. HTTP starts with a method.
    if reader.fill_buf()?.first().is_some_and(u8::is_ascii_alphabetic) {
        return http::serve(state, host, reader);
    }
    let mut body = Vec::new();
    reader.by_ref().take(MAX_REQUEST).read_until(b'\n', &mut body)?;
    ensure!(body.last() == Some(&b'\n'), "Incomplete tool request");
    let req: ToolRequest = serde_json::from_slice(&body)?;
    let result = authorize(state, &req.session)
        .and_then(|task| request(state, host, task, req.plugin.as_deref(), req.tool, req.arguments));
    let reply = match result {
        Ok(data) => ToolReply::Data(data),
        Err(err) => ToolReply::Error(message(err)),
    };
    let mut socket = reader.into_inner();
    serde_json::to_writer(&mut socket, &reply)?;
    socket.flush()?;
    Ok(())
}

/// Starts taking tool requests. Call after the plugin host has started.
pub fn listen(state: &Arc<Runtime>) -> Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).context("tool listener")?;
    state.engine().enable_agent_tools(listener.local_addr()?.port());
    let listener = Arc::new(listener);
    // A fixed number of workers, so slow clients never make threads without end.
    for _ in 0..4 {
        let state = state.clone();
        let listener = listener.clone();
        std::thread::spawn(move || {
            for socket in listener.incoming().map_while(Result::ok) {
                if let Some(host) = state.plugins.get() {
                    let _ = serve(&state, host, socket);
                }
            }
        });
    }
    Ok(())
}
