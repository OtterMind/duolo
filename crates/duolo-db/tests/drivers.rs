use duolo_core::database::{Access, Action, Connection, Operation, Target};
use duolo_db::run;
use serde_json::{json, Value};

fn op(action: Action, sql: &str, params: Vec<Value>) -> Operation {
    Operation { action, sql: sql.into(), params, schema: None, table: None }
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
    write("DROP TABLE driver_rows").unwrap();
}

#[test]
fn sqlite_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.sqlite");
    let c = Connection {
        default_access: None,
        id: "test".into(),
        name: "test".into(),
        target: Target::Sqlite { path: path.clone() },
    };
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
        assert!(format!("{err:#}").contains("must return rows"), "{sql}: {err:#}");
    }
}

fn sqlite_fixture() -> (tempfile::TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.sqlite");
    rusqlite::Connection::open(&path).unwrap();
    let c =
        Connection { default_access: None, id: "test".into(), name: "Test".into(), target: Target::Sqlite { path } };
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
    let fits = "a".repeat(512 * 1024 - 8);
    let out = read(&exact, vec![json!(fits)]).unwrap();
    assert_eq!(out.rows[0][0].as_ref().unwrap().len(), fits.len());
    assert!(!out.truncated);
    let out = read(&exact, vec![json!("界".repeat(175_000))]).unwrap();
    assert!(out.rows.is_empty() && out.truncated);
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
fn sqlite_concurrent_writers_and_a_released_lock() {
    let (_dir, c) = sqlite_fixture();
    let Target::Sqlite { path } = &c.target else { unreachable!() };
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

fn postgres_fixture() -> (Connection, String, u16) {
    let port = std::env::var("DUOLO_TEST_PG_PORT").unwrap().parse().unwrap();
    let password = std::env::var("DUOLO_TEST_PG_PASSWORD").unwrap();
    (
        Connection {
            default_access: None,
            id: "test".into(),
            name: "test".into(),
            target: Target::Postgres {
                host: "127.0.0.1".into(),
                port,
                database: "duolo_test".into(),
                user: "postgres".into(),
                tls: false,
            },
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
    if let Target::Postgres { user, .. } = &mut c.target {
        *user = "duolo_read_test".into();
    }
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
    if let Target::Postgres { tls, .. } = &mut c.target {
        *tls = true;
    }
    assert!(run(&c, &password, &query, Access::Read).is_err());
    if let Target::Postgres { tls, .. } = &mut c.target {
        *tls = false;
    }
    assert_eq!(run(&c, &password, &query, Access::Read).unwrap().rows, [[Some("1".into())]]);
    if let Ok(cert_host) = std::env::var("DUOLO_TEST_PG_TLS_HOST") {
        if let Target::Postgres { host, tls, .. } = &mut c.target {
            *host = cert_host;
            *tls = true;
        }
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
        default_access: None,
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
    // 只读查询必须返回结果列（`SET`、`DO` 这类不返回的也会改东西）。
    let err = run(&c, &password, &op(Action::Query, "SET @duolo = 1", vec![]), Access::Read).unwrap_err();
    assert!(format!("{err:#}").contains("must return rows"), "{err:#}");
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
