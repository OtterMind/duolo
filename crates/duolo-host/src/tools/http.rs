//! Stateless Streamable HTTP for local CLI agents. Each POST carries its own bearer token.
//! No browser origins, streaming GETs, transfer encodings or persistent connections.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;

use anyhow::Result;
use duolo_plugin_api::manifest::valid_plugin_id;
use serde_json::Value;

use super::{authorize, mcp, message, request, ToolTarget, MAX_REQUEST};

const MAX_HEADERS: u64 = 16 * 1024;
const BAD_REQUEST: &str = "400 Bad Request";
const FORBIDDEN: &str = "403 Forbidden";
const UNAUTHORIZED: &str = "401 Unauthorized";
const NOT_FOUND: &str = "404 Not Found";
const POST_ONLY: &str = "405 Method Not Allowed";

pub(super) fn serve(target: &ToolTarget<'_>, mut reader: BufReader<TcpStream>) -> Result<()> {
    let (status, body) = match post(target, &mut reader) {
        Ok(Some(reply)) => {
            let status = if reply.get("error").is_some() && reply["id"].is_null() { BAD_REQUEST } else { "200 OK" };
            (status, serde_json::to_vec(&reply)?)
        }
        Ok(None) => ("202 Accepted", Vec::new()),
        Err(status) => (status, Vec::new()),
    };
    let mut socket = reader.into_inner();
    let extra = match status {
        POST_ONLY => "Allow: POST\r\n",
        UNAUTHORIZED => "WWW-Authenticate: Bearer\r\n",
        _ => "",
    };
    write!(
        socket,
        "HTTP/1.1 {status}\r\n{extra}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    socket.write_all(&body)?;
    Ok(())
}

fn post(target: &ToolTarget<'_>, reader: &mut BufReader<TcpStream>) -> Result<Option<Value>, &'static str> {
    let mut head = Vec::new();
    let mut limited = reader.by_ref().take(MAX_HEADERS);
    while !head.ends_with(b"\r\n\r\n") {
        if limited.read_until(b'\n', &mut head).map_err(|_| BAD_REQUEST)? == 0 {
            return Err(BAD_REQUEST);
        }
    }
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut req = httparse::Request::new(&mut headers);
    if req.parse(&head) != Ok(httparse::Status::Complete(head.len())) {
        return Err(BAD_REQUEST);
    }
    let header = |name: &str| {
        let mut matches = req.headers.iter().filter(|h| h.name.eq_ignore_ascii_case(name));
        let value = matches.next().map(|h| std::str::from_utf8(h.value)).transpose().map_err(|_| BAD_REQUEST)?;
        if matches.next().is_some() {
            return Err(BAD_REQUEST);
        }
        Ok(value)
    };
    let address = reader.get_ref().local_addr().map_err(|_| BAD_REQUEST)?.to_string();
    if header("Origin")?.is_some() || header("Host")? != Some(address.as_str()) {
        return Err(FORBIDDEN);
    }
    let plugin = req
        .path
        .and_then(|p| p.strip_prefix("/mcp/"))
        .filter(|id| *id == duolo_core::tools::CONTEXT_SERVER || valid_plugin_id(id))
        .ok_or(NOT_FOUND)?;
    if req.method != Some("POST") {
        return Err(POST_ONLY);
    }
    if header("Transfer-Encoding")?.is_some() || header("MCP-Protocol-Version")?.is_some_and(|v| !mcp::supported(v)) {
        return Err(BAD_REQUEST);
    }
    let content_type = header("Content-Type")?.unwrap_or_default().split(';').next().unwrap_or_default();
    if !content_type.trim().eq_ignore_ascii_case("application/json") {
        return Err("415 Unsupported Media Type");
    }
    let (scheme, token) = header("Authorization")?.and_then(|s| s.split_once(' ')).ok_or(UNAUTHORIZED)?;
    let token = token.trim_start_matches(' ');
    if !scheme.eq_ignore_ascii_case("bearer") || token.is_empty() {
        return Err(UNAUTHORIZED);
    }
    let len = header("Content-Length")?.ok_or("411 Length Required")?.parse::<u64>().map_err(|_| BAD_REQUEST)?;
    if len > MAX_REQUEST {
        return Err("413 Payload Too Large");
    }
    let mut body = vec![0; len as usize];
    reader.read_exact(&mut body).map_err(|_| BAD_REQUEST)?;
    let task = authorize(target, token).map_err(|_| UNAUTHORIZED)?;
    Ok(mcp::mcp_reply(plugin, &body, |tool, arguments| {
        request(target, task, token, Some(plugin), tool, arguments).map_err(message)
    }))
}
