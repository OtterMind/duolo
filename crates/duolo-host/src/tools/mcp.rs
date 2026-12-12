//! The same MCP messages and tool errors over stdio and Streamable HTTP.

use duolo_core::tools::{server_name, ToolInfo};
use serde_json::{json, Value};

pub(super) fn supported(version: &str) -> bool {
    matches!(version, "2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25")
}

/// Returns no message for a notification. The transport supplies the authenticated tool call.
pub fn mcp_reply(
    plugin: &str,
    message: &[u8],
    request: impl FnOnce(Option<String>, Value) -> Result<Value, String>,
) -> Option<Value> {
    let error = |id: &Value, code: i32, message: &str| {
        Some(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}))
    };
    let req: Value = match serde_json::from_slice(message) {
        Ok(req) => req,
        Err(_) => return error(&Value::Null, -32700, "Parse error"),
    };
    if req["jsonrpc"] != "2.0" || !req["method"].is_string() {
        return error(&Value::Null, -32600, "Invalid Request");
    }
    let id = req.get("id")?;
    let result = match req["method"].as_str() {
        Some("initialize") => {
            let version = req["params"]["protocolVersion"].as_str().filter(|v| supported(v)).unwrap_or("2025-11-25");
            json!({
                "protocolVersion": version,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": server_name(plugin), "version": env!("CARGO_PKG_VERSION")},
            })
        }
        Some("ping") => json!({}),
        // A plugin that is off or a task that may not ask has no tools, rather than a broken server.
        Some("tools/list") => {
            let tools = request(None, Value::Null).ok();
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
            let (error, text) = match request(Some(tool), arguments) {
                Ok(data) => (false, data.to_string()),
                Err(message) => (true, message),
            };
            json!({"isError": error, "content": [{"type": "text", "text": text}]})
        }
        _ => return error(id, -32601, "Method not found"),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}
