//! MySQL / MariaDB through the `mysql` crate (pure Rust protocol, native TLS).

use crate::{Canceller, Connection, DataSource, Driver, QueryOutput, Ssl};
use mysql::prelude::Queryable;
use mysql::{Conn, Opts, OptsBuilder, SslOpts, Value};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

pub const INTROSPECT: &str = "\
select c.table_schema, c.table_name, t.table_type, c.column_name, c.column_type, c.is_nullable,
       c.column_key = 'PRI'
from information_schema.columns c
join information_schema.tables t on t.table_schema = c.table_schema and t.table_name = c.table_name
where c.table_schema not in ('mysql', 'information_schema', 'performance_schema', 'sys')
order by c.table_schema, c.table_name, c.ordinal_position";

pub const SCHEMAS: &str = "\
select schema_name from information_schema.schemata
where schema_name not in ('mysql', 'information_schema', 'performance_schema', 'sys')";

pub struct My {
    conn: Conn,
    opts: Opts,
}

/// `ssl`: None for a plain connection, else the mode whose checks the TLS connection makes
/// (`root_cert`: the CA file to check against in the verifying modes).
fn opts(ds: &DataSource, password: &str, ssl: Option<Ssl>, root_cert: Option<&PathBuf>) -> Opts {
    let mut b = OptsBuilder::new()
        .ip_or_hostname(Some(if ds.host.is_empty() { "localhost".to_string() } else { ds.host.clone() }))
        .tcp_port(if ds.port == 0 { 3306 } else { ds.port })
        .user(Some(ds.user.clone()))
        .pass((!password.is_empty()).then(|| password.to_string()))
        .db_name((!ds.database.is_empty()).then(|| ds.database.clone()))
        .tcp_connect_timeout(Some(Duration::from_secs(10)))
        .prefer_socket(false);
    if let Some(ssl) = ssl {
        b = b.ssl_opts(Some(ssl_opts(ssl, root_cert)));
    }
    b.into()
}

/// The TLS checks of a mode, as in libpq: `prefer`/`require` encrypt without checking the
/// certificate, `verify-ca` checks its chain, `verify-full` its chain and host name. A CA
/// file (`ssl-ca`) is trusted in the verifying modes; unlike libpq's `sslrootcert`, the
/// `mysql` crate adds it to the system's roots rather than replacing them.
fn ssl_opts(ssl: Ssl, root_cert: Option<&PathBuf>) -> SslOpts {
    SslOpts::default()
        .with_danger_accept_invalid_certs(!ssl.verify_cert())
        .with_danger_skip_domain_validation(!ssl.verify_host())
        .with_root_cert_path(root_cert.filter(|_| ssl.verify_cert()).cloned())
}

/// `prefer` may fall back to a plain connection only when the server said it has no TLS.
/// Any other failure (a wrong password, a broken or refused handshake) is not a reason to
/// send the password again without encryption. That is stricter than libpq on purpose:
/// libpq's `prefer` retries without TLS after any failed TLS attempt, so whoever can break
/// the handshake can read the password; here such a server is an error to look into.
fn plain_fallback(ssl: Ssl, e: &mysql::Error) -> bool {
    ssl == Ssl::Prefer && matches!(e, mysql::Error::DriverError(mysql::DriverError::TlsNotSupported))
}

pub fn connect(ds: &DataSource, password: &str, root_cert: Option<PathBuf>) -> Result<My, String> {
    if let Some(ca) = &root_cert {
        // Read here so a missing file says so, rather than as a failed handshake.
        std::fs::metadata(ca).map_err(|e| format!("Cannot read the CA certificate {}: {e}", ca.display()))?;
    }
    let first = opts(ds, password, (ds.ssl != Ssl::Disable).then_some(ds.ssl), root_cert.as_ref());
    match Conn::new(first.clone()) {
        Ok(conn) => Ok(My { conn, opts: first }),
        Err(e) if plain_fallback(ds.ssl, &e) => {
            // Server without TLS: fall back to plain, like `prefer` in libpq.
            let plain = opts(ds, password, None, None);
            Conn::new(plain.clone()).map(|conn| My { conn, opts: plain }).map_err(fmt_err)
        }
        Err(e) => Err(fmt_err(e)),
    }
}

fn fmt_err(e: mysql::Error) -> String {
    match e {
        mysql::Error::MySqlError(m) => format!("[{}] {}", m.state, m.message),
        e => e.to_string(),
    }
}

fn cell(v: Value) -> Option<String> {
    Some(match v {
        Value::NULL => return None,
        Value::Bytes(b) => match String::from_utf8(b) {
            Ok(s) => s,
            Err(e) => {
                let b = e.into_bytes();
                let mut s = String::from("0x");
                for x in b.iter().take(64) {
                    s.push_str(&format!("{x:02X}"));
                }
                s
            }
        },
        Value::Int(i) => i.to_string(),
        Value::UInt(u) => u.to_string(),
        Value::Float(f) => f.to_string(),
        Value::Double(f) => f.to_string(),
        Value::Date(y, mo, d, h, mi, s, us) => {
            if h == 0 && mi == 0 && s == 0 && us == 0 {
                format!("{y:04}-{mo:02}-{d:02}")
            } else if us == 0 {
                format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}")
            } else {
                format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}.{us:06}")
            }
        }
        Value::Time(neg, d, h, mi, s, us) => {
            let sign = if neg { "-" } else { "" };
            let h = d * 24 + h as u32;
            if us == 0 {
                format!("{sign}{h:02}:{mi:02}:{s:02}")
            } else {
                format!("{sign}{h:02}:{mi:02}:{s:02}.{us:06}")
            }
        }
    })
}

/// A plain read without a `limit` of its own, with `limit + 1` added (one more tells that
/// there are more). Not wrapped in a derived table as for PostgreSQL: MySQL may drop the
/// ORDER BY of a derived table and rejects duplicate column names in one. The limit goes on
/// its own line so a trailing `--` comment does not swallow it.
fn capped_read(sql: &str, limit: usize) -> Option<String> {
    if limit == usize::MAX || !crate::pg::wrappable(sql, Driver::Mysql) {
        return None;
    }
    let code = crate::split::code_only(sql, Driver::Mysql).to_ascii_lowercase();
    if code.split(|c: char| !(c.is_alphanumeric() || c == '_')).any(|w| w == "limit") {
        return None;
    }
    Some(format!("{sql}\nlimit {}", limit + 1))
}

impl Connection for My {
    fn driver(&self) -> Driver {
        Driver::Mysql
    }

    fn run(&mut self, sql: &str, limit: usize) -> Result<QueryOutput, String> {
        let mut out = QueryOutput::default();
        // The rows past the limit would still be read (and dropped) to finish the result:
        // cap plain reads on the server side.
        let capped;
        let q = match capped_read(sql, limit) {
            Some(c) => {
                capped = c;
                capped.as_str()
            }
            None => sql,
        };
        let mut res = self.conn.query_iter(q).map_err(fmt_err)?;
        // A statement may return several sets (CALL); show the first one that has columns.
        while let Some(set) = res.iter() {
            let cols: Vec<String> = set.columns().as_ref().iter().map(|c| c.name_str().into_owned()).collect();
            let affected = set.affected_rows();
            if cols.is_empty() || !out.columns.is_empty() {
                if out.columns.is_empty() {
                    out.affected = Some(affected);
                }
                for _ in set {}
                continue;
            }
            out.columns = cols;
            for row in set {
                let row = row.map_err(fmt_err)?;
                if out.rows.len() >= limit {
                    out.truncated = true;
                    // Remaining rows are drained when the result is dropped.
                    break;
                }
                out.rows.push(row.unwrap().into_iter().map(cell).collect());
            }
        }
        Ok(out)
    }

    fn execute_params(&mut self, sql: &str, params: &[Option<String>]) -> Result<u64, String> {
        let values: Vec<Value> = params.iter().map(|v| v.as_ref().map_or(Value::NULL, |s| Value::Bytes(s.clone().into_bytes()))).collect();
        self.conn.exec_drop(sql, mysql::Params::Positional(values)).map_err(fmt_err)?;
        Ok(self.conn.affected_rows())
    }

    fn canceller(&self) -> Canceller {
        let id = self.conn.connection_id();
        let opts = self.opts.clone();
        Canceller(Arc::new(move || {
            if let Ok(mut c) = Conn::new(opts.clone()) {
                let _ = c.query_drop(format!("KILL QUERY {id}"));
            }
        }))
    }

    fn server_version(&mut self) -> String {
        let (a, b, c) = self.conn.server_version();
        let maria = self.conn.query_first::<String, _>("select version()").ok().flatten().is_some_and(|v| v.to_lowercase().contains("mariadb"));
        format!("{} {a}.{b}.{c}", if maria { "MariaDB" } else { "MySQL" })
    }
}

#[cfg(test)]
mod t {
    use crate::Ssl;

    #[test]
    fn tls_checks_follow_the_mode() {
        for (ssl, invalid_certs, skip_host) in
            [(Ssl::Prefer, true, true), (Ssl::Require, true, true), (Ssl::VerifyCa, false, true), (Ssl::VerifyFull, false, false)]
        {
            let o = super::ssl_opts(ssl, None);
            assert_eq!((o.accept_invalid_certs(), o.skip_domain_validation()), (invalid_certs, skip_host), "{ssl:?}");
        }
        let ds = crate::DataSource::new(crate::Driver::Mysql);
        assert!(super::opts(&ds, "", None, None).get_ssl_opts().is_none());
        let full = super::opts(&ds, "", Some(Ssl::VerifyFull), None);
        let o = full.get_ssl_opts().unwrap();
        assert!(!o.accept_invalid_certs() && !o.skip_domain_validation());
        // A CA file is used only where the certificate is checked.
        let ca = std::path::PathBuf::from("ca.pem");
        assert_eq!(super::ssl_opts(Ssl::VerifyCa, Some(&ca)).root_cert_path(), Some(ca.as_path()));
        assert_eq!(super::ssl_opts(Ssl::Require, Some(&ca)).root_cert_path(), None);
    }

    /// `prefer` sends the password in plain text again only to a server without TLS.
    #[test]
    fn prefer_falls_back_only_without_server_tls() {
        let no_tls = mysql::Error::DriverError(mysql::DriverError::TlsNotSupported);
        assert!(super::plain_fallback(Ssl::Prefer, &no_tls));
        assert!(!super::plain_fallback(Ssl::Require, &no_tls));
        assert!(!super::plain_fallback(Ssl::VerifyFull, &no_tls));
        let denied = mysql::Error::MySqlError(mysql::MySqlError { state: "28000".into(), message: "Access denied".into(), code: 1045 });
        assert!(!super::plain_fallback(Ssl::Prefer, &denied));
        let io = mysql::Error::IoError(std::io::Error::other("handshake failed"));
        assert!(!super::plain_fallback(Ssl::Prefer, &io));
    }

    #[test]
    fn caps_plain_reads() {
        let c = |s: &str| super::capped_read(s, 10);
        assert_eq!(c("select * from t order by id -- newest").as_deref(), Some("select * from t order by id -- newest\nlimit 11"));
        assert_eq!(c("select * from t limit 5"), None, "its own limit");
        assert_eq!(c("select * from t for update"), None);
        assert_eq!(c("select * from t lock in share mode"), None);
        assert_eq!(c("select 1 into @x"), None);
        assert_eq!(c("update t set a = 1"), None);
        // Words in strings do not count.
        assert!(c("select * from t where note = 'no limit, into the wild'").is_some());
        assert_eq!(super::capped_read("select 1", usize::MAX), None);
    }
}
