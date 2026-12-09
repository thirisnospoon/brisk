//! Database access for the Database tool window: data sources, connections, queries and
//! schema introspection. UI-free; every call here blocks, so the app runs them off the UI thread.
//!
//! Drivers are native Rust/C libraries (no JDBC, no JVM): SQLite (bundled), PostgreSQL and
//! MySQL/MariaDB. Results come back as text, which is what a grid shows anyway.

mod config;
mod data;
mod env;
mod meta;
mod my;
mod pg;
mod split;
mod sqlite;
#[cfg(test)]
mod tests;

pub use config::{config_dir, load as load_sources, save as save_sources, CONFIG_FILE};
pub use data::{apply_changes, change_sql, sql_literal, table_name, to_csv, to_inserts, to_json, to_tsv, RowChange, Statement};
pub use env::{env_id, env_value, find_env_source, EnvSource, ENV_FILES, URL_VARS};
pub use meta::{error_position, line_col, run_page, table_ddl, table_details, Index, Key, KeyKind, TableDetails, TableView, Trigger};
pub use platform::secrets::{forget_password, load_password, store_password};
pub use split::{split_statements, statement_at};

use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// PyCharm's default page size for result sets.
pub const DEFAULT_LIMIT: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Driver {
    Postgres,
    Mysql,
    Sqlite,
}

impl Driver {
    pub const ALL: [Driver; 3] = [Driver::Postgres, Driver::Mysql, Driver::Sqlite];

    pub fn title(self) -> &'static str {
        match self {
            Driver::Postgres => "PostgreSQL",
            Driver::Mysql => "MySQL",
            Driver::Sqlite => "SQLite",
        }
    }
    pub fn default_port(self) -> u16 {
        match self {
            Driver::Postgres => 5432,
            Driver::Mysql => 3306,
            Driver::Sqlite => 0,
        }
    }
    fn default_user(self) -> &'static str {
        match self {
            Driver::Postgres => "postgres",
            Driver::Mysql => "root",
            Driver::Sqlite => "",
        }
    }
}

/// TLS mode, libpq semantics: `Prefer` tries TLS and falls back to plain only when the
/// server has no TLS; `Require` insists on TLS but, like libpq's `require`, does not verify
/// the certificate (self-signed dev servers work). `VerifyCa` also checks that the
/// certificate chains to a root Windows trusts; `VerifyFull` checks that and that it is
/// for the host name connected to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Ssl {
    Disable,
    #[default]
    Prefer,
    Require,
    VerifyCa,
    VerifyFull,
}

impl Ssl {
    pub const ALL: [Ssl; 5] = [Ssl::Disable, Ssl::Prefer, Ssl::Require, Ssl::VerifyCa, Ssl::VerifyFull];

    pub fn title(self) -> &'static str {
        match self {
            Ssl::Disable => "disable",
            Ssl::Prefer => "prefer",
            Ssl::Require => "require",
            Ssl::VerifyCa => "verify-ca",
            Ssl::VerifyFull => "verify-full",
        }
    }
    pub fn next(self) -> Self {
        let i = Ssl::ALL.iter().position(|s| *s == self).unwrap_or(0);
        Ssl::ALL[(i + 1) % Ssl::ALL.len()]
    }
    pub fn prev(self) -> Self {
        let i = Ssl::ALL.iter().position(|s| *s == self).unwrap_or(0);
        Ssl::ALL[(i + Ssl::ALL.len() - 1) % Ssl::ALL.len()]
    }
    /// The server's certificate must chain to a trusted root.
    pub fn verify_cert(self) -> bool {
        matches!(self, Ssl::VerifyCa | Ssl::VerifyFull)
    }
    /// The certificate must be for the host name.
    pub fn verify_host(self) -> bool {
        self == Ssl::VerifyFull
    }
}

/// A configured connection. Stored in `.litebrisk-ide/dataSources.json` without the password.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DataSource {
    pub id: String,
    pub name: String,
    pub driver: Driver,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub database: String,
    /// SQLite database file; relative paths are relative to the project root.
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub ssl: Ssl,
    /// The CA certificate(s) the server's certificate is checked against in the verifying
    /// modes (libpq's `sslrootcert`, MySQL's `ssl-ca`), PEM or DER; relative to the project.
    /// Empty: the system's trusted roots.
    #[serde(default, rename = "sslRootCert", skip_serializing_if = "String::is_empty")]
    pub ssl_root_cert: String,
    /// PyCharm "Save: Forever" (true) or "Never" (false, asked once per session).
    #[serde(default = "yes")]
    pub save_password: bool,
}

fn yes() -> bool {
    true
}

impl DataSource {
    pub fn new(driver: Driver) -> Self {
        let mut ds = Self {
            id: new_id(),
            name: String::new(),
            driver,
            host: "localhost".into(),
            port: driver.default_port(),
            user: driver.default_user().into(),
            database: String::new(),
            file: String::new(),
            ssl: Ssl::default(),
            ssl_root_cert: String::new(),
            save_password: true,
        };
        if driver == Driver::Postgres {
            ds.database = "postgres".into();
        }
        ds
    }

    /// Switch driver, swapping in that driver's default port/user if the old ones were defaults.
    pub fn set_driver(&mut self, driver: Driver) {
        if self.port == 0 || self.port == self.driver.default_port() {
            self.port = driver.default_port();
        }
        if self.user.is_empty() || self.user == self.driver.default_user() {
            self.user = driver.default_user().into();
        }
        if driver == Driver::Postgres && self.database.is_empty() {
            self.database = "postgres".into();
        } else if self.driver == Driver::Postgres && self.database == "postgres" {
            self.database.clear();
        }
        if driver != Driver::Sqlite && self.host.is_empty() {
            self.host = "localhost".into();
        }
        self.driver = driver;
    }

    /// The name shown in the tree when the user left Name empty: `postgres@localhost`, `app.db`.
    pub fn display_name(&self) -> String {
        if !self.name.trim().is_empty() {
            return self.name.trim().to_string();
        }
        match self.driver {
            Driver::Sqlite => Path::new(&self.file).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "sqlite".into()),
            _ => {
                let db = if self.database.is_empty() { self.user.as_str() } else { self.database.as_str() };
                format!("{db}@{}", if self.host.is_empty() { "localhost" } else { &self.host })
            }
        }
    }

    /// Connection URL without the password, shown under the fields like PyCharm's URL line.
    pub fn url(&self) -> String {
        match self.driver {
            Driver::Sqlite => format!("sqlite:{}", self.file),
            d => {
                let scheme = if d == Driver::Postgres { "postgresql" } else { "mysql" };
                let user = if self.user.is_empty() { String::new() } else { format!("{}@", self.user) };
                format!("{scheme}://{user}{}:{}/{}", self.host, self.port, self.database)
            }
        }
    }

    /// Fill fields from a pasted URL (`postgresql://u:p@host:5432/db?sslmode=require`,
    /// `jdbc:mysql://host/db`, `sqlite:path`). Returns the password if the URL has one.
    pub fn apply_url(&mut self, url: &str) -> Option<Option<String>> {
        let u = url.trim();
        let u = u.strip_prefix("jdbc:").unwrap_or(u);
        let (scheme, rest) = u.split_once(':')?;
        // SQLAlchemy names the driver after a `+`: `postgresql+psycopg2://`.
        let scheme = scheme.split('+').next().unwrap_or(scheme);
        let driver = match scheme.to_ascii_lowercase().as_str() {
            "postgres" | "postgresql" => Driver::Postgres,
            "mysql" | "mariadb" => Driver::Mysql,
            "sqlite" | "sqlite3" => Driver::Sqlite,
            _ => return None,
        };
        self.set_driver(driver);
        if driver == Driver::Sqlite {
            // `sqlite:///app.db` is relative, `sqlite:////srv/app.db` absolute (SQLAlchemy);
            // `sqlite:app.db` and `sqlite://app.db` as JDBC and others write them.
            let f = rest.strip_prefix("///").or_else(|| rest.strip_prefix("//")).unwrap_or(rest);
            let f = f.split('?').next().unwrap_or(f);
            self.file = f.replace("$PROJECT_DIR$/", "").replace("$PROJECT_DIR$\\", "");
            return Some(None);
        }
        let rest = rest.strip_prefix("//")?;
        let (main, query) = rest.split_once('?').unwrap_or((rest, ""));
        let (auth, hostpart) = match main.rsplit_once('@') {
            Some((a, h)) => (Some(a), h),
            None => (None, main),
        };
        let (hostport, db) = hostpart.split_once('/').unwrap_or((hostpart, ""));
        let (host, port) = match hostport.rsplit_once(':') {
            Some((h, p)) if p.parse::<u16>().is_ok() => (h, p.parse().unwrap()),
            _ => (hostport, driver.default_port()),
        };
        self.host = if host.is_empty() { "localhost".into() } else { host.to_string() };
        self.port = port;
        self.database = percent_decode(db);
        let mut password = None;
        if let Some(a) = auth {
            let (user, pass) = a.split_once(':').unwrap_or((a, ""));
            self.user = percent_decode(user);
            if a.contains(':') {
                password = Some(percent_decode(pass));
            }
        }
        for kv in query.split('&') {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            match k {
                "sslmode" | "ssl-mode" => {
                    // libpq's sslmode and MySQL's ssl-mode; the verifying modes stay verifying.
                    self.ssl = match v.to_ascii_lowercase().replace('_', "-").as_str() {
                        "disable" | "disabled" => Ssl::Disable,
                        "require" | "required" => Ssl::Require,
                        "verify-ca" => Ssl::VerifyCa,
                        "verify-full" | "verify-identity" => Ssl::VerifyFull,
                        _ => Ssl::Prefer,
                    }
                }
                "sslrootcert" | "ssl-ca" | "sslca" => self.ssl_root_cert = percent_decode(v),
                "user" => self.user = percent_decode(v),
                "password" => password = Some(percent_decode(v)),
                _ => {}
            }
        }
        Some(password)
    }

    /// Where its password is kept in the secret store. The id comes from the project's
    /// `.litebrisk-ide/dataSources.json`, which anyone with commit access can edit: the key also
    /// holds the driver, user, host, port and SSL mode, so a data source whose server was
    /// changed, or whose TLS was turned down (to read the password off the wire), does not
    /// get the password saved for the old one.
    pub fn secret_key(&self) -> String {
        let key = format!("db:{}|{:?}|{}@{}:{}|{:?}", self.id, self.driver, self.user, self.host.trim().to_ascii_lowercase(), self.port, self.ssl);
        // A CA of someone else's choosing verifies their server just as well.
        match self.ssl_root_cert.trim() {
            "" => key,
            ca => format!("{key}|{ca}"),
        }
    }

    /// [`Self::ssl_root_cert`] as a path (relative ones are in the project), when it is set
    /// and the mode checks the certificate.
    pub fn root_cert_path(&self, project_root: &Path) -> Option<std::path::PathBuf> {
        let ca = self.ssl_root_cert.trim();
        (self.ssl.verify_cert() && !ca.is_empty()).then(|| project_root.join(ca))
    }

    /// The password saved for it, if any. One saved before passwords were keyed by the server
    /// too (under the bare id) is moved to [`Self::secret_key`] the first time it is read.
    /// That old entry says nothing about the server it was saved for, so it is trusted once,
    /// as the version that saved it did.
    pub fn saved_password(&self) -> Option<String> {
        self.saved_password_in(load_password, store_password, forget_password)
    }

    fn saved_password_in(
        &self,
        load: impl Fn(&str) -> Option<String>,
        store: impl Fn(&str, &str) -> std::io::Result<()>,
        forget: impl Fn(&str),
    ) -> Option<String> {
        let key = self.secret_key();
        if let Some(p) = load(&key) {
            return Some(p);
        }
        let old = load(&self.id)?;
        // Removed only once it is safe under the new key: a failed save keeps the old one.
        if store(&key, &old).is_ok() {
            forget(&self.id);
        }
        Some(old)
    }

    pub fn sqlite_path(&self, project_root: &Path) -> std::path::PathBuf {
        let p = Path::new(self.file.trim());
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            project_root.join(p)
        }
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether `id` can name a folder (consoles and DDL files live in `<config>/consoles/<id>/`):
/// letters, digits, `-` and `_` only.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

/// `id` itself when it is [`valid_id`], else a stable stand-in made from it (the same on
/// every load, so a data source keeps its consoles).
pub fn safe_id(id: &str) -> String {
    if valid_id(id) {
        return id.to_string();
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in id.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
    }
    format!("x{h:016x}")
}

pub fn new_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let x = t ^ (std::process::id() as u64).rotate_left(32) ^ n.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    format!("{:016x}", x)
}

/// Output of one statement.
#[derive(Clone, Debug, Default)]
pub struct QueryOutput {
    pub statement: String,
    /// Empty for statements that return no rows (DDL, DML).
    pub columns: Vec<String>,
    /// `None` is SQL NULL.
    pub rows: Vec<Vec<Option<String>>>,
    pub affected: Option<u64>,
    /// More rows exist beyond the limit.
    pub truncated: bool,
    /// Rows skipped before the first one here: the page's start (see [`run_page`]).
    pub offset: usize,
    pub elapsed: Duration,
}

impl QueryOutput {
    pub fn has_rows(&self) -> bool {
        !self.columns.is_empty()
    }

    /// PyCharm-style summary for the output pane.
    pub fn summary(&self) -> String {
        let ms = self.elapsed.as_millis();
        if self.has_rows() {
            let n = self.rows.len();
            let more = if self.truncated { "+" } else { "" };
            format!("{n}{more} row{} retrieved starting from {} in {ms} ms", if n == 1 && !self.truncated { "" } else { "s" }, self.offset + 1)
        } else {
            match self.affected {
                Some(n) => format!("{n} row{} affected in {ms} ms", if n == 1 { "" } else { "s" }),
                None => format!("completed in {ms} ms"),
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableKind {
    Table,
    View,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub name: String,
    pub type_name: String,
    pub nullable: bool,
    pub primary_key: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub name: String,
    pub kind: TableKind,
    pub columns: Vec<Column>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Schema {
    pub name: String,
    pub tables: Vec<Table>,
}

/// Cancels the statement currently running on a connection, from any thread (Ctrl+F2).
#[derive(Clone)]
pub struct Canceller(Arc<dyn Fn() + Send + Sync>);

impl Canceller {
    pub fn cancel(&self) {
        (self.0)()
    }
}

/// A live connection. Calls block; one statement at a time per connection.
pub trait Connection: Send {
    fn driver(&self) -> Driver;
    /// Run one statement and return at most `limit` rows.
    fn run(&mut self, sql: &str, limit: usize) -> Result<QueryOutput, String>;
    /// Run one statement that returns no rows, with bind parameters (placeholders as
    /// [`Statement`] writes them; each value text or NULL). Returns the rows affected.
    fn execute_params(&mut self, sql: &str, params: &[Option<String>]) -> Result<u64, String>;
    fn canceller(&self) -> Canceller;
    /// e.g. "PostgreSQL 16.2".
    fn server_version(&mut self) -> String;
}

/// Open a connection. `project_root` resolves relative SQLite paths.
pub fn connect(ds: &DataSource, password: &str, project_root: &Path) -> Result<Box<dyn Connection>, String> {
    match ds.driver {
        Driver::Sqlite => sqlite::connect(&ds.sqlite_path(project_root)).map(|c| Box::new(c) as Box<dyn Connection>),
        Driver::Postgres => pg::connect(ds, password, ds.root_cert_path(project_root).as_deref()).map(|c| Box::new(c) as Box<dyn Connection>),
        Driver::Mysql => my::connect(ds, password, ds.root_cert_path(project_root)).map(|c| Box::new(c) as Box<dyn Connection>),
    }
}

/// The certificates of a CA file: every `BEGIN CERTIFICATE` block of a PEM file, or one DER
/// certificate.
fn root_certs(path: &Path) -> Result<Vec<native_tls::Certificate>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("Cannot read the CA certificate {}: {e}", path.display()))?;
    let bad = |e: native_tls::Error| format!("{} is not a certificate: {e}", path.display());
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    const END: &str = "-----END CERTIFICATE-----";
    let text = String::from_utf8_lossy(&bytes);
    if !text.contains(BEGIN) {
        return Ok(vec![native_tls::Certificate::from_der(&bytes).map_err(bad)?]);
    }
    let mut certs = Vec::new();
    for block in text.split(BEGIN).skip(1) {
        let body = block.split(END).next().unwrap_or("");
        certs.push(native_tls::Certificate::from_pem(format!("{BEGIN}{body}{END}\n").as_bytes()).map_err(bad)?);
    }
    Ok(certs)
}

/// Run a script: every statement in order, stopping at the first error.
/// Returns the outputs so far and the error, if any.
pub fn execute(conn: &mut dyn Connection, script: &str, limit: usize) -> (Vec<QueryOutput>, Option<String>) {
    let mut out = Vec::new();
    for r in split_statements(script, conn.driver()) {
        let stmt = &script[r];
        let t0 = Instant::now();
        match conn.run(stmt, limit) {
            Ok(mut o) => {
                o.statement = stmt.to_string();
                o.elapsed = t0.elapsed();
                out.push(o);
            }
            // The position in the message counts from the script's start, not the statement's.
            Err(e) => return (out, Some(meta::shift_position(&e, script[..stmt_start(script, stmt)].chars().count()))),
        }
    }
    (out, None)
}

fn stmt_start(script: &str, stmt: &str) -> usize {
    stmt.as_ptr() as usize - script.as_ptr() as usize
}

/// Does running this statement change the schema (so the tree should be refreshed)?
pub fn is_ddl(stmt: &str) -> bool {
    let first = first_keyword(stmt);
    matches!(first.as_str(), "create" | "alter" | "drop" | "rename" | "truncate" | "comment") || (first == "attach" || first == "detach")
}

/// Can this statement run again to show another page, a sort or a filter of its results, or
/// to export them all? Only reads: a plain SELECT / WITH / VALUES / TABLE (see
/// `pg::wrappable`), SHOW, DESCRIBE and EXPLAIN without ANALYZE. An `INSERT … RETURNING`
/// run twice inserts twice, and `nextval()` advances the sequence again.
pub fn safe_to_rerun(stmt: &str, driver: Driver) -> bool {
    let code = split::code_only(stmt, driver).to_ascii_lowercase();
    let words: Vec<&str> = code.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()).collect();
    if words.iter().any(|w| matches!(*w, "nextval" | "setval")) {
        return false;
    }
    match first_keyword(stmt).as_str() {
        "show" | "describe" | "desc" => true,
        "explain" => !words.iter().any(|w| matches!(*w, "analyze" | "analyse")),
        _ => pg::wrappable(stmt, driver),
    }
}

/// First keyword of a statement, lowercase, skipping comments and parentheses.
pub fn first_keyword(stmt: &str) -> String {
    let mut s = stmt.trim_start();
    loop {
        if let Some(r) = s.strip_prefix("--") {
            s = r.split_once('\n').map(|x| x.1).unwrap_or("").trim_start();
        } else if let Some(r) = s.strip_prefix("/*") {
            s = r.split_once("*/").map(|x| x.1).unwrap_or("").trim_start();
        } else if let Some(r) = s.strip_prefix('(') {
            s = r.trim_start();
        } else {
            break;
        }
    }
    s.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect::<String>().to_ascii_lowercase()
}

/// Quote an identifier for this driver.
pub fn quote_ident(driver: Driver, name: &str) -> String {
    match driver {
        Driver::Mysql => format!("`{}`", name.replace('`', "``")),
        _ => format!("\"{}\"", name.replace('"', "\"\"")),
    }
}

/// The query behind "Edit Data" (F4 on a table).
pub fn select_all(driver: Driver, schema: &str, table: &str) -> String {
    format!("SELECT * FROM {}", table_name(driver, schema, table))
}

/// Read the schema tree: schemas, tables/views, columns.
pub fn introspect(conn: &mut dyn Connection) -> Result<Vec<Schema>, String> {
    let rows = match conn.driver() {
        Driver::Sqlite => return sqlite_introspect(conn),
        Driver::Postgres => conn.run(pg::INTROSPECT, usize::MAX)?,
        Driver::Mysql => conn.run(my::INTROSPECT, usize::MAX)?,
    };
    let empty_schemas = match conn.driver() {
        Driver::Postgres => conn.run(pg::SCHEMAS, usize::MAX)?.rows,
        Driver::Mysql => conn.run(my::SCHEMAS, usize::MAX)?.rows,
        Driver::Sqlite => Vec::new(),
    };
    let s = |r: &Vec<Option<String>>, i: usize| r.get(i).cloned().flatten().unwrap_or_default();
    let mut schemas: Vec<Schema> = Vec::new();
    for r in &empty_schemas {
        schemas.push(Schema { name: s(r, 0), tables: Vec::new() });
    }
    for r in &rows.rows {
        let (sn, tn, tt) = (s(r, 0), s(r, 1), s(r, 2));
        let col = Column {
            name: s(r, 3),
            type_name: s(r, 4),
            nullable: s(r, 5).eq_ignore_ascii_case("yes"),
            primary_key: matches!(s(r, 6).as_str(), "t" | "true" | "1"),
        };
        let si = match schemas.iter().position(|x| x.name == sn) {
            Some(i) => i,
            None => {
                schemas.push(Schema { name: sn, tables: Vec::new() });
                schemas.len() - 1
            }
        };
        let tables = &mut schemas[si].tables;
        if tables.last().is_none_or(|t| t.name != tn) {
            let kind = if tt.to_ascii_uppercase().contains("VIEW") { TableKind::View } else { TableKind::Table };
            tables.push(Table { name: tn, kind, columns: Vec::new() });
        }
        tables.last_mut().unwrap().columns.push(col);
    }
    // Tables first, then views, alphabetical, as in PyCharm's tree.
    for sc in &mut schemas {
        sc.tables.sort_by(|a, b| (a.kind == TableKind::View).cmp(&(b.kind == TableKind::View)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    }
    schemas.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(schemas)
}

fn sqlite_introspect(conn: &mut dyn Connection) -> Result<Vec<Schema>, String> {
    let list = conn.run("SELECT name, type FROM sqlite_master WHERE type IN ('table','view') AND name NOT LIKE 'sqlite_%' ORDER BY type, name", usize::MAX)?;
    let mut tables = Vec::new();
    for r in list.rows {
        let name = r.first().cloned().flatten().unwrap_or_default();
        let kind = if r.get(1).cloned().flatten().as_deref() == Some("view") { TableKind::View } else { TableKind::Table };
        let info = conn.run(&format!("PRAGMA table_info({})", quote_ident(Driver::Sqlite, &name)), usize::MAX)?;
        // cid, name, type, notnull, dflt_value, pk
        let columns = info
            .rows
            .iter()
            .map(|c| {
                let g = |i: usize| c.get(i).cloned().flatten().unwrap_or_default();
                Column { name: g(1), type_name: g(2).to_lowercase(), nullable: g(3) == "0", primary_key: g(5) != "0" }
            })
            .collect();
        tables.push(Table { name, kind, columns });
    }
    tables.sort_by(|a, b| (a.kind == TableKind::View).cmp(&(b.kind == TableKind::View)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(vec![Schema { name: "main".into(), tables }])
}

/// Connect, read the server version and close: the "Test Connection" button.
pub fn test_connection(ds: &DataSource, password: &str, project_root: &Path) -> Result<String, String> {
    let t0 = Instant::now();
    let mut c = connect(ds, password, project_root)?;
    let v = c.server_version();
    Ok(format!("{v} · {} ms", t0.elapsed().as_millis()))
}
