//! Plugin tools for agents (docs/plugin-database.md): the local port where Duolo's MCP bridge and
//! `duolo tool` send their requests. The engine says which task holds the token, and the plugin host hands the
//! call to the plugin with that task's grants. No lock is held while the plugin works.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{ensure, Context, Result};
use duolo_core::tools::{ToolReply, ToolRequest};
use duolo_core::UserError;
use duolo_plugin_api::protocol::ToolCallParams;
use duolo_plugin_host::{Host, HostError};
use serde_json::Value;
use tauri::{AppHandle, Manager};

use crate::AppState;

/// Largest request; SQL statements and the like fit easily.
const MAX_REQUEST: u64 = 256 * 1024;

/// What a plugin said went wrong reaches the agent as the plugin wrote it.
#[derive(Debug)]
struct Refused(String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

fn request(state: &AppState, host: &Host, req: ToolRequest) -> Result<Value> {
    let task = {
        let mut engine = state.engine();
        engine.sync();
        engine.tool_task(&req.session)?
    };
    let tools = host.agent_tools(req.plugin.as_deref());
    let Some(name) = req.tool else { return Ok(serde_json::to_value(tools)?) };
    let tool = tools.into_iter().find(|t| t.name == name).ok_or(UserError::ToolNotFound { tool: name.clone() })?;
    let grants = state.engine().task_grants(task, &tool.plugin);
    let params = ToolCallParams { tool: name, task, grants, arguments: req.arguments };
    host.call_tool(&tool.plugin, params).map_err(|err| match err {
        HostError::Failed { detail, .. } => Refused(detail).into(),
        other => other.into_user_error().into(),
    })
}

fn serve(state: &AppState, host: &Host, mut socket: TcpStream) -> Result<()> {
    socket.set_read_timeout(Some(Duration::from_secs(3)))?;
    socket.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut body = Vec::new();
    BufReader::new((&socket).take(MAX_REQUEST)).read_until(b'\n', &mut body)?;
    ensure!(body.last() == Some(&b'\n'), "Incomplete tool request");
    let req = serde_json::from_slice(&body)?;
    let reply = match request(state, host, req) {
        Ok(data) => ToolReply::Data(data),
        Err(err) => match err.downcast_ref::<Refused>() {
            Some(Refused(message)) => ToolReply::Error(message.clone()),
            None => ToolReply::Error(duolo_core::error::describe(&err)),
        },
    };
    serde_json::to_writer(&mut socket, &reply)?;
    socket.flush()?;
    Ok(())
}

/// Starts taking tool requests. Call after the plugin host has started.
pub fn listen(app: &AppHandle) -> Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).context("tool listener")?;
    app.state::<AppState>().engine().enable_agent_tools(listener.local_addr()?.port());
    let listener = Arc::new(listener);
    // A fixed number of workers, so slow clients never make threads without end.
    for _ in 0..4 {
        let app = app.clone();
        let listener = listener.clone();
        std::thread::spawn(move || {
            for socket in listener.incoming().map_while(Result::ok) {
                let state = app.state::<AppState>();
                if let Some(host) = state.plugins.get() {
                    let _ = serve(&state, host, socket);
                }
            }
        });
    }
    Ok(())
}
