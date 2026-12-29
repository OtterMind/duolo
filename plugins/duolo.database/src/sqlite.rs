use std::path::Path;
use std::time::Instant;

use crate::model::{Action, Operation};
use anyhow::{ensure, Result};
use rusqlite::fallible_iterator::FallibleIterator;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::limits::Limit;
use rusqlite::types::{Value, ValueRef};
use rusqlite::{params_from_iter, Batch, Connection, OpenFlags};

use super::{deadline, hex, left, statement, Output, Paging, MAX_ROW};

pub(super) fn run(path: &Path, op: &Operation, until: Instant) -> Result<Output> {
    ensure!(path.is_absolute() && path.is_file(), "{}", duolo_core::tf("db.fileMissing", &[("database", &"SQLite")]));
    let write = op.action == Action::Execute;
    let flags = if write { OpenFlags::SQLITE_OPEN_READ_WRITE } else { OpenFlags::SQLITE_OPEN_READ_ONLY };
    // 不接收 URI 或 CREATE 标志；文件不存在时不能悄悄建一个空数据库。
    let mut db = Connection::open_with_flags(path, flags)?;
    let deadline = deadline(until);
    db.busy_timeout(left(deadline)?)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON;")?;
    db.set_limit(Limit::SQLITE_LIMIT_LENGTH, MAX_ROW as i32)?;
    db.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0)?;
    db.progress_handler(1000, Some(move || Instant::now() >= deadline));
    if !write {
        return execute(&db, op);
    }
    // 单条语句的 FAIL 冲突策略也可能保留部分改动。只有执行和读取 RETURNING 都成功才提交。
    let tx = db.transaction()?;
    let result = execute(&tx, op);
    tx.authorizer(None::<fn(AuthContext<'_>) -> Authorization>);
    let output = result?;
    tx.commit()?;
    Ok(output)
}

fn execute(db: &Connection, op: &Operation) -> Result<Output> {
    let write = op.action == Action::Execute;
    let (sql, values) = statement(op,
        "SELECT 'main' AS schema, name, type FROM sqlite_schema WHERE type IN ('table','view') AND name NOT GLOB 'sqlite_*'",
        "SELECT name, type, \"notnull\", pk FROM pragma_table_xinfo(?1) ORDER BY cid", None, "instr(lower(name), lower(?1)) > 0", Paging::Limit);
    if op.action != Action::Schema {
        db.authorizer(Some(|ctx: AuthContext<'_>| match ctx.action {
            AuthAction::Attach { .. }
            | AuthAction::Detach { .. }
            | AuthAction::Pragma { .. }
            | AuthAction::Transaction { .. }
            | AuthAction::Savepoint { .. } => Authorization::Deny,
            AuthAction::Function { function_name } if function_name.eq_ignore_ascii_case("load_extension") => {
                Authorization::Deny
            }
            _ => Authorization::Allow,
        }));
    }
    let mut batch = Batch::new(db, &sql);
    let mut stmt = batch.next()?.ok_or_else(|| anyhow::anyhow!("Empty SQL statement"))?;
    ensure!(batch.next()?.is_none(), "Run one SQL statement at a time");
    ensure!(write || stmt.readonly(), "A read-only connection is required for queries");
    let values = values.into_iter().map(|v| match v {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Bool(b) => Value::Integer(i64::from(b)),
        serde_json::Value::Number(n) => match n.as_i64() {
            Some(i) => Value::Integer(i),
            None if n.is_u64() => Value::Text(n.to_string()),
            None => Value::Real(n.as_f64().unwrap_or_default()),
        },
        serde_json::Value::String(s) => Value::Text(s),
        v => Value::Text(v.to_string()),
    });
    let mut out = Output { columns: stmt.column_names().into_iter().map(str::to_owned).collect(), ..Output::of(op) };
    let count = out.columns.len();
    let mut rows = stmt.query(params_from_iter(values))?;
    while let Some(row) = rows.next()? {
        if out.truncated || out.skips() {
            continue;
        }
        let cells = (0..count)
            .map(|i| {
                Ok(match row.get_ref(i)? {
                    ValueRef::Null => None,
                    ValueRef::Integer(n) => Some(n.to_string()),
                    ValueRef::Real(n) => Some(n.to_string()),
                    ValueRef::Text(s) => Some(String::from_utf8_lossy(s).into_owned()),
                    ValueRef::Blob(b) => Some(hex(b)),
                })
            })
            .collect::<rusqlite::Result<_>>()?;
        if !out.push(cells) && !write {
            break;
        }
    }
    if write {
        out.affected = Some(db.changes());
    }
    Ok(out)
}
