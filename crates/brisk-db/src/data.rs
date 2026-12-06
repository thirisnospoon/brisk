//! Result sets out of the grid (CSV, TSV, JSON, SQL INSERTs) and edits back into a table
//! (UPDATE / INSERT / DELETE, submitted as one transaction).

use crate::{quote_ident, Connection, Driver, QueryOutput};

/// A value as an SQL literal: `NULL` or a quoted string, which every server converts to the
/// column's type (`'42'` into an integer column, `'t'` into a boolean).
pub fn sql_literal(driver: Driver, v: Option<&str>) -> String {
    match v {
        None => "NULL".into(),
        Some(s) => {
            let s = s.replace('\'', "''");
            // MySQL strings take backslash escapes; the others read a backslash as itself.
            let s = if driver == Driver::Mysql { s.replace('\\', "\\\\") } else { s };
            format!("'{s}'")
        }
    }
}

/// `"schema"."table"`, or just `"table"` for SQLite's main schema and an empty schema.
pub fn table_name(driver: Driver, schema: &str, table: &str) -> String {
    let t = quote_ident(driver, table);
    if schema.is_empty() || (driver == Driver::Sqlite && schema == "main") {
        t
    } else {
        format!("{}.{t}", quote_ident(driver, schema))
    }
}

fn delimited(o: &QueryOutput, sep: char, header: bool) -> String {
    let field = |v: &str| {
        if v.contains(sep) || v.contains('"') || v.contains('\n') || v.contains('\r') {
            format!("\"{}\"", v.replace('"', "\"\""))
        } else {
            v.to_string()
        }
    };
    let mut out = String::new();
    if header {
        out.push_str(&o.columns.iter().map(|c| field(c)).collect::<Vec<_>>().join(&sep.to_string()));
        out.push_str("\r\n");
    }
    for r in &o.rows {
        out.push_str(&r.iter().map(|v| v.as_deref().map(field).unwrap_or_default()).collect::<Vec<_>>().join(&sep.to_string()));
        out.push_str("\r\n");
    }
    out
}

/// CSV with a header row (RFC 4180); NULL is an empty field.
pub fn to_csv(o: &QueryOutput) -> String {
    delimited(o, ',', true)
}

/// Tab-separated values without a header: what Copy puts on the clipboard, as PyCharm does.
pub fn to_tsv(o: &QueryOutput) -> String {
    let s = delimited(o, '\t', false);
    s.strip_suffix("\r\n").unwrap_or(&s).replace("\r\n", "\n")
}

/// A JSON array of objects, one per row; values are strings (the grid's text) or null.
pub fn to_json(o: &QueryOutput) -> String {
    let rows: Vec<serde_json::Value> = o
        .rows
        .iter()
        .map(|r| {
            let m: serde_json::Map<String, serde_json::Value> =
                o.columns.iter().zip(r).map(|(c, v)| (c.clone(), v.clone().map_or(serde_json::Value::Null, serde_json::Value::String))).collect();
            serde_json::Value::Object(m)
        })
        .collect();
    serde_json::to_string_pretty(&rows).unwrap_or_default()
}

/// One `INSERT INTO table (...) VALUES (...);` per row.
pub fn to_inserts(driver: Driver, table: &str, o: &QueryOutput) -> String {
    let cols = o.columns.iter().map(|c| quote_ident(driver, c)).collect::<Vec<_>>().join(", ");
    o.rows
        .iter()
        .map(|r| format!("INSERT INTO {table} ({cols}) VALUES ({});\n", r.iter().map(|v| sql_literal(driver, v.as_deref())).collect::<Vec<_>>().join(", ")))
        .collect()
}

/// An edit of a table's data, as the grid collects it before Submit.
#[derive(Clone, Debug, PartialEq)]
pub enum RowChange {
    /// `key`: the row's primary key columns and values as loaded; `set`: the changed cells.
    Update {
        key: Vec<(String, Option<String>)>,
        set: Vec<(String, Option<String>)>,
    },
    /// The cells given a value; the other columns get their defaults.
    Insert(Vec<(String, Option<String>)>),
    Delete {
        key: Vec<(String, Option<String>)>,
    },
}

/// One statement of a Submit: SQL with placeholders (`$1` for PostgreSQL, `?` for the
/// others) and their values, sent apart from it as bind parameters. A value is text or NULL;
/// the server converts it to the column's type as it would a quoted literal, and no setting
/// (`NO_BACKSLASH_ESCAPES`, `standard_conforming_strings`) changes how it reads.
#[derive(Clone, Debug, PartialEq)]
pub struct Statement {
    pub sql: String,
    pub params: Vec<Option<String>>,
    /// The SQL with the values written in as literals: what the review before Submit shows.
    /// Only for reading; what runs is `sql` with `params`.
    pub shown: String,
}

impl Statement {
    /// A statement without parameters.
    pub fn plain(sql: impl Into<String>) -> Statement {
        let sql = sql.into();
        Statement { shown: sql.clone(), sql, params: Vec::new() }
    }
}

/// Writes placeholders and collects their values, for one statement; or, `literal`, writes
/// the values in (for [`Statement::shown`]).
struct Binds {
    driver: Driver,
    literal: bool,
    params: Vec<Option<String>>,
}

impl Binds {
    fn bind(&mut self, v: &Option<String>) -> String {
        if self.literal {
            return sql_literal(self.driver, v.as_deref());
        }
        self.params.push(v.clone());
        match self.driver {
            Driver::Postgres => format!("${}", self.params.len()),
            _ => "?".into(),
        }
    }

    fn where_key(&mut self, key: &[(String, Option<String>)]) -> String {
        let driver = self.driver;
        key.iter()
            .map(|(c, v)| match v {
                None => format!("{} IS NULL", quote_ident(driver, c)),
                Some(_) => format!("{} = {}", quote_ident(driver, c), self.bind(v)),
            })
            .collect::<Vec<_>>()
            .join(" AND ")
    }
}

/// The statement for one change of `table` (as [`table_name`] writes it).
pub fn change_sql(driver: Driver, table: &str, change: &RowChange) -> Statement {
    let mut b = Binds { driver, literal: false, params: Vec::new() };
    let sql = write_change(&mut b, table, change);
    let shown = write_change(&mut Binds { driver, literal: true, params: Vec::new() }, table, change);
    Statement { sql, params: b.params, shown }
}

fn write_change(b: &mut Binds, table: &str, change: &RowChange) -> String {
    let driver = b.driver;
    match change {
        RowChange::Update { key, set } => {
            let set = set.iter().map(|(c, v)| format!("{} = {}", quote_ident(driver, c), b.bind(v))).collect::<Vec<_>>().join(", ");
            format!("UPDATE {table} SET {set} WHERE {}", b.where_key(key))
        }
        RowChange::Insert(cells) if cells.is_empty() => match driver {
            Driver::Mysql => format!("INSERT INTO {table} () VALUES ()"),
            _ => format!("INSERT INTO {table} DEFAULT VALUES"),
        },
        RowChange::Insert(cells) => {
            let cols = cells.iter().map(|(c, _)| quote_ident(driver, c)).collect::<Vec<_>>().join(", ");
            let vals = cells.iter().map(|(_, v)| b.bind(v)).collect::<Vec<_>>().join(", ");
            format!("INSERT INTO {table} ({cols}) VALUES ({vals})")
        }
        RowChange::Delete { key } => format!("DELETE FROM {table} WHERE {}", b.where_key(key)),
    }
}

/// Run the statements of a Submit in one transaction: all of them or none. An UPDATE or
/// DELETE that finds no row (it was changed or deleted meanwhile) rolls everything back too.
/// Returns the rows changed.
pub fn apply_changes(conn: &mut dyn Connection, statements: &[Statement]) -> Result<u64, String> {
    let begin = if conn.driver() == Driver::Mysql { "START TRANSACTION" } else { "BEGIN" };
    conn.run(begin, 0)?;
    let mut total = 0;
    for st in statements {
        let r = conn.execute_params(&st.sql, &st.params).and_then(|n| {
            if n == 0 && !st.sql.starts_with("INSERT") {
                Err(format!("No row matched, nothing was changed: {}", st.shown))
            } else {
                Ok(n)
            }
        });
        match r {
            Ok(n) => total += n,
            Err(e) => {
                let _ = conn.run("ROLLBACK", 0);
                return Err(e);
            }
        }
    }
    conn.run("COMMIT", 0)?;
    Ok(total)
}
