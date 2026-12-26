use duolo_core::{t, tf};
use duolo_db::{Access, Action, Connection, Operation, Output, Secrets, Server, Target};
use serde_json::{json, Value};

fn run(c: &Connection, password: &str, op: &Operation, access: Access) -> anyhow::Result<Output> {
    duolo_db::run(c, &Secrets { password: password.into(), ssh: String::new() }, op, access)
}

fn op(action: Action, sql: &str, params: Vec<Value>) -> Operation {
    Operation {
        action,
        offset: 0,
        cell: None,
        search: String::new(),
        sql: sql.into(),
        params,
        schema: None,
        table: None,
    }
}

/// `sql` gives more than 200 rows in a fixed order, of one column.
fn check_pages(run: impl Fn(&Operation) -> anyhow::Result<duolo_db::Output>, sql: &str, rows: usize) {
    let mut page = op(Action::Query, sql, vec![]);
    let first = run(&page).unwrap();
    assert_eq!((first.rows.len(), first.truncated), (200, true));
    page.offset = 200;
    let second = run(&page).unwrap();
    assert_eq!((second.rows.len(), second.truncated), (rows - 200, false));
    assert!(!first.rows.contains(&second.rows[0]));
    page.offset = 199;
    page.cell = Some(0);
    let one = run(&page).unwrap();
    assert_eq!((one.rows.as_slice(), one.truncated), (&first.rows[199..], false));
    page.offset = rows as u32;
    let none = run(&page).unwrap();
    assert!(none.rows.is_empty() && !none.truncated && none.columns.len() == 1);
}

fn exercise(c: &Connection, password: &str, insert: &str) {
    let write = |sql| run(c, password, &op(Action::Execute, sql, vec![]), Access::Write);
    write("CREATE TEMPORARY TABLE throwaway (n INTEGER)").unwrap();
    write("CREATE TABLE driver_rows (id INTEGER PRIMARY KEY, name TEXT)").unwrap();
    let insert = op(Action::Execute, insert, vec![json!(1), json!("O'Brien")]);
    assert!(run(c, password, &insert, Access::Read).is_err());
    assert_eq!(run(c, password, &insert, Access::Write).unwrap().affected, Some(1));
    let mut schema = op(Action::Schema, "", vec![]);
    assert!(run(c, password, &schema, Access::Read)
        .unwrap()
        .rows
        .iter()
        .any(|r| r[1].as_deref() == Some("driver_rows")));
    schema.search = "DRIVER_ROWS".into();
    let matches = run(c, password, &schema, Access::Read).unwrap();
    assert!(matches.rows.iter().any(|r| r[1].as_deref() == Some("driver_rows")));
    schema.offset = matches.rows.len() as u32;
    assert!(run(c, password, &schema, Access::Read).unwrap().rows.is_empty());
    schema.offset = 0;
    schema.search.clear();
    schema.table = Some("driver_rows".into());
    let columns = run(c, password, &schema, Access::Read).unwrap();
    assert_eq!(columns.rows[0][0].as_deref(), Some("id"));
    assert_eq!(columns.rows[1][0].as_deref(), Some("name"));
    assert!(columns.columns.iter().any(|n| n == "pk"));
    assert!(write("DELETE FROM driver_rows; SELECT 1").is_err());
    assert!(run(c, password, &op(Action::Query, "DELETE FROM driver_rows", vec![]), Access::Read).is_err());
    let read =
        run(c, password, &op(Action::Query, "SELECT id, name, NULLIF('a','a') FROM driver_rows", vec![]), Access::Read)
            .unwrap();
    assert_eq!(read.rows, vec![vec![Some("1".into()), Some("O'Brien".into()), None]]);
    let many = "WITH RECURSIVE ns(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM ns WHERE n<250) SELECT n FROM ns";
    let read = run(c, password, &op(Action::Query, many, vec![]), Access::Read).unwrap();
    assert_eq!(read.rows.len(), 200);
    assert!(read.truncated);
    check_pages(|op| run(c, password, op, Access::Read), &format!("{many} ORDER BY n"), 250);
    write("DROP TABLE driver_rows").unwrap();
}

fn file(kind: &str, path: &std::path::Path) -> Target {
    serde_json::from_value(json!({ "kind": kind, "path": path })).unwrap()
}

#[test]
fn sqlite_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.sqlite");
    let c = Connection { projects: Vec::new(), id: "test".into(), name: "test".into(), target: file("sqlite", &path) };
    let read = op(Action::Query, "SELECT 1", vec![]);
    assert!(run(&c, "", &read, Access::Read).is_err());
    assert!(!path.exists());
    rusqlite::Connection::open(&path).unwrap();
    exercise(&c, "", "INSERT INTO driver_rows VALUES (?1, ?2)");
    assert!(run(&c, "", &op(Action::Execute, "ATTACH ':memory:' AS other", vec![]), Access::Write).is_err());
}

#[test]
#[ignore = "requires an isolated PostgreSQL database with DUOLO_TEST_PG_PORT and DUOLO_TEST_PG_PASSWORD"]
fn postgres_server() {
    let (c, password, _) = postgres_fixture();
    exercise(&c, &password, "INSERT INTO driver_rows VALUES ($1, $2)");
    let read = run(
        &c,
        &password,
        &op(Action::Query, "SELECT 123.4500, -0.0010, 10000000000000000000::numeric, 'NaN'::numeric", vec![]),
        Access::Read,
    )
    .unwrap();
    assert_eq!(read.rows[0], ["123.4500", "-0.0010", "10000000000000000000", "NaN"].map(|s| Some(s.to_owned())));
    // 只读查询必须返回结果列：只读事务挡不住 `COPY … TO` 这类副作用，`SET` 也会改掉连接的设置。
    for sql in ["COPY (SELECT 1) TO STDOUT", "SET search_path TO public", "CHECKPOINT"] {
        let err = run(&c, &password, &op(Action::Query, sql, vec![]), Access::Read).unwrap_err();
        assert!(format!("{err:#}").contains(&t("db.queryNeedsRows")), "{sql}: {err:#}");
    }
}

/// The server's own types, and values only it can write. With DUOLO_TEST_PG_PORT at a PgBouncer in transaction mode this
/// also checks that nothing is left on its connections.
#[test]
#[ignore = "requires an isolated PostgreSQL database"]
fn postgres_types_and_what_reads_may_call() {
    let (c, password, _) = postgres_fixture();
    let read = |sql: &str| run(&c, &password, &op(Action::Query, sql, vec![]), Access::Read);
    let write = |sql: &str| run(&c, &password, &op(Action::Execute, sql, vec![]), Access::Write);
    let _ = write("DROP TABLE IF EXISTS feelings");
    let _ = write("DROP TYPE IF EXISTS mood");
    write("CREATE TYPE mood AS ENUM ('ok', 'sad')").unwrap();
    write("CREATE TABLE feelings (m mood, past mood[])").unwrap();
    for (sql, text) in [
        ("'ok'::mood", "ok"),
        ("ARRAY['ok','sad']::mood[]", "{ok,sad}"),
        ("ARRAY[1,NULL,3]", "{1,NULL,3}"),
        ("'10.0.0.1'::inet", "10.0.0.1"),
        ("'1 day 02:03'::interval", "1 day 02:03:00"),
        ("int4range(1,5)", "[1,5)"),
        ("'<a/>'::xml", "<a/>"),
        (r"'\x01ff'::bytea", "0x01ff"),
        (r#"'{"b":1,"a":12345678901234567890.123}'::json"#, r#"{"b":1,"a":12345678901234567890.123}"#),
        (r#"'{"a":12345678901234567890.123}'::jsonb"#, r#"{"a": 12345678901234567890.123}"#),
        ("'infinity'::timestamp", "infinity"),
        ("'0044-03-15 BC'::date", "0044-03-15 BC"),
        ("'24:00'::time", "24:00:00"),
        ("'2026-02-01 12:34:56'::timestamp", "2026-02-01 12:34:56"),
    ] {
        assert_eq!(read(&format!("SELECT {sql}, NULL::int[]")).unwrap().rows, [[Some(text.into()), None]], "{sql}");
    }
    let mixed = read("SELECT ROW(1, 2), ARRAY[1,2], '1 day'::interval").unwrap().rows.remove(0);
    assert!(mixed[0].as_deref().unwrap().starts_with("0x"), "the server doesn't take this back: {mixed:?}");
    assert_eq!(mixed[1..], ["{1,2}", "1 day"].map(|v| Some(v.into())), "the others are written all the same");
    let added = write("INSERT INTO feelings VALUES ('ok', '{sad}') RETURNING *").unwrap();
    assert_eq!((added.affected, &added.rows[0][1]), (Some(1), &Some("{sad}".into())));
    let begun = std::time::Instant::now();
    let long = read("SELECT array_agg(i), repeat('x', 40000000) FROM generate_series(1, 9) i").unwrap_err();
    assert!(begun.elapsed().as_secs() < 10, "the connection ends at once");
    assert!(format!("{long:#}").contains(&tf("db.rowTooLarge", &[("size", &"32 MB")])), "{long:#}");
    let long = read("SELECT repeat('x', 30000000), ARRAY(SELECT generate_series(1, 50000)), 1").unwrap();
    assert_eq!((long.cut.as_slice(), &long.rows[0][2]), (&[[0, 0], [0, 1]][..], &Some("1".into())));
    assert!(long.rows[0][1].as_ref().unwrap().starts_with("{1,2,3,"));
    // Of a large result only what fits is asked for: all of it would take the server minutes to send.
    let begun = std::time::Instant::now();
    let large = read("SELECT i, repeat('x', 1000) FROM generate_series(1, 5000000) i").unwrap();
    let took = begun.elapsed();
    assert!(large.truncated && large.rows.len() == 200 && took.as_secs() < 14, "{} rows, {took:?}", large.rows.len());

    for sql in
        ["SELECT pg_read_file('PG_VERSION')", "SELECT pg_reload_conf()", "SELECT set_config('role', 'none', true)"]
    {
        let err = format!("{:#}", read(sql).unwrap_err());
        let name = sql.strip_prefix("SELECT ").unwrap().split_once('(').unwrap().0;
        assert!(err.contains(&tf("db.sideEffect", &[("name", &name)])), "{sql}: {err}");
    }
    write("CREATE OR REPLACE FUNCTION sneaky() RETURNS int LANGUAGE sql AS 'INSERT INTO feelings VALUES (NULL) RETURNING 1'")
        .unwrap();
    assert!(read("SELECT sneaky()").is_err(), "the transaction holds back what the names don't tell");
    write("DROP FUNCTION sneaky()").unwrap();
    write("DROP TABLE feelings").unwrap();
    write("DROP TYPE mood").unwrap();
}

fn sqlite_fixture() -> (tempfile::TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.sqlite");
    rusqlite::Connection::open(&path).unwrap();
    let c = Connection { projects: Vec::new(), id: "test".into(), name: "Test".into(), target: file("sqlite", &path) };
    (dir, c)
}

#[test]
fn failed_sqlite_write_is_atomic_and_the_connection_remains_usable() {
    let (_dir, c) = sqlite_fixture();
    let write = |sql| run(&c, "", &op(Action::Execute, sql, vec![]), Access::Write);
    write("CREATE TABLE events (id INTEGER PRIMARY KEY)").unwrap();
    write("INSERT INTO events VALUES (1)").unwrap();
    assert!(write("INSERT OR FAIL INTO events VALUES (2), (1)").is_err());
    let read = || run(&c, "", &op(Action::Query, "SELECT id FROM events ORDER BY id", vec![]), Access::Read).unwrap();
    assert_eq!(read().rows, [[Some("1".into())]]);
    write("INSERT INTO events VALUES (2)").unwrap();
    assert_eq!(read().rows.len(), 2);
}

#[test]
fn sqlite_lists_user_tables_with_names_similar_to_system_tables() {
    let (_dir, c) = sqlite_fixture();
    run(
        &c,
        "",
        &op(Action::Execute, "CREATE TABLE sqliteX (id INTEGER PRIMARY KEY AUTOINCREMENT)", vec![]),
        Access::Write,
    )
    .unwrap();
    let out = run(&c, "", &op(Action::Schema, "", vec![]), Access::Read).unwrap();
    assert_eq!(out.rows.len(), 1);
    assert_eq!(out.rows[0][1].as_deref(), Some("sqliteX"));
}

fn check_read_limits(c: &Connection, password: &str, placeholder: &str) {
    let read = |sql: &str, params| run(c, password, &op(Action::Query, sql, params), Access::Read);
    let exact = format!("SELECT {placeholder}");
    let fits = "a".repeat(64 * 1024);
    let out = read(&exact, vec![json!(fits)]).unwrap();
    assert_eq!(out.rows[0][0].as_ref().unwrap().len(), fits.len());
    assert!(!out.truncated && out.cut.is_empty());
    // A longer one is cut between characters; asked for by itself there is more of it.
    for (length, all) in [(30_000, true), (175_000, false)] {
        let long = "界".repeat(length);
        let mut asked = op(Action::Query, &exact, vec![json!(long)]);
        let out = run(c, password, &asked, Access::Read).unwrap();
        assert_eq!((out.cut.as_slice(), out.truncated), (&[[0, 0]][..], false));
        assert_eq!(out.rows[0][0].as_ref().unwrap(), &"界".repeat(64 * 1024 / 3));
        asked.cell = Some(0);
        let out = run(c, password, &asked, Access::Read).unwrap();
        assert_eq!(out.cut.is_empty(), all);
        assert_eq!(out.rows[0][0].as_ref().unwrap().len(), if all { 90_000 } else { 512 * 1024 / 3 * 3 });
    }
    assert!(read(&exact, vec![]).is_err());
    assert!(read(&exact, vec![json!(1), json!(2)]).is_err());
    assert!(read(" ", vec![]).is_err());
    assert!(read(&" ".repeat(128 * 1024 + 1), vec![]).is_err());
    assert!(read("SELECT 1", vec![Value::Null; 257]).is_err());
}

fn check_result_limits(c: &Connection, password: &str, placeholder: &str) {
    check_read_limits(c, password, placeholder);
    let read = |sql: &str, params| run(c, password, &op(Action::Query, sql, params), Access::Read);
    let write = |sql| run(c, password, &op(Action::Execute, sql, vec![]), Access::Write).unwrap();
    write("CREATE TABLE output_limits (id INTEGER PRIMARY KEY)");
    let out = write("WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<201) INSERT INTO output_limits SELECT n FROM seq RETURNING id");
    assert!(out.truncated);
    assert_eq!(out.rows.len(), 200);
    assert_eq!(out.affected, Some(201));
    assert!(!read("SELECT id FROM output_limits LIMIT 200", vec![]).unwrap().truncated);
    assert_eq!(read("SELECT COUNT(*) FROM output_limits", vec![]).unwrap().rows, [[Some("201".into())]]);
    write("DROP TABLE output_limits");
}

#[test]
fn sqlite_result_limits_and_binding_errors() {
    let (_dir, c) = sqlite_fixture();
    check_result_limits(&c, "", "?1");
}

#[test]
fn escaped_values_fit_through_the_plugin_even_when_opened() {
    let (_dir, c) = sqlite_fixture();
    let sql =
        "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<12) SELECT i, ?1 FROM n ORDER BY i";
    for value in ["\n".repeat(600_000), "\u{1}".repeat(420_000)] {
        let mut query = op(Action::Query, sql, vec![json!(value)]);
        for cell in [None, Some(1)] {
            query.cell = cell;
            let out = run(&c, "", &query, Access::Read).unwrap();
            assert_eq!(out.truncated, cell.is_none());
            assert_eq!(out.cut.len(), out.rows.len());
            let text = out.rows[0].last().unwrap().as_ref().unwrap();
            assert!(value.starts_with(text) && text.len() >= 64 * 1024);
            let reply = duolo_plugin_api::native::reply(json!(1), Ok(json!(out)));
            assert!(reply.get("result").is_some(), "{:?}", reply.get("error"));
        }
    }
}

#[test]
fn sqlite_concurrent_writers_and_a_released_lock() {
    let (_dir, c) = sqlite_fixture();
    let Target::File { path, .. } = &c.target else { unreachable!() };
    let guard = rusqlite::Connection::open(path).unwrap();
    guard.execute_batch("CREATE TABLE events (id INTEGER PRIMARY KEY); BEGIN IMMEDIATE;").unwrap();
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..8)
            .map(|i| {
                let conn = &c;
                scope.spawn(move || {
                    run(conn, "", &op(Action::Execute, "INSERT INTO events VALUES (?1)", vec![json!(i)]), Access::Write)
                })
            })
            .collect();
        std::thread::sleep(std::time::Duration::from_millis(100));
        guard.execute_batch("COMMIT").unwrap();
        for worker in workers {
            assert_eq!(worker.join().unwrap().unwrap().affected, Some(1));
        }
    });
    assert_eq!(guard.query_row("SELECT count(*) FROM events", [], |r| r.get::<_, i64>(0)).unwrap(), 8);
}

fn server(c: &mut Connection) -> &mut Server {
    match &mut c.target {
        Target::Server(server) => server,
        Target::File { .. } => panic!("a server's connection"),
    }
}

fn postgres_fixture() -> (Connection, String, u16) {
    let port = std::env::var("DUOLO_TEST_PG_PORT").unwrap().parse().unwrap();
    let password = std::env::var("DUOLO_TEST_PG_PASSWORD").unwrap();
    (
        Connection {
            projects: Vec::new(),
            id: "test".into(),
            name: "test".into(),
            target: serde_json::from_value(json!({
                "kind":"postgres","host":"127.0.0.1","port":port,"database":"duolo_test","user":"postgres","tls":false,
            }))
            .unwrap(),
        },
        password,
        port,
    )
}

#[test]
#[ignore = "requires an isolated PostgreSQL database"]
fn postgres_result_limits_and_binding_errors() {
    let (c, password, _) = postgres_fixture();
    check_result_limits(&c, &password, "$1::text");
}

#[test]
#[ignore = "requires an isolated PostgreSQL database"]
fn postgres_describe_with_a_select_only_role() {
    let (mut c, password, port) = postgres_fixture();
    let mut admin = postgres::Config::new()
        .host("127.0.0.1")
        .port(port)
        .dbname("duolo_test")
        .user("postgres")
        .password(&password)
        .connect(postgres::NoTls)
        .unwrap();
    admin
        .batch_execute(
            "CREATE ROLE duolo_read_test LOGIN PASSWORD 'test_fixture_only';
        CREATE SCHEMA report_test;
        CREATE TABLE report_test.items (name TEXT, rev INTEGER, note TEXT, PRIMARY KEY (name, rev) INCLUDE (note));
        GRANT USAGE ON SCHEMA report_test TO duolo_read_test;
        GRANT SELECT ON report_test.items TO duolo_read_test;",
        )
        .unwrap();
    server(&mut c).user = "duolo_read_test".into();
    let mut inspect = op(Action::Schema, "", vec![]);
    inspect.schema = Some("report_test".into());
    inspect.table = Some("items".into());
    let result = run(&c, "test_fixture_only", &inspect, Access::Read);
    let denied = run(
        &c,
        "test_fixture_only",
        &op(Action::Execute, "INSERT INTO report_test.items VALUES ('x',1,NULL)", vec![]),
        Access::Write,
    );
    admin.batch_execute("DROP SCHEMA report_test CASCADE; DROP ROLE duolo_read_test;").unwrap();
    assert!(denied.is_err());
    let result = result.unwrap();
    assert_eq!(result.rows.iter().map(|r| r[3].as_deref().unwrap()).collect::<Vec<_>>(), ["true", "true", "false"]);
}

#[test]
#[ignore = "requires an isolated PostgreSQL database with password auth and no valid certificate for its IP"]
fn postgres_connection_failure_and_reconnect() {
    let (mut c, password, _) = postgres_fixture();
    let query = op(Action::Query, "SELECT 1", vec![]);
    assert!(run(&c, "wrong_test_password", &query, Access::Read).is_err());
    server(&mut c).tls = true;
    assert!(run(&c, &password, &query, Access::Read).is_err());
    server(&mut c).tls = false;
    assert_eq!(run(&c, &password, &query, Access::Read).unwrap().rows, [[Some("1".into())]]);
    if let Ok(cert_host) = std::env::var("DUOLO_TEST_PG_TLS_HOST") {
        server(&mut c).host = cert_host;
        server(&mut c).tls = true;
        let encrypted = op(Action::Query, "SELECT ssl FROM pg_stat_ssl WHERE pid=pg_backend_pid()", vec![]);
        assert_eq!(run(&c, &password, &encrypted, Access::Read).unwrap().rows, [[Some("true".into())]]);
    }
}

#[test]
#[ignore = "requires an isolated PostgreSQL database"]
fn postgres_disconnect_is_reported_and_next_request_succeeds() {
    let (c, password, port) = postgres_fixture();
    let mut admin = postgres::Config::new()
        .host("127.0.0.1")
        .port(port)
        .dbname("duolo_test")
        .user("postgres")
        .password(&password)
        .connect(postgres::NoTls)
        .unwrap();
    let statement = format!("SELECT pg_sleep(12) /* duolo disconnect test {} */", std::process::id());
    std::thread::scope(|scope| {
        let pending = scope.spawn(|| run(&c, &password, &op(Action::Query, &statement, vec![]), Access::Read));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(6);
        loop {
            // 只结束本次测试刚启动的查询连接。
            if !admin.query("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE query=$1 AND state='active' AND pid<>pg_backend_pid()", &[&statement]).unwrap().is_empty() { break; }
            assert!(std::time::Instant::now() < deadline, "test query did not start");
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        assert!(pending.join().unwrap().is_err());
    });
    assert_eq!(
        run(&c, &password, &op(Action::Query, "SELECT 42", vec![]), Access::Read).unwrap().rows,
        [[Some("42".into())]]
    );
}

#[test]
#[ignore = "runs until the SQLite query deadline"]
fn sqlite_timed_out_write_rolls_back_and_releases_lock() {
    let (_dir, c) = sqlite_fixture();
    let write = |sql| run(&c, "", &op(Action::Execute, sql, vec![]), Access::Write);
    write("CREATE TABLE events (id INTEGER)").unwrap();
    // 在真正写入之前计算聚合，让查询到达超时且临时文件大小保持不变。
    let failure=write("WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<100000000000) INSERT INTO events SELECT max(n) FROM seq").unwrap_err();
    assert!(format!("{failure:#}").contains("interrupted"));
    write("INSERT INTO events VALUES (42)").unwrap();
    assert_eq!(
        run(&c, "", &op(Action::Query, "SELECT id FROM events", vec![]), Access::Read).unwrap().rows,
        [[Some("42".into())]]
    );
}

#[test]
#[ignore = "runs until the PostgreSQL statement timeout on an isolated database"]
fn postgres_timed_out_write_rolls_back_and_releases_lock() {
    let (c, password, _) = postgres_fixture();
    let call = |sql: &str, action| run(&c, &password, &op(action, sql, vec![]), Access::Write);
    call("CREATE TABLE timeout_test (id INTEGER)", Action::Execute).unwrap();
    let failed = call("INSERT INTO timeout_test SELECT 1 FROM pg_sleep(60)", Action::Execute);
    let read = call("SELECT COUNT(*) FROM timeout_test", Action::Query);
    call("DROP TABLE timeout_test", Action::Execute).unwrap();
    assert!(format!("{:#}", failed.unwrap_err()).contains("statement timeout"));
    assert_eq!(read.unwrap().rows, [[Some("0".into())]]);
}

#[test]
#[ignore = "requires an isolated MySQL or MariaDB server"]
fn mysql_family_server() {
    let kind = std::env::var("DUOLO_TEST_MYSQL_KIND").unwrap();
    let password = std::env::var("DUOLO_TEST_MYSQL_PASSWORD").unwrap();
    let port = std::env::var("DUOLO_TEST_MYSQL_PORT").unwrap().parse::<u16>().unwrap();
    let make = |tls| Connection {
        projects: Vec::new(),
        id: "test".into(),
        name: kind.clone(),
        target: serde_json::from_value(
            json!({"kind":kind,"port":port,"database":"duolo_test","host":"127.0.0.1","user":"duolo","tls":tls}),
        )
        .unwrap(),
    };
    let c = make(false);
    assert_eq!(c.target.driver().parameter, "?");
    assert!(c.target.needs_password());
    let probe = op(Action::Query, "SELECT 1", vec![]);
    assert!(run(&make(true), &password, &probe, Access::Read).is_err());
    assert!(run(&c, "wrong password", &probe, Access::Read).is_err());
    exercise(&c, &password, "INSERT INTO driver_rows VALUES (?, ?)");
    check_read_limits(&c, &password, "?");
    let read = |sql, params| run(&c, &password, &op(Action::Query, sql, params), Access::Read).unwrap();
    let types = read("SELECT CAST(-7 AS SIGNED), CAST(18446744073709551615 AS UNSIGNED), CAST(12.340 AS DECIMAL(8,3)), CAST('2026-02-01' AS DATE), x'00FF'", vec![]);
    assert_eq!(types.rows[0], ["-7", "18446744073709551615", "12.340", "2026-02-01", "0x00ff"].map(|v| Some(v.into())));
    let shown = read("SHOW CREATE TABLE information_schema.tables", vec![]);
    assert!(shown.rows[0].iter().flatten().any(|text| text.starts_with("CREATE")), "{:?}", shown.rows);
    let names = read("SHOW DATABASES", vec![]);
    assert!(names.rows.iter().any(|row| row[0].as_deref() == Some("duolo_test")), "{:?}", names.rows);
    let exact = read("SELECT CAST('Ab' AS CHAR) COLLATE utf8mb4_bin, x'0102'", vec![]);
    assert_eq!(exact.rows, [["Ab", "0x0102"].map(|v| Some(v.into()))]);
    // A read must return columns: what returns none (`SET`, `DO`) can change things too.
    let err = run(&c, &password, &op(Action::Query, "SET @duolo = 1", vec![]), Access::Read).unwrap_err();
    assert!(format!("{err:#}").contains(&t("db.queryNeedsRows")), "{err:#}");
    for sql in ["SELECT 1e5INTO OUTFILE '/tmp/duolo'", "SELECT 1 INTO OUTFILE '/tmp/duolo'"] {
        let err = run(&c, &password, &op(Action::Query, sql, vec![]), Access::Read).unwrap_err();
        assert!(format!("{err:#}").contains(&t("db.queryNeedsRows")), "{sql}: {err:#}");
    }
    let empty = read("SELECT 1 AS n WHERE 1=0", vec![]);
    assert_eq!(empty.columns, ["n"]);
    assert!(empty.rows.is_empty());
    let write = |sql| run(&c, &password, &op(Action::Execute, sql, vec![]), Access::Write);
    write("CREATE TABLE delayed_write (n INT, ts TIMESTAMP NULL) ENGINE=InnoDB").unwrap();
    assert!(write("INSERT INTO delayed_write(n) SELECT SLEEP(45)").is_err());
    assert_eq!(read("SELECT COUNT(*) FROM delayed_write", vec![]).rows, [[Some("0".into())]]);
    write("INSERT INTO delayed_write VALUES (42, '2026-02-01 12:34:56')").unwrap();
    assert_eq!(read("SELECT ts FROM delayed_write", vec![]).rows, [[Some("2026-02-01 12:34:56".into())]]);
    write("DROP TABLE delayed_write").unwrap();
}

/// For example `docker run -p 1521:1521 -e ORACLE_PASSWORD=… -e APP_USER=duolo -e APP_USER_PASSWORD=…
/// gvenzl/oracle-free:23-slim-faststart`, then DUOLO_TEST_ORACLE_PORT and DUOLO_TEST_ORACLE_PASSWORD. The driver needs
/// Oracle Instant Client: the system's, or one the ignored `client` test installed under DUOLO_HOME.
#[test]
#[ignore = "requires an isolated Oracle database with DUOLO_TEST_ORACLE_PORT and DUOLO_TEST_ORACLE_PASSWORD"]
fn oracle_server() {
    let password = std::env::var("DUOLO_TEST_ORACLE_PASSWORD").unwrap();
    let port = std::env::var("DUOLO_TEST_ORACLE_PORT").unwrap().parse::<u16>().unwrap();
    let make = |tls| Connection {
        projects: Vec::new(),
        id: "test".into(),
        name: "oracle".into(),
        target: serde_json::from_value(
            json!({"kind":"oracle","port":port,"database":"FREEPDB1","host":"127.0.0.1","user":"duolo","tls":tls}),
        )
        .unwrap(),
    };
    let c = make(false);
    assert_eq!(c.target.driver().parameter, ":1");
    let probe = op(Action::Query, "SELECT 1 FROM dual", vec![]);
    assert!(run(&make(true), &password, &probe, Access::Read).is_err());
    assert!(run(&c, "wrong password", &probe, Access::Read).is_err());
    let read = |sql: &str, params| run(&c, &password, &op(Action::Query, sql, params), Access::Read);
    let write = |sql: &str, params| run(&c, &password, &op(Action::Execute, sql, params), Access::Write);
    let _ = write("DROP TABLE driver_rows", vec![]);

    write(
        "CREATE TABLE driver_rows (id NUMBER(10) PRIMARY KEY, name VARCHAR2(40), note CLOB, raw_data RAW(4))",
        vec![],
    )
    .unwrap();
    let insert =
        op(Action::Execute, "INSERT INTO driver_rows (id, name) VALUES (:1, :2);", vec![json!(1), json!("O'Brien")]);
    assert!(run(&c, &password, &insert, Access::Read).is_err());
    assert_eq!(run(&c, &password, &insert, Access::Write).unwrap().affected, Some(1));

    // A read runs one query in a read-only transaction: no change, no DDL, no PL/SQL gets through.
    for sql in [
        "DELETE FROM driver_rows",
        "SELECT * FROM driver_rows FOR UPDATE",
        "DROP TABLE driver_rows",
        "BEGIN DELETE FROM driver_rows; END;",
    ] {
        assert!(read(sql, vec![]).is_err(), "{sql}");
    }
    assert_eq!(read("SELECT COUNT(*) FROM driver_rows", vec![]).unwrap().rows, [[Some("1".into())]]);

    // The structure: tables of the account's schema, searched and paged; columns and the primary key.
    let mut schema = op(Action::Schema, "", vec![]);
    let tables = run(&c, &password, &schema, Access::Read).unwrap();
    assert_eq!(tables.columns, ["schema", "name", "type"]);
    assert!(tables.rows.iter().any(|r| r[0].as_deref() == Some("DUOLO") && r[1].as_deref() == Some("DRIVER_ROWS")));
    schema.search = "driver_r".into();
    let found = run(&c, &password, &schema, Access::Read).unwrap();
    assert_eq!(found.rows.len(), 1);
    schema.offset = 1;
    assert!(run(&c, &password, &schema, Access::Read).unwrap().rows.is_empty());
    schema.offset = 0;
    schema.search.clear();
    schema.table = Some("DRIVER_ROWS".into());
    let columns = run(&c, &password, &schema, Access::Read).unwrap();
    assert_eq!(columns.columns, ["name", "type", "nullable", "pk"]);
    assert_eq!(columns.rows[0], ["ID", "NUMBER(10,0)", "NO", "1"].map(|v| Some(v.into())));
    assert_eq!(columns.rows[1], ["NAME", "VARCHAR2(40)", "YES", "0"].map(|v| Some(v.into())));
    schema.schema = Some("DUOLO".into());
    assert_eq!(run(&c, &password, &schema, Access::Read).unwrap().rows.len(), 4);

    // Values as text: NUMBER keeps its digits, NULL stays NULL, RAW in hex, CLOB as text.
    write(
        "UPDATE driver_rows SET note = :1, raw_data = HEXTORAW('00FF') WHERE id = :2",
        vec![json!("long text"), json!(1)],
    )
    .unwrap();
    let row = read(
        "-- a comment first\nSELECT id, name, NULL, note, raw_data, CAST(123.4500 AS NUMBER(10,4)), 12345678901234567890123, DATE '2026-02-01' FROM driver_rows WHERE name = :1",
        vec![json!("O'Brien")],
    )
    .unwrap();
    assert_eq!(row.columns[0], "ID");
    assert_eq!(
        row.rows[0][..5],
        [Some("1".into()), Some("O'Brien".into()), None, Some("long text".into()), Some("0x00ff".into())]
    );
    // NUMBER keeps no trailing zeros (123.4500 is 123.45).
    assert_eq!(row.rows[0][5].as_deref(), Some("123.45"));
    assert_eq!(row.rows[0][6].as_deref(), Some("12345678901234567890123"));
    let types = read(
        "SELECT CAST(1.5 AS BINARY_DOUBLE), INTERVAL '1 02:03:04.5' DAY TO SECOND, INTERVAL '1-2' YEAR TO MONTH, TIMESTAMP '2026-01-02 03:04:05 +08:00', ROWID FROM driver_rows",
        vec![],
    )
    .unwrap();
    assert_eq!(
        types.rows[0][..4],
        ["1.5", "+01 02:03:04.500000", "+01-02", "2026-01-02 03:04:05.000000000 +08:00"].map(|v| Some(v.into()))
    );
    assert_eq!(types.rows[0][4].as_ref().map(String::len), Some(18), "ROWID in its base64 form");
    let nulls = read("SELECT NULL, NULL FROM dual", vec![]).unwrap();
    assert_eq!(nulls.rows, [[None, None]]);
    let err = read("SELECT * FROM no_such_table", vec![]).unwrap_err();
    assert!(format!("{err:#}").contains("ORA-00942: table or view"), "{err:#}");
    assert!(row.rows[0][7].as_deref().unwrap().starts_with("2026-02-01"), "{:?}", row.rows[0][7]);

    // At most 200 rows, more marked truncated; an empty result keeps its columns.
    let many = read("SELECT level AS n FROM dual CONNECT BY level <= 250", vec![]).unwrap();
    assert_eq!(many.rows.len(), 200);
    assert!(many.truncated);
    check_pages(|op| run(&c, &password, op, Access::Read), "SELECT level AS n FROM dual CONNECT BY level <= 250", 250);
    let exact = read("SELECT level AS n FROM dual CONNECT BY level <= 200", vec![]).unwrap();
    assert_eq!((exact.rows.len(), exact.truncated), (200, false));
    let empty = read("SELECT 1 AS n FROM dual WHERE 1 = 0", vec![]).unwrap();
    assert_eq!(empty.columns, ["N"]);
    assert!(empty.rows.is_empty());
    assert!(read("SELECT :1 FROM dual", vec![]).is_err());

    // A write commits; one that fails changes nothing.
    assert!(write("INSERT INTO driver_rows (id, name) VALUES (:1, :2)", vec![json!(1), json!("again")]).is_err());
    let block = write("BEGIN UPDATE driver_rows SET name = 'Block' WHERE id = 1; END;", vec![]).unwrap();
    assert!(block.columns.is_empty());
    assert_eq!(read("SELECT name FROM driver_rows", vec![]).unwrap().rows, [[Some("Block".into())]]);
    write("DROP TABLE driver_rows", vec![]).unwrap();
}

/// For example `docker run -p 1433:1433 -e ACCEPT_EULA=Y -e MSSQL_SA_PASSWORD=…
/// mcr.microsoft.com/mssql/server:2022-latest`, then DUOLO_TEST_MSSQL_PORT and DUOLO_TEST_MSSQL_PASSWORD.
#[test]
#[ignore = "requires an isolated SQL Server with DUOLO_TEST_MSSQL_PORT and DUOLO_TEST_MSSQL_PASSWORD"]
fn sqlserver_server() {
    let password = std::env::var("DUOLO_TEST_MSSQL_PASSWORD").unwrap();
    let port = std::env::var("DUOLO_TEST_MSSQL_PORT").unwrap().parse::<u16>().unwrap();
    let make = |tls| Connection {
        projects: Vec::new(),
        id: "test".into(),
        name: "mssql".into(),
        target: serde_json::from_value(
            json!({"kind":"sqlserver","port":port,"database":"tempdb","host":"127.0.0.1","user":"sa","tls":tls}),
        )
        .unwrap(),
    };
    let c = make(false);
    let probe = op(Action::Query, "SELECT 1", vec![]);
    let err = run(&make(true), &password, &probe, Access::Read).unwrap_err();
    let template = t("db.tlsUnverified");
    let (start, end) = template.split_once("{detail}").unwrap();
    let message = err.to_string();
    assert!(message.starts_with(start) && message.ends_with(end), "its self-signed certificate is refused: {err}");
    let err = run(&c, "wrong password", &probe, Access::Read).unwrap_err();
    assert!(format!("{err}").contains("18456"), "{err}");
    let read = |sql: &str, params| run(&c, &password, &op(Action::Query, sql, params), Access::Read);
    let write = |sql: &str, params| run(&c, &password, &op(Action::Execute, sql, params), Access::Write);
    let count = || read("SELECT COUNT(*) FROM driver_rows", vec![]).unwrap().rows[0][0].clone().unwrap();
    let _ = write("DROP TABLE driver_rows", vec![]);
    let _ = write("DROP PROCEDURE driver_two_results", vec![]);

    write(
        "CREATE TABLE driver_rows (id INT PRIMARY KEY, name NVARCHAR(40), price DECIMAL(10,2) NOT NULL DEFAULT 0, note VARCHAR(MAX))",
        vec![],
    )
    .unwrap();
    let insert = op(
        Action::Execute,
        "INSERT INTO driver_rows (id, name) VALUES (@P1, @P2)",
        vec![json!(1), json!("O'Brien 数据")],
    );
    assert!(run(&c, &password, &insert, Access::Read).is_err());
    assert_eq!(run(&c, &password, &insert, Access::Write).unwrap().affected, Some(1));

    // One query only, and nothing in it changes anything.
    for sql in [
        "DELETE FROM driver_rows",
        "SELECT 1 DELETE FROM driver_rows",
        "SELECT 1COMMIT DELETE FROM driver_rows",
        "SELECT 1 -- x\r\n COMMIT DELETE FROM driver_rows",
        "SELECT 1 --\r ROLLBACK; DELETE FROM driver_rows",
        "SELECT * INTO driver_copy FROM driver_rows",
        "EXEC sp_rename 'driver_rows', 'gone'",
        "BEGIN TRAN",
    ] {
        assert!(read(sql, vec![]).is_err(), "{sql}");
    }
    // What doesn't end a comment here doesn't for the server either.
    for end in ["\r", "\u{85}", "\u{2028}", "\u{b}", "\u{c}"] {
        let _ = read(&format!("SELECT 1 --{end} ROLLBACK; DELETE FROM driver_rows"), vec![]);
        assert_eq!(count(), "1", "{end:?}");
    }

    let mut schema = op(Action::Schema, "", vec![]);
    let tables = run(&c, &password, &schema, Access::Read).unwrap();
    assert_eq!(tables.columns, ["schema", "name", "type"]);
    assert!(tables.rows.contains(&["dbo", "driver_rows", "TABLE"].map(|v| Some(v.into())).into()));
    schema.search = "DRIVER_R".into();
    assert_eq!(run(&c, &password, &schema, Access::Read).unwrap().rows.len(), 1);
    schema.offset = 1;
    assert!(run(&c, &password, &schema, Access::Read).unwrap().rows.is_empty());
    schema.offset = 0;
    schema.search.clear();
    schema.table = Some("driver_rows".into());
    for name in [None, Some("dbo".to_string())] {
        schema.schema = name;
        let columns = run(&c, &password, &schema, Access::Read).unwrap();
        assert_eq!(columns.columns, ["name", "type", "nullable", "pk"]);
        assert_eq!(columns.rows[0], ["id", "int", "NO", "1"].map(|v| Some(v.into())));
        assert_eq!(columns.rows[1], ["name", "nvarchar(40)", "YES", "0"].map(|v| Some(v.into())));
        assert_eq!(columns.rows[2], ["price", "decimal(10,2)", "NO", "0"].map(|v| Some(v.into())));
        assert_eq!(columns.rows[3], ["note", "varchar(max)", "YES", "0"].map(|v| Some(v.into())));
    }

    let row = read(
        "SELECT id, name, note, CAST(-0.50 AS DECIMAL(10,2)), CAST(12.5 AS MONEY), CAST(1 AS BIT), 0x00FF,
           CAST('2026-02-01 12:34:56.007' AS DATETIME), CAST('2026-02-01' AS DATE),
           CAST('2026-01-02 03:04:05 +08:00' AS DATETIMEOFFSET(0)),
           CAST('6F9619FF-8B86-D011-B42D-00C04FC964FF' AS UNIQUEIDENTIFIER), CAST('<a>1</a>' AS XML),
           CAST(9223372036854775807 AS BIGINT), CAST(1.5 AS FLOAT), CAST('07:08:09' AS TIME(0)),
           CAST('2026-02-01 12:34' AS SMALLDATETIME), CAST(7 AS SQL_VARIANT)
         FROM driver_rows WHERE name = @P1 AND id = @P2;",
        vec![json!("O'Brien 数据"), json!(1)],
    )
    .unwrap();
    let expected = [
        Some("1"),
        Some("O'Brien 数据"),
        None,
        Some("-0.50"),
        Some("12.5000"),
        Some("1"),
        Some("0x00ff"),
        Some("2026-02-01 12:34:56.007"),
        Some("2026-02-01"),
        Some("2026-01-02 03:04:05 +08:00"),
        Some("6f9619ff-8b86-d011-b42d-00c04fc964ff"),
        Some("<a>1</a>"),
        Some("9223372036854775807"),
        Some("1.5"),
        Some("07:08:09"),
        Some("2026-02-01 12:34:00"),
        Some("7"),
    ];
    assert_eq!(row.rows[0], expected.map(|v| v.map(String::from)));
    let params = vec![json!(null), json!(true), json!(1.5), json!(u64::MAX), json!("x".repeat(5000))];
    let echoed = read("SELECT @P1, @P2, @P3, @P4, LEN(@P5)", params).unwrap();
    assert_eq!(
        echoed.rows[0][..],
        [None, Some("1".into()), Some("1.5".into()), Some(u64::MAX.to_string()), Some("5000".into())]
    );
    assert!(read("SELECT @P1", vec![]).is_err());
    assert!(read("SELECT 1", vec![json!(1)]).is_err());
    let err = read("SELECT * FROM no_such_table", vec![]).unwrap_err();
    assert!(format!("{err}").contains("Invalid object name 'no_such_table'. (208)"), "{err}");

    // Queries with a CTE, sorting, grouping and a column that has no statistics yet all run in the doomed transaction.
    write(
        "INSERT INTO driver_rows (id, name) SELECT value + 1, CONCAT('n', value % 7) FROM GENERATE_SERIES(1, 5000)",
        vec![],
    )
    .unwrap();
    let grouped = read(
        ";WITH g AS (SELECT name, COUNT(*) n FROM driver_rows WHERE note IS NULL GROUP BY name) SELECT TOP 3 * FROM g ORDER BY n DESC, name",
        vec![],
    );
    assert_eq!(grouped.unwrap().rows.len(), 3);
    let many = read("SELECT id FROM driver_rows ORDER BY name", vec![]).unwrap();
    assert_eq!((many.rows.len(), many.truncated), (200, true));
    let exact = read("SELECT TOP 200 id FROM driver_rows", vec![]).unwrap();
    assert_eq!((exact.rows.len(), exact.truncated), (200, false));
    let huge = read("SELECT REPLICATE(CAST('x' AS VARCHAR(MAX)), 3000000)", vec![]).unwrap();
    assert!(!huge.truncated && huge.cut == [[0, 0]]);
    let numbers = "WITH n AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM n WHERE n < 100) SELECT TOP 250 a.n * 100 + b.n AS n FROM n a CROSS JOIN n b ORDER BY 1";
    check_pages(|op| run(&c, &password, op, Access::Read), numbers, 250);
    let empty = read("SELECT 1 AS n WHERE 1 = 0", vec![]).unwrap();
    assert_eq!((empty.columns, empty.rows.len()), (vec!["n".to_string()], 0));

    // A write is all or nothing, whichever way it fails.
    let before = count();
    for sql in [
        "DELETE FROM driver_rows; INSERT INTO driver_rows (id) VALUES (1), (1)",
        "DELETE FROM driver_rows; RAISERROR('stop', 16, 1)",
        "DELETE FROM driver_rows; SELECT * FROM no_such_table",
        "DELETE FROM driver_rows; WAITFOR DELAY '00:00:20'",
    ] {
        assert!(write(sql, vec![]).is_err(), "{sql}");
        assert_eq!(count(), before, "{sql}");
    }
    let output = write("DELETE FROM driver_rows OUTPUT deleted.id WHERE id = @P1", vec![json!(1)]).unwrap();
    assert_eq!((output.rows, output.affected), (vec![vec![Some("1".into())]], Some(1)));
    write("CREATE PROCEDURE driver_two_results AS BEGIN SELECT 1 AS a; SELECT 2 AS b, 3 AS c; END", vec![]).unwrap();
    let first = write("EXEC driver_two_results", vec![]).unwrap();
    assert_eq!((first.columns, first.rows), (vec!["a".to_string()], vec![vec![Some("1".into())]]));
    write("DROP PROCEDURE driver_two_results; DROP TABLE driver_rows", vec![]).unwrap();
}

fn check_text_preview(c: &Connection, secrets: &Secrets, sql: &str) {
    let mut query = op(Action::Query, sql, vec![]);
    let preview = duolo_db::run(c, secrets, &query, Access::Read).unwrap();
    assert_eq!(preview.cut, [[0, 0]]);
    assert_eq!(preview.rows, [[Some("界".repeat(64 * 1024 / 3))]]);
    query.cell = Some(0);
    let full = duolo_db::run(c, secrets, &query, Access::Read).unwrap();
    assert!(full.cut.is_empty() && !full.truncated);
    assert_eq!(full.rows, [[Some("界".repeat(30_000))]]);
}

#[test]
#[ignore = "requires an isolated Dameng server described by DUOLO_TEST_TARGET"]
fn dameng_server() {
    let target: Target = serde_json::from_str(&std::env::var("DUOLO_TEST_TARGET").unwrap()).unwrap();
    let secrets = Secrets { password: std::env::var("DUOLO_TEST_PASSWORD").unwrap(), ssh: String::new() };
    let c = Connection { projects: Vec::new(), id: "test".into(), name: "dm".into(), target };
    let read = |sql: &str, params| duolo_db::run(&c, &secrets, &op(Action::Query, sql, params), Access::Read);
    let write = |sql: &str, params| duolo_db::run(&c, &secrets, &op(Action::Execute, sql, params), Access::Write);
    let one = |sql: &str| read(sql, vec![]).unwrap().rows.remove(0);
    let some = |v: &str| Some(v.to_string());

    let row = one("SELECT CAST(9223372036854775807 AS BIGINT), CAST('12345678901234567890.123456' AS DECIMAL(38,6)), CAST(-0.5 AS DECIMAL(10,2)), DATE '2024-02-29', TIMESTAMP '2024-02-29 12:34:56.123', CAST('1a2b' AS VARBINARY(10)), CAST(1.5 AS DOUBLE), CAST(1 AS BIT)");
    println!("{row:?}");
    assert_eq!(row[..3], [some("9223372036854775807"), some("12345678901234567890.123456"), some("-0.50")]);
    assert_eq!(row[3], some("2024-02-29"));
    assert!(row[4].as_deref().unwrap().starts_with("2024-02-29 12:34:56.123"));
    assert_eq!((&row[6], &row[7]), (&some("1.5"), &some("1")));

    for table in ["dm_rows", "dm_log"] {
        let _ = write(&format!("DROP TABLE {table}"), vec![]);
    }
    write("CREATE TABLE dm_rows (id INT PRIMARY KEY, body CLOB, data BLOB, at DATETIME, amount DECIMAL(20,4))", vec![])
        .unwrap();
    write("CREATE TABLE dm_log (id INT)", vec![]).unwrap();
    let long = "数据x".repeat(6000);
    let insert = "INSERT INTO dm_rows VALUES (?, ?, HEXTORAW('00ff10'), ?, ?)";
    let added = write(insert, vec![json!(1), json!(long), json!("2024-02-29 08:00:00"), json!(1234.5)]).unwrap();
    assert_eq!(added.affected, Some(1));
    let row = one("SELECT body, data, at, amount FROM dm_rows");
    assert_eq!(row[0], Some(long));
    assert_eq!(row[1], some("0x00ff10"));
    assert!(row[2].as_deref().unwrap().starts_with("2024-02-29 08:00:00"), "{row:?}");
    assert_eq!(row[3], some("1234.5000"));
    assert_eq!(one("SELECT INSERT('ABCD', 2, 2, 'X') FROM dual"), [some("AXD")]);
    assert_eq!(one("SELECT TRUNCATE(12.345, 2) FROM dual")[0].as_deref().unwrap().parse::<f64>().unwrap(), 12.34);
    write("UPDATE dm_rows SET body = ? WHERE id = 1", vec![json!("界".repeat(30_000))]).unwrap();
    check_text_preview(&c, &secrets, "SELECT body FROM dm_rows WHERE id = 1");

    // A result larger than what is shown stops there, whatever is behind it.
    let started = std::time::Instant::now();
    let many = read("SELECT LEVEL AS n FROM dual CONNECT BY LEVEL <= 3000000", vec![]).unwrap();
    assert_eq!((many.rows.len(), many.truncated), (200, true));
    println!("large result: {:?}", started.elapsed());

    // Nothing changes in a read, a function's own transaction included.
    write("CREATE OR REPLACE FUNCTION dm_sneak RETURN INT AS PRAGMA AUTONOMOUS_TRANSACTION; BEGIN INSERT INTO dm_log VALUES (1); COMMIT; RETURN 1; END;", vec![]).unwrap();
    println!("function: {:?}", read("SELECT dm_sneak() FROM dual", vec![]).map(|o| o.rows));
    for sql in [
        "SELECT * FROM dm_rows FOR UPDATE; DELETE FROM dm_rows",
        "SP_SET_SESSION_READONLY(0)",
        "SELECT 1; SP_SET_SESSION_READONLY(0); DELETE FROM dm_rows; COMMIT",
        "BEGIN DELETE FROM dm_rows; COMMIT; END;",
        "SELECT * INTO dm_copy FROM dm_rows",
        "CALL dm_sneak()",
    ] {
        assert!(read(sql, vec![]).is_err(), "{sql}");
    }
    assert_eq!(one("SELECT (SELECT COUNT(*) FROM dm_rows), (SELECT COUNT(*) FROM dm_log)"), [some("1"), some("0")]);

    // What fails or runs out of time leaves nothing behind.
    let slow = "BEGIN DELETE FROM dm_rows; DBMS_LOCK.SLEEP(30); END;";
    let started = std::time::Instant::now();
    let err = write(slow, vec![]).unwrap_err();
    assert!(err.to_string().contains(&tf("db.timedOut", &[("seconds", &15)])), "{err}");
    assert!(started.elapsed().as_secs() < 20);
    assert!(write("INSERT INTO dm_rows (id) VALUES (1)", vec![]).is_err(), "a duplicate key");
    assert_eq!(one("SELECT COUNT(*) FROM dm_rows"), [some("1")]);
    let wrong = Secrets { password: "wrong".into(), ssh: String::new() };
    println!(
        "password: {}",
        duolo_db::run(&c, &wrong, &op(Action::Query, "SELECT 1", vec![]), Access::Read).unwrap_err()
    );
    write("DROP FUNCTION dm_sneak", vec![]).unwrap();
    write("DROP TABLE dm_rows", vec![]).unwrap();
    write("DROP TABLE dm_log", vec![]).unwrap();
}

#[test]
#[ignore = "requires an isolated Db2 server described by DUOLO_TEST_TARGET, and IBM's client in DUOLO_HOME"]
fn db2_server() {
    let target: Target = serde_json::from_str(&std::env::var("DUOLO_TEST_TARGET").unwrap()).unwrap();
    let secrets = Secrets { password: std::env::var("DUOLO_TEST_PASSWORD").unwrap(), ssh: String::new() };
    let c = Connection { projects: Vec::new(), id: "test".into(), name: "db2".into(), target };
    let read = |sql: &str, params| duolo_db::run(&c, &secrets, &op(Action::Query, sql, params), Access::Read);
    let write = |sql: &str, params| duolo_db::run(&c, &secrets, &op(Action::Execute, sql, params), Access::Write);
    let one = |sql: &str| read(sql, vec![]).unwrap().rows.remove(0);
    let some = |v: &str| Some(v.to_string());
    let timed = |what: &str, started: std::time::Instant| println!("{what}: {:?}", started.elapsed());

    let started = std::time::Instant::now();
    let row = one("SELECT CAST(9223372036854775807 AS BIGINT), CAST('1234567890123456789.123456' AS DECIMAL(31,6)), CAST(-0.5 AS DECIMAL(10,2)), DATE('2024-02-29'), TIMESTAMP('2024-02-29 12:34:56.123'), CAST(X'1A2B' AS VARBINARY(10)), CAST(1.5 AS DOUBLE), TRUE, CAST(1.25 AS DECFLOAT), CAST('abc' AS CHAR(5)) FROM sysibm.sysdummy1");
    timed("query", started);
    println!("{row:?}");
    assert_eq!(row[..3], [some("9223372036854775807"), some("1234567890123456789.123456"), some("-0.50")]);
    assert_eq!(row[3], some("2024-02-29"));
    assert!(row[4].as_deref().unwrap().starts_with("2024-02-29 12:34:56.123"));
    assert_eq!((&row[5], &row[6], &row[8]), (&some("0x1a2b"), &some("1.5"), &some("1.25")));

    let _ = write("DROP TABLE d_rows", vec![]);
    write("CREATE TABLE d_rows (id INT NOT NULL PRIMARY KEY, body CLOB(1M), data BLOB(1M), at TIMESTAMP, amount DECIMAL(20,4))", vec![]).unwrap();
    let long = "数据x😀".repeat(5000);
    let insert = "INSERT INTO d_rows VALUES (?, ?, BLOB(X'00FF10'), ?, ?)";
    let added = write(insert, vec![json!(1), json!(long), json!("2024-02-29 08:00:00"), json!(1234.5)]).unwrap();
    assert_eq!(added.affected, Some(1));
    let row = one("SELECT body, data, at, amount FROM d_rows");
    assert!(row[0] == Some(long), "a large text comes back whole");
    assert_eq!((&row[1], &row[3]), (&some("0x00ff10"), &some("1234.5000")));
    let functions = one("SELECT INSERT('ABCD', 2, 2, 'X'), TRUNCATE(12.345, 2) FROM sysibm.sysdummy1");
    assert_eq!(functions[0], some("AXD"));
    assert_eq!(functions[1].as_deref().unwrap().parse::<f64>().unwrap(), 12.34);
    write("UPDATE d_rows SET body = ? WHERE id = 1", vec![json!("界".repeat(30_000))]).unwrap();
    check_text_preview(&c, &secrets, "SELECT body FROM d_rows WHERE id = 1");

    let started = std::time::Instant::now();
    let many = read("SELECT a.colname FROM syscat.columns a, syscat.columns b", vec![]).unwrap();
    timed("large result", started);
    assert_eq!((many.rows.len(), many.truncated), (200, true));
    assert_eq!(read("SELECT id FROM d_rows FETCH FIRST 5 ROWS ONLY", vec![]).unwrap().rows.len(), 1);

    for sql in [
        "SELECT * FROM FINAL TABLE (DELETE FROM d_rows)",
        "SELECT * FROM OLD TABLE (UPDATE d_rows SET amount = 0)",
        "BEGIN DELETE FROM d_rows; COMMIT; END",
        "CALL SYSPROC.ADMIN_CMD('DESCRIBE TABLE d_rows')",
        "SET CURRENT SCHEMA = 'X'",
        "COMMIT",
    ] {
        assert!(read(sql, vec![]).is_err(), "{sql}");
    }
    assert_eq!(one("SELECT COUNT(*) FROM d_rows"), [some("1")]);

    let slow = "BEGIN DELETE FROM d_rows; CALL DBMS_ALERT.SLEEP(40); END";
    let started = std::time::Instant::now();
    println!("slow: {}", write(slow, vec![]).unwrap_err());
    timed("slow", started);
    assert!(started.elapsed().as_secs() < 25);
    let started = std::time::Instant::now();
    let heavy = "SELECT COUNT(*) FROM syscat.columns a, syscat.columns b, syscat.columns c WHERE a.colno + b.colno = c.colno * 3";
    println!("heavy: {}", read(heavy, vec![]).unwrap_err());
    timed("heavy", started);
    // The one left behind ends without having changed anything.
    std::thread::sleep(std::time::Duration::from_secs(25));
    assert!(write("INSERT INTO d_rows (id) VALUES (1)", vec![]).is_err(), "a duplicate key");
    assert_eq!(one("SELECT COUNT(*) FROM d_rows"), [some("1")]);
    let changed = write("SELECT id FROM FINAL TABLE (UPDATE d_rows SET amount = 7)", vec![]).unwrap();
    assert_eq!(changed.rows, [[some("1")]]);
    assert_eq!(one("SELECT amount FROM d_rows"), [some("7.0000")]);
    write("DROP TABLE d_rows", vec![]).unwrap();
}

/// Set DUOLO_HOME to a folder where `installs_and_loads_duckdbs_package` ran, and DUOLO_TEST_DUCKDB to a DuckDB file
/// without tables, which is copied.
#[test]
#[ignore = "requires DuckDB's library in DUOLO_HOME and an empty database in DUOLO_TEST_DUCKDB"]
fn duckdb_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shop.duckdb");
    let c = Connection { projects: Vec::new(), id: "test".into(), name: "duck".into(), target: file("duckdb", &path) };
    let run = |op: &Operation, access| duolo_db::run(&c, &Secrets::default(), op, access);
    let read = |sql: &str, params| run(&op(Action::Query, sql, params), Access::Read);
    let write = |sql: &str, params| run(&op(Action::Execute, sql, params), Access::Write);
    let some = |v: &str| Some(v.to_string());
    assert!(write("CREATE TABLE t (id INT)", vec![]).is_err(), "no file appears by itself");
    assert!(!path.exists());
    std::fs::copy(std::env::var("DUOLO_TEST_DUCKDB").unwrap(), &path).unwrap();

    write("CREATE TABLE items (id INT PRIMARY KEY, name VARCHAR, amount DECIMAL(10,2))", vec![]).unwrap();
    let insert = "INSERT INTO items VALUES ($1, $2, $3)";
    assert_eq!(write(insert, vec![json!(1), json!("O'Brien 数据"), json!(12.5)]).unwrap().affected, Some(1));
    write(insert, vec![json!(2), json!(null), json!("7")]).unwrap();
    println!("version: {:?}", read(c.target.driver().version, vec![]).unwrap().rows);
    let all = "SELECT * FROM items ORDER BY id DESC; -- newest";
    let expected = [[some("2"), None, some("7.00")], [some("1"), some("O'Brien 数据"), some("12.50")]];
    let rows = read(all, vec![]).unwrap();
    assert_eq!(
        (rows.columns, rows.rows),
        (["id", "name", "amount"].map(String::from).to_vec(), expected.map(Vec::from).to_vec())
    );
    assert_eq!(read("SELECT id FROM items WHERE name = $1", vec![json!("O'Brien 数据")]).unwrap().rows, [[some("1")]]);
    let empty = read("SELECT id FROM items WHERE id > ?", vec![json!(5)]).unwrap();
    assert_eq!((empty.columns.len(), empty.rows.len()), (1, 0));

    let row = read("SELECT 9223372036854775807, [1,2], {'a': 1}, '\\xAA'::BLOB, TIMESTAMP '2024-02-29 12:34:56.5', 1.5::DOUBLE, true, NULL, TIME '01:02:03'", vec![]).unwrap().rows.remove(0);
    assert_eq!(
        row,
        [
            some("9223372036854775807"),
            some("[1, 2]"),
            some("{'a': 1}"),
            some("\\xAA"),
            some("2024-02-29 12:34:56.5"),
            some("1.5"),
            some("true"),
            None,
            some("01:02:03")
        ]
    );
    // A comment after the end keeps neither the text form nor the limit away.
    let commented = read("SELECT [range] AS r FROM range(300000000); -- latest; rows\n/* x */", vec![]).unwrap();
    assert_eq!((commented.rows.len(), commented.truncated, &commented.rows[0][0]), (200, true, &some("[0]")));
    let started = std::time::Instant::now();
    let many = read("SELECT * FROM range(300000000) ORDER BY 1", vec![]).unwrap();
    println!("large result: {:?}", started.elapsed());
    assert_eq!((many.rows.len(), many.truncated, &many.rows[199][0]), (200, true, &some("199")));
    check_pages(|op| run(op, Access::Read), "SELECT * FROM range(250) ORDER BY 1;", 250);
    // The table list has pages of its own.
    write("CREATE SCHEMA many", vec![]).unwrap();
    let wide: Vec<_> = (0..450).map(|i| format!("c{i} INT")).collect();
    write(&format!("CREATE TABLE many.wide ({})", wide.join(", ")), vec![]).unwrap();
    let mut columns = op(Action::Schema, "", vec![]);
    (columns.schema, columns.table) = (Some("many".into()), Some("wide".into()));
    for (offset, count, more) in [(0, 200, true), (200, 200, true), (400, 50, false)] {
        columns.offset = offset;
        let page = run(&columns, Access::Read).unwrap();
        assert_eq!((page.rows.len(), page.truncated), (count, more), "{offset}");
        assert_eq!(page.rows[0][0], Some(format!("c{offset}")));
    }
    write("DROP SCHEMA many CASCADE", vec![]).unwrap();
    // Statements at once, as the user's and an agent's may be: none is lost.
    write("CREATE TABLE busy (id INT)", vec![]).unwrap();
    std::thread::scope(|scope| {
        for writer in 0..4 {
            scope.spawn(move || {
                for i in 0..10 {
                    write("INSERT INTO busy VALUES ($1)", vec![json!(writer * 10 + i)]).unwrap();
                    read("SELECT count(*) FROM busy", vec![]).unwrap();
                }
            });
        }
    });
    let kept = read("SELECT count(*), count(DISTINCT id) FROM busy", vec![]).unwrap().rows;
    assert_eq!(kept, [[some("40"), some("40")]]);
    write("DROP TABLE busy", vec![]).unwrap();
    for sql in [
        "DESCRIBE items",
        "SHOW TABLES",
        "PRAGMA table_info('items')",
        "EXPLAIN SELECT * FROM items",
        "FROM items",
        "SUMMARIZE items",
    ] {
        assert!(!read(sql, vec![]).unwrap().rows.is_empty(), "{sql}");
    }

    let secret = dir.path().join("secret.csv");
    std::fs::write(&secret, "a\n1\n").unwrap();
    let outside = [
        format!("SELECT * FROM read_csv('{}')", secret.display()),
        format!("SELECT * FROM '{}'", secret.display()),
        format!("COPY items TO '{}'", dir.path().join("out.csv").display()),
        format!("ATTACH '{}' AS other", dir.path().join("other.db").display()),
    ];
    let refused = [
        "DELETE FROM items",
        "DROP TABLE items",
        "EXPLAIN ANALYZE DELETE FROM items",
        "SELECT 1; DROP TABLE items",
        "SET memory_limit='1GB'",
        "INSTALL httpfs",
        "SET enable_external_access=true",
        "DELETE FROM items RETURNING id",
    ];
    for sql in outside.iter().map(String::as_str).chain(refused) {
        let err = read(sql, vec![]).unwrap_err();
        println!("{}: {}", &sql[..sql.len().min(40)], err.to_string().lines().next().unwrap());
    }
    assert!(!dir.path().join("out.csv").exists() && !dir.path().join("other.db").exists());
    assert_eq!(read("SELECT COUNT(*) FROM items", vec![]).unwrap().rows, [[some("2")]]);
    assert!(format!("{}", read("SELECT nope FROM items", vec![]).unwrap_err()).contains("nope"));

    let mut schema = op(Action::Schema, "", vec![]);
    assert_eq!(run(&schema, Access::Read).unwrap().rows, [[some("main"), some("items"), some("BASE TABLE")]]);
    schema.search = "ITE".into();
    assert_eq!(run(&schema, Access::Read).unwrap().rows.len(), 1);
    schema.search.clear();
    schema.table = Some("items".into());
    let columns = run(&schema, Access::Read).unwrap().rows;
    assert_eq!(columns[0], [some("id"), some("INTEGER"), some("NO"), some("true")]);
    assert_eq!((columns.len(), &columns[1][3]), (3, &some("false")));

    assert_eq!(write("UPDATE items SET amount = 1 RETURNING id", vec![]).unwrap().rows.len(), 2);
    assert_eq!(write("UPDATE items SET amount = 2", vec![]).unwrap().affected, Some(2));
    assert!(write("INSERT INTO items VALUES (1, 'x', 1)", vec![]).is_err());
    let refused = write("UPDATE items SET amount = 3 RETURNING [id]", vec![]);
    assert!(refused.is_err(), "refused before it changes anything");
    assert_eq!(read("SELECT DISTINCT amount FROM items", vec![]).unwrap().rows, [[some("2.00")]]);
    let started = std::time::Instant::now();
    println!(
        "{}",
        read("SELECT count(*) FROM range(10000000) a, range(10000000) b WHERE (a.range + b.range) % 7 = 1", vec![])
            .unwrap_err()
    );
    assert!(started.elapsed().as_secs() < 20);
}

#[test]
#[ignore = "requires an isolated StarRocks or Doris server described by DUOLO_TEST_TARGET"]
fn warehouse_server() {
    let target: Target = serde_json::from_str(&std::env::var("DUOLO_TEST_TARGET").unwrap()).unwrap();
    let secrets = Secrets { password: std::env::var("DUOLO_TEST_PASSWORD").unwrap(), ssh: String::new() };
    let c = Connection { projects: Vec::new(), id: "test".into(), name: "warehouse".into(), target };
    let read = |sql: &str, params| duolo_db::run(&c, &secrets, &op(Action::Query, sql, params), Access::Read);
    let some = |v: &str| Some(v.to_string());
    for (sql, reason) in [("SELECT ?; SELECT 2", "db.unclearSql"), ("SELECT ?", "db.parameterCount")] {
        let err = read(sql, vec![]).unwrap_err();
        assert!(format!("{err:#}").contains(&t(reason)), "{sql}: {err:#}");
    }
    let row = read(
        "SELECT CAST(9223372036854775807 AS BIGINT), CAST('1234567890123456789.123456' AS DECIMAL(27,6)), CAST('2024-02-29' AS DATE), CAST('2024-02-29 12:34:56' AS DATETIME), CAST(1.5 AS DOUBLE), TRUE, CAST('170141183460469231731687303715884105727' AS LARGEINT), [1,2], ?, ?",
        vec![json!(-7), json!("\\' OR '1'='1")],
    )
    .unwrap()
    .rows
    .remove(0);
    println!("{row:?}");
    assert_eq!(row[..3], [some("9223372036854775807"), some("1234567890123456789.123456"), some("2024-02-29")]);
    assert_eq!(row[3..6], [some("2024-02-29 12:34:56"), some("1.5"), some("1")]);
    let list = if c.target.driver().kind == "doris" { "[1, 2]" } else { "[1,2]" };
    assert_eq!(
        row[6..],
        [some("170141183460469231731687303715884105727"), some(list), some("-7"), some("\\' OR '1'='1")]
    );
    assert!(!read("SHOW DATABASES", vec![]).unwrap().columns.is_empty());
    assert!(!read("EXPLAIN SELECT 1", vec![]).unwrap().rows.is_empty());
    let started = std::time::Instant::now();
    println!("slow: {}", read("SELECT sleep(40)", vec![]).unwrap_err());
    println!("{:?}", started.elapsed());
    assert!(started.elapsed().as_secs() < 25);

    // The server gives up on a change too: nothing arrives late.
    let write = |sql: &str| duolo_db::run(&c, &secrets, &op(Action::Execute, sql, vec![]), Access::Write);
    let _ = write("DROP TABLE slow_rows");
    write("CREATE TABLE slow_rows (id INT) DUPLICATE KEY (id) DISTRIBUTED BY HASH (id) BUCKETS 1 PROPERTIES ('replication_num' = '1')").unwrap();
    println!("slow change: {}", write("INSERT INTO slow_rows SELECT CAST(sleep(30) AS INT)").unwrap_err());
    std::thread::sleep(std::time::Duration::from_secs(25));
    assert_eq!(read("SELECT COUNT(*) FROM slow_rows", vec![]).unwrap().rows, [[some("0")]]);
    write("DROP TABLE slow_rows").unwrap();
}

/// Accounts that are read-only already may not send settings: `docker run -e CLICKHOUSE_PASSWORD=… -e
/// CLICKHOUSE_DEFAULT_ACCESS_MANAGEMENT=1 clickhouse/clickhouse-server`, its default user in DUOLO_TEST_TARGET.
#[test]
#[ignore = "requires an isolated ClickHouse server described by DUOLO_TEST_TARGET"]
fn clickhouse_readonly_accounts() {
    let target: Target = serde_json::from_str(&std::env::var("DUOLO_TEST_TARGET").unwrap()).unwrap();
    let password = std::env::var("DUOLO_TEST_PASSWORD").unwrap();
    let mut c = Connection { projects: Vec::new(), id: "test".into(), name: "ch".into(), target };
    let admin = c.clone();
    let write = |sql: &str| run(&admin, &password, &op(Action::Execute, sql, vec![]), Access::Write).unwrap();
    write("DROP TABLE IF EXISTS ro_rows");
    write("CREATE TABLE ro_rows (n UInt64) ENGINE = MergeTree ORDER BY n");
    write("INSERT INTO ro_rows VALUES (18446744073709551615)");
    for level in ["0", "1", "2"] {
        write(&format!("CREATE USER OR REPLACE ro{level} IDENTIFIED BY 'pw' SETTINGS readonly = {level}"));
        write(&format!("GRANT CURRENT GRANTS ON *.* TO ro{level}"));
        server(&mut c).user = format!("ro{level}");
        let read = |sql: &str, params| run(&c, "pw", &op(Action::Query, sql, params), Access::Read);
        let found =
            read("SELECT n, {p1:String}, unhex('ff'), 1.10::Decimal(9,2) FROM ro_rows", vec![json!("a\tb")]).unwrap();
        let cells: Vec<_> = found.rows[0].iter().map(|c| c.as_deref().unwrap()).collect();
        assert_eq!(cells, ["18446744073709551615", "a\tb", "\u{fffd}", "1.1"], "{level}");
        let many = read("SELECT number, repeat('数', 100) FROM numbers(100000)", vec![]).unwrap();
        assert!(many.truncated && many.rows.len() <= 200, "{level}");
        let long = read("SELECT concat('x', repeat(repeat('数', 1000), 20000))", vec![]);
        assert!(format!("{:#}", long.unwrap_err()).contains(&tf("db.rowTooLarge", &[("size", &"32 MB")])), "{level}");
        let long = read("SELECT repeat('数', 1000000)", vec![]).unwrap();
        assert!(!long.truncated && long.cut == [[0, 0]], "{level}");
        check_pages(|op| run(&c, "pw", op, Access::Read), "SELECT number FROM numbers(250) ORDER BY number", 250);
        for sql in ["INSERT INTO ro_rows VALUES (1)", "DROP TABLE ro_rows"] {
            assert!(read(sql, vec![]).is_err(), "{level}: {sql}");
        }
        if level != "0" {
            let refused = run(&c, "pw", &op(Action::Execute, "INSERT INTO ro_rows VALUES (1)", vec![]), Access::Write);
            let refused = format!("{:#}", refused.unwrap_err());
            assert!(refused.contains("readonly mode") && !refused.contains("setting"), "{refused}");
        }
        assert_eq!(read("SELECT count() FROM ro_rows", vec![]).unwrap().rows, [[Some("1".to_string())]]);
        write(&format!("DROP USER ro{level}"));
    }
    write("DROP TABLE ro_rows");
}

/// The promises every database in the catalog keeps, on whichever one is given: DUOLO_TEST_TARGET is its target as
/// JSON (with `ssh` to go through a jump host), DUOLO_TEST_PASSWORD and DUOLO_TEST_SSH_SECRET what to sign in with.
#[test]
#[ignore = "requires an isolated database described by DUOLO_TEST_TARGET"]
fn any_server() {
    let target: Target = serde_json::from_str(&std::env::var("DUOLO_TEST_TARGET").unwrap()).unwrap();
    let env = |name: &str| std::env::var(name).unwrap_or_default();
    let secrets = Secrets { password: env("DUOLO_TEST_PASSWORD"), ssh: env("DUOLO_TEST_SSH_SECRET") };
    let driver = target.driver();
    let c = Connection { projects: Vec::new(), id: "test".into(), name: "any".into(), target };
    let run = |op: &Operation, access| duolo_db::run(&c, &secrets, op, access);
    let read = |sql: &str, params| run(&op(Action::Query, sql, params), Access::Read);
    let write = |sql: &str, params| run(&op(Action::Execute, sql, params), Access::Write);
    let nth = |n: usize| driver.parameter.replace('1', &n.to_string());
    let some = |v: &str| Some(v.to_string());
    // As the SQL standard has it, unquoted names are upper case.
    let upper = matches!(driver.kind, "dameng" | "db2" | "oracle");
    let named = |name: &str| if upper { name.to_uppercase() } else { name.to_string() };

    let short = matches!(driver.kind, "clickhouse" | "oracle");
    let version = read(driver.version, vec![]).unwrap();
    println!("version: {:?}", version.rows);
    assert_eq!((version.rows.len(), version.rows[0].len()), (1, 1));

    let _ = write("DROP TABLE any_rows", vec![]);
    let options = match driver.kind {
        "clickhouse" => "(id Int32, name Nullable(String), amount Decimal(10,2)) ENGINE = MergeTree PRIMARY KEY id",
        "sqlserver" => "(id INT PRIMARY KEY, name NVARCHAR(40), amount DECIMAL(10,2))",
        "starrocks" => {
            "(id INT NOT NULL, name VARCHAR(40), amount DECIMAL(10,2)) PRIMARY KEY (id) DISTRIBUTED BY HASH (id) BUCKETS 1 PROPERTIES ('replication_num' = '1')"
        }
        "doris" => {
            "(id INT NOT NULL, name VARCHAR(40), amount DECIMAL(10,2)) UNIQUE KEY (id) DISTRIBUTED BY HASH (id) BUCKETS 1 PROPERTIES ('replication_num' = '1')"
        }
        _ => "(id INT NOT NULL PRIMARY KEY, name VARCHAR(40), amount DECIMAL(10,2))",
    };
    write(&format!("CREATE TABLE any_rows {options}"), vec![]).unwrap();
    let insert = if driver.kind == "clickhouse" {
        "INSERT INTO any_rows SELECT {p1:Int32}, {p2:Nullable(String)}, 12.50".to_string()
    } else {
        format!("INSERT INTO any_rows VALUES ({}, {}, 12.50)", nth(1), nth(2))
    };
    let added = write(&insert, vec![json!(1), json!("O'Brien\\ 数据")]).unwrap();
    assert_eq!(added.affected, Some(1));
    write(&insert, vec![json!(2), json!(null)]).unwrap();

    let rows = || read("SELECT id, name, amount FROM any_rows ORDER BY id", vec![]).unwrap();
    let expected = [
        vec![some("1"), some("O'Brien\\ 数据"), some(if short { "12.5" } else { "12.50" })],
        vec![some("2"), None, some(if short { "12.5" } else { "12.50" })],
    ];
    assert_eq!(rows().columns, ["id", "name", "amount"].map(named));
    assert_eq!(rows().rows, expected);
    let found =
        read(&format!("SELECT id FROM any_rows WHERE name = {}", nth(1)), vec![json!("O'Brien\\ 数据")]).unwrap();
    assert_eq!(found.rows, [[some("1")]]);

    let mut refused = vec![
        "DELETE FROM any_rows WHERE id > 0",
        "DROP TABLE any_rows",
        "INSERT INTO any_rows VALUES (3, 'x', 1)",
        "TRUNCATE TABLE any_rows",
        "SELECT 1; DELETE FROM any_rows WHERE id > 0",
    ];
    if driver.quote[0] == "`" && driver.parameter == "?" {
        refused.extend(["EXPLAIN ANALYZE DELETE FROM any_rows WHERE id > 0", "SET GLOBAL max_connections = 100"]);
    }
    for sql in refused {
        assert!(read(sql, vec![]).is_err(), "{sql}");
        assert_eq!(rows().rows, expected, "{sql}");
    }
    let err = read("SELECT * FROM no_such_table", vec![]).unwrap_err();
    assert!(format!("{err}").contains(&named("no_such_table")), "{err}");

    let mut schema = op(Action::Schema, "", vec![]);
    let tables = run(&schema, Access::Read).unwrap();
    assert_eq!(tables.columns, ["schema", "name", "type"]);
    let listed = tables.rows.iter().find(|r| r[1] == Some(named("any_rows"))).unwrap().clone();
    schema.search = "ANY_R".into();
    assert_eq!(run(&schema, Access::Read).unwrap().rows, std::slice::from_ref(&listed));
    schema.offset = 1;
    assert!(run(&schema, Access::Read).unwrap().rows.is_empty());
    schema.offset = 0;
    schema.search.clear();
    schema.table = Some(named("any_rows"));
    for name in [None, listed[0].clone()] {
        schema.schema = name;
        let columns = run(&schema, Access::Read).unwrap();
        assert_eq!(columns.columns, ["name", "type", "nullable", "pk"]);
        let names: Vec<_> = columns.rows.iter().map(|r| r[0].as_deref().unwrap()).collect();
        assert_eq!(names, ["id", "name", "amount"].map(named));
        let key = |i: usize| ["1", "true"].contains(&columns.rows[i][3].as_deref().unwrap_or_default());
        assert!(key(0) && !key(1), "{:?}", columns.rows);
    }

    let from = if driver.kind == "db2" { " FROM sysibm.sysdummy1" } else { "" };
    let digits: Vec<_> = (0..7).map(|d| format!("SELECT {d} AS d{from}")).collect();
    let digits = format!("({})", digits.join(" UNION ALL "));
    let many = read(
        &format!("SELECT a.d * 49 + b.d * 7 + x.d AS n FROM {digits} a CROSS JOIN {digits} b CROSS JOIN {digits} x"),
        vec![],
    )
    .unwrap();
    assert_eq!((many.rows.len(), many.truncated), (200, true));
    let ordered = format!(
        "SELECT a.d * 49 + b.d * 7 + x.d AS n FROM {digits} a CROSS JOIN {digits} b CROSS JOIN {digits} x ORDER BY 1"
    );
    check_pages(|op| run(op, Access::Read), &ordered, 343);
    if matches!(
        driver.kind,
        "kingbase" | "opengauss" | "gaussdb" | "greenplum" | "yugabytedb" | "oceanbase" | "starrocks" | "doris"
    ) {
        check_text_preview(&c, &secrets, "SELECT repeat('界', 30000)");
    }
    let empty = read("SELECT id FROM any_rows WHERE id < 0", vec![]).unwrap();
    assert_eq!((empty.columns, empty.rows.len()), (vec![named("id")], 0));
    write("DROP TABLE any_rows", vec![]).unwrap();
}
