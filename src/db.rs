//! SQLite: percakapan, provider, dan setting. Tabel metrik, arena, dan batch dari rilis lama dibiarkan apa adanya.

use rusqlite::{
    Connection, Params,
    types::{Value as SqlValue, ValueRef},
};
use serde_json::{Map, Value};
use std::{path::Path, sync::Mutex};

const SCHEMA: &str = r#"
PRAGMA journal_mode=WAL;
PRAGMA secure_delete=ON;

CREATE TABLE IF NOT EXISTS sessions (
  token_hash TEXT PRIMARY KEY,
  expires_at REAL NOT NULL
);

CREATE TABLE IF NOT EXISTS settings (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS providers (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  base_url TEXT NOT NULL,
  api_key TEXT DEFAULT '',
  api_key_env TEXT DEFAULT '',
  models TEXT DEFAULT '',
  enabled INTEGER DEFAULT 1,
  use_stream_usage INTEGER DEFAULT 1,
  extra_headers TEXT DEFAULT '{}',
  builtin INTEGER DEFAULT 0,
  created_at REAL
);

CREATE TABLE IF NOT EXISTS conversations (
  id TEXT PRIMARY KEY,
  title TEXT NOT NULL,
  provider_id TEXT,
  model TEXT,
  params TEXT DEFAULT '{}',
  messages TEXT DEFAULT '[]',
  pinned INTEGER DEFAULT 0,
  created_at REAL,
  updated_at REAL
);
"#;

pub struct Db(Mutex<Connection>);

pub fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn new_id() -> String {
    hex::encode(rand::random::<[u8; 8]>())
}

fn row_to_json(row: &rusqlite::Row, names: &[String]) -> rusqlite::Result<Value> {
    let mut m = Map::with_capacity(names.len());
    for (i, name) in names.iter().enumerate() {
        let v = match row.get_ref(i)? {
            ValueRef::Null => Value::Null,
            ValueRef::Integer(x) => Value::from(x),
            ValueRef::Real(x) => serde_json::Number::from_f64(x)
                .map(Value::Number)
                .unwrap_or(Value::Null),
            ValueRef::Text(t) => Value::String(String::from_utf8_lossy(t).into_owned()),
            ValueRef::Blob(_) => Value::Null,
        };
        m.insert(name.clone(), v);
    }
    Ok(Value::Object(m))
}

/// Chats are stored as plain text, so only the owner of the process may read the files.
/// SQLite gives its log files the mode of the main file.
#[cfg(unix)]
fn keep_private(path: &Path) {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let _ = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path);
    for suffix in ["", "-wal", "-shm"] {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        match std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                tracing::warn!("Izin file database tidak bisa diubah: {e}");
            }
            _ => {}
        }
    }
}

fn truncate_wal(conn: &Connection) {
    if let Err(e) = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)") {
        tracing::warn!("Gagal membersihkan log database: {e}");
    }
}

impl Db {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        #[cfg(unix)]
        if path != Path::new(":memory:") {
            keep_private(path);
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(30))?;
        conn.execute_batch(SCHEMA)?;
        Ok(Db(Mutex::new(conn)))
    }

    /// Jalankan SELECT, hasil berupa array objek JSON.
    pub fn query<P: Params>(&self, sql: &str, params: P) -> rusqlite::Result<Vec<Value>> {
        rows(&self.0.lock().unwrap(), sql, params)
    }

    pub fn query_one<P: Params>(&self, sql: &str, params: P) -> rusqlite::Result<Option<Value>> {
        Ok(self.query(sql, params)?.into_iter().next())
    }

    pub fn exec<P: Params>(&self, sql: &str, params: P) -> rusqlite::Result<usize> {
        let conn = self.0.lock().unwrap();
        let count = conn.execute(sql, params)?;
        if count > 0 && sql.trim_start().starts_with("DELETE") {
            truncate_wal(&conn);
        }
        Ok(count)
    }

    /// Everything in `work` is stored together, or nothing is.
    pub fn transaction<T, E: From<rusqlite::Error>>(
        &self,
        work: impl FnOnce(&Connection) -> Result<T, E>,
    ) -> Result<T, E> {
        let mut conn = self.0.lock().unwrap();
        let tx = conn.transaction()?;
        let result = work(&tx)?;
        tx.commit()?;
        Ok(result)
    }

    /// secure_delete clears the main file. Older copies can remain in the write-ahead log.
    pub fn forget_overwritten(&self) {
        truncate_wal(&self.0.lock().unwrap());
    }

    /// Databases from before secure_delete can hold deleted rows in free space.
    /// Rebuild the file once. A failure is retried on the next start.
    pub fn scrub_once(&self) -> rusqlite::Result<()> {
        let conn = self.0.lock().unwrap();
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version < 1 {
            conn.execute_batch("VACUUM; PRAGMA user_version=1;")?;
        }
        truncate_wal(&conn);
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> Option<Value> {
        self.query_one("SELECT value FROM settings WHERE key=?1", [key])
            .ok()
            .flatten()
            .and_then(|r| r.get("value").and_then(|v| v.as_str()).map(String::from))
            .and_then(|s| serde_json::from_str(&s).ok())
    }

    pub fn set_setting(&self, key: &str, value: &Value) -> rusqlite::Result<()> {
        self.exec(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) \
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            rusqlite::params![key, value.to_string()],
        )?;
        Ok(())
    }
}

/// What happened to one record of a backup.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    Added,
    Kept,
    Invalid,
}

/// Adds a row unless one with the same identity exists. Columns that this release does not
/// know are ignored, and missing ones get their default.
pub fn rows<P: Params>(conn: &Connection, sql: &str, params: P) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = conn.prepare_cached(sql)?;
    let names: Vec<String> = stmt.column_names().map(str::to_owned).collect();
    let rows = stmt.query_map(params, |r| row_to_json(r, &names))?;
    rows.collect()
}

pub fn insert_missing(conn: &Connection, table: &str, row: &Value) -> rusqlite::Result<Outcome> {
    let mut stmt = conn.prepare_cached("SELECT name FROM pragma_table_info(?1)")?;
    let names: Vec<String> = stmt
        .query_map([table], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let mut columns = Vec::new();
    let mut values = Vec::new();
    for name in names {
        values.push(match &row[&name] {
            Value::String(s) => SqlValue::Text(s.clone()),
            Value::Number(n) => n
                .as_i64()
                .map(SqlValue::Integer)
                .unwrap_or_else(|| SqlValue::Real(n.as_f64().unwrap_or_default())),
            _ => continue,
        });
        columns.push(name);
    }
    let marks = vec!["?"; columns.len()].join(",");
    let sql = format!(
        "INSERT OR IGNORE INTO {table}({}) VALUES({marks})",
        columns.join(",")
    );
    let count = conn
        .prepare_cached(&sql)?
        .execute(rusqlite::params_from_iter(values))?;
    Ok(if count > 0 {
        Outcome::Added
    } else {
        Outcome::Kept
    })
}

/// Ubah kolom TEXT berisi JSON menjadi nilai JSON asli (untuk respons API).
pub fn parse_json_fields(v: &mut Value, fields: &[&str]) {
    if let Some(obj) = v.as_object_mut() {
        for f in fields {
            if let Some(Value::String(s)) = obj.get(*f)
                && let Ok(parsed) = serde_json::from_str::<Value>(s)
            {
                obj.insert((*f).to_string(), parsed);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on_disk(folder: &Path, needle: &str) -> bool {
        std::fs::read_dir(folder).unwrap().any(|f| {
            let bytes = std::fs::read(f.unwrap().path()).unwrap();
            bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
        })
    }

    #[test]
    fn deleted_text_leaves_the_database_files() {
        let folder = std::env::temp_dir().join(format!("llm-db-{}", new_id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("dashboard.db");
        let insert = "INSERT INTO conversations(id,title,messages) VALUES(?1,'t',?2)";
        // A database from an older release keeps deleted rows in free space.
        {
            let db = Db::open(&path).unwrap();
            db.0.lock()
                .unwrap()
                .execute_batch("PRAGMA secure_delete=OFF")
                .unwrap();
            db.exec(insert, ["old", &"legacy-private ".repeat(2000)])
                .unwrap();
            db.exec("DELETE FROM conversations WHERE id='old'", [])
                .unwrap();
            assert!(on_disk(&folder, "legacy-private"));
        }
        let db = Db::open(&path).unwrap();
        db.scrub_once().unwrap();
        assert!(!on_disk(&folder, "legacy-private"));
        db.exec(insert, ["new", &"fresh-private ".repeat(2000)])
            .unwrap();
        assert!(on_disk(&folder, "fresh-private"));
        db.exec("DELETE FROM conversations WHERE id='new'", [])
            .unwrap();
        assert!(!on_disk(&folder, "fresh-private"));
        drop(db);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn database_files_are_private_also_after_an_update() {
        use std::os::unix::fs::PermissionsExt;
        let folder = std::env::temp_dir().join(format!("llm-db-{}", new_id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("dashboard.db");
        // An older release left the file readable for everyone.
        std::fs::write(&path, "").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let db = Db::open(&path).unwrap();
        db.set_setting("a", &Value::Null).unwrap();
        let files: Vec<_> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|f| f.unwrap())
            .collect();
        assert!(files.len() > 1);
        for file in files {
            assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        }
        drop(db);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
