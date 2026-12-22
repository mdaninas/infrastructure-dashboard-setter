//! SQLite: percakapan, run (metrik), provider, test suite, arena vote, setting.

use rusqlite::{Connection, Params, types::ValueRef};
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

CREATE TABLE IF NOT EXISTS runs (
  id TEXT PRIMARY KEY,
  created_at REAL,
  provider_id TEXT,
  provider_name TEXT,
  model TEXT,
  mode TEXT,
  status TEXT,
  error TEXT,
  ttft_ms REAL,
  latency_ms REAL,
  prompt_tokens INTEGER,
  completion_tokens INTEGER,
  tokens_per_sec REAL,
  usage_estimated INTEGER DEFAULT 0,
  finish_reason TEXT,
  params TEXT DEFAULT '{}',
  ref_id TEXT
);
CREATE INDEX IF NOT EXISTS idx_runs_created ON runs(created_at);
CREATE INDEX IF NOT EXISTS idx_runs_model ON runs(model);

CREATE TABLE IF NOT EXISTS arena_votes (
  id TEXT PRIMARY KEY,
  created_at REAL,
  prompt TEXT,
  contenders TEXT,
  winner TEXT
);

CREATE TABLE IF NOT EXISTS suites (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  description TEXT DEFAULT '',
  cases TEXT DEFAULT '[]',
  created_at REAL,
  updated_at REAL
);

CREATE TABLE IF NOT EXISTS batch_runs (
  id TEXT PRIMARY KEY,
  created_at REAL,
  finished_at REAL,
  suite_id TEXT,
  suite_name TEXT,
  targets TEXT,
  params TEXT,
  status TEXT,
  total INTEGER,
  completed INTEGER DEFAULT 0
);

CREATE TABLE IF NOT EXISTS batch_results (
  id TEXT PRIMARY KEY,
  batch_id TEXT,
  case_index INTEGER,
  provider_id TEXT,
  provider_name TEXT,
  model TEXT,
  prompt TEXT,
  expected TEXT,
  check_type TEXT,
  output TEXT,
  reasoning TEXT,
  passed INTEGER,
  rating INTEGER,
  run_id TEXT,
  ttft_ms REAL,
  latency_ms REAL,
  completion_tokens INTEGER,
  tokens_per_sec REAL,
  status TEXT,
  error TEXT
);
CREATE INDEX IF NOT EXISTS idx_batch_results_batch ON batch_results(batch_id);
CREATE TRIGGER IF NOT EXISTS delete_batch_results AFTER DELETE ON batch_runs
BEGIN
  DELETE FROM batch_results WHERE batch_id = OLD.id;
END;
CREATE TRIGGER IF NOT EXISTS count_batch_result AFTER INSERT ON batch_results
BEGIN
  UPDATE batch_runs SET completed = completed + 1 WHERE id = NEW.batch_id;
END;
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

fn truncate_wal(conn: &Connection) {
    if let Err(e) = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)") {
        tracing::warn!("Gagal membersihkan log database: {e}");
    }
}

impl Db {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(30))?;
        conn.execute_batch(SCHEMA)?;
        Ok(Db(Mutex::new(conn)))
    }

    /// Jalankan SELECT, hasil berupa array objek JSON.
    pub fn query<P: Params>(&self, sql: &str, params: P) -> rusqlite::Result<Vec<Value>> {
        let conn = self.0.lock().unwrap();
        let mut stmt = conn.prepare_cached(sql)?;
        let names: Vec<String> = stmt.column_names().map(str::to_owned).collect();
        let rows = stmt.query_map(params, |r| row_to_json(r, &names))?;
        rows.collect()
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

/// Ubah kolom TEXT berisi JSON menjadi nilai JSON asli (untuk respons API).
pub fn parse_json_fields(v: &mut Value, fields: &[&str]) {
    if let Some(obj) = v.as_object_mut() {
        for f in fields {
            if let Some(Value::String(s)) = obj.get(*f) {
                if let Ok(parsed) = serde_json::from_str::<Value>(s) {
                    obj.insert((*f).to_string(), parsed);
                }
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
            db.0.lock().unwrap().execute_batch("PRAGMA secure_delete=OFF").unwrap();
            db.exec(insert, ["old", &"legacy-private ".repeat(2000)]).unwrap();
            db.exec("DELETE FROM conversations WHERE id='old'", []).unwrap();
            assert!(on_disk(&folder, "legacy-private"));
        }
        let db = Db::open(&path).unwrap();
        db.scrub_once().unwrap();
        assert!(!on_disk(&folder, "legacy-private"));
        db.exec(insert, ["new", &"fresh-private ".repeat(2000)]).unwrap();
        assert!(on_disk(&folder, "fresh-private"));
        db.exec("DELETE FROM conversations WHERE id='new'", []).unwrap();
        assert!(!on_disk(&folder, "fresh-private"));
        drop(db);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
