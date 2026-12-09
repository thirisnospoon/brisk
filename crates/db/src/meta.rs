//! What the tree loads when a table is expanded (keys, foreign keys, indexes), the queries
//! behind a table's data tab (sort, WHERE filter, pages), and error positions.

use crate::{quote_ident, select_all, Connection, Driver, QueryOutput};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyKind {
    Primary,
    Unique,
    Foreign,
}

/// A primary key, unique constraint or foreign key.
#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    pub name: String,
    pub kind: KeyKind,
    pub columns: Vec<String>,
    /// A foreign key's target: `schema.table` (just `table` in SQLite) and its columns.
    pub references: Option<(String, Vec<String>)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Index {
    pub name: String,
    /// Column names, or expressions for expression indexes.
    pub columns: Vec<String>,
    pub unique: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Trigger {
    pub name: String,
    /// When it fires: `BEFORE INSERT`, `AFTER UPDATE OR DELETE`, ...
    pub when: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TableDetails {
    pub keys: Vec<Key>,
    pub indexes: Vec<Index>,
    pub triggers: Vec<Trigger>,
}

/// `BEFORE INSERT` out of a `CREATE TRIGGER` statement.
fn trigger_when(ddl: &str) -> String {
    let words: Vec<&str> = ddl.split_whitespace().collect();
    let up = |w: &str| w.to_ascii_uppercase();
    let Some(i) = words.iter().position(|w| matches!(up(w).as_str(), "BEFORE" | "AFTER" | "INSTEAD")) else { return String::new() };
    let end = words[i..].iter().position(|w| up(w) == "ON").map_or(words.len(), |n| i + n);
    words[i..end].iter().map(|w| up(w)).collect::<Vec<_>>().join(" ")
}

fn lit(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn list(s: &str) -> Vec<String> {
    s.split(", ").filter(|x| !x.is_empty()).map(str::to_string).collect()
}

fn cell(r: &[Option<String>], i: usize) -> String {
    r.get(i).cloned().flatten().unwrap_or_default()
}

/// Keys and indexes of one table: what expanding a table in the tree loads.
pub fn table_details(conn: &mut dyn Connection, schema: &str, table: &str) -> Result<TableDetails, String> {
    match conn.driver() {
        Driver::Sqlite => sqlite_details(conn, table),
        Driver::Postgres => pg_details(conn, schema, table),
        Driver::Mysql => my_details(conn, schema, table),
    }
}

fn sqlite_details(conn: &mut dyn Connection, table: &str) -> Result<TableDetails, String> {
    let q = quote_ident(Driver::Sqlite, table);
    let mut d = TableDetails::default();
    // cid, name, type, notnull, dflt_value, pk (its position in the key, 0 if not in it)
    let mut pk: Vec<(usize, String)> = conn
        .run(&format!("PRAGMA table_info({q})"), usize::MAX)?
        .rows
        .iter()
        .filter_map(|r| cell(r, 5).parse::<usize>().ok().filter(|n| *n > 0).map(|n| (n, cell(r, 1))))
        .collect();
    pk.sort();
    if !pk.is_empty() {
        d.keys.push(Key { name: format!("{table}_pk"), kind: KeyKind::Primary, columns: pk.into_iter().map(|x| x.1).collect(), references: None });
    }
    // seq, name, unique, origin (c: CREATE INDEX, u: UNIQUE, pk), partial
    let idx = conn.run(&format!("PRAGMA index_list({q})"), usize::MAX)?;
    let mut indexes = Vec::new();
    for r in &idx.rows {
        let name = cell(r, 1);
        // seqno, cid, name (NULL for an expression)
        let cols = conn
            .run(&format!("PRAGMA index_info({})", quote_ident(Driver::Sqlite, &name)), usize::MAX)?
            .rows
            .iter()
            .map(|c| c.get(2).cloned().flatten().unwrap_or_else(|| "<expression>".into()))
            .collect::<Vec<_>>();
        let unique = cell(r, 2) == "1";
        if cell(r, 3) == "u" {
            d.keys.push(Key { name: name.clone(), kind: KeyKind::Unique, columns: cols.clone(), references: None });
        }
        indexes.push(Index { name, columns: cols, unique });
    }
    indexes.sort_by(|a, b| a.name.cmp(&b.name));
    d.indexes = indexes;
    // id, seq, table, from, to, on_update, on_delete, match
    let fks = conn.run(&format!("PRAGMA foreign_key_list({q})"), usize::MAX)?;
    let mut by_id: Vec<(String, Key)> = Vec::new();
    for r in &fks.rows {
        let id = cell(r, 0);
        let to = r.get(4).cloned().flatten();
        let i = match by_id.iter().position(|(x, _)| *x == id) {
            Some(i) => i,
            None => {
                let target = cell(r, 2);
                let name = format!("{table}_{target}_fk");
                by_id.push((id.clone(), Key { name, kind: KeyKind::Foreign, columns: Vec::new(), references: Some((target, Vec::new())) }));
                by_id.len() - 1
            }
        };
        let k = &mut by_id[i].1;
        k.columns.push(cell(r, 3));
        // `REFERENCES t` without columns points at t's primary key.
        if let (Some(to), Some((_, cols))) = (to, k.references.as_mut()) {
            cols.push(to);
        }
    }
    d.keys.extend(by_id.into_iter().map(|x| x.1));
    let tr = conn.run(&format!("SELECT name, sql FROM sqlite_master WHERE type = 'trigger' AND tbl_name = {} ORDER BY name", lit(table)), usize::MAX)?;
    d.triggers = tr.rows.iter().map(|r| Trigger { name: cell(r, 0), when: trigger_when(&cell(r, 1)) }).collect();
    Ok(d)
}

fn key_kind(s: &str) -> KeyKind {
    match s {
        "p" | "PRIMARY KEY" => KeyKind::Primary,
        "f" | "FOREIGN KEY" => KeyKind::Foreign,
        _ => KeyKind::Unique,
    }
}

fn keys_from(o: QueryOutput) -> Vec<Key> {
    o.rows
        .iter()
        .map(|r| {
            let kind = key_kind(&cell(r, 1));
            let references = (kind == KeyKind::Foreign).then(|| (cell(r, 3), list(&cell(r, 4))));
            Key { name: cell(r, 0), kind, columns: list(&cell(r, 2)), references }
        })
        .collect()
}

fn indexes_from(o: QueryOutput) -> Vec<Index> {
    o.rows.iter().map(|r| Index { name: cell(r, 0), unique: matches!(cell(r, 1).as_str(), "t" | "true" | "1"), columns: list(&cell(r, 2)) }).collect()
}

fn pg_details(conn: &mut dyn Connection, schema: &str, table: &str) -> Result<TableDetails, String> {
    let (s, t) = (lit(schema), lit(table));
    let cols = |key: &str, rel: &str| {
        format!(
            "array_to_string(array(select a.attname from unnest(c.{key}) with ordinality k(n, o) \
             join pg_attribute a on a.attrelid = c.{rel} and a.attnum = k.n order by k.o), ', ')"
        )
    };
    let keys = format!(
        "select c.conname, c.contype, {}, \
           (select nr.nspname || '.' || r.relname from pg_class r join pg_namespace nr on nr.oid = r.relnamespace where r.oid = c.confrelid), \
           {} \
         from pg_constraint c join pg_class t on t.oid = c.conrelid join pg_namespace n on n.oid = t.relnamespace \
         where n.nspname = {s} and t.relname = {t} and c.contype in ('p', 'u', 'f') \
         order by position(c.contype in 'puf'), c.conname",
        cols("conkey", "conrelid"),
        cols("confkey", "confrelid"),
    );
    let indexes = format!(
        "select i.relname, x.indisunique, \
           array_to_string(array(select pg_get_indexdef(x.indexrelid, k, true) from generate_series(1, x.indnkeyatts) k order by k), ', ') \
         from pg_index x join pg_class i on i.oid = x.indexrelid join pg_class t on t.oid = x.indrelid \
           join pg_namespace n on n.oid = t.relnamespace \
         where n.nspname = {s} and t.relname = {t} order by i.relname"
    );
    let triggers = format!(
        "select g.tgname, pg_get_triggerdef(g.oid) from pg_trigger g join pg_class t on t.oid = g.tgrelid \
           join pg_namespace n on n.oid = t.relnamespace \
         where n.nspname = {s} and t.relname = {t} and not g.tgisinternal order by g.tgname"
    );
    Ok(TableDetails {
        keys: keys_from(conn.run(&keys, usize::MAX)?),
        indexes: indexes_from(conn.run(&indexes, usize::MAX)?),
        triggers: conn.run(&triggers, usize::MAX)?.rows.iter().map(|r| Trigger { name: cell(r, 0), when: trigger_when(&cell(r, 1)) }).collect(),
    })
}

fn my_details(conn: &mut dyn Connection, schema: &str, table: &str) -> Result<TableDetails, String> {
    let (s, t) = (lit(schema), lit(table));
    let keys = format!(
        "select tc.CONSTRAINT_NAME, tc.CONSTRAINT_TYPE, \
           group_concat(k.COLUMN_NAME order by k.ORDINAL_POSITION separator ', '), \
           max(concat(k.REFERENCED_TABLE_SCHEMA, '.', k.REFERENCED_TABLE_NAME)), \
           group_concat(k.REFERENCED_COLUMN_NAME order by k.ORDINAL_POSITION separator ', ') \
         from information_schema.TABLE_CONSTRAINTS tc join information_schema.KEY_COLUMN_USAGE k \
           on k.CONSTRAINT_SCHEMA = tc.CONSTRAINT_SCHEMA and k.CONSTRAINT_NAME = tc.CONSTRAINT_NAME and k.TABLE_NAME = tc.TABLE_NAME \
         where tc.TABLE_SCHEMA = {s} and tc.TABLE_NAME = {t} and tc.CONSTRAINT_TYPE in ('PRIMARY KEY', 'UNIQUE', 'FOREIGN KEY') \
         group by tc.CONSTRAINT_NAME, tc.CONSTRAINT_TYPE order by field(tc.CONSTRAINT_TYPE, 'PRIMARY KEY', 'UNIQUE', 'FOREIGN KEY'), 1"
    );
    let indexes = format!(
        "select INDEX_NAME, min(NON_UNIQUE) = 0, group_concat(COLUMN_NAME order by SEQ_IN_INDEX separator ', ') \
         from information_schema.STATISTICS where TABLE_SCHEMA = {s} and TABLE_NAME = {t} group by INDEX_NAME order by INDEX_NAME"
    );
    let triggers = format!(
        "select TRIGGER_NAME, concat(ACTION_TIMING, ' ', EVENT_MANIPULATION) from information_schema.TRIGGERS \
         where EVENT_OBJECT_SCHEMA = {s} and EVENT_OBJECT_TABLE = {t} order by TRIGGER_NAME"
    );
    Ok(TableDetails {
        keys: keys_from(conn.run(&keys, usize::MAX)?),
        indexes: indexes_from(conn.run(&indexes, usize::MAX)?),
        triggers: conn.run(&triggers, usize::MAX)?.rows.iter().map(|r| Trigger { name: cell(r, 0), when: cell(r, 1) }).collect(),
    })
}

/// The DDL of a table or view (Jump to DDL): its CREATE statement with its indexes and
/// triggers. PostgreSQL has no `SHOW CREATE TABLE`, so it is put together from the catalog.
pub fn table_ddl(conn: &mut dyn Connection, schema: &str, table: &str) -> Result<String, String> {
    let one = |o: QueryOutput, col: usize| o.rows.iter().map(|r| cell(r, col)).filter(|x| !x.trim().is_empty()).collect::<Vec<_>>();
    let parts = match conn.driver() {
        Driver::Sqlite => one(
            conn.run(
                &format!("SELECT sql FROM sqlite_master WHERE tbl_name = {} AND sql IS NOT NULL ORDER BY type = 'trigger', type = 'index', name", lit(table)),
                usize::MAX,
            )?,
            0,
        ),
        Driver::Mysql => {
            let q = format!("SHOW CREATE TABLE {}.{}", quote_ident(Driver::Mysql, schema), quote_ident(Driver::Mysql, table));
            let mut v = one(conn.run(&q, usize::MAX)?, 1);
            let tr = format!(
                "select ACTION_STATEMENT, TRIGGER_NAME, ACTION_TIMING, EVENT_MANIPULATION from information_schema.TRIGGERS \
                 where EVENT_OBJECT_SCHEMA = {} and EVENT_OBJECT_TABLE = {} order by TRIGGER_NAME",
                lit(schema),
                lit(table)
            );
            for r in conn.run(&tr, usize::MAX)?.rows {
                v.push(format!(
                    "CREATE TRIGGER {} {} {} ON {} FOR EACH ROW {}",
                    quote_ident(Driver::Mysql, &cell(&r, 1)),
                    cell(&r, 2),
                    cell(&r, 3),
                    quote_ident(Driver::Mysql, table),
                    cell(&r, 0)
                ));
            }
            v
        }
        Driver::Postgres => pg_ddl(conn, schema, table)?,
    };
    if parts.is_empty() {
        return Err(format!("No DDL found for {table}"));
    }
    Ok(parts.iter().map(|p| format!("{};\n", p.trim().trim_end_matches(';'))).collect::<Vec<_>>().join("\n"))
}

fn pg_ddl(conn: &mut dyn Connection, schema: &str, table: &str) -> Result<Vec<String>, String> {
    let (s, t) = (lit(schema), lit(table));
    let name = format!("{}.{}", quote_ident(Driver::Postgres, schema), quote_ident(Driver::Postgres, table));
    let rel = format!("(select c.oid from pg_class c join pg_namespace n on n.oid = c.relnamespace where n.nspname = {s} and c.relname = {t})");
    let kind = conn.run(&format!("select c.relkind from pg_class c where c.oid = {rel}"), 1)?;
    let mut out = Vec::new();
    let k = kind.rows.first().map(|r| cell(r, 0));
    match k.as_deref() {
        None => return Ok(out),
        Some("v") | Some("m") => {
            let def = conn.run(&format!("select pg_get_viewdef({rel}, true)"), 1)?;
            let mat = if k.as_deref() == Some("m") { "MATERIALIZED " } else { "" };
            out.push(format!("CREATE {mat}VIEW {name} AS\n{}", def.rows.first().map(|r| cell(r, 0)).unwrap_or_default().trim_end()));
        }
        Some(_) => {
            let cols = conn.run(
                &format!(
                    "select quote_ident(a.attname) || ' ' || format_type(a.atttypid, a.atttypmod) \
                       || coalesce(' DEFAULT ' || pg_get_expr(d.adbin, d.adrelid), '') || case when a.attnotnull then ' NOT NULL' else '' end \
                     from pg_attribute a left join pg_attrdef d on d.adrelid = a.attrelid and d.adnum = a.attnum \
                     where a.attrelid = {rel} and a.attnum > 0 and not a.attisdropped order by a.attnum"
                ),
                usize::MAX,
            )?;
            let cons = conn.run(
                &format!(
                    "select 'CONSTRAINT ' || quote_ident(conname) || ' ' || pg_get_constraintdef(oid, true) from pg_constraint \
                     where conrelid = {rel} order by contype <> 'p', conname"
                ),
                usize::MAX,
            )?;
            let lines: Vec<String> = cols.rows.iter().chain(cons.rows.iter()).map(|r| format!("    {}", cell(r, 0))).collect();
            out.push(format!("CREATE TABLE {name} (\n{}\n)", lines.join(",\n")));
        }
    }
    let idx = conn.run(
        &format!(
            "select pg_get_indexdef(i.indexrelid) from pg_index i where i.indrelid = {rel} \
             and not exists (select 1 from pg_constraint c where c.conindid = i.indexrelid) order by 1"
        ),
        usize::MAX,
    )?;
    out.extend(idx.rows.iter().map(|r| cell(r, 0)));
    let tr =
        conn.run(&format!("select pg_get_triggerdef(oid, true) from pg_trigger where tgrelid = {rel} and not tgisinternal order by tgname"), usize::MAX)?;
    out.extend(tr.rows.iter().map(|r| cell(r, 0)));
    Ok(out)
}

/// Sort and filter of a table's data tab.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableView {
    pub schema: String,
    pub table: String,
    /// A console statement's results instead of a table: filtered and sorted as
    /// `SELECT * FROM (statement) litebrisk_q`.
    pub base: Option<String>,
    /// The text of the WHERE field, as typed (without `WHERE`).
    pub filter: String,
    /// Column name and ascending.
    pub sort: Option<(String, bool)>,
}

impl TableView {
    /// The query of the data tab: `SELECT * FROM t WHERE … ORDER BY …`.
    pub fn query(&self, driver: Driver) -> String {
        let mut q = match &self.base {
            Some(b) => format!("SELECT * FROM (\n{}\n) litebrisk_q", b.trim().trim_end_matches(';')),
            None => select_all(driver, &self.schema, &self.table),
        };
        let f = self.filter.trim();
        let f = f.strip_prefix("where ").or_else(|| f.strip_prefix("WHERE ")).unwrap_or(f).trim();
        if !f.is_empty() {
            q.push_str(&format!(" WHERE {f}"));
        }
        if let Some((c, asc)) = &self.sort {
            q.push_str(&format!(" ORDER BY {}{}", quote_ident(driver, c), if *asc { "" } else { " DESC" }));
        }
        q
    }

    /// A header click: ascending, then descending, then unsorted.
    pub fn cycle_sort(&mut self, column: &str) {
        self.sort = match &self.sort {
            Some((c, true)) if c == column => Some((column.to_string(), false)),
            Some((c, false)) if c == column => None,
            _ => Some((column.to_string(), true)),
        };
    }
}

/// One page of a statement: rows `offset + 1 ..= offset + limit`. The statement runs again with
/// room for the rows before the page (PostgreSQL still caps it on the server), so it needs no
/// rewriting and works for any read.
pub fn run_page(conn: &mut dyn Connection, sql: &str, offset: usize, limit: usize) -> Result<QueryOutput, String> {
    let t0 = std::time::Instant::now();
    let mut o = conn.run(sql, offset.saturating_add(limit))?;
    o.rows.drain(..offset.min(o.rows.len()));
    o.offset = offset;
    o.statement = sql.to_string();
    o.elapsed = t0.elapsed();
    Ok(o)
}

/// The character position (1-based) an error message points at: `Position: N` as the drivers
/// write it.
pub fn error_position(message: &str) -> Option<usize> {
    message.lines().find_map(|l| l.trim().strip_prefix("Position: ")?.trim().parse().ok())
}

/// `message` with its position moved by `shift` characters (from a statement to the script).
pub(crate) fn shift_position(message: &str, shift: usize) -> String {
    match error_position(message) {
        Some(p) if shift > 0 => message.replace(&format!("Position: {p}"), &format!("Position: {}", p + shift)),
        _ => message.to_string(),
    }
}

/// 1-based line and column of character `pos` (1-based) in `text`.
pub fn line_col(text: &str, pos: usize) -> (usize, usize) {
    let mut line = 1;
    let mut col = 1;
    for c in text.chars().take(pos.saturating_sub(1)) {
        if c == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}
