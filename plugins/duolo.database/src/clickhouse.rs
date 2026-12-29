//! ClickHouse, over its HTTP interface. Parameters are `{p1:Type}`, `{p2:Type}`, sent apart from the SQL.
use std::io::{BufRead, BufReader, Read};
use std::net::SocketAddr;
use std::time::Instant;

use crate::model::{Action, Operation, Server};
use anyhow::{bail, ensure, Result};
use duolo_core::t;
use serde_json::value::RawValue;
use serde_json::Value;
use ureq::config::Config;
use ureq::http::{HeaderValue, Uri};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};
use ureq::Agent;

use super::{deadline, left, row_too_large, statement, timed_out, trace, Output, Paging, CONNECT, MAX_ROW, TIMEOUT};

const TABLES: &str =
    "SELECT database AS schema, name, if(engine LIKE '%View', 'VIEW', 'TABLE') AS type FROM system.tables
    WHERE database NOT IN ('system', 'INFORMATION_SCHEMA', 'information_schema') AND NOT is_temporary";
const COLUMNS: &str = "SELECT name, type, if(type LIKE 'Nullable(%', 'YES', 'NO') AS nullable, is_in_primary_key AS pk
    FROM system.columns WHERE table = {p1:String} AND database = {p2:String} ORDER BY position";

/// Connects through the tunnel, while the request and the certificate keep the server's own name.
#[derive(Debug)]
struct Via(Option<SocketAddr>);

impl Resolver for Via {
    fn resolve(&self, uri: &Uri, config: &Config, timeout: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let Some(address) = self.0 else { return DefaultResolver::default().resolve(uri, config, timeout) };
        let mut found = self.empty();
        found.push(address);
        Ok(found)
    }
}

/// A value's text: a string's own; numbers as they were written, which a float would round; arrays, maps and
/// tuples as JSON.
fn cell(v: &RawValue) -> Option<String> {
    match v.get() {
        "null" => None,
        text => Some(serde_json::from_str(text).unwrap_or_else(|_| text.to_owned())),
    }
}

/// What a read-only account's `readonly` setting lets a request change.
#[derive(Clone, Copy, PartialEq)]
enum Settings {
    All,
    /// `readonly = 2`: everything but `readonly`.
    ButReadonly,
    /// `readonly = 1`.
    None,
}
/// ClickHouse's `READONLY` error.
const READONLY: &str = "164";
/// The query took longer than `max_execution_time`.
const TIMEOUT_EXCEEDED: u32 = 159;

/// A parameter's text, escaped as in ClickHouse's tab-separated format, which it is read as.
fn parameter(v: Value) -> String {
    let text = match v {
        Value::Null => return "\\N".into(),
        Value::String(s) => s,
        v => v.to_string(),
    };
    text.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n").replace('\r', "\\r")
}

pub(super) fn run(
    s: &Server,
    via: Option<SocketAddr>,
    password: &str,
    op: &Operation,
    until: Instant,
) -> Result<Output> {
    let (sql, params) = statement(
        op,
        TABLES,
        COLUMNS,
        Some(op.schema.as_deref().filter(|s| !s.is_empty()).unwrap_or(&s.database)),
        "positionCaseInsensitiveUTF8(name, {p1:String}) > 0",
        Paging::Limit,
    );
    let limit = left(deadline(until))?;
    let config = Agent::config_builder()
        .timeout_global(Some(limit))
        .timeout_connect(Some(CONNECT.min(limit)))
        .http_status_as_error(false)
        // Credentials go to this server only.
        .max_redirects(0)
        .proxy(None)
        .tls_config(
            TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build(),
        )
        .build();
    let agent = Agent::with_parts(config, DefaultConnector::default(), Via(via));
    let host = s.host.trim();
    let host = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_owned() };
    let url = format!("{}://{host}:{}/", if s.tls { "https" } else { "http" }, s.port);
    // As bytes: a header given as text may only hold ASCII.
    let header = |text: &str| HeaderValue::from_bytes(text.as_bytes());
    let (user, key) = (header(s.user.trim())?, header(password)?);
    let post = || agent.post(&url).header("X-ClickHouse-User", user.clone()).header("X-ClickHouse-Key", key.clone());
    let params: Vec<String> = params.into_iter().map(parameter).collect();
    let send = |settings: Settings| {
        // These two are the interface's own, not settings. The whole result is made before the answer starts, so a
        // failure is its status, not text among the rows.
        let mut request = post().query("default_format", "JSONCompactEachRowWithNames").query("wait_end_of_query", "1");
        if !s.database.trim().is_empty() {
            request = request.query("database", s.database.trim());
        }
        if settings != Settings::None {
            request = request
                .query("output_format_json_quote_denormals", "1")
                .query("max_execution_time", limit.as_secs().max(1).to_string());
            if op.action != Action::Execute {
                request = request
                    .query("max_result_rows", Output::of(op).wanted().to_string())
                    .query("result_overflow_mode", "break");
            }
        }
        if settings == Settings::All && op.action != Action::Execute {
            // `readonly` has the server refuse every change, of settings too.
            request = request.query("readonly", "1");
        }
        for (i, v) in params.iter().enumerate() {
            request = request.query(format!("param_p{}", i + 1), v);
        }
        request.send(sql.as_str())
    };
    trace::step("request");
    let mut response = send(Settings::All)?;
    if response.headers().get("X-ClickHouse-Exception-Code").is_some_and(|code| code == READONLY) {
        // Either the statement is a change, or the account is a read-only one, which may not send settings. Only when
        // the server says it is one does a read go without `readonly`: the account's own holds it then.
        let mut own = String::new();
        let mut asked = post().send("SELECT getSetting('readonly')")?;
        if asked.status().is_success() {
            asked.body_mut().as_reader().take(16).read_to_string(&mut own)?;
        }
        match own.trim() {
            "1" => response = send(Settings::None)?,
            "2" => response = send(Settings::ButReadonly)?,
            _ => {}
        }
    }
    if !response.status().is_success() {
        let mut text = Vec::new();
        response.body_mut().as_reader().take(16 * 1024).read_to_end(&mut text)?;
        let text = String::from_utf8_lossy(&text);
        let text = text.trim();
        let code = response.headers().get("X-ClickHouse-Exception-Code").and_then(|code| code.to_str().ok());
        // A number, or something else than ClickHouse wrote it: its words are not for the records of errors.
        let code = code.and_then(|code| code.trim().parse::<u32>().ok());
        if code == Some(TIMEOUT_EXCEEDED) {
            bail!(timed_out(TIMEOUT));
        }
        if let Some(code) = code.filter(|_| !text.is_empty()) {
            bail!(crate::ServerError::new(text, code));
        }
        if text.is_empty() {
            bail!("HTTP {}", response.status());
        }
        bail!("{text}");
    }
    let written = response
        .headers()
        .get("X-ClickHouse-Summary")
        .and_then(|h| serde_json::from_slice::<Value>(h.as_bytes()).ok())
        .and_then(|v| v["written_rows"].as_str().and_then(|n| n.parse().ok()));
    let mut out = Output::of(op);
    let mut lines = BufReader::new(response.body_mut().as_reader());
    let mut bytes = Vec::new();
    while lines.by_ref().take(MAX_ROW as u64).read_until(b'\n', &mut bytes)? > 0 {
        ensure!(bytes.len() < MAX_ROW || bytes.ends_with(b"\n"), row_too_large());
        if !out.columns.is_empty() && out.skips() {
            bytes.clear();
            continue;
        }
        // A String holds any bytes, and the limit above may cut a character in two.
        let line = String::from_utf8_lossy(&bytes);
        if !line.trim().is_empty() {
            if out.columns.is_empty() {
                out.columns = serde_json::from_str(&line).map_err(|_| anyhow::anyhow!(t("db.clickhouse.noFormat")))?;
            } else {
                // The last line may be one cut short above.
                match serde_json::from_str::<Vec<&RawValue>>(&line) {
                    Ok(row) => {
                        if !out.push(row.into_iter().map(cell).collect()) {
                            break;
                        }
                    }
                    Err(_) => {
                        out.truncated = true;
                        break;
                    }
                }
            }
        }
        bytes.clear();
    }
    if op.action == Action::Execute {
        out.affected = written;
    } else {
        ensure!(!out.columns.is_empty(), "{}", t("db.queryNeedsRows"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_keep_their_digits() {
        let row: Vec<&RawValue> =
            serde_json::from_str(r#"[null,"a\"b",18446744073709551616,1.10,[1,"x"],true]"#).unwrap();
        let cells: Vec<_> = row.into_iter().map(cell).collect();
        let texts = [r#"a"b"#, "18446744073709551616", "1.10", r#"[1,"x"]"#, "true"];
        assert_eq!(cells[0], None);
        assert!(cells[1..].iter().map(|c| c.as_deref().unwrap()).eq(texts));
    }

    #[test]
    fn parameters_are_escaped_text() {
        assert_eq!(parameter(Value::Null), "\\N");
        assert_eq!(parameter("a\\b\tc\nd".into()), "a\\\\b\\tc\\nd");
        assert_eq!(parameter(42.into()), "42");
    }
}
