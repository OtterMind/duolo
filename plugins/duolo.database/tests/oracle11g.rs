//! Checks the Oracle driver against an 11g server (read only): address, port, service, user and password come
//! from DUOLO_TEST_ORACLE_* variables. TLS is off, as 11g listeners usually have no TCPS.
use duolo_db::{Access, Action, Connection, Operation, Output, Secrets};
use serde_json::json;

fn op(action: Action) -> Operation {
    Operation {
        action,
        offset: 0,
        cell: None,
        search: String::new(),
        sql: String::new(),
        params: vec![],
        schema: None,
        table: None,
    }
}

fn run(c: &Connection, password: &str, op: &Operation) -> anyhow::Result<Output> {
    duolo_db::run(c, &Secrets { password: password.into(), ssh: String::new() }, op, Access::Read)
}

#[test]
#[ignore = "needs DUOLO_TEST_ORACLE_HOST/PORT/SERVICE/USER/PASSWORD of a live Oracle 11g"]
fn oracle_11g_schema() {
    let env = |k: &str| std::env::var(format!("DUOLO_TEST_ORACLE_{k}")).unwrap();
    let c = Connection {
        projects: Vec::new(),
        id: "test".into(),
        name: "oracle".into(),
        target: serde_json::from_value(json!({
            "kind": "oracle",
            "host": env("HOST"),
            "port": env("PORT").parse::<u16>().unwrap(),
            "database": env("SERVICE"),
            "user": env("USER"),
            "tls": false,
        }))
        .unwrap(),
    };
    let password = env("PASSWORD");

    let mut probe = op(Action::Query);
    probe.sql = "SELECT 1 FROM dual".into();
    assert_eq!(run(&c, &password, &probe).unwrap().rows, [[Some("1".into())]]);

    let mut schema = op(Action::Schema);
    let tables = run(&c, &password, &schema).unwrap();
    assert_eq!(tables.columns, ["schema", "name", "type"]);
    assert!(!tables.rows.is_empty(), "no tables listed");

    schema.search = tables.rows[0][1].clone().unwrap();
    let found = run(&c, &password, &schema).unwrap();
    assert!(found.rows.iter().any(|r| r[1] == tables.rows[0][1]));

    schema.offset = tables.rows.len() as u32;
    let after = run(&c, &password, &schema).unwrap();
    assert!(after.rows.is_empty());

    schema.offset = 0;
    schema.search.clear();
    schema.schema = Some(tables.rows[0][0].clone().unwrap());
    schema.table = Some(tables.rows[0][1].clone().unwrap());
    let columns = run(&c, &password, &schema).unwrap();
    assert_eq!(columns.columns, ["name", "type", "nullable", "pk"]);
    assert!(!columns.rows.is_empty(), "no columns described");
}
