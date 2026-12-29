//! Answers in progress for saved conversations. They belong to the server, so closing the
//! page does not lose them. The browser only watches.
use crate::{ApiResult, AppError, db};
use axum::http::StatusCode;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{Notify, mpsc};

const STOPPED: &str = "Respons dihentikan.";
const CUT: &str = "Koneksi ke model terputus sebelum jawaban selesai.";

struct Running {
    provider: String,
    stop: Notify,
    message: Mutex<Value>,
}

impl Running {
    fn apply(&self, event: &Value) {
        let mut message = self.message.lock().unwrap();
        for key in ["content", "reasoning"] {
            let Some(text) = event[key].as_str() else {
                continue;
            };
            match event["type"].as_str() {
                Some("delta") => {
                    if let Value::String(all) = &mut message[key] {
                        all.push_str(text);
                    }
                }
                Some("done") => message[key] = json!(text),
                _ => {}
            }
        }
        if event["type"] == "error" {
            message["error"] = event["message"]
                .as_str()
                .unwrap_or("Permintaan gagal.")
                .into();
        }
        if event["metrics"].is_object() {
            message["metrics"] = event["metrics"].clone();
        }
    }
}

#[derive(Default)]
pub struct Answers(Mutex<HashMap<String, Arc<Running>>>);

/// One conversation has at most one answer in progress.
pub struct Ticket {
    answers: Arc<Answers>,
    id: String,
    running: Arc<Running>,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        self.answers.0.lock().unwrap().remove(&self.id);
    }
}

impl Answers {
    pub fn begin(self: &Arc<Self>, id: &str, provider: &str, model: &str) -> ApiResult<Ticket> {
        let mut all = self.0.lock().unwrap();
        if all.contains_key(id) {
            return Err(busy());
        }
        let running = Arc::new(Running {
            provider: provider.into(),
            stop: Notify::new(),
            message: Mutex::new(
                json!({"role":"assistant","content":"","reasoning":"","model":model}),
            ),
        });
        all.insert(id.into(), running.clone());
        Ok(Ticket {
            answers: self.clone(),
            id: id.into(),
            running,
        })
    }

    /// The answer so far, or null.
    pub fn current(&self, id: &str) -> Value {
        let running = self.0.lock().unwrap().get(id).cloned();
        running.map_or(Value::Null, |r| r.message.lock().unwrap().clone())
    }

    pub fn is_running(&self, id: &str) -> bool {
        self.0.lock().unwrap().contains_key(id)
    }

    pub fn uses(&self, provider: &str) -> bool {
        self.0
            .lock()
            .unwrap()
            .values()
            .any(|r| r.provider == provider)
    }

    pub fn stop(&self, id: &str) -> bool {
        let running = self.0.lock().unwrap().get(id).cloned();
        running.inspect(|r| r.stop.notify_one()).is_some()
    }

    /// Keeps what was written so far when the dashboard closes.
    pub fn stop_all(&self) {
        for running in self.0.lock().unwrap().values() {
            running.stop.notify_one();
        }
    }

    pub async fn finished(&self) {
        for _ in 0..30 {
            if self.0.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

pub fn busy() -> AppError {
    AppError(
        StatusCode::CONFLICT,
        "Model masih menjawab di percakapan ini. Tunggu selesai atau hentikan dulu.".into(),
    )
}

/// Adds the answer unless the last question was replaced or already has one.
fn save(db: &db::Db, id: &str, message: Value) -> rusqlite::Result<()> {
    db.transaction(|conn| {
        let stored: Option<String> = conn
            .query_row(
                "SELECT messages FROM conversations WHERE id=?1",
                [id],
                |r| r.get(0),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                e => Err(e),
            })?;
        let Some(Ok(mut messages)) = stored.map(|m| serde_json::from_str::<Vec<Value>>(&m)) else {
            return Ok(());
        };
        if messages.last().is_none_or(|m| m["role"] != "user") {
            return Ok(());
        }
        messages.push(message);
        conn.execute(
            "UPDATE conversations SET messages=?1,updated_at=?2 WHERE id=?3",
            rusqlite::params![json!(messages).to_string(), db::now(), id],
        )?;
        Ok(())
    })
}

/// Follows the model until the end and stores the answer before the browser hears about it.
pub async fn follow(
    ticket: Ticket,
    db: &db::Db,
    mut events: mpsc::Receiver<Value>,
    browser: &mpsc::UnboundedSender<Value>,
) {
    let last = loop {
        let event = tokio::select! {
            biased;
            _ = ticket.running.stop.notified() => json!({"type":"error","message":STOPPED}),
            event = events.recv() => event.unwrap_or_else(|| json!({"type":"error","message":CUT})),
        };
        ticket.running.apply(&event);
        if event["type"] == "done" || event["type"] == "error" {
            break event;
        }
        // Nobody may be watching.
        let _ = browser.send(event);
    };
    // Dropping the receiver cancels the request to the model.
    drop(events);
    let message = ticket.running.message.lock().unwrap().clone();
    if let Err(e) = save(db, &ticket.id, message) {
        tracing::error!("Jawaban tidak tersimpan: {e}");
    }
    drop(ticket);
    let _ = browser.send(last);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conversation(messages: Value) -> db::Db {
        let db = db::Db::open(std::path::Path::new(":memory:")).unwrap();
        db.exec(
            "INSERT INTO conversations(id,title,messages) VALUES('c','t',?1)",
            [messages.to_string()],
        )
        .unwrap();
        db
    }
    fn messages(db: &db::Db) -> Vec<Value> {
        let row = db
            .query_one("SELECT messages FROM conversations", [])
            .unwrap()
            .unwrap();
        serde_json::from_str(row["messages"].as_str().unwrap()).unwrap()
    }

    #[tokio::test]
    async fn an_answer_is_saved_without_a_browser() {
        let db = conversation(json!([{"role":"user","content":"hi"}]));
        let answers = Arc::new(Answers::default());
        let ticket = answers.begin("c", "gcp-vm-a", "demo").unwrap();
        assert!(answers.begin("c", "gcp-vm-a", "demo").is_err());
        assert!(answers.uses("gcp-vm-a") && !answers.uses("gcp-vm-b"));
        let (tx, rx) = mpsc::channel(8);
        let (browser, watching) = mpsc::unbounded_channel();
        drop(watching);
        for event in [
            json!({"type":"delta","content":"He","reasoning":"r"}),
            json!({"type":"delta","content":"llo","reasoning":""}),
            json!({"type":"done","content":"Hello","reasoning":"r","metrics":{"status":"ok"}}),
        ] {
            tx.send(event).await.unwrap();
        }
        follow(ticket, &db, rx, &browser).await;
        assert!(answers.current("c").is_null());
        assert_eq!(
            messages(&db)[1],
            json!({"role":"assistant","content":"Hello","reasoning":"r","model":"demo","metrics":{"status":"ok"}})
        );
    }

    #[tokio::test]
    async fn stopping_keeps_the_text_so_far() {
        let db = conversation(json!([{"role":"user","content":"hi"}]));
        let answers = Arc::new(Answers::default());
        let ticket = answers.begin("c", "p", "demo").unwrap();
        let (tx, rx) = mpsc::channel(8);
        let (browser, mut watching) = mpsc::unbounded_channel();
        tx.send(json!({"type":"delta","content":"part","reasoning":""}))
            .await
            .unwrap();
        let stop = async {
            watching.recv().await.unwrap();
            assert_eq!(answers.current("c")["content"], "part");
            assert!(answers.stop("c") && !answers.stop("other"));
        };
        tokio::join!(follow(ticket, &db, rx, &browser), stop);
        assert!(tx.is_closed());
        let saved = messages(&db);
        assert_eq!(
            (&saved[1]["content"], &saved[1]["error"]),
            (&json!("part"), &json!(STOPPED))
        );
        // A finished conversation does not get a second answer.
        save(&db, "c", json!({"role":"assistant"})).unwrap();
        assert_eq!(messages(&db).len(), 2);
    }
}
