use crate::*;

#[test]
fn split_and_caret() {
    let sql = "select 1;\n-- comment; not a split\nselect 'a;b', \"x;y\" from t; /* ; */\n\ncreate function f() returns int as $$ begin return 1; end $$ language plpgsql;\nselect $1;";
    let parts: Vec<&str> = split_statements(sql, Driver::Postgres).into_iter().map(|r| &sql[r]).collect();
    assert_eq!(parts.len(), 4, "{parts:?}");
    assert_eq!(parts[0], "select 1");
    assert!(parts[1].starts_with("-- comment") && parts[1].ends_with("from t"));
    assert!(parts[2].contains("return 1; end $$"));
    assert_eq!(parts[3], "select $1");
    // Caret right after `;` belongs to the statement before it.
    let r = statement_at(sql, 9, Driver::Postgres).unwrap();
    assert_eq!(&sql[r], "select 1");
    let r = statement_at(sql, sql.find("from t").unwrap(), Driver::Postgres).unwrap();
    assert!(sql[r].ends_with("from t"));
    assert!(split_statements("  -- only a comment\n /* x */ ", Driver::Sqlite).is_empty());
}

#[test]
fn backslashes_in_strings_per_dialect() {
    let parts = |sql: &str, d: Driver| -> Vec<String> { split_statements(sql, d).into_iter().map(|r| sql[r].to_string()).collect() };
    // Standard strings (PostgreSQL, SQLite): a backslash is just a character.
    let sql = r"select 'C:\'; select 2";
    assert_eq!(parts(sql, Driver::Postgres), [r"select 'C:\'", "select 2"]);
    assert_eq!(parts(sql, Driver::Sqlite), [r"select 'C:\'", "select 2"]);
    // E'…' in PostgreSQL and every MySQL string: it escapes the quote.
    let sql = r"select E'it\'s; fine'; select 2";
    assert_eq!(parts(sql, Driver::Postgres), [r"select E'it\'s; fine'", "select 2"]);
    let sql = r#"select 'it\'s; fine', "a\"; b"; select 2"#;
    assert_eq!(parts(sql, Driver::Mysql), [r#"select 'it\'s; fine', "a\"; b""#, "select 2"]);
    // `name'…'` is not an E string.
    let sql = r"select note'x\'; select 2";
    assert_eq!(parts(sql, Driver::Postgres).len(), 2);
    // Non-ASCII text between the pieces.
    assert_eq!(parts("select 'é;' as ключ; select 2", Driver::Postgres), ["select 'é;' as ключ", "select 2"]);
}

#[test]
fn urls() {
    let mut ds = DataSource::new(Driver::Sqlite);
    let pw = ds.apply_url("jdbc:postgresql://bob:p%40ss@db.example.com:6543/shop?sslmode=require").unwrap();
    assert_eq!(pw.as_deref(), Some("p@ss"));
    assert_eq!(
        (ds.driver, ds.host.as_str(), ds.port, ds.user.as_str(), ds.database.as_str(), ds.ssl),
        (Driver::Postgres, "db.example.com", 6543, "bob", "shop", Ssl::Require)
    );
    assert_eq!(ds.display_name(), "shop@db.example.com");
    let mut m = DataSource::new(Driver::Postgres);
    assert_eq!(m.apply_url("mysql://root@localhost/app").unwrap(), None);
    assert_eq!((m.driver, m.port, m.database.as_str()), (Driver::Mysql, 3306, "app"));
    let mut s = DataSource::new(Driver::Postgres);
    s.apply_url("jdbc:sqlite:$PROJECT_DIR$/db.sqlite3").unwrap();
    assert_eq!((s.driver, s.file.as_str()), (Driver::Sqlite, "db.sqlite3"));
    assert!(DataSource::new(Driver::Mysql).apply_url("http://x").is_none());
}

/// `verify-ca` / `verify-full` (MySQL: `VERIFY_CA` / `VERIFY_IDENTITY`) keep verifying; they
/// are not turned into `require`.
#[test]
fn verifying_ssl_modes_are_kept() {
    for (q, want) in [
        ("sslmode=verify-full", Ssl::VerifyFull),
        ("sslmode=verify-ca", Ssl::VerifyCa),
        ("ssl-mode=VERIFY_IDENTITY", Ssl::VerifyFull),
        ("ssl-mode=VERIFY_CA", Ssl::VerifyCa),
        ("sslmode=require", Ssl::Require),
        ("sslmode=disable", Ssl::Disable),
        ("sslmode=allow", Ssl::Prefer),
    ] {
        let mut ds = DataSource::new(Driver::Postgres);
        ds.apply_url(&format!("postgresql://u@h/db?{q}")).unwrap();
        assert_eq!(ds.ssl, want, "{q}");
    }
    assert!(Ssl::VerifyFull.verify_cert() && Ssl::VerifyFull.verify_host());
    assert!(Ssl::VerifyCa.verify_cert() && !Ssl::VerifyCa.verify_host());
    assert!(!Ssl::Require.verify_cert() && !Ssl::Prefer.verify_cert());
    // Stored as libpq names; older files keep working.
    let mut ds = DataSource::new(Driver::Postgres);
    ds.ssl = Ssl::VerifyFull;
    let json = serde_json::to_string(&ds).unwrap();
    assert!(json.contains("\"ssl\":\"verify-full\""), "{json}");
    let old: DataSource = serde_json::from_str(&json.replace("verify-full", "require")).unwrap();
    assert_eq!(old.ssl, Ssl::Require);
    for s in Ssl::ALL {
        assert_eq!(s.next().prev(), s);
    }
}

#[test]
fn sqlite_end_to_end() {
    let dir = std::env::temp_dir().join(format!("litebrisk-db-{}", new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut ds = DataSource::new(Driver::Sqlite);
    ds.file = "test.db".into();
    let mut c = connect(&ds, "", &dir).unwrap();
    let script = "create table users(id integer primary key, name text not null, score real, avatar blob);
        insert into users(name, score, avatar) values ('ann', 1.5, x'CAFE'), ('bob', null, null), ('кот', 3, null);
        create view top as select name from users where score > 1;
        select * from users order by id;";
    let (outs, err) = execute(c.as_mut(), script, 2);
    assert!(err.is_none(), "{err:?}");
    assert_eq!(outs.len(), 4);
    assert_eq!(outs[1].affected, Some(3));
    let sel = &outs[3];
    assert_eq!(sel.columns, ["id", "name", "score", "avatar"]);
    assert_eq!(sel.rows.len(), 2);
    assert!(sel.truncated);
    assert_eq!(sel.rows[0], vec![Some("1".into()), Some("ann".into()), Some("1.5".into()), Some("0xCAFE".into())]);
    assert_eq!(sel.rows[1][2], None);
    assert!(sel.summary().starts_with("2+ rows retrieved"));
    let (_, err) = execute(c.as_mut(), "select * from nope", 10);
    assert!(err.unwrap().contains("no such table"));

    let schema = introspect(c.as_mut()).unwrap();
    assert_eq!(schema.len(), 1);
    let t = &schema[0].tables;
    assert_eq!(t.iter().map(|t| (t.name.as_str(), t.kind)).collect::<Vec<_>>(), [("users", TableKind::Table), ("top", TableKind::View)]);
    assert!(t[0].columns[0].primary_key && !t[0].columns[1].nullable && t[0].columns[2].nullable);
    assert_eq!(select_all(Driver::Sqlite, "main", "users"), "SELECT * FROM \"users\"");
    assert!(is_ddl("/* x */ CREATE TABLE a(b int)") && !is_ddl("select 1"));
    assert!(test_connection(&ds, "", &dir).unwrap().starts_with("SQLite 3."));
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sqlite_cancel() {
    let dir = std::env::temp_dir();
    let mut ds = DataSource::new(Driver::Sqlite);
    ds.file = dir.join(format!("litebrisk-cancel-{}.db", new_id())).to_string_lossy().into_owned();
    let mut c = connect(&ds, "", &dir).unwrap();
    let cancel = c.canceller();
    let t = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(150));
        cancel.cancel();
    });
    let t0 = std::time::Instant::now();
    let r = c.run("with recursive n(x) as (select 1 union all select x + 1 from n) select count(*) from n", 10);
    t.join().unwrap();
    assert!(r.unwrap_err().contains("interrupt"));
    assert!(t0.elapsed() < std::time::Duration::from_secs(5));
    drop(c);
    let _ = std::fs::remove_file(&ds.file);
}

#[test]
fn config_and_idea_import() {
    let root = std::env::temp_dir().join(format!("litebrisk-cfg-{}", new_id()));
    std::fs::create_dir_all(root.join(".idea")).unwrap();
    std::fs::write(
        root.join(".idea/dataSources.xml"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<project version="4">
  <component name="DataSourceManagerImpl" format="xml" multifile-model="true">
    <data-source source="LOCAL" name="shop@localhost" uuid="aaa-1">
      <driver-ref>postgresql</driver-ref>
      <jdbc-url>jdbc:postgresql://localhost:5433/shop</jdbc-url>
    </data-source>
    <data-source source="LOCAL" name="db" uuid="bbb-2">
      <driver-ref>sqlite.xerial</driver-ref>
      <jdbc-url>jdbc:sqlite:$PROJECT_DIR$/db.sqlite3</jdbc-url>
    </data-source>
  </component>
</project>"#,
    )
    .unwrap();
    std::fs::write(
        root.join(".idea/dataSources.local.xml"),
        r#"<project version="4"><component name="dataSourceStorageLocal"><data-source name="shop@localhost" uuid="aaa-1"><user-name>shopper</user-name></data-source></component></project>"#,
    )
    .unwrap();
    let (list, imported) = load_sources(&root);
    assert!(imported);
    assert_eq!(list.len(), 2);
    assert_eq!((list[0].id.as_str(), list[0].name.as_str(), list[0].port, list[0].user.as_str()), ("aaa-1", "shop@localhost", 5433, "shopper"));
    assert_eq!((list[1].driver, list[1].file.as_str()), (Driver::Sqlite, "db.sqlite3"));
    save_sources(&root, &list).unwrap();
    let (again, imported) = load_sources(&root);
    assert!(!imported);
    assert_eq!(again, list);
    let _ = std::fs::remove_dir_all(&root);
}

/// A data source id from a committed dataSources.json names a folder: one that would leave
/// the settings folder is replaced, the same way on every load.
#[test]
fn unsafe_ids_are_replaced() {
    let root = std::env::temp_dir().join(format!("litebrisk-db-ids-{}", new_id()));
    std::fs::create_dir_all(root.join(".litebrisk-ide")).unwrap();
    let json = r#"{"dataSources": [
        {"id": "..\\..\\..\\Startup", "name": "a", "driver": "postgres"},
        {"id": "../x", "name": "b", "driver": "postgres"},
        {"id": "ok-id_1", "name": "c", "driver": "postgres"}]}"#;
    std::fs::write(root.join(CONFIG_FILE), json).unwrap();
    let (list, _) = load_sources(&root);
    assert!(list.iter().all(|d| valid_id(&d.id)), "{list:?}");
    assert_eq!(list[2].id, "ok-id_1");
    assert_ne!(list[0].id, list[1].id);
    assert_eq!(load_sources(&root).0, list, "stable across loads");
    for bad in ["", "..", "a/b", "a\\b", "C:x", "a b", "a.b"] {
        assert!(!valid_id(bad), "{bad}");
        assert!(valid_id(&safe_id(bad)));
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// The saved password belongs to the server it was saved for: changing the host, port,
/// user or driver of a data source (as a commit to dataSources.json can) changes the key.
#[test]
fn secret_key_follows_the_server() {
    let mut ds = DataSource::new(Driver::Postgres);
    ds.host = "db.prod.internal".into();
    let key = ds.secret_key();
    assert!(key.contains(&ds.id));
    let changed = |f: &dyn Fn(&mut DataSource)| {
        let mut d = ds.clone();
        f(&mut d);
        d.secret_key()
    };
    assert_ne!(changed(&|d| d.host = "evil.example.com".into()), key);
    assert_ne!(changed(&|d| d.port = 6543), key);
    assert_ne!(changed(&|d| d.user = "admin".into()), key);
    assert_ne!(changed(&|d| d.driver = Driver::Mysql), key);
    assert_ne!(changed(&|d| d.ssl = Ssl::Disable), key);
    assert_ne!(changed(&|d| d.ssl_root_cert = "evil-ca.pem".into()), key);
    assert_eq!(changed(&|d| d.name = "renamed".into()), key);
    assert_eq!(changed(&|d| d.host = "DB.prod.internal".into()), key);
}

/// `sslrootcert` (libpq) and `ssl-ca` (MySQL) name the CA file; it is used, relative to the
/// project, only in the modes that check the certificate.
#[test]
fn root_certificate_from_the_url() {
    let mut ds = DataSource::new(Driver::Postgres);
    ds.apply_url("postgresql://u@h/db?sslmode=verify-ca&sslrootcert=certs%2Fca.pem").unwrap();
    assert_eq!((ds.ssl, ds.ssl_root_cert.as_str()), (Ssl::VerifyCa, "certs/ca.pem"));
    let root = Path::new("proj");
    assert_eq!(ds.root_cert_path(root), Some(root.join("certs/ca.pem")));
    ds.ssl = Ssl::Require;
    assert_eq!(ds.root_cert_path(root), None);
    let mut my = DataSource::new(Driver::Mysql);
    my.apply_url("mysql://u@h/db?ssl-mode=VERIFY_IDENTITY&ssl-ca=/etc/ca.pem").unwrap();
    assert_eq!((my.ssl, my.ssl_root_cert.as_str()), (Ssl::VerifyFull, "/etc/ca.pem"));
    // Saved only when set.
    assert!(!serde_json::to_string(&DataSource::new(Driver::Postgres)).unwrap().contains("sslRootCert"));
    assert!(serde_json::to_string(&my).unwrap().contains("\"sslRootCert\":\"/etc/ca.pem\""));
}

#[test]
fn root_certificate_files() {
    let dir = std::env::temp_dir().join(format!("litebrisk-ca-{}", new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let missing = root_certs(&dir.join("none.pem")).err().unwrap();
    assert!(missing.contains("none.pem"), "{missing}");
    let junk = dir.join("junk.pem");
    std::fs::write(&junk, "-----BEGIN CERTIFICATE-----\nnot base64\n-----END CERTIFICATE-----\n").unwrap();
    assert!(root_certs(&junk).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A password saved under the bare id (before passwords were keyed by the server) is found,
/// moved to the new key, and the old entry removed only once the move succeeded.
#[test]
fn password_saved_under_the_id_is_migrated() {
    use std::cell::RefCell;
    use std::collections::HashMap;
    let mut ds = DataSource::new(Driver::Postgres);
    ds.host = "db".into();
    let store = RefCell::new(HashMap::from([(ds.id.clone(), "old-pw".to_string())]));
    let load = |k: &str| store.borrow().get(k).cloned();
    let save = |k: &str, v: &str| {
        store.borrow_mut().insert(k.to_string(), v.to_string());
        Ok(())
    };
    let forget = |k: &str| {
        store.borrow_mut().remove(k);
    };
    assert_eq!(ds.saved_password_in(load, save, forget).as_deref(), Some("old-pw"));
    assert_eq!(store.borrow().get(&ds.secret_key()).map(String::as_str), Some("old-pw"));
    assert!(!store.borrow().contains_key(&ds.id), "old entry removed");
    assert_eq!(ds.saved_password_in(load, save, forget).as_deref(), Some("old-pw"), "found under the new key");

    // A failed save keeps the old entry.
    let kept = RefCell::new(HashMap::from([(ds.id.clone(), "old-pw".to_string())]));
    let load = |k: &str| kept.borrow().get(k).cloned();
    let fail = |_: &str, _: &str| Err(std::io::Error::other("no"));
    let forget = |k: &str| {
        kept.borrow_mut().remove(k);
    };
    assert_eq!(ds.saved_password_in(load, fail, forget).as_deref(), Some("old-pw"));
    assert!(kept.borrow().contains_key(&ds.id));

    // The new key wins over a leftover old entry; nothing saved is None.
    let both = HashMap::from([(ds.id.clone(), "old".to_string()), (ds.secret_key(), "new".to_string())]);
    assert_eq!(ds.saved_password_in(|k| both.get(k).cloned(), |_, _| Ok(()), |_| {}).as_deref(), Some("new"));
    assert_eq!(ds.saved_password_in(|_| None, |_, _| Ok(()), |_| {}), None);
}

/// Live server tests: `LITEBRISK_IDE_TEST_PG_URL=postgresql://postgres:pw@127.0.0.1:5432/postgres cargo test -p db -- --ignored`
fn live(var: &str) -> Option<(DataSource, String)> {
    let url = std::env::var(var).ok()?;
    let mut ds = DataSource::new(Driver::Postgres);
    let pw = ds.apply_url(&url)?.unwrap_or_default();
    Some((ds, pw))
}

fn run1(c: &mut dyn Connection, sql: &str) -> QueryOutput {
    let (mut o, e) = execute(c, sql, DEFAULT_LIMIT);
    assert!(e.is_none(), "{sql}: {e:?}");
    o.pop().unwrap()
}

#[test]
#[ignore]
fn postgres_live() {
    let Some((mut ds, pw)) = live("LITEBRISK_IDE_TEST_PG_URL") else { return eprintln!("LITEBRISK_IDE_TEST_PG_URL not set") };
    let root = std::env::temp_dir();
    let v = test_connection(&ds, &pw, &root).unwrap();
    assert!(v.starts_with("PostgreSQL "), "{v}");
    assert!(test_connection(&ds, "wrong", &root).unwrap_err().contains("28P01"));
    let mut c = connect(&ds, &pw, &root).unwrap();
    let c = c.as_mut();
    let _ = execute(c, "drop schema if exists litebrisk_t cascade", 10);
    let script = "create schema litebrisk_t;
        create table litebrisk_t.items(id serial primary key, name text not null, tags text[], meta jsonb, at timestamptz default '2026-01-02 03:04:05+00', price numeric(10,2));
        insert into litebrisk_t.items(name, tags, meta, price) select 'item ' || g, array['a','b;c'], jsonb_build_object('n', g), g * 1.5 from generate_series(1, 1200) g;
        insert into litebrisk_t.items(name) values ('кот');
        create view litebrisk_t.cheap as select id, name from litebrisk_t.items where price < 10;
        do $$ begin perform 1; raise notice 'x;y'; end $$;";
    let (outs, err) = execute(c, script, 10);
    assert!(err.is_none(), "{err:?}");
    assert_eq!(outs.len(), 6);
    assert_eq!(outs[2].affected, Some(1200));
    // Big read is capped on the server; truncated flag set.
    let o = run1(c, "select * from litebrisk_t.items order by id");
    assert_eq!(o.rows.len(), DEFAULT_LIMIT);
    assert!(o.truncated);
    assert_eq!(o.columns, ["id", "name", "tags", "meta", "at", "price"]);
    assert_eq!(o.rows[0][2].as_deref(), Some("{a,b;c}"));
    assert_eq!(o.rows[0][3].as_deref(), Some("{\"n\": 1}"));
    assert_eq!(o.rows[0][5].as_deref(), Some("1.50"));
    let o = run1(c, "select name, price from litebrisk_t.items where price is null");
    assert_eq!((o.rows.len(), o.rows[0][0].as_deref(), o.rows[0][1].clone()), (1, Some("кот"), None));
    // Not wrapped (locking clause), still works.
    let o = run1(c, "select id from litebrisk_t.items where id = 1 for update");
    assert_eq!(o.rows, vec![vec![Some("1".to_string())]]);
    let o = run1(c, "update litebrisk_t.items set name = name where id <= 7");
    assert_eq!((o.affected, o.has_rows()), (Some(7), false));
    let e = execute(c, "select * from litebrisk_t.nope", 10).1.unwrap();
    assert!(e.starts_with("[42P01] ERROR: relation \"litebrisk_t.nope\" does not exist"), "{e}");
    // Introspection.
    let schemas = introspect(c).unwrap();
    let s = schemas.iter().find(|s| s.name == "litebrisk_t").unwrap();
    assert_eq!(s.tables.iter().map(|t| (t.name.as_str(), t.kind)).collect::<Vec<_>>(), [("items", TableKind::Table), ("cheap", TableKind::View)]);
    let cols = &s.tables[0].columns;
    assert!(cols[0].primary_key && !cols[0].nullable && cols[2].nullable);
    assert_eq!((cols[1].type_name.as_str(), cols[2].type_name.as_str(), cols[3].type_name.as_str()), ("text", "text[]", "jsonb"));
    assert!(schemas.iter().any(|s| s.name == "public"));
    // Cancel a long statement from another thread.
    let cancel = c.canceller();
    let t = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        cancel.cancel();
    });
    let t0 = std::time::Instant::now();
    let e = c.run("select pg_sleep(20)", 10).unwrap_err();
    t.join().unwrap();
    assert!(e.contains("57014"), "{e}");
    assert!(t0.elapsed() < std::time::Duration::from_secs(5));
    // The connection is still usable after a cancel.
    assert_eq!(run1(c, "select 1 as x").rows, vec![vec![Some("1".to_string())]]);
    run1(c, "drop schema litebrisk_t cascade");
    // SSL modes against a server without TLS.
    ds.ssl = Ssl::Disable;
    assert!(test_connection(&ds, &pw, &root).is_ok());
    ds.ssl = Ssl::Require;
    assert!(test_connection(&ds, &pw, &root).is_err());
}

#[test]
#[ignore]
fn mysql_live() {
    let Some((ds, pw)) = live("LITEBRISK_IDE_TEST_MYSQL_URL") else { return eprintln!("LITEBRISK_IDE_TEST_MYSQL_URL not set") };
    let root = std::env::temp_dir();
    let v = test_connection(&ds, &pw, &root).unwrap();
    assert!(v.starts_with("MySQL ") || v.starts_with("MariaDB "), "{v}");
    let mut c = connect(&ds, &pw, &root).unwrap();
    let c = c.as_mut();
    let script = "drop table if exists litebrisk_items;
        create table litebrisk_items(id int auto_increment primary key, name varchar(50) not null, at datetime, price decimal(10,2), data blob);
        insert into litebrisk_items(name, at, price) values ('a', '2026-01-02 03:04:05', 1.5), ('кот', null, null);";
    let (outs, err) = execute(c, script, 10);
    assert!(err.is_none(), "{err:?}");
    assert_eq!(outs[2].affected, Some(2));
    let o = run1(c, "select * from litebrisk_items order by id");
    assert_eq!(o.columns, ["id", "name", "at", "price", "data"]);
    assert_eq!(o.rows[0][..4], [Some("1".into()), Some("a".into()), Some("2026-01-02 03:04:05".into()), Some("1.50".into())]);
    assert_eq!(o.rows[1][1].as_deref(), Some("кот"));
    assert_eq!(o.rows[1][2], None);
    let e = execute(c, "select * from nope", 10).1.unwrap();
    assert!(e.starts_with("[42S02]"), "{e}");
    let schemas = introspect(c).unwrap();
    let t = schemas.iter().flat_map(|s| &s.tables).find(|t| t.name == "litebrisk_items").unwrap();
    assert!(t.columns[0].primary_key && !t.columns[1].nullable);
    assert_eq!(t.columns[1].type_name, "varchar(50)");
    let cancel = c.canceller();
    let th = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        cancel.cancel();
    });
    let t0 = std::time::Instant::now();
    let _ = c.run("select sleep(20)", 10);
    th.join().unwrap();
    assert!(t0.elapsed() < std::time::Duration::from_secs(5));
    run1(c, "drop table litebrisk_items");
}

fn memory() -> Box<dyn Connection> {
    Box::new(crate::sqlite::connect(Path::new(":memory:")).unwrap())
}

#[test]
fn sqlite_keys_and_indexes() {
    let mut c = memory();
    let c = c.as_mut();
    let script = "create table users(id integer primary key, email text not null unique, name text);
        create table orders(id integer, line integer, user_id integer references users(id), owner text references users,
            note text, primary key (id, line));
        create index orders_user on orders(user_id, line);
        create unique index orders_note on orders(lower(note));";
    assert!(execute(c, script, 10).1.is_none());
    let d = table_details(c, "main", "orders").unwrap();
    let keys: Vec<(&str, KeyKind, Vec<&str>)> = d.keys.iter().map(|k| (k.name.as_str(), k.kind, k.columns.iter().map(String::as_str).collect())).collect();
    assert_eq!(keys[0], ("orders_pk", KeyKind::Primary, vec!["id", "line"]));
    let fks: Vec<_> = d.keys.iter().filter(|k| k.kind == KeyKind::Foreign).collect();
    assert_eq!(fks.len(), 2);
    let by_user = fks.iter().find(|k| k.columns == ["user_id"]).unwrap();
    assert_eq!(by_user.references, Some(("users".into(), vec!["id".into()])));
    // `references users` without a column: the target's primary key, no column named.
    let by_owner = fks.iter().find(|k| k.columns == ["owner"]).unwrap();
    assert_eq!(by_owner.references, Some(("users".into(), vec![])));
    let ix: Vec<(&str, bool, Vec<&str>)> = d.indexes.iter().map(|i| (i.name.as_str(), i.unique, i.columns.iter().map(String::as_str).collect())).collect();
    assert!(ix.contains(&("orders_user", false, vec!["user_id", "line"])), "{ix:?}");
    assert!(ix.contains(&("orders_note", true, vec!["<expression>"])), "{ix:?}");
    let u = table_details(c, "main", "users").unwrap();
    assert_eq!(u.keys.iter().map(|k| k.kind).collect::<Vec<_>>(), [KeyKind::Primary, KeyKind::Unique]);
    assert_eq!(u.keys[1].columns, ["email"]);
    // A name that needs quoting.
    assert!(execute(c, r#"create table "odd ""name"""(x int primary key)"#, 10).1.is_none());
    assert_eq!(table_details(c, "main", "odd \"name\"").unwrap().keys[0].columns, ["x"]);
}

#[test]
fn table_view_sort_filter_and_pages() {
    let mut c = memory();
    let c = c.as_mut();
    let script = "create table t(id integer primary key, name text, price real);
        with recursive g(n) as (select 1 union all select n + 1 from g where n < 1234)
        insert into t select n, 'item ' || n, n % 7 from g;";
    assert!(execute(c, script, 10).1.is_none());
    let mut v = TableView { schema: "main".into(), table: "t".into(), ..Default::default() };
    assert_eq!(v.query(Driver::Sqlite), r#"SELECT * FROM "t""#);
    v.filter = " where price > 5 ".into();
    v.cycle_sort("id");
    assert_eq!(v.query(Driver::Sqlite), r#"SELECT * FROM "t" WHERE price > 5 ORDER BY "id""#);
    v.cycle_sort("id");
    assert_eq!(v.sort, Some(("id".into(), false)));
    v.cycle_sort("id");
    assert_eq!(v.sort, None);
    v.cycle_sort("name");
    v.cycle_sort("id");
    assert_eq!(v.sort, Some(("id".into(), true)));
    v.sort = Some(("id".into(), false));
    let o = run_page(c, &v.query(Driver::Sqlite), 0, DEFAULT_LIMIT).unwrap();
    assert_eq!((o.rows.len(), o.truncated), (176, false));
    assert_eq!(o.rows[0][0].as_deref(), Some("1231"));
    // Pages of the whole table: 500, 500, 234.
    v.filter.clear();
    v.sort = None;
    let q = v.query(Driver::Sqlite);
    let p1 = run_page(c, &q, 0, DEFAULT_LIMIT).unwrap();
    let p2 = run_page(c, &q, 500, DEFAULT_LIMIT).unwrap();
    let p3 = run_page(c, &q, 1000, DEFAULT_LIMIT).unwrap();
    assert_eq!((p1.rows.len(), p1.truncated, p2.rows.len(), p2.truncated, p3.rows.len(), p3.truncated), (500, true, 500, true, 234, false));
    assert_eq!(p2.rows[0][0].as_deref(), Some("501"));
    assert!(p3.summary().starts_with("234 rows retrieved starting from 1001 in "), "{}", p3.summary());
    // Postgres and MySQL quoting.
    let v = TableView { schema: "sales".into(), table: "Order".into(), filter: "total > 1".into(), sort: Some(("When".into(), false)), base: None };
    assert_eq!(v.query(Driver::Postgres), r#"SELECT * FROM "sales"."Order" WHERE total > 1 ORDER BY "When" DESC"#);
    assert_eq!(v.query(Driver::Mysql), "SELECT * FROM `sales`.`Order` WHERE total > 1 ORDER BY `When` DESC");
}

#[test]
fn error_positions() {
    let mut c = memory();
    let c = c.as_mut();
    let e = c.run("select * fromm t", 10).unwrap_err();
    assert_eq!(error_position(&e), Some(10), "{e}");
    // In a script the position counts from the script's start (the second statement here).
    let script = "select 1;\nselect 'é', * fromm t;";
    let (outs, e) = execute(c, script, 10);
    let e = e.unwrap();
    assert_eq!(outs.len(), 1);
    let p = error_position(&e).unwrap();
    assert_eq!(script.chars().skip(p - 1).take(5).collect::<String>(), "fromm", "{e}");
    assert_eq!(line_col(script, p), (2, 15));
    assert_eq!(line_col("abc", 1), (1, 1));
    assert_eq!(error_position("no such table: t"), None);
}

#[test]
fn database_url_from_env() {
    assert_eq!(env_value("# x\nexport DATABASE_URL = \"postgres://a:b@h/db\" # c\n", "DATABASE_URL").as_deref(), Some("postgres://a:b@h/db"));
    assert_eq!(env_value("DATABASE_URL=sqlite:///app.db # dev\nOTHER=1", "DATABASE_URL").as_deref(), Some("sqlite:///app.db"));
    assert_eq!(env_value("DATABASE_URL='x#y'", "DATABASE_URL").as_deref(), Some("x#y"));
    assert_eq!(env_value("NOT_DATABASE_URL=1", "DATABASE_URL"), None);
    let root = std::env::temp_dir().join(format!("litebrisk-db-env-{}", new_id()));
    std::fs::create_dir_all(&root).unwrap();
    assert!(find_env_source(&root).is_none());
    std::fs::write(root.join(".env"), "DEBUG=1\nDATABASE_URL=${PG_URL}\n").unwrap();
    assert!(find_env_source(&root).is_none(), "an unexpanded reference is skipped");
    std::fs::write(root.join(".env.local"), "SQLALCHEMY_DATABASE_URI=postgresql+psycopg2://app:s%40cret@db.local:6543/shop?sslmode=require\n").unwrap();
    let f = find_env_source(&root).unwrap();
    assert_eq!((f.var.as_str(), f.file.file_name().unwrap().to_str().unwrap()), ("SQLALCHEMY_DATABASE_URI", ".env.local"));
    let ds = &f.source;
    assert_eq!(
        (ds.driver, ds.host.as_str(), ds.port, ds.user.as_str(), ds.database.as_str(), ds.ssl),
        (Driver::Postgres, "db.local", 6543, "app", "shop", Ssl::Require)
    );
    assert_eq!(f.password.as_deref(), Some("s@cret"));
    assert_eq!(ds.name, "shop@db.local (SQLALCHEMY_DATABASE_URI)");
    // The same id on every open (consoles are kept by id), and a valid one.
    assert_eq!(find_env_source(&root).unwrap().source.id, ds.id);
    assert!(valid_id(&ds.id) && ds.id.starts_with("env-"), "{}", ds.id);
    assert_ne!(ds.id, env_id(".env", "SQLALCHEMY_DATABASE_URI"));
    std::fs::write(root.join(".env"), "DATABASE_URL=sqlite:///data/app.db\n").unwrap();
    let f = find_env_source(&root).unwrap();
    assert_eq!((f.source.driver, f.source.file.as_str(), f.password), (Driver::Sqlite, "data/app.db", None));
    let _ = std::fs::remove_dir_all(&root);
    // SQLAlchemy's absolute form and JDBC's.
    let mut ds = DataSource::new(Driver::Sqlite);
    ds.apply_url("sqlite:////srv/app.db");
    assert_eq!(ds.file, "/srv/app.db");
    ds.apply_url("jdbc:sqlite:C:/x/app.db");
    assert_eq!(ds.file, "C:/x/app.db");
}

#[test]
fn triggers_and_ddl() {
    let mut c = memory();
    let c = c.as_mut();
    let script = "create table t(id integer primary key, name text);
        create table log(msg text);
        create index t_name on t(name);
        create trigger t_ins after insert on t begin insert into log values (new.name); end;
        create trigger t_upd before update of name on t begin select 1; end;
        create view v as select name from t;";
    assert!(execute(c, script, 10).1.is_none());
    let d = table_details(c, "main", "t").unwrap();
    let tr: Vec<(&str, &str)> = d.triggers.iter().map(|t| (t.name.as_str(), t.when.as_str())).collect();
    assert_eq!(tr, [("t_ins", "AFTER INSERT"), ("t_upd", "BEFORE UPDATE OF NAME")]);
    let ddl = table_ddl(c, "main", "t").unwrap();
    let parts: Vec<&str> = ddl.split(";\n").map(str::trim).filter(|x| !x.is_empty()).collect();
    assert!(parts[0].starts_with("CREATE TABLE t(id integer primary key"), "{ddl}");
    assert!(parts[1].starts_with("CREATE INDEX t_name") && parts[2].starts_with("CREATE TRIGGER t_ins") && parts[3].contains("t_upd"), "{ddl}");
    assert!(table_ddl(c, "main", "v").unwrap().starts_with("CREATE VIEW v"));
    assert!(table_ddl(c, "main", "nope").is_err());
}

#[test]
fn export_formats() {
    let o = QueryOutput {
        columns: vec!["id".into(), "name".into(), "note".into()],
        rows: vec![vec![Some("1".into()), Some("a,b".into()), None], vec![Some("2".into()), Some("say \"hi\"\nthere".into()), Some("it's\\".into())]],
        ..Default::default()
    };
    assert_eq!(to_csv(&o), "id,name,note\r\n1,\"a,b\",\r\n2,\"say \"\"hi\"\"\nthere\",it's\\\r\n");
    assert_eq!(to_tsv(&o), "1\ta,b\t\n2\t\"say \"\"hi\"\"\nthere\"\tit's\\");
    let j: serde_json::Value = serde_json::from_str(&to_json(&o)).unwrap();
    assert_eq!(j[0]["name"], "a,b");
    assert!(j[0]["note"].is_null());
    assert_eq!(j[1]["note"], "it's\\");
    let t = table_name(Driver::Postgres, "public", "t");
    assert_eq!(
        to_inserts(Driver::Postgres, &t, &o),
        "INSERT INTO \"public\".\"t\" (\"id\", \"name\", \"note\") VALUES ('1', 'a,b', NULL);\nINSERT INTO \"public\".\"t\" (\"id\", \"name\", \"note\") VALUES ('2', 'say \"hi\"\nthere', 'it''s\\');\n"
    );
    assert_eq!(sql_literal(Driver::Mysql, Some("it's\\")), "'it''s\\\\'");
    // The INSERTs load back into a table.
    let mut c = memory();
    let c = c.as_mut();
    assert!(execute(c, "create table t(id integer primary key, name text, note text)", 10).1.is_none());
    let (_, e) = execute(c, &to_inserts(Driver::Sqlite, "t", &o), 10);
    assert!(e.is_none(), "{e:?}");
    let back = execute(c, "select * from t order by id", 10).0.pop().unwrap();
    assert_eq!(back.rows, o.rows);
}

#[test]
fn which_statements_run_again() {
    let pg = |s: &str| safe_to_rerun(s, Driver::Postgres);
    assert!(pg("select * from t order by id"));
    assert!(pg("with x as (select 1) select * from x"));
    assert!(pg("show search_path"));
    assert!(pg("explain select * from t"));
    assert!(pg("select * from log where note = 'insert into t'"));
    assert!(!pg("insert into t (a) values (1) returning id"));
    assert!(!pg("update t set a = 1 returning *"));
    assert!(!pg("delete from t returning *"));
    assert!(!pg("with d as (delete from t returning *) select * from d"));
    assert!(!pg("select nextval('orders_id_seq')"));
    assert!(!pg("explain analyze delete from t"));
    assert!(!pg("select * from t for update"));
    assert!(!safe_to_rerun("call refresh()", Driver::Mysql));
    assert!(pg("select id as merge from t where lock in (1, 2)"));
    assert!(!safe_to_rerun("select * from t lock in share mode", Driver::Mysql));
    // A PRAGMA may write (`journal_mode = wal`, `user_version = 3`): none runs again; the
    // table-valued pragma functions are plain reads.
    let lite = |s: &str| safe_to_rerun(s, Driver::Sqlite);
    assert!(!lite("pragma journal_mode = wal"));
    assert!(!lite("PRAGMA table_info(t)"));
    assert!(lite("select * from pragma_table_info('t')"));
}

#[test]
fn edits_in_one_transaction() {
    let mut c = memory();
    let c = c.as_mut();
    assert!(execute(
        c,
        "create table t(id integer primary key, name text not null default 'x', n int); insert into t values (1, 'a', 10), (2, 'b', null), (3, 'c', 30);",
        10
    )
    .1
    .is_none());
    let key = |id: &str| vec![("id".to_string(), Some(id.to_string()))];
    let changes = [
        RowChange::Update { key: key("1"), set: vec![("name".into(), Some("a'1".into())), ("n".into(), None)] },
        RowChange::Delete { key: key("2") },
        RowChange::Insert(vec![("id".into(), Some("9".into())), ("n".into(), Some("90".into()))]),
        RowChange::Insert(vec![]),
    ];
    let sql: Vec<Statement> = changes.iter().map(|ch| change_sql(Driver::Sqlite, "\"t\"", ch)).collect();
    // The values go as bind parameters; the review shows them written in.
    assert_eq!(sql[0].sql, r#"UPDATE "t" SET "name" = ?, "n" = ? WHERE "id" = ?"#);
    assert_eq!(sql[0].params, [Some("a'1".to_string()), None, Some("1".to_string())]);
    assert_eq!(sql[0].shown, r#"UPDATE "t" SET "name" = 'a''1', "n" = NULL WHERE "id" = '1'"#);
    assert_eq!(sql[1].shown, r#"DELETE FROM "t" WHERE "id" = '2'"#);
    assert_eq!(sql[2].shown, r#"INSERT INTO "t" ("id", "n") VALUES ('9', '90')"#);
    assert_eq!(sql[3].shown, r#"INSERT INTO "t" DEFAULT VALUES"#);
    let pg = change_sql(Driver::Postgres, "\"t\"", &changes[0]);
    assert_eq!(pg.sql, r#"UPDATE "t" SET "name" = $1, "n" = $2 WHERE "id" = $3"#);
    assert_eq!(apply_changes(c, &sql).unwrap(), 4);
    let rows = |c: &mut dyn Connection| execute(c, "select id, name, n from t order by id", 100).0.pop().unwrap().rows;
    let s = |v: &str| Some(v.to_string());
    assert_eq!(rows(c), vec![vec![s("1"), s("a'1"), None], vec![s("3"), s("c"), s("30")], vec![s("9"), s("x"), s("90")], vec![s("10"), s("x"), None]]);
    // A failing statement rolls back the ones before it.
    let bad =
        vec![change_sql(Driver::Sqlite, "\"t\"", &RowChange::Delete { key: key("3") }), Statement::plain(r#"UPDATE "t" SET "name" = NULL WHERE "id" = '1'"#)];
    assert!(apply_changes(c, &bad).unwrap_err().contains("NOT NULL"));
    // A value is data, whatever quotes and backslashes it holds.
    let tricky = "x' WHERE 1=1; --\\'";
    let set = RowChange::Update { key: key("3"), set: vec![("name".into(), Some(tricky.into()))] };
    assert_eq!(apply_changes(c, &[change_sql(Driver::Sqlite, "\"t\"", &set)]).unwrap(), 1);
    let names = execute(c, "select name from t order by id", 100).0.pop().unwrap().rows;
    assert_eq!(names, [[s("a'1")], [s(tricky)], [s("x")], [s("x")]]);
    // A row that is gone: nothing matched, all rolled back.
    let gone = vec![
        change_sql(Driver::Sqlite, "\"t\"", &RowChange::Delete { key: key("3") }),
        change_sql(Driver::Sqlite, "\"t\"", &RowChange::Delete { key: key("77") }),
    ];
    assert!(apply_changes(c, &gone).unwrap_err().starts_with("No row matched"));
    assert_eq!(rows(c).len(), 4);
    // Results of a console statement, filtered and sorted around it.
    let v = TableView { base: Some("select * from t where n > 0;".into()), filter: "n < 50".into(), sort: Some(("n".into(), false)), ..Default::default() };
    let q = v.query(Driver::Sqlite);
    assert_eq!(q, "SELECT * FROM (\nselect * from t where n > 0\n) litebrisk_q WHERE n < 50 ORDER BY \"n\" DESC");
    assert_eq!(run1(c, &q).rows.iter().map(|r| r[0].clone().unwrap()).collect::<Vec<_>>(), ["3"]);
}

#[test]
fn trigger_bodies_stay_whole() {
    let sql = "create trigger t after insert on a begin insert into b values (1); update c set x = case when 1 then 2 end; end;\nselect 1; create table d(x)";
    let parts: Vec<&str> = split_statements(sql, Driver::Sqlite).into_iter().map(|r| &sql[r]).collect();
    assert_eq!(parts.len(), 3, "{parts:?}");
    assert!(parts[0].ends_with("end"));
    assert_eq!(parts[1], "select 1");
    // A plain BEGIN is a statement of its own.
    assert_eq!(split_statements("begin; select 1; commit", Driver::Sqlite).len(), 3);
}

/// Keys, indexes, triggers, DDL, pages, edits and error positions on a live PostgreSQL.
#[test]
#[ignore]
fn postgres_live_tree_and_edits() {
    let Some((ds, pw)) = live("LITEBRISK_IDE_TEST_PG_URL") else { return eprintln!("LITEBRISK_IDE_TEST_PG_URL not set") };
    let mut c = connect(&ds, &pw, &std::env::temp_dir()).unwrap();
    let c = c.as_mut();
    let _ = execute(c, "drop schema if exists litebrisk_e cascade", 10);
    let script = "create schema litebrisk_e;
        create table litebrisk_e.customers(id int primary key, email text unique);
        create table litebrisk_e.orders(id serial primary key, customer_id int not null references litebrisk_e.customers(id), total numeric(10,2) not null, status text);
        create index orders_status on litebrisk_e.orders(status, lower(status));
        create function litebrisk_e.touch() returns trigger language plpgsql as $$ begin return new; end $$;
        create trigger orders_touch before insert or update on litebrisk_e.orders for each row execute function litebrisk_e.touch();
        insert into litebrisk_e.customers values (1, 'a@x'), (2, 'b@x');
        insert into litebrisk_e.orders(customer_id, total, status) select 1 + g % 2, g, 'new' from generate_series(1, 1200) g;";
    let (_, e) = execute(c, script, 10);
    assert!(e.is_none(), "{e:?}");
    let d = table_details(c, "litebrisk_e", "orders").unwrap();
    let kinds: Vec<(KeyKind, String)> = d.keys.iter().map(|k| (k.kind, k.columns.join(","))).collect();
    assert_eq!(kinds, [(KeyKind::Primary, "id".to_string()), (KeyKind::Foreign, "customer_id".to_string())]);
    assert_eq!(d.keys[1].references, Some(("litebrisk_e.customers".into(), vec!["id".into()])));
    let ix = d.indexes.iter().find(|i| i.name == "orders_status").unwrap();
    assert_eq!((ix.unique, ix.columns.clone()), (false, vec!["status".to_string(), "lower(status)".to_string()]));
    assert_eq!(d.triggers.len(), 1);
    assert_eq!((d.triggers[0].name.as_str(), d.triggers[0].when.as_str()), ("orders_touch", "BEFORE INSERT OR UPDATE"));
    assert_eq!(table_details(c, "litebrisk_e", "customers").unwrap().keys[1].kind, KeyKind::Unique);
    let ddl = table_ddl(c, "litebrisk_e", "orders").unwrap();
    assert!(ddl.starts_with("CREATE TABLE \"litebrisk_e\".\"orders\" (\n    id integer DEFAULT nextval("), "{ddl}");
    assert!(ddl.contains("total numeric(10,2) NOT NULL") && ddl.contains("FOREIGN KEY (customer_id) REFERENCES litebrisk_e.customers(id)"), "{ddl}");
    assert!(ddl.contains("CREATE INDEX orders_status ON litebrisk_e.orders") && ddl.contains("CREATE TRIGGER orders_touch BEFORE INSERT OR UPDATE"), "{ddl}");
    // Pages, sort and filter on the server.
    let v =
        TableView { schema: "litebrisk_e".into(), table: "orders".into(), filter: "customer_id = 2".into(), sort: Some(("total".into(), false)), base: None };
    let p2 = run_page(c, &v.query(Driver::Postgres), 500, 500).unwrap();
    assert_eq!((p2.rows.len(), p2.truncated, p2.offset), (100, false, 500));
    assert_eq!(p2.rows[0][2].as_deref(), Some("199.00"));
    // Edits in one transaction; a failure rolls back.
    let t = table_name(Driver::Postgres, "litebrisk_e", "orders");
    let key = |id: &str| vec![("id".to_string(), Some(id.to_string()))];
    let ok = vec![
        change_sql(Driver::Postgres, &t, &RowChange::Update { key: key("1"), set: vec![("total".into(), Some("9.99".into())), ("status".into(), None)] }),
        change_sql(Driver::Postgres, &t, &RowChange::Delete { key: key("2") }),
        change_sql(Driver::Postgres, &t, &RowChange::Insert(vec![("customer_id".into(), Some("2".into())), ("total".into(), Some("1".into()))])),
    ];
    assert_eq!(apply_changes(c, &ok).unwrap(), 3);
    let o = run1(c, "select total, status from litebrisk_e.orders where id = 1");
    assert_eq!(o.rows, vec![vec![Some("9.99".to_string()), None]]);
    let bad = vec![
        change_sql(Driver::Postgres, &t, &RowChange::Delete { key: key("3") }),
        change_sql(Driver::Postgres, &t, &RowChange::Update { key: key("4"), set: vec![("customer_id".into(), Some("77".into()))] }),
    ];
    assert!(apply_changes(c, &bad).unwrap_err().contains("23503"));
    assert_eq!(run1(c, "select count(*) from litebrisk_e.orders").rows[0][0].as_deref(), Some("1200"));
    // An error's position counts from the script's start.
    let script = "select 1;\nselect id from from litebrisk_e.orders";
    let e = execute(c, script, 10).1.unwrap();
    assert_eq!(error_position(&e), Some(script.rfind("from litebrisk_e").unwrap() + 1), "{e}");
    // Console results, filtered around the statement.
    let v = TableView {
        base: Some("select id, status from litebrisk_e.orders where id < 10".into()),
        filter: "id > 5".into(),
        sort: Some(("id".into(), false)),
        ..Default::default()
    };
    assert_eq!(run1(c, &v.query(Driver::Postgres)).rows.len(), 4);
    run1(c, "drop schema litebrisk_e cascade");
}
