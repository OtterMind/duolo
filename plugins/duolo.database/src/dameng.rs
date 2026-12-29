//! Dameng DM8, over its own protocol. The messages are `dm_rust`'s; the connection is ours, so a result stops at
//! what is shown (theirs reads a table to its end), the deadline holds, and TLS that was asked for is there.
//! Parameters are `?`.
use std::net::SocketAddr;

use anyhow::{bail, ensure, Result};
use bytes::{Bytes, BytesMut};
use dm_rust::proto::codec::Codec;
use dm_rust::proto::crypto::{Cipher, DhKeyPair, CIPHER_DES_CFB};
use dm_rust::proto::msg::{self, Column, ExecOpts, ExecParamType, ExecResponse, ParamData, ParamDesc, RawRow};
use dm_rust::proto::types;
use dm_rust::proto::value::{self, ColumnCtx, LobRef};
use dm_rust::proto::wire::{Encoding, Frame, HEADER_LEN};
use dm_rust::Value;
use duolo_core::t;
use serde_json::Value as Json;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{timeout_at, Instant};

use super::guard::one_query;
use super::{deadline, hex, statement, timed_out, trace, Output, Paging, MAX_BYTES, TIMEOUT};
use crate::model::{Action, Operation, Server};

// Dameng's own schemas are left out. `owner` is the schema, which a user may have several of.
const TABLES: &str = r#"SELECT owner AS "schema", table_name AS "name", 'TABLE' AS "type" FROM all_tables
      WHERE owner NOT IN ('SYS', 'CTISYS', 'SYSAUDITOR', 'SYSSSO', 'SYSJOB') AND table_name NOT LIKE '##%'
    UNION ALL
    SELECT owner, view_name, 'VIEW' FROM all_views
      WHERE owner NOT IN ('SYS', 'CTISYS', 'SYSAUDITOR', 'SYSSSO', 'SYSJOB')"#;
const COLUMNS: &str = r#"SELECT c.column_name AS "name",
      c.data_type || CASE
        WHEN c.data_type IN ('VARCHAR', 'VARCHAR2', 'CHAR', 'CHARACTER', 'BINARY', 'VARBINARY') THEN '(' || c.data_length || ')'
        WHEN c.data_type IN ('NUMBER', 'NUMERIC', 'DECIMAL', 'DEC') AND c.data_precision > 0
          THEN '(' || c.data_precision || ',' || c.data_scale || ')'
        ELSE '' END AS "type",
      CASE c.nullable WHEN 'Y' THEN 'YES' ELSE 'NO' END AS "nullable",
      CASE WHEN EXISTS (SELECT 1 FROM all_constraints k
                        JOIN all_cons_columns kc ON kc.owner = k.owner AND kc.constraint_name = k.constraint_name
                        WHERE k.constraint_type = 'P' AND k.owner = c.owner AND k.table_name = c.table_name
                          AND kc.column_name = c.column_name) THEN 1 ELSE 0 END AS "pk"
    FROM all_tab_columns c
    WHERE c.table_name = ? AND c.owner = ?
    ORDER BY c.column_id"#;

/// The protocol as the driver of this version speaks it.
const CLIENT: (&str, u16) = ("8.1.3.62", 8);
/// More rows than a packet holds were asked for: not a failure.
const ROWS_LEFT: i32 = -7036;
/// The largest answer taken: a LOB or a packet of rows is far below it.
const LARGEST: usize = 64 << 20;

trait Transport: AsyncRead + AsyncWrite + Unpin {}
impl<T: AsyncRead + AsyncWrite + Unpin> Transport for T {}

struct Session {
    stream: Box<dyn Transport>,
    codec: Codec,
    encoding: Encoding,
    version: u16,
    new_lob: bool,
    schema: String,
}

impl Session {
    async fn open(s: &Server, via: Option<SocketAddr>, password: &str, read_only: bool) -> Result<Self> {
        let tcp = match via {
            Some(tunnel) => TcpStream::connect(tunnel).await?,
            None => crate::dial::dial(&s.host, s.port).await?,
        };
        tcp.set_nodelay(true)?;
        let keys = DhKeyPair::generate();
        let hello = msg::startup_request(&msg::StartupParams {
            compress_mode: 0,
            compress_id: 0,
            login_encrypt: true,
            bdta: false,
            msg_version: CLIENT.1,
            driver_version: CLIENT.0,
            dh_public: Some(keys.public_bytes()),
        });
        let mut session = Self {
            stream: Box::new(tcp),
            codec: Codec::default(),
            encoding: Encoding::Gb18030,
            version: CLIENT.1,
            new_lob: false,
            schema: String::new(),
        };
        let frame = session.ask_as(hello, true).await?;
        let hello = msg::StartupResponse::parse_with(&frame, CLIENT.1)?;
        ensure!(!hello.bdta, "{}", t("db.dameng.resultForm"));
        session.encoding = hello.encoding;
        session.version = hello.msg_version.min(CLIENT.1);
        session.codec.crc = hello.crc;
        session.codec.compress_mode = hello.compress_mode.clamp(0, 2) as u8;
        session.codec.compress_id = hello.compress_id;
        // Whether there is TLS is the server's setting.
        match hello.ssl_encrypt {
            0 => ensure!(!s.tls, "{}", t("db.dameng.noTls")),
            1 | 4 => session.start_tls(s.host.trim(), s.tls).await?,
            _ => bail!(t("db.dameng.clientCertificate")),
        }
        let mut credentials = None;
        if let Some(theirs) = &hello.server_public {
            let key = keys.session_key(theirs);
            match hello.cipher_id {
                None | Some(-1) => credentials = Some(Cipher::new(CIPHER_DES_CFB, &key)?),
                Some(id) => session.codec.cipher = Some(Cipher::new(id, &key)?),
            }
        }
        // With neither, the password would travel readable.
        ensure!(
            credentials.is_some() || session.codec.cipher.is_some() || hello.ssl_encrypt != 0,
            "{}",
            t("db.dameng.plainPassword")
        );
        let (mut user, mut password) = (session.encoding.encode(s.user.trim()), session.encoding.encode(password));
        ensure!(user.len() <= 128 && password.len() <= 128, "{}", t("db.signInTooLong"));
        if let Some(cipher) = &credentials {
            (user, password) = (cipher.encrypt(&user, false), cipher.encrypt(&password, false));
        }
        let login = msg::login_request(&msg::LoginParams {
            client_type: if hello.new_client_type { 5 } else { 2 },
            isolation: -1,
            locale: 0,
            readonly: read_only,
            timezone_min: (chrono::Local::now().offset().local_minus_utc() / 60) as i16,
            session_timeout: 0,
            username: &user,
            password: &password,
            app_name: b"Duolo",
            os_name: std::env::consts::OS.as_bytes(),
            host_name: b"",
        });
        let frame = session.ask(login).await?;
        let login = msg::LoginResponse::parse_with(&frame, session.encoding, hello.msg_version)?;
        session.new_lob = login.new_lob;
        session.schema = if login.schema.is_empty() { s.user.trim().to_uppercase() } else { login.schema };
        Ok(session)
    }

    async fn start_tls(&mut self, host: &str, verify: bool) -> Result<()> {
        let mut connector = native_tls::TlsConnector::builder();
        // Turned off, it is the server that insists: encrypted, but nobody vouches for the server.
        connector.danger_accept_invalid_certs(!verify).danger_accept_invalid_hostnames(!verify);
        let connector = tokio_native_tls::TlsConnector::from(connector.build()?);
        let stream = std::mem::replace(&mut self.stream, Box::new(tokio::io::empty()));
        self.stream = Box::new(connector.connect(host, stream).await?);
        Ok(())
    }

    async fn ask(&mut self, request: BytesMut) -> Result<Frame> {
        self.ask_as(request, false).await
    }

    async fn ask_as(&mut self, request: BytesMut, startup: bool) -> Result<Frame> {
        self.stream.write_all(&self.codec.encode(request)?).await?;
        self.stream.flush().await?;
        let mut raw = vec![0; HEADER_LEN];
        self.stream.read_exact(&mut raw).await?;
        let len = Codec::body_len(&raw)?;
        ensure!(len <= LARGEST, "{}", t("db.answerTooLarge"));
        raw.resize(HEADER_LEN + len, 0);
        self.stream.read_exact(&mut raw[HEADER_LEN..]).await?;
        let frame = self.codec.decode(raw, startup)?;
        if frame.ret_code() < 0 && frame.ret_code() != ROWS_LEFT {
            let e = msg::parse_error(&frame, self.encoding);
            bail!(crate::ServerError::new(format!("{} ({})", e.message.trim(), e.code), e.code));
        }
        Ok(frame)
    }

    /// Runs `sql`, taking no more rows than a result shows and one to tell that there are others.
    async fn run(
        &mut self,
        sql: &str,
        params: Vec<Json>,
        action: Action,
        mut out: Output,
        left: Instant,
    ) -> Result<Output> {
        let frame = self.ask(msg::alloc_request()).await?;
        let (id, base_name) = msg::parse_alloc(&frame)?;
        // Rounded up: the time limit here comes first, whose error says what it is.
        let seconds = left.saturating_duration_since(Instant::now()).as_secs() as i32 + 1;
        let frame = self
            .ask(msg::prepare_request(
                id,
                &self.encoding.encode(sql),
                &msg::PrepareOpts {
                    auto_commit: false,
                    direct: false,
                    max_rows: i64::MAX,
                    bdta: false,
                    query_timeout: seconds,
                    msg_version: self.version,
                },
            ))
            .await?;
        let prepared = msg::PrepareResponse::parse(&frame, self.encoding, base_name)?;
        ensure!(action != Action::Query || !prepared.columns.is_empty(), "{}", t("db.queryNeedsRows"));
        ensure!(prepared.params.len() == params.len(), "{}", t("db.parameterCount"));
        let (mut types, mut values) = (Vec::new(), Vec::new());
        let mut uploads = Vec::new();
        for (i, (wanted, value)) in prepared.params.iter().zip(params).enumerate() {
            let (kind, data) = bind(wanted, value, self.encoding)?;
            values.push(match data {
                None => ParamData::Null,
                // A LOB of some size goes ahead of the statement, in pieces.
                Some(data)
                    if [types::BLOB, types::CLOB].contains(&kind.col_type) && data.len() > msg::LOB_INLINE_MAX =>
                {
                    uploads.push((i as i16, data));
                    ParamData::OffRow
                }
                Some(data) => {
                    ensure!(data.len() <= msg::VALUE_MAX_INLINE, "{}", t("db.parameterTooLong"));
                    ParamData::Inline(data)
                }
            });
            types.push(kind);
        }
        if !uploads.is_empty() {
            self.ask(msg::pre_exec_request(id, &types)).await?;
            for (i, data) in &uploads {
                for piece in data.chunks(16_000) {
                    self.ask(msg::put_data_request(id, *i, piece, self.new_lob)).await?;
                }
            }
        }
        let wanted = out.wanted() as i64;
        let most = if action == Action::Execute { i64::MAX } else { wanted };
        let options = ExecOpts {
            auto_commit: false,
            max_rows: most,
            query_timeout: seconds,
            msg_version: self.version,
            ..ExecOpts::default()
        };
        let rows = if types.is_empty() { vec![] } else { vec![values] };
        let frame = self.ask(msg::exec_request(id, &options, &types, &rows)?).await?;
        let done = ExecResponse::parse(&frame, self.encoding, base_name, &prepared.columns)?;
        if done.columns.is_empty() {
            out.affected = (action == Action::Execute && done.update_count != i64::MAX)
                .then(|| u64::try_from(done.update_count).unwrap_or(0));
            return Ok(out);
        }
        out.columns = done.columns.iter().map(|c| c.name.clone()).collect();
        let mut total = done.update_count;
        let mut got = done.rows.len() as i64;
        let mut rows = done.rows;
        loop {
            let none = rows.is_empty();
            for row in rows {
                if out.skips() {
                    continue;
                }
                let row = self.row(id, &done.columns, row).await?;
                if !out.push(row) {
                    return Ok(out);
                }
            }
            if got >= total || (none && got > 0) {
                return Ok(out);
            }
            let frame = self.ask(msg::fetch_request(id, got, wanted - got, 0, 0)).await?;
            let next = msg::FetchResponse::parse(&frame, done.columns.len())?;
            if next.rows.is_empty() {
                return Ok(out);
            }
            (total, got, rows) = (next.total, got + next.rows.len() as i64, next.rows);
        }
    }

    async fn row(&mut self, statement: i32, columns: &[Column], row: RawRow) -> Result<Vec<Option<String>>> {
        let mut cells = Vec::with_capacity(row.len());
        for (column, data) in columns.iter().zip(row) {
            let Some(data) = data else {
                cells.push(None);
                continue;
            };
            let context = ColumnCtx {
                col_type: column.col_type,
                new_lob: self.new_lob,
                lob_tab_id: column.lob_tab_id,
                lob_col_id: column.lob_col_id,
            };
            cells.push(match value::decode_value(&context, data, self.encoding)? {
                Value::Lob(lob) => {
                    let data = self.lob(statement, &lob).await?;
                    Some(if lob.is_clob { self.encoding.decode(&data) } else { hex(&data) })
                }
                Value::Bytes(bytes) => Some(hex(&bytes)),
                // Sent without the zeros it ends with: `12.50` as `12.5`.
                Value::Decimal(d) => Some(with_scale(d.to_string(), column.scale)),
                value => value.to_text(),
            });
        }
        Ok(cells)
    }

    /// At most what a result may hold of a LOB, plus a chunk, so a larger one marks the result truncated.
    async fn lob(&mut self, statement: i32, lob: &LobRef) -> Result<Bytes> {
        if let Some(data) = &lob.inline {
            return Ok(data.clone());
        }
        let chunk = if lob.is_clob { msg::LOB_READ_CHUNK_CLOB } else { msg::LOB_READ_CHUNK_BLOB };
        let mut at = msg::LobCursor { cur_file_id: lob.head.file_id, cur_page_no: lob.head.page_no, total_offset: 0 };
        let mut data = BytesMut::new();
        let mut offset = 0;
        while data.len() <= MAX_BYTES {
            let request = msg::lob_read_request(statement, lob.is_clob, &lob.head, &at, offset, chunk, self.new_lob);
            let read = msg::parse_lob_read(&self.ask(request).await?)?;
            if read.data.is_empty() {
                break;
            }
            // Counted in characters for text.
            offset += match read.char_len {
                Some(n) if lob.is_clob => n as i32,
                _ if lob.is_clob => self.encoding.decode(&read.data).chars().count() as i32,
                _ => read.data.len() as i32,
            };
            at = read.cursor;
            data.extend_from_slice(&read.data);
            if read.read_over {
                break;
            }
        }
        Ok(data.freeze())
    }
}

fn with_scale(number: String, scale: i32) -> String {
    let have = number.split_once('.').map_or(0, |(_, digits)| digits.len());
    let missing = usize::try_from(scale).unwrap_or(0).saturating_sub(have);
    let point = if have == 0 && missing > 0 { "." } else { "" };
    number + point + &"0".repeat(missing)
}

/// A parameter as the type the server expects there; where it leaves that open, as the value's own. Text for a date,
/// a number and the like is sent as text, which the server converts by its own rules.
fn bind(wanted: &ParamDesc, value: Json, encoding: Encoding) -> Result<(ExecParamType, Option<Vec<u8>>)> {
    ensure!(wanted.io_type == 0 || wanted.io_type == -1, "{}", t("db.outParameter"));
    let value = match value {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::BigInt(b.into()),
        Json::Number(n) => match n.as_i64() {
            Some(i) => Value::BigInt(i),
            // The text keeps every digit.
            None => Value::String(n.to_string()),
        },
        Json::String(s) => Value::String(s),
        v => Value::String(v.to_string()),
    };
    let known = wanted.col_type != types::UNKNOWN && !wanted.type_recommended();
    let takes_text = |t| types::is_char(t) || [types::BINARY, types::VARBINARY, types::BLOB, types::CLOB].contains(&t);
    let as_wanted =
        value == Value::Null || (known && (takes_text(wanted.col_type) || !matches!(value, Value::String(_))));
    let (mut col_type, mut prec, mut scale) =
        if as_wanted { (wanted.col_type, wanted.prec, wanted.scale) } else { value.natural_type() };
    if [types::UNKNOWN, types::NULL].contains(&col_type) {
        (col_type, prec, scale) = (types::VARCHAR, types::VARCHAR_PREC, 0);
    }
    let data = match &value {
        Value::Null => None,
        value => Some(value::encode_value_with_scale(value, col_type, Some(scale), encoding)?),
    };
    if let Some(data) =
        data.as_ref().filter(|_| takes_text(col_type) && ![types::BLOB, types::CLOB].contains(&col_type))
    {
        prec = prec.max(value::bucket_prec(data.len() as i32));
    }
    Ok((ExecParamType { io_type: 0, col_type, prec, scale }, data))
}

pub(super) fn run(
    s: &Server,
    via: Option<SocketAddr>,
    password: &str,
    op: &Operation,
    until: std::time::Instant,
) -> Result<Output> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let deadline = Instant::from_std(deadline(until));
    let work = async {
        // A read-only session refuses changes itself, but one statement can hold several, the first of which might
        // end that: so a read is also held to one query.
        let read = op.action != Action::Execute;
        trace::step("connect and sign in");
        let mut session = Session::open(s, via, password, read).await?;
        trace::step("run");
        let schema = s.database.trim();
        if !schema.is_empty() {
            let set = format!("SET SCHEMA \"{}\"", schema.replace('"', "\"\""));
            session.run(&set, vec![], Action::Execute, Output::default(), deadline).await?;
            session.schema = schema.to_owned();
        }
        let own = session.schema.clone();
        let named = op.schema.as_deref().filter(|n| !n.is_empty()).unwrap_or(&own);
        let (sql, params) =
            statement(op, TABLES, COLUMNS, Some(named), r#"instr(lower("name"), lower(?)) > 0"#, Paging::Limit);
        let sql = if read {
            let Some(query) = one_query(&sql) else { bail!("{}", t("db.queryNeedsRows")) };
            query
        } else {
            &sql
        };
        let out = session.run(sql, params, op.action, Output::of(op), deadline).await?;
        if !read {
            session.ask(msg::commit_request()).await?;
        }
        Ok(out)
    };
    let result = runtime.block_on(async { timeout_at(deadline, work).await });
    // Looking up a name can't be stopped, and isn't waited for.
    runtime.shutdown_background();
    let Ok(result) = result else { bail!(timed_out(TIMEOUT)) };
    result
}

#[cfg(test)]
mod tests {
    use super::with_scale;

    #[test]
    fn numbers_keep_their_columns_scale() {
        for (sent, scale, shown) in [("12.5", 2, "12.50"), ("12", 2, "12.00"), ("12", 0, "12"), ("1.25", 1, "1.25")] {
            assert_eq!(with_scale(sent.into(), scale), shown);
        }
    }
}
