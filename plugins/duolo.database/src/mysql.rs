//! MySQL 与 MariaDB 共用预编译协议，参数和 SQL 分开发送。
use crate::model::{Action, Operation};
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
use tokio::time::{timeout, timeout_at, Instant};

use super::{hex, statement, Output, Paging, TIMEOUT};

const TABLES: &str = "SELECT table_schema AS `schema`, table_name AS name, table_type AS type
    FROM information_schema.tables WHERE table_schema=DATABASE() ORDER BY table_name";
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
        "BINARY" | "VARBINARY" | "GEOMETRY" | "TINYBLOB" | "BLOB" | "MEDIUMBLOB" | "LONGBLOB" => {
            hex(row.try_get_unchecked::<&[u8], _>(i)?)
        }
        // DECIMAL 的协议表示也是文本，可以保留全部精度及末尾的零。
        _ => row.try_get_unchecked::<String, _>(i)?,
    }))
}

async fn execute(conn: &mut MySqlConnection, database: &str, op: &Operation) -> Result<Output> {
    if op.action != Action::Execute {
        conn.execute("SET SESSION TRANSACTION READ ONLY").await?;
    }
    conn.execute("START TRANSACTION").await?;
    let (sql, params) = statement(
        op,
        TABLES,
        COLUMNS,
        Some(op.schema.as_deref().unwrap_or(database)),
        "locate(lower(?), lower(name)) > 0",
        Paging::Limit,
    );
    let stmt = conn.prepare(&sql).await?;
    ensure!(op.action != Action::Query || !stmt.columns().is_empty(), "{}", t("db.queryNeedsRows"));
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
    let mut out = Output { columns: stmt.columns().iter().map(|c| c.name().to_owned()).collect(), ..Output::default() };
    let mut stream = conn.fetch_many(q);
    while let Some(item) = stream.try_next().await? {
        match item {
            Either::Right(row) if !out.truncated => {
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
    conn.execute("COMMIT").await?;
    Ok(out)
}

pub(super) fn run(
    host: &str,
    port: u16,
    db: &str,
    user: &str,
    tls: bool,
    password: &str,
    op: &Operation,
) -> Result<Output> {
    let options = MySqlConnectOptions::new()
        .host(host)
        .port(port)
        .database(db)
        .username(user)
        .password(password)
        .pipes_as_concat(false)
        .no_engine_substitution(false)
        .timezone(None)
        .ssl_mode(if tls { MySqlSslMode::VerifyIdentity } else { MySqlSslMode::Disabled })
        .disable_statement_logging();
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    runtime.block_on(async {
        let deadline = Instant::now() + TIMEOUT;
        let mut conn = timeout_at(deadline, options.connect()).await??;
        // 会话级命名锁随连接关闭自动释放。负载均衡后的不同实例可能使用相同的连接号。
        let marker = format!("duolo:{}", uuid::Uuid::new_v4());
        timeout_at(deadline, query("SELECT GET_LOCK(?, 0)").bind(&marker).fetch_one(&mut conn)).await??;
        let result = timeout_at(deadline, execute(&mut conn, db, op)).await;
        if result.is_err() || matches!(&result, Ok(Ok(out)) if out.truncated && op.action != Action::Execute) {
            let _ = timeout(std::time::Duration::from_secs(2), cancel(&options, &marker)).await;
        }
        result?
    })
}

async fn cancel(options: &MySqlConnectOptions, marker: &str) -> Result<()> {
    let mut control = options.connect().await?;
    let owner = query("SELECT IS_USED_LOCK(?)").bind(marker).fetch_one(&mut control).await?;
    if let Some(id) = owner.try_get_unchecked::<Option<u64>, _>(0)? {
        control.execute(format!("KILL CONNECTION {id}").as_str()).await?;
    }
    Ok(())
}
