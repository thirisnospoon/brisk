//! PostgreSQL through the `postgres` crate. Statements go over the simple-query protocol, so
//! every value arrives as text and any statement (DDL, DO blocks, COPY-less scripts) works.

use crate::{Canceller, Connection, DataSource, Driver, QueryOutput, Ssl};
use postgres::types::{to_sql_checked, Format, IsNull, ToSql, Type};
use postgres::{Client, SimpleQueryMessage};
use postgres_native_tls::MakeTlsConnector;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

pub const INTROSPECT: &str = "\
select c.table_schema, c.table_name, t.table_type, c.column_name,
       case when c.data_type = 'USER-DEFINED' then c.udt_name
            when c.data_type = 'ARRAY' then substr(c.udt_name, 2) || '[]'
            when c.character_maximum_length is not null then c.data_type || '(' || c.character_maximum_length || ')'
            else c.data_type end,
       c.is_nullable,
       exists(select 1 from information_schema.table_constraints tc
              join information_schema.key_column_usage k
                on k.constraint_name = tc.constraint_name and k.table_schema = tc.table_schema and k.table_name = tc.table_name
              where tc.constraint_type = 'PRIMARY KEY' and k.table_schema = c.table_schema
                and k.table_name = c.table_name and k.column_name = c.column_name)
from information_schema.columns c
join information_schema.tables t on t.table_schema = c.table_schema and t.table_name = c.table_name
where c.table_schema not in ('pg_catalog', 'information_schema') and c.table_schema not like 'pg_toast%'
  and c.table_schema not like 'pg_temp%'
order by 1, 2, c.ordinal_position";

pub const SCHEMAS: &str = "\
select schema_name from information_schema.schemata
where schema_name not in ('pg_catalog', 'information_schema') and schema_name not like 'pg_toast%'
  and schema_name not like 'pg_temp%'";

pub struct Pg {
    client: Client,
    tls: MakeTlsConnector,
}

fn tls(ssl: Ssl, root_cert: Option<&Path>) -> Result<MakeTlsConnector, String> {
    // libpq semantics: "prefer" and "require" encrypt without checking the certificate;
    // "verify-ca" checks it against the trusted roots, "verify-full" also the host name.
    let mut b = native_tls::TlsConnector::builder();
    b.danger_accept_invalid_certs(!ssl.verify_cert()).danger_accept_invalid_hostnames(!ssl.verify_host());
    // With `sslrootcert`, as in libpq, only its CAs are trusted, not the system's.
    if let Some(path) = root_cert.filter(|_| ssl.verify_cert()) {
        for c in crate::root_certs(path)? {
            b.add_root_certificate(c);
        }
        b.disable_built_in_roots(true);
    }
    Ok(MakeTlsConnector::new(b.build().map_err(|e| e.to_string())?))
}

fn ssl_mode(ssl: Ssl) -> postgres::config::SslMode {
    match ssl {
        Ssl::Disable => postgres::config::SslMode::Disable,
        Ssl::Prefer => postgres::config::SslMode::Prefer,
        // The verifying modes insist on TLS; the connector does the checks.
        Ssl::Require | Ssl::VerifyCa | Ssl::VerifyFull => postgres::config::SslMode::Require,
    }
}

pub fn connect(ds: &DataSource, password: &str, root_cert: Option<&Path>) -> Result<Pg, String> {
    let mut cfg = postgres::Config::new();
    cfg.host(if ds.host.is_empty() { "localhost" } else { &ds.host })
        .port(if ds.port == 0 { 5432 } else { ds.port })
        .user(&ds.user)
        .application_name("Litebrisk IDE")
        .connect_timeout(Duration::from_secs(10));
    if !password.is_empty() {
        cfg.password(password);
    }
    if !ds.database.is_empty() {
        cfg.dbname(&ds.database);
    }
    cfg.ssl_mode(ssl_mode(ds.ssl));
    let tls = tls(ds.ssl, root_cert)?;
    let client = cfg.connect(tls.clone()).map_err(fmt_err)?;
    Ok(Pg { client, tls })
}

fn fmt_err(e: postgres::Error) -> String {
    fmt_err_at(e, 0)
}

/// `fmt_err` for a statement sent with `shift` characters of wrapper before it: the error
/// position points into the user's text.
fn fmt_err_at(e: postgres::Error, shift: u32) -> String {
    if let Some(db) = e.as_db_error() {
        let mut s = format!("[{}] {}: {}", db.code().code(), db.severity(), db.message());
        if let Some(d) = db.detail() {
            s.push_str(&format!("\nDetail: {d}"));
        }
        if let Some(h) = db.hint() {
            s.push_str(&format!("\nHint: {h}"));
        }
        if let Some(postgres::error::ErrorPosition::Original(p)) = db.position() {
            s.push_str(&format!("\nPosition: {}", p.saturating_sub(shift).max(1)));
        }
        return s;
    }
    // Include the source chain: "error connecting to server: Connection refused".
    let mut s = e.to_string();
    let mut src = std::error::Error::source(&e);
    while let Some(x) = src {
        let m = x.to_string();
        if !s.contains(&m) {
            s.push_str(": ");
            s.push_str(&m);
        }
        src = x.source();
    }
    s
}

/// The text before the user's statement in [`wrap`]. ASCII, so its length in bytes is its
/// length in characters (what the server's error position counts).
const WRAP_HEAD: &str = "select * from (\n";

/// Can this statement be wrapped as `select * from (...) limit n`? Only plain reads; anything
/// with locking clauses (`for update`, `for share`, ...), `select ... into` or data-modifying
/// CTEs runs as written. Words in strings, quoted names and comments do not count.
pub(crate) fn wrappable(sql: &str, driver: crate::Driver) -> bool {
    let k = crate::first_keyword(sql);
    if !matches!(k.as_str(), "select" | "with" | "table" | "values") {
        return false;
    }
    let l = crate::split::code_only(sql, driver).to_ascii_lowercase();
    let words: Vec<&str> = l.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()).collect();
    // MERGE is not listed: it is always `MERGE INTO`, and `merge` alone is a name PostgreSQL
    // allows unquoted (`select a as merge`).
    let bad = ["into", "insert", "update", "delete"];
    // PostgreSQL / MySQL 8 `for update|share|no key update|key share`, MySQL `lock in share
    // mode` (in full: `lock` is a name too, as in `where lock in (1, 2)`).
    let locking = words.windows(2).any(|w| w[0] == "for" && matches!(w[1], "update" | "share" | "no" | "key"))
        || words.windows(4).any(|w| w == ["lock", "in", "share", "mode"]);
    !locking && !words.iter().any(|w| bad.contains(w))
}

/// `sql` capped at `limit + 1` rows (one more tells that there are more).
pub(crate) fn wrap(sql: &str, limit: usize) -> String {
    format!("{WRAP_HEAD}{sql}\n) litebrisk_q limit {}", limit + 1)
}

/// A bind parameter sent as text, whatever type the server gives its placeholder: the
/// server parses it as it would a quoted literal (`'42'` into an integer column).
#[derive(Debug)]
struct TextParam<'a>(Option<&'a str>);

impl ToSql for TextParam<'_> {
    fn to_sql(&self, _: &Type, out: &mut bytes::BytesMut) -> Result<IsNull, Box<dyn std::error::Error + Sync + Send>> {
        match self.0 {
            Some(s) => {
                out.extend_from_slice(s.as_bytes());
                Ok(IsNull::No)
            }
            None => Ok(IsNull::Yes),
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

impl Connection for Pg {
    fn driver(&self) -> Driver {
        Driver::Postgres
    }

    fn run(&mut self, sql: &str, limit: usize) -> Result<QueryOutput, String> {
        // The simple protocol buffers the whole result; cap big reads on the server side.
        let wrapped;
        let (q, shift) = if limit < usize::MAX && wrappable(sql, Driver::Postgres) {
            wrapped = wrap(sql, limit);
            (wrapped.as_str(), WRAP_HEAD.len() as u32)
        } else {
            (sql, 0)
        };
        let msgs = self.client.simple_query(q).map_err(|e| fmt_err_at(e, shift))?;
        let mut out = QueryOutput::default();
        for m in msgs {
            match m {
                SimpleQueryMessage::RowDescription(cols) => {
                    out.columns = cols.iter().map(|c| c.name().to_string()).collect();
                }
                SimpleQueryMessage::Row(r) => {
                    if out.columns.is_empty() {
                        out.columns = r.columns().iter().map(|c| c.name().to_string()).collect();
                    }
                    if out.rows.len() >= limit {
                        out.truncated = true;
                        continue;
                    }
                    out.rows.push((0..r.len()).map(|i| r.get(i).map(str::to_string)).collect());
                }
                SimpleQueryMessage::CommandComplete(n) if out.columns.is_empty() => {
                    out.affected = Some(n);
                }
                _ => {}
            }
        }
        Ok(out)
    }

    fn execute_params(&mut self, sql: &str, params: &[Option<String>]) -> Result<u64, String> {
        let params: Vec<TextParam> = params.iter().map(|v| TextParam(v.as_deref())).collect();
        let refs: Vec<&(dyn ToSql + Sync)> = params.iter().map(|p| p as _).collect();
        self.client.execute(sql, &refs).map_err(fmt_err)
    }

    fn canceller(&self) -> Canceller {
        let token = self.client.cancel_token();
        let tls = self.tls.clone();
        Canceller(Arc::new(move || {
            let _ = token.cancel_query(tls.clone());
        }))
    }

    fn server_version(&mut self) -> String {
        match self.client.simple_query("show server_version") {
            Ok(m) => m
                .into_iter()
                .find_map(|m| match m {
                    SimpleQueryMessage::Row(r) => r.get(0).map(|v| format!("PostgreSQL {v}")),
                    _ => None,
                })
                .unwrap_or_else(|| "PostgreSQL".into()),
            Err(e) => fmt_err(e),
        }
    }
}

#[cfg(test)]
mod t {
    #[test]
    fn wrap_rules() {
        let w = |s: &str| super::wrappable(s, crate::Driver::Postgres);
        assert!(w("select * from t"));
        assert!(w("  -- c\nWITH x as (select 1) select * from x"));
        assert!(!w("select * from t for update"));
        assert!(!w("select * from t for no key update skip locked"));
        assert!(!w("select * from t FOR SHARE nowait"));
        assert!(!w("with d as (delete from t returning *) select * from d"));
        assert!(!w("select 1 into tmp"));
        assert!(!w("insert into t values (1)"));
        // The words in strings, quoted names and comments, or as part of a name, are data.
        assert!(w("select * from log where action = 'insert into x' -- for update"));
        assert!(w("select \"update\", locked_at, share from t /* delete */"));
        assert!(w("select * from t where note = E'it\\'s insert'"));
        assert!(w("select * from t where path = 'C:\\' and kind = 'locked'"));
        // Names that are also keywords.
        assert!(w("select a as merge, lock from t where lock in (1, 2)"));
        assert!(!w("select * from t lock in share mode"));
        assert!(!w("with m as (merge into t using s on t.id = s.id when matched then delete returning *) select * from m"));
    }

    /// The verifying modes insist on TLS (a server without it is an error, not a plain
    /// connection).
    #[test]
    fn verifying_modes_require_tls() {
        use crate::Ssl;
        use postgres::config::SslMode;
        assert_eq!(super::ssl_mode(Ssl::Prefer), SslMode::Prefer);
        for s in [Ssl::Require, Ssl::VerifyCa, Ssl::VerifyFull] {
            assert_eq!(super::ssl_mode(s), SslMode::Require, "{s:?}");
        }
        assert!(super::tls(Ssl::VerifyFull, None).is_ok());
        let e = super::tls(Ssl::VerifyCa, Some(std::path::Path::new("no/such/ca.pem"))).err().unwrap();
        assert!(e.contains("ca.pem"), "{e}");
        // Not read in a mode that does not check the certificate.
        assert!(super::tls(Ssl::Require, Some(std::path::Path::new("no/such/ca.pem"))).is_ok());
    }

    #[test]
    fn wrapper_head_length() {
        let q = super::wrap("select 1", 10);
        assert!(q.starts_with(super::WRAP_HEAD) && q[super::WRAP_HEAD.len()..].starts_with("select 1"));
    }
}
