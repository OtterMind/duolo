use std::error::Error;

use crate::model::{Action, Operation};
use anyhow::{ensure, Result};
use bytes::BytesMut;
use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use duolo_core::t;
use fallible_iterator::FallibleIterator;
use postgres::config::SslMode;
use postgres::types::{to_sql_checked, Format, FromSql, IsNull, ToSql, Type};
use postgres::{Config, NoTls, Row};
use postgres_native_tls::MakeTlsConnector;
use serde_json::Value;

use super::{hex, statement, Output, Paging, TIMEOUT};

// 让 PostgreSQL 按预编译语句的实际类型解析绑定参数（也支持数值、枚举、UUID 和日期）。
#[derive(Debug)]
struct Param(Option<String>);
impl ToSql for Param {
    fn to_sql(&self, _: &Type, out: &mut BytesMut) -> Result<IsNull, Box<dyn Error + Sync + Send>> {
        if let Some(s) = &self.0 {
            out.extend_from_slice(s.as_bytes());
            Ok(IsNull::No)
        } else {
            Ok(IsNull::Yes)
        }
    }
    fn accepts(_: &Type) -> bool {
        true
    }
    fn encode_format(&self, _: &Type) -> Format {
        Format::Text
    }
    to_sql_checked!();
}

struct Raw<'a>(&'a [u8]);
impl<'a> FromSql<'a> for Raw<'a> {
    fn from_sql(_: &Type, raw: &'a [u8]) -> Result<Self, Box<dyn Error + Sync + Send>> {
        Ok(Self(raw))
    }
    fn accepts(_: &Type) -> bool {
        true
    }
}

// PostgreSQL 的 NUMERIC 以一万为基数。直接格式化可保留任意精度和小数末尾的零。
fn numeric(raw: &[u8]) -> Result<String> {
    use std::fmt::Write;
    ensure!(raw.len() >= 8, "Invalid NUMERIC header");
    let word = |offset| u16::from_be_bytes([raw[offset], raw[offset + 1]]);
    let digits = usize::from(word(0));
    let weight = i32::from(word(2) as i16);
    let scale = usize::from(word(6));
    ensure!(raw.len() == 8 + 2 * digits, "Invalid NUMERIC length");
    let mut text = match word(4) {
        0 => String::new(),
        0x4000 => String::from("-"),
        0xc000 => return Ok(String::from("NaN")),
        0xd000 => return Ok(String::from("Infinity")),
        0xf000 => return Ok(String::from("-Infinity")),
        _ => anyhow::bail!("Invalid NUMERIC sign"),
    };
    let group =
        |position: i32| usize::try_from(weight - position).ok().filter(|&i| i < digits).map_or(0, |i| word(8 + 2 * i));
    let top = weight.max(0);
    write!(text, "{}", group(top))?;
    for position in (0..top).rev() {
        write!(text, "{:04}", group(position))?;
    }
    if scale > 0 {
        text.push('.');
        let end = text.len() + scale;
        for i in 1..=scale.div_ceil(4) {
            write!(text, "{:04}", group(-(i as i32)))?;
        }
        text.truncate(end);
    }
    Ok(text)
}

fn cell(row: &Row, idx: usize) -> Result<Option<String>> {
    let ty = row.columns()[idx].type_();
    macro_rules! display {
        ($t:ty) => {
            row.try_get::<_, Option<$t>>(idx)?.map(|v| v.to_string())
        };
    }
    Ok(match *ty {
        Type::INT2 => display!(i16),
        Type::INT4 => display!(i32),
        Type::INT8 => display!(i64),
        Type::NUMERIC => row.try_get::<_, Option<Raw>>(idx)?.map(|r| numeric(r.0)).transpose()?,
        Type::OID => display!(u32),
        Type::BOOL => display!(bool),
        Type::FLOAT4 => display!(f32),
        Type::FLOAT8 => display!(f64),
        Type::UUID => display!(uuid::Uuid),
        Type::JSON | Type::JSONB => display!(Value),
        Type::DATE => display!(NaiveDate),
        Type::TIME => display!(NaiveTime),
        Type::TIMESTAMP => display!(NaiveDateTime),
        Type::TIMESTAMPTZ => display!(DateTime<Utc>),
        _ if <String as FromSql>::accepts(ty) => row.try_get(idx)?,
        _ => row.try_get::<_, Option<Raw>>(idx)?.map(|r| hex(r.0)),
    })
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
    ensure!(!host.trim().is_empty() && !db.trim().is_empty() && !user.trim().is_empty(), "Missing connection details");
    let mut cfg = Config::new();
    cfg.host(host)
        .port(port)
        .dbname(db)
        .user(user)
        .password(password)
        .connect_timeout(TIMEOUT)
        .options("-c statement_timeout=15000 -c lock_timeout=10000 -c idle_in_transaction_session_timeout=30000");
    let mut client = if tls {
        cfg.ssl_mode(SslMode::Require).connect(MakeTlsConnector::new(native_tls::TlsConnector::new()?))?
    } else {
        cfg.ssl_mode(SslMode::Disable).connect(NoTls)?
    };
    let mut tx = client.build_transaction().read_only(op.action != Action::Execute).start()?;
    let (sql, values) = statement(op,
        "SELECT table_schema::text AS schema, table_name::text AS name, table_type::text AS type FROM information_schema.tables WHERE table_schema NOT IN ('pg_catalog','information_schema') ORDER BY 1,2",
        "SELECT c.column_name::text AS name, c.data_type::text AS type, c.is_nullable::text AS nullable,
                EXISTS (SELECT 1 FROM pg_catalog.pg_index i
                        JOIN pg_catalog.pg_class r ON r.oid=i.indrelid
                        JOIN pg_catalog.pg_namespace n ON n.oid=r.relnamespace
                        JOIN pg_catalog.pg_attribute a ON a.attrelid=r.oid
                        WHERE i.indisprimary AND n.nspname=c.table_schema AND r.relname=c.table_name
                          AND a.attname=c.column_name AND a.attnum=ANY(i.indkey[0:i.indnkeyatts-1])) AS pk
         FROM information_schema.columns c WHERE c.table_name=$1 AND c.table_schema=$2 ORDER BY c.ordinal_position", Some(op.schema.as_deref().unwrap_or("public")), "strpos(lower(name), lower($1)) > 0", Paging::Limit);
    let stmt = tx.prepare(&sql)?;
    // 只读事务挡不住所有副作用（例如 `COPY … TO`）。查询必须返回结果列，和 MySQL 一样。
    ensure!(op.action != Action::Query || !stmt.columns().is_empty(), "{}", t("db.queryNeedsRows"));
    let params: Vec<_> = values
        .into_iter()
        .map(|v| {
            Param(match v {
                Value::Null => None,
                Value::String(s) => Some(s),
                v => Some(v.to_string()),
            })
        })
        .collect();
    let mut out = Output { columns: stmt.columns().iter().map(|c| c.name().to_owned()).collect(), ..Output::default() };
    {
        let mut rows = tx.query_raw(&stmt, params.iter())?;
        while let Some(row) = rows.next()? {
            if !out.truncated
                && !out.push((0..row.len()).map(|idx| cell(&row, idx)).collect::<Result<_>>()?)
                && op.action != Action::Execute
            {
                break;
            }
        }
        if op.action == Action::Execute {
            out.affected = rows.rows_affected();
        }
    }
    tx.commit()?;
    Ok(out)
}
