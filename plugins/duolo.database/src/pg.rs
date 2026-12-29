use std::error::Error;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use crate::model::{Action, Operation, Server};
use anyhow::{ensure, Result};
use bytes::BytesMut;
use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use duolo_core::{t, tf};
use fallible_iterator::FallibleIterator;
use postgres::config::{SslMode, SslNegotiation};
use postgres::error::SqlState;
use postgres::types::{to_sql_checked, Format, FromSql, IsNull, Kind, ToSql, Type};
use postgres::{Config, Row, SimpleQueryMessage, Transaction};
use postgres_native_tls::MakeTlsConnector;
use serde_json::Value;

use super::wire::Connector;
use super::{
    beginning, connect_timed_out, deadline, guard, hex, left, statement, trace, Output, Paging, Refusal, CONNECT,
    MAX_BYTES,
};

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

/// What a column holds: its text, or bytes only the server knows how to write.
enum Cell {
    Text(Option<String>),
    Bytes(Vec<u8>),
}

fn cell(row: &Row, idx: usize) -> Result<Cell> {
    let ty = row.columns()[idx].type_();
    let Some(Raw(raw)) = row.try_get::<_, Option<Raw>>(idx)? else { return Ok(Cell::Text(None)) };
    macro_rules! display {
        ($t:ty) => {
            <$t>::from_sql(ty, raw).map_err(|e| anyhow::anyhow!(e))?.to_string()
        };
    }
    // Dates before year 1 or past what `chrono` holds, `infinity` and 24:00 are left to the server.
    macro_rules! date {
        ($t:ty) => {
            match <$t>::from_sql(ty, raw) {
                Ok(v) if v.year() > 0 => v.to_string(),
                _ => return Ok(Cell::Bytes(raw.to_vec())),
            }
        };
    }
    Ok(Cell::Text(Some(match *ty {
        Type::INT2 => display!(i16),
        Type::INT4 => display!(i32),
        Type::INT8 => display!(i64),
        Type::NUMERIC => numeric(raw)?,
        Type::OID => display!(u32),
        Type::BOOL => display!(bool),
        Type::FLOAT4 => display!(f32),
        Type::FLOAT8 => display!(f64),
        Type::UUID => display!(uuid::Uuid),
        Type::BYTEA => hex(raw),
        // As the server wrote it: parsing would round large numbers and reorder keys. JSONB has its version in front.
        Type::JSONB => beginning(std::str::from_utf8(raw.get(1..).unwrap_or_default())?),
        Type::JSON | Type::XML => beginning(std::str::from_utf8(raw)?),
        Type::DATE => date!(NaiveDate),
        Type::TIMESTAMP => date!(NaiveDateTime),
        Type::TIMESTAMPTZ => date!(DateTime<Utc>),
        Type::TIME if raw != DAY_END.to_be_bytes() => display!(NaiveTime),
        _ if matches!(ty.kind(), Kind::Enum(_)) => std::str::from_utf8(raw)?.to_owned(),
        _ if <&str as FromSql>::accepts(ty) => beginning(<&str>::from_sql(ty, raw).map_err(|e| anyhow::anyhow!(e))?),
        _ => return Ok(Cell::Bytes(raw.to_vec())),
    })))
}

/// `24:00:00` in microseconds, which PostgreSQL allows as a time of day.
const DAY_END: i64 = 24 * 60 * 60 * 1_000_000;

/// A value on its way back to the server, in the binary form it came in.
#[derive(Debug)]
struct Same(Vec<u8>);
impl ToSql for Same {
    fn to_sql(&self, _: &Type, out: &mut BytesMut) -> Result<IsNull, Box<dyn Error + Sync + Send>> {
        out.extend_from_slice(&self.0);
        Ok(IsNull::No)
    }
    fn accepts(_: &Type) -> bool {
        true
    }
    to_sql_checked!();
}

/// A value of a type not read here (arrays, ranges, intervals, addresses, a database's own types), and its place.
struct Unread {
    row: usize,
    column: usize,
    ty: Type,
    value: Same,
}

/// Has the server write those values as it does in its own tools. Results come in binary form only, and there is no end
/// to the types a server may have.
fn write_out(tx: &mut Transaction<'_>, kind: &str, unread: &[Unread]) -> Result<Vec<Option<String>>> {
    let mut texts = Vec::new();
    // A statement takes 65535 parameters at most, and some servers fewer.
    for part in unread.chunks(10_000) {
        let types: Vec<Type> = part.iter().map(|u| u.ty.clone()).collect();
        let each: Vec<String> = (1..=part.len())
            .map(|i| match kind {
                // Its `format` writes arrays as they are written in SQL.
                "cockroachdb" => format!("${i}::text"),
                _ => format!("format('%s', ${i})"),
            })
            .collect();
        let stmt = tx.prepare_typed(&format!("SELECT ARRAY[{}]::text[]", each.join(",")), &types)?;
        let values: Vec<&(dyn ToSql + Sync)> = part.iter().map(|u| &u.value as _).collect();
        texts.extend(tx.query_one(&stmt, &values)?.try_get::<_, Vec<Option<String>>>(0)?);
    }
    Ok(texts)
}

/// How long a statement may take and wait, set in the transaction: poolers (PgBouncer, and the ones clouds put in front)
/// refuse settings sent on connecting, and one set for the session would stay for whoever gets the connection next.
fn limits(kind: &str, most: Duration) -> String {
    let (most, locked) = (most.as_millis(), most.as_millis().min(10_000));
    match kind {
        // Forked from PostgreSQL before it had the others.
        "gaussdb" | "opengauss" => format!("SET LOCAL statement_timeout={most}"),
        // Greenplum 6 is PostgreSQL 9.4, which has no limit for an idle transaction.
        "greenplum" => format!("SET LOCAL statement_timeout={most}; SET LOCAL lock_timeout={locked}"),
        _ => {
            format!(
                "SET LOCAL statement_timeout={most}; SET LOCAL lock_timeout={locked}; \
                 SET LOCAL idle_in_transaction_session_timeout=30000"
            )
        }
    }
}

/// The client looks up types it doesn't know with statements it keeps prepared. A pooler gives the server's connection to
/// others after the transaction, and these with it, where the next one of the same name fails.
fn forget_lookups(tx: &mut Transaction<'_>) -> Result<()> {
    let ours = "SELECT name FROM pg_catalog.pg_prepared_statements WHERE name ~ '^s[0-9]+$' AND prepare_time >= now()";
    let names: Vec<String> = tx
        .simple_query(ours)?
        .iter()
        .filter_map(|m| if let SimpleQueryMessage::Row(row) = m { row.get(0) } else { None })
        .map(|name| format!("DEALLOCATE {name}"))
        .collect();
    Ok(tx.batch_execute(&names.join(";"))?)
}

fn pick(s: &Server, until: Instant) -> Result<Option<SocketAddr>> {
    trace::step("connect: find the address");
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let most = until.min(Instant::now() + CONNECT);
    let picked =
        runtime.block_on(async { tokio::time::timeout_at(most.into(), crate::dial::pick(&s.host, s.port)).await });
    // The lookup can't be stopped, and isn't waited for.
    runtime.shutdown_background();
    let Ok(picked) = picked else { anyhow::bail!(connect_timed_out()) };
    Ok(picked?.map(|address| SocketAddr::new(address, s.port)))
}

pub(super) fn run(
    s: &Server,
    via: Option<SocketAddr>,
    password: &str,
    op: &Operation,
    until: Instant,
) -> Result<Output> {
    // The client gives each address of a name the whole time, one after the other, and looking it up none at all.
    let via = match via {
        None if !s.host.starts_with('/') => pick(s, until)?,
        via => via,
    };
    let mut tries = 0..5;
    loop {
        let result = attempt(s, via, password, op, until);
        // A name left on a pooler's connection all the same, by a transaction that failed. It comes up while preparing,
        // before anything ran, and the next try uses other names.
        let taken = result.as_ref().is_err_and(|e| {
            e.downcast_ref::<postgres::Error>().and_then(|e| e.code()) == Some(&SqlState::DUPLICATE_PSTATEMENT)
        });
        if !taken || tries.next().is_none() {
            // What this end refused, not the server, comes as the reason the connection was lost.
            return result.map_err(|e| {
                let own = |cause: &(dyn Error + 'static)| {
                    cause.downcast_ref::<std::io::Error>()?.get_ref()?.downcast_ref::<Refusal>().cloned()
                };
                match e.chain().find_map(own) {
                    Some(refusal) => refusal.into(),
                    None => e,
                }
            });
        }
    }
}

fn attempt(s: &Server, via: Option<SocketAddr>, password: &str, op: &Operation, until: Instant) -> Result<Output> {
    ensure!(!s.database.trim().is_empty(), "{}", t("db.missingDetails"));
    if op.action == Action::Query {
        if let Some(name) = guard::reaches_out(&op.sql) {
            anyhow::bail!("{}", tf("db.sideEffect", &[("name", &name)]));
        }
    }
    let mut cfg = Config::new();
    if let Some(address) = via {
        // `host` stays the name the certificate is checked against.
        cfg.hostaddr(address.ip());
    }
    cfg.host(&s.host)
        .port(via.map_or(s.port, |a| a.port()))
        .dbname(&s.database)
        .user(&s.user)
        .password(password)
        .connect_timeout(left(deadline(until))?);
    let tls = s.tls.then(|| native_tls::TlsConnector::new().map(MakeTlsConnector::new)).transpose()?;
    // For the client to go through `Connector` right away, also without TLS: "direct" is TLS without asking the server
    // first, which `Connector` does itself.
    let negotiation = SslNegotiation::Direct;
    let gauss = matches!(s.driver.kind, "gaussdb" | "opengauss");
    // A socket's folder instead of a host: the client has no TLS without a host's name, so no `Connector` either, and
    // a row of any size is taken in.
    let mode = if s.host.starts_with('/') && !s.tls { SslMode::Disable } else { SslMode::Require };
    trace::step("connect and sign in");
    let mut client = cfg.ssl_mode(mode).ssl_negotiation(negotiation).connect(Connector { tls, gauss, until })?;
    trace::step("start transaction");
    let mut tx = client.build_transaction().read_only(op.action != Action::Execute).start()?;
    tx.batch_execute(&limits(s.driver.kind, left(deadline(until))?))?;
    let (sql, values) = statement(op,
        "SELECT table_schema::text AS schema, table_name::text AS name, table_type::text AS type FROM information_schema.tables WHERE table_schema NOT IN ('pg_catalog','information_schema')",
        "SELECT c.column_name::text AS name, c.data_type::text AS type, c.is_nullable::text AS nullable,
                EXISTS (SELECT 1 FROM pg_catalog.pg_constraint k
                        JOIN pg_catalog.pg_class r ON r.oid=k.conrelid
                        JOIN pg_catalog.pg_namespace n ON n.oid=r.relnamespace
                        JOIN pg_catalog.pg_attribute a ON a.attrelid=r.oid
                        WHERE k.contype='p' AND n.nspname=c.table_schema AND r.relname=c.table_name
                          AND a.attname=c.column_name AND a.attnum = ANY (k.conkey)) AS pk
         FROM information_schema.columns c WHERE c.table_name=$1 AND c.table_schema=COALESCE(NULLIF($2::text,''), current_schema()::text) ORDER BY c.ordinal_position", Some(op.schema.as_deref().unwrap_or("")), "strpos(lower(name), lower($1)) > 0", Paging::Limit);
    trace::step("prepare");
    let stmt = tx.prepare(&sql)?;
    // A read-only transaction doesn't hold back everything (`COPY … TO`): a query must return columns, as for MySQL.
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
    let mut out = Output { columns: stmt.columns().iter().map(|c| c.name().to_owned()).collect(), ..Output::of(op) };
    let mut unread = Vec::new();
    let mut read = |row: Row, out: &mut Output| -> Result<bool> {
        if out.skips() {
            return Ok(true);
        }
        let mut cells = Vec::with_capacity(row.len());
        let mut later = Vec::new();
        for column in 0..row.len() {
            cells.push(match cell(&row, column)? {
                Cell::Text(text) => text,
                // What it stays if the server can't write it.
                Cell::Bytes(bytes) => {
                    let text = hex(&bytes);
                    let ty = row.columns()[column].type_().clone();
                    if bytes.len() <= MAX_BYTES {
                        later.push(Unread { row: out.rows.len(), column, ty, value: Same(bytes) });
                    }
                    Some(text)
                }
            });
        }
        let kept = out.push(cells);
        if kept {
            unread.append(&mut later);
        }
        Ok(kept)
    };
    trace::step("run");
    if op.action == Action::Execute {
        let mut rows = tx.query_raw(&stmt, params.iter())?;
        while let Some(row) = rows.next()? {
            if !out.truncated {
                read(row, &mut out)?;
            }
        }
        out.affected = rows.rows_affected();
    } else {
        // The server is asked for one row more than fits, not for all there are: it would send them all before the
        // connection can be used again.
        let params: Vec<&(dyn ToSql + Sync)> = params.iter().map(|p| p as _).collect();
        let portal = tx.bind(&stmt, &params)?;
        let mut rows = tx.query_portal_raw(&portal, i32::try_from(out.wanted()).unwrap_or(i32::MAX))?;
        while let Some(row) = rows.next()? {
            if !read(row, &mut out)? {
                break;
            }
        }
    }
    // Behind a pooler the server's connection goes on to others: nothing prepared stays on it.
    let looked_up = stmt.params().iter().chain(stmt.columns().iter().map(|c| c.type_()));
    let looked_up = looked_up.into_iter().any(|ty| Type::from_oid(ty.oid()).is_none());
    drop(stmt);
    if looked_up {
        forget_lookups(&mut tx)?;
    }
    // The limit is each statement's own, and there were several.
    left(until)?;
    trace::step("commit");
    tx.commit()?;
    if !unread.is_empty() {
        // Apart from the statement, which this can't undo any more.
        let mut write = |part: &[Unread]| {
            let mut tx = client.build_transaction().read_only(true).start()?;
            tx.batch_execute(&limits(s.driver.kind, left(deadline(until))?))?;
            let texts = write_out(&mut tx, s.driver.kind, part)?;
            tx.commit()?;
            for (at, text) in part.iter().zip(texts) {
                out.set(at.row, at.column, text);
            }
            anyhow::Ok(())
        };
        if write(&unread).is_err() {
            // One value the server doesn't take back (a `ROW(…)`) fails them all: each type by itself then.
            unread.sort_by_key(|u| u.ty.oid());
            for part in unread.chunk_by(|a, b| a.ty == b.ty) {
                if Instant::now() < until {
                    let _ = write(part);
                }
            }
        }
    }
    Ok(out)
}
