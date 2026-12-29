//! MySQL and the databases that speak its protocol. Prepared statements: parameters are sent apart from the SQL.
use std::net::SocketAddr;
use std::time::Instant;

use crate::model::{Action, Operation, Server};
use anyhow::{ensure, Result};
use chrono::{NaiveDate, NaiveDateTime};
use duolo_core::t;
use futures_util::TryStreamExt;
use serde_json::Value;
use sqlx_core::{
    column::Column, connection::ConnectOptions, executor::Executor, query::query, row::Row, statement::Statement,
    type_info::TypeInfo, types::Type, value::ValueRef, Either,
};
use sqlx_mysql::{types::MySqlTime, MySql, MySqlConnectOptions, MySqlConnection, MySqlRow, MySqlSslMode};
use tokio::time::{timeout, timeout_at};

use super::{
    connect_timed_out, deadline, dial, hex, mysql_text, statement, timed_out, trace, Output, Paging, CONNECT, TIMEOUT,
};

pub(super) const TABLES: &str = "SELECT table_schema AS `schema`, table_name AS name, table_type AS type
    FROM information_schema.tables WHERE table_schema=DATABASE()";
const COLUMNS: &str = "SELECT column_name AS name, column_type AS type, is_nullable AS nullable,
    column_key='PRI' AS pk FROM information_schema.columns
    WHERE table_name=? AND table_schema=? ORDER BY ordinal_position";

fn cell(row: &MySqlRow, i: usize, action: Action) -> Result<Option<String>> {
    if row.try_get_raw(i)?.is_null() {
        return Ok(None);
    }
    // 两个结构查询的前三列都是文本。MySQL 8 会把系统表中区分大小写的名称也标成二进制。
    if action == Action::Schema && i < 3 {
        return Ok(Some(row.try_get_unchecked::<String, _>(i)?));
    }
    let ty = row.column(i).type_info();
    Ok(Some(match ty.name() {
        _ if <u64 as Type<MySql>>::compatible(ty) => row.try_get::<u64, _>(i)?.to_string(),
        "BOOLEAN" | "TINYINT" | "SMALLINT" | "MEDIUMINT" | "INT" | "BIGINT" => {
            row.try_get_unchecked::<i64, _>(i)?.to_string()
        }
        "BIT" | "YEAR" => row.try_get_unchecked::<u64, _>(i)?.to_string(),
        "FLOAT" => row.try_get::<f32, _>(i)?.to_string(),
        "DOUBLE" => row.try_get::<f64, _>(i)?.to_string(),
        "DATE" => row.try_get::<NaiveDate, _>(i)?.to_string(),
        "DATETIME" | "TIMESTAMP" => row.try_get_unchecked::<NaiveDateTime, _>(i)?.to_string(),
        "TIME" => row.try_get::<MySqlTime, _>(i)?.to_string(),
        "GEOMETRY" => hex(row.try_get_unchecked::<&[u8], _>(i)?),
        // Also text that tells upper from lower case (`utf8mb4_bin`, and names in `SHOW`): MySQL marks it as binary too,
        // and the driver doesn't pass on the character set that tells them apart. So it goes by what is in it.
        "BINARY" | "VARBINARY" | "TINYBLOB" | "BLOB" | "MEDIUMBLOB" | "LONGBLOB" => {
            let bytes = row.try_get_unchecked::<&[u8], _>(i)?;
            match std::str::from_utf8(bytes) {
                Ok(text) if !text.contains(|c: char| c.is_control() && !matches!(c, '\t' | '\n' | '\r')) => {
                    text.to_owned()
                }
                _ => hex(bytes),
            }
        }
        // DECIMAL 的协议表示也是文本，可以保留全部精度及末尾的零。
        _ => row.try_get_unchecked::<String, _>(i)?,
    }))
}

async fn execute(conn: &mut MySqlConnection, s: &Server, op: &Operation) -> Result<Output> {
    trace::step("start transaction");
    if s.driver.read_only && op.action != Action::Execute {
        conn.execute("SET SESSION TRANSACTION READ ONLY").await?;
    }
    conn.execute("START TRANSACTION").await?;
    let (sql, params) = statement(
        op,
        TABLES,
        COLUMNS,
        Some(op.schema.as_deref().unwrap_or(&s.database)),
        "locate(lower(?), lower(name)) > 0",
        Paging::Limit,
    );
    if !s.driver.read_only && op.action != Action::Execute {
        let escapes = mysql_text::escapes(conn).await?;
        ensure!(mysql_text::reads(&sql, escapes), "{}", t("db.queryNeedsRows"));
    }
    trace::step("prepare");
    let stmt = conn.prepare(&sql).await?;
    if op.action == Action::Query && stmt.columns().is_empty() {
        // Preparing doesn't tell the columns of some statements that do return rows (`SHOW CREATE TABLE`).
        let escapes = mysql_text::escapes(conn).await?;
        ensure!(mysql_text::reads(&sql, escapes), "{}", t("db.queryNeedsRows"));
    }
    ensure!(stmt.parameters() == Some(Either::Right(params.len())), "{}", t("db.parameterCount"));
    let mut q = stmt.query();
    for v in params {
        q = match v {
            Value::Null => q.bind(None::<String>),
            Value::Bool(b) => q.bind(b),
            Value::Number(n) if n.is_i64() => q.bind(n.as_i64()),
            Value::Number(n) if n.is_u64() => q.bind(n.as_u64()),
            Value::Number(n) => q.bind(n.as_f64()),
            Value::String(s) => q.bind(s),
            v => q.bind(v.to_string()),
        };
    }
    let mut out = Output { columns: stmt.columns().iter().map(|c| c.name().to_owned()).collect(), ..Output::of(op) };
    trace::step("run");
    let mut stream = conn.fetch_many(q);
    while let Some(item) = stream.try_next().await? {
        match item {
            Either::Right(row) if !out.truncated => {
                if out.columns.is_empty() {
                    out.columns = row.columns().iter().map(|c| c.name().to_owned()).collect();
                }
                if out.skips() {
                    continue;
                }
                if !out.push((0..row.len()).map(|i| cell(&row, i, op.action)).collect::<Result<_>>()?)
                    && op.action != Action::Execute
                {
                    // 此连接仅服务当前请求，丢弃它即可结束只读事务。
                    return Ok(out);
                }
            }
            Either::Left(result) if op.action == Action::Execute => out.affected = Some(result.rows_affected()),
            _ => {}
        }
    }
    drop(stream);
    trace::step("commit");
    conn.execute("COMMIT").await?;
    Ok(out)
}

/// Where and as whom to connect.
fn options(s: &Server, via: Option<SocketAddr>, password: &str) -> MySqlConnectOptions {
    let (host, port) = via.map_or_else(|| (s.host.clone(), s.port), |a| (a.ip().to_string(), a.port()));
    let mut options = MySqlConnectOptions::new()
        .host(&host)
        .port(port)
        .database(&s.database)
        .username(&s.user)
        .pipes_as_concat(false)
        .no_engine_substitution(false)
        .timezone(None)
        .ssl_mode(match via {
            _ if !s.tls => MySqlSslMode::Disabled,
            None => MySqlSslMode::VerifyIdentity,
            // The driver compares the certificate's name with the address it connects to, the tunnel's end here. It
            // still has to be one the system trusts, and SSH leads to the server.
            Some(_) => MySqlSslMode::VerifyCa,
        })
        .disable_statement_logging();
    // An account without one refuses even an empty password.
    if !password.is_empty() {
        options = options.password(password);
    }
    options
}

/// Connects and signs in, in a time of its own. Also how to connect to the same server again.
pub(super) async fn connect(
    s: &Server,
    via: Option<SocketAddr>,
    password: &str,
    until: Instant,
) -> Result<(MySqlConnection, MySqlConnectOptions)> {
    let mut options = options(s, via, password);
    let work = async {
        // The driver tries the addresses of a name in turn, each for as long as the system waits. With TLS it needs the
        // name, for the certificate.
        if via.is_none() && !s.tls {
            trace::step("connect: find the address");
            if let Some(address) = dial::pick(&s.host, s.port).await? {
                options = options.host(&address.to_string());
            }
        }
        trace::step("connect and sign in");
        let conn = options.connect().await?;
        anyhow::Ok((conn, options))
    };
    timeout_at(until.min(Instant::now() + CONNECT).into(), work)
        .await
        .map_err(|_| anyhow::anyhow!(connect_timed_out()))?
}

pub(super) fn run(
    s: &Server,
    via: Option<SocketAddr>,
    password: &str,
    op: &Operation,
    until: Instant,
) -> Result<Output> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let result = runtime.block_on(async {
        let (mut conn, options) = connect(s, via, password, until).await?;
        let deadline = deadline(until).into();
        let late = |_| anyhow::anyhow!(timed_out(TIMEOUT));
        // A named lock tells this connection apart, for `cancel`: servers behind one load balancer may use the same
        // connection number. The server lets it go with the connection.
        let marker = format!("duolo:{}", uuid::Uuid::new_v4());
        trace::step("named lock");
        let lock = query("SELECT GET_LOCK(?, 0)").bind(&marker).fetch_one(&mut conn);
        let locked = match timeout_at(deadline, lock).await.map_err(late)? {
            Ok(_) => true,
            // Not every server has named locks (OceanBase 4.1). Its statement ends with the connection then.
            Err(sqlx_core::Error::Database(_)) => false,
            Err(e) => return Err(e.into()),
        };
        let result = timeout_at(deadline, execute(&mut conn, s, op)).await;
        let stopped =
            result.is_err() || matches!(&result, Ok(Ok(out)) if out.truncated && op.action != Action::Execute);
        if locked && stopped {
            trace::step("cancel");
            let _ = timeout(std::time::Duration::from_secs(2), cancel(&options, &marker)).await;
        }
        result.map_err(late)?
    });
    // Dropping it would wait for a name still being looked up.
    runtime.shutdown_background();
    result
}

async fn cancel(options: &MySqlConnectOptions, marker: &str) -> Result<()> {
    let mut control = options.connect().await?;
    let owner = query("SELECT IS_USED_LOCK(?)").bind(marker).fetch_one(&mut control).await?;
    if let Some(id) = owner.try_get_unchecked::<Option<u64>, _>(0)? {
        control.execute(format!("KILL CONNECTION {id}").as_str()).await?;
    }
    Ok(())
}
