use super::*;
use rusqlite::params;

#[derive(Default, Deserialize)]
pub(super) struct Conversation {
    title: Option<String>,
    provider_id: Option<String>,
    model: Option<String>,
    params: Option<Value>,
    messages: Option<Vec<Value>>,
    pinned: Option<bool>,
}

impl Conversation {
    pub(super) fn validate(&self) -> ApiResult<()> {
        if self.title.as_ref().is_some_and(|s| s.trim().is_empty()) {
            return Err(bad("Judul percakapan wajib diisi"));
        }
        if let Some(v) = &self.params {
            check_params(v)?;
        }
        if let Some(items) = &self.messages {
            if items.iter().any(|m| {
                !m["role"].is_string() || !(m["content"].is_string() || m["content"].is_array())
            }) {
                return Err(bad("Setiap pesan memerlukan role dan content"));
            }
        }
        Ok(())
    }
}

fn unpack(mut row: Value) -> Value {
    db::parse_json_fields(&mut row, &["params", "messages"]);
    row["pinned"] = json!(row["pinned"].as_i64().unwrap_or(0) != 0);
    row
}

#[derive(Deserialize)]
pub(super) struct Scope {
    vm: Option<String>,
}

type Target = (String, String);

impl Scope {
    pub(super) async fn target(&self, st: &Shared, sending: bool) -> ApiResult<Option<Target>> {
        match &self.vm {
            Some(id) => crate::compute::chat_target(st, id, sending).await.map(Some),
            None => Ok(None),
        }
    }
}

pub(super) fn check_binding(
    target: Option<&Target>,
    provider: Option<&str>,
    model: Option<&str>,
) -> ApiResult<()> {
    let valid = match target {
        Some((p, m)) => provider.is_none_or(|v| v == p) && model.is_none_or(|v| v == m),
        None => !provider.is_some_and(|v| v.starts_with("gcp-vm-")),
    };
    if !valid {
        return Err(bad(
            "Percakapan dan model harus sesuai dengan VM yang dipilih.",
        ));
    }
    Ok(())
}

fn bind(body: &mut Conversation, target: Option<&Target>) -> ApiResult<()> {
    body.validate()?;
    check_binding(target, body.provider_id.as_deref(), body.model.as_deref())?;
    if let Some((p, m)) = target {
        body.provider_id = Some(p.clone());
        body.model = Some(m.clone());
    }
    Ok(())
}

// Managed provider IDs already contain the immutable deployment ID, including
// conversations created before per-VM history was introduced.
const FILTER: &str =
    "((?1 IS NULL AND COALESCE(provider_id,'') NOT GLOB 'gcp-vm-*') OR provider_id=?1)";

pub(super) async fn list(State(st): State<Shared>, Query(scope): Query<Scope>) -> Reply {
    let target = scope.target(&st, false).await?;
    let rows = st.db.query(
        &format!(
            "SELECT id,title,provider_id,model,pinned,created_at,updated_at FROM conversations
         WHERE {FILTER} ORDER BY pinned DESC,updated_at DESC"
        ),
        [target.map(|t| t.0)],
    )?;
    Ok(Json(Value::Array(rows.into_iter().map(unpack).collect())))
}

pub(super) async fn detail(
    State(st): State<Shared>,
    Query(scope): Query<Scope>,
    Path(id): Path<String>,
) -> Reply {
    let target = scope.target(&st, false).await?;
    // Read before the row. An answer that ends in between is then in the messages.
    let answering = st.answers.current(&id);
    let row = st
        .db
        .query_one(
            &format!("SELECT * FROM conversations WHERE {FILTER} AND id=?2"),
            params![target.map(|t| t.0), id],
        )?
        .ok_or_else(|| not_found("Percakapan tidak ditemukan"))?;
    let mut row = unpack(row);
    let last = row["messages"].as_array().and_then(|m| m.last());
    if !answering.is_null() && last.is_some_and(|m| m["role"] == "user") {
        row["answering"] = answering;
    }
    Ok(Json(row))
}

async fn check_exists(st: &Shared, scope: &Scope, id: &str) -> ApiResult<()> {
    let target = scope.target(st, false).await?;
    st.db
        .query_one(
            &format!("SELECT 1 FROM conversations WHERE {FILTER} AND id=?2"),
            params![target.map(|t| t.0), id],
        )?
        .map(|_| ())
        .ok_or_else(|| not_found("Percakapan tidak ditemukan"))
}

/// The answer in progress without the rest of the conversation, which can hold images.
pub(super) async fn answer(
    State(st): State<Shared>,
    Query(scope): Query<Scope>,
    Path(id): Path<String>,
) -> Reply {
    check_exists(&st, &scope, &id).await?;
    Ok(Json(json!({"answering":st.answers.current(&id)})))
}

pub(super) async fn stop(
    State(st): State<Shared>,
    Query(scope): Query<Scope>,
    Path(id): Path<String>,
) -> Reply {
    check_exists(&st, &scope, &id).await?;
    Ok(Json(json!({"stopped":st.answers.stop(&id)})))
}

pub(super) async fn create(
    State(st): State<Shared>,
    Query(scope): Query<Scope>,
    Json(mut body): Json<Conversation>,
) -> Reply {
    let target = scope.target(&st, true).await?;
    bind(&mut body, target.as_ref())?;
    let id = db::new_id();
    let row = st.db.query_one(
        "INSERT INTO conversations (id,title,provider_id,model,params,messages,pinned,created_at,updated_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?8) RETURNING *",
        params![id, body.title.as_deref().unwrap_or("Percakapan baru"), body.provider_id, body.model,
                body.params.unwrap_or_else(empty_object).to_string(),
                json!(body.messages.unwrap_or_default()).to_string(), body.pinned.unwrap_or(false), db::now()])?
        .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
    let mut row = unpack(row);
    row.as_object_mut().map(|r| r.remove("messages"));
    Ok(Json(row))
}

/// The part of a saved conversation that changed. The rest stays on the server, so
/// earlier photos are not uploaded again.
#[derive(Deserialize)]
pub(super) struct Turn {
    /// Stored messages to keep. Later ones are replaced.
    keep: usize,
    #[serde(default)]
    pub(super) add: Vec<Value>,
    /// For models that answer each question on its own.
    #[serde(default)]
    last_only: bool,
}

/// Stores the turn and returns the messages to send to the model.
pub(super) fn take_turn(
    db: &db::Db,
    id: &str,
    provider: &str,
    model: &str,
    params: &Value,
    turn: Turn,
) -> ApiResult<Vec<Value>> {
    let messages = db.transaction(|conn| {
        let stored: String = conn
            .query_row("SELECT messages FROM conversations WHERE id=?1", [id], |r| r.get(0))
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => not_found("Percakapan tidak ditemukan"),
                e => e.into(),
            })?;
        let mut messages: Vec<Value> = serde_json::from_str(&stored)
            .map_err(|_| bad("Percakapan tersimpan tidak dapat dibaca."))?;
        if turn.keep > messages.len() {
            return Err(AppError(
                StatusCode::CONFLICT,
                "Percakapan ini berubah di tab lain. Muat ulang halaman.".into(),
            ));
        }
        messages.truncate(turn.keep);
        messages.extend(turn.add);
        if messages.last().is_none_or(|m| m["role"] != "user") {
            return Err(bad("Pesan terakhir harus dari pengguna."));
        }
        conn.execute(
            "UPDATE conversations SET messages=?1,provider_id=?2,model=?3,params=?4,updated_at=?5 WHERE id=?6",
            params![json!(messages).to_string(), provider, model, params.to_string(), db::now(), id],
        )?;
        Ok(messages)
    })?;
    Ok(prompt(messages, params, turn.last_only))
}

fn has_text(content: &Value) -> bool {
    match content {
        Value::Array(parts) => parts.iter().any(|p| p["type"] == "text" && p["text"].as_str().is_some_and(|t| !t.is_empty())),
        content => content.as_str().is_some_and(|t| !t.is_empty()),
    }
}

/// What the model reads: no metrics, reasoning, or answers that failed before any text.
fn prompt(mut messages: Vec<Value>, params: &Value, last_only: bool) -> Vec<Value> {
    if last_only {
        messages.drain(..messages.len() - 1);
    }
    let system = params["system"].as_str().filter(|s| !s.is_empty());
    system
        .map(|text| json!({"role":"system","content":text}))
        .into_iter()
        .chain(messages.into_iter().filter_map(|mut m| {
            let used = m["role"] == "user" || (m["role"] == "assistant" && has_text(&m["content"]));
            used.then(|| json!({"role":m["role"].take(),"content":m["content"].take()}))
        }))
        .collect()
}

pub(super) async fn update(
    State(st): State<Shared>,
    Query(scope): Query<Scope>,
    Path(id): Path<String>,
    Json(mut body): Json<Conversation>,
) -> Reply {
    let target = scope.target(&st, false).await?;
    bind(&mut body, target.as_ref())?;
    if body.messages.is_some() && st.answers.is_running(&id) {
        return Err(crate::answers::busy());
    }
    let with_messages = body.messages.is_some();
    let row = st.db.query_one(
        &format!("UPDATE conversations SET title=COALESCE(?3,title),provider_id=COALESCE(?4,provider_id),
         model=COALESCE(?5,model),params=COALESCE(?6,params),messages=COALESCE(?7,messages),
         pinned=COALESCE(?8,pinned),updated_at=?9 WHERE {FILTER} AND id=?2 RETURNING *"),
        params![target.map(|t|t.0),id,body.title,body.provider_id,body.model,body.params.map(|v| v.to_string()),
                body.messages.map(|v| json!(v).to_string()),body.pinned,db::now()])?
        .ok_or_else(|| not_found("Percakapan tidak ditemukan"))?;
    let mut row = unpack(row);
    if !with_messages {
        // Photos can make them large, and the browser already has them.
        row.as_object_mut().map(|r| r.remove("messages"));
    }
    Ok(Json(row))
}

pub(super) async fn delete(
    State(st): State<Shared>,
    Query(scope): Query<Scope>,
    Path(id): Path<String>,
) -> Reply {
    let target = scope.target(&st, false).await?;
    let count = st.db.exec(
        &format!("DELETE FROM conversations WHERE {FILTER} AND id=?2"),
        params![target.map(|t| t.0), id],
    )?;
    if count > 0 {
        st.answers.stop(&id);
    }
    deleted(count, "Percakapan")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(keep: usize, add: Value) -> Turn {
        serde_json::from_value(json!({"keep":keep,"add":add})).unwrap()
    }

    #[test]
    fn a_turn_changes_only_the_end_of_a_conversation() {
        let db = db::Db::open(std::path::Path::new(":memory:")).unwrap();
        let photo = json!([{"type":"image_url","image_url":{"url":"data:image/png;base64,AA"}}]);
        let stored = json!([
            {"role":"user","content":photo},
            {"role":"assistant","content":"one","reasoning":"r","metrics":{"status":"ok"}},
            {"role":"user","content":"again"},
            {"role":"assistant","content":"","error":"failed"},
        ]);
        db.exec("INSERT INTO conversations(id,title,messages) VALUES('c','t',?1)", [stored.to_string()]).unwrap();
        let params = json!({"system":"short"});
        let next = json!({"role":"user","content":"next"});
        let sent = take_turn(&db, "c", "p", "m", &params, turn(4, json!([next]))).unwrap();
        assert_eq!(json!(sent), json!([
            {"role":"system","content":"short"}, {"role":"user","content":photo},
            {"role":"assistant","content":"one"}, {"role":"user","content":"again"}, next,
        ]));
        // Editing the second question drops everything after it.
        let edited = json!({"role":"user","content":"edited"});
        let sent = take_turn(&db, "c", "p2", "m2", &json!({}), turn(2, json!([edited]))).unwrap();
        assert_eq!(sent.len(), 3);
        let row = unpack(db.query_one("SELECT * FROM conversations", []).unwrap().unwrap());
        assert_eq!(row["messages"], json!([stored[0], stored[1], edited]));
        assert_eq!((&row["provider_id"], &row["model"], &row["params"]), (&json!("p2"), &json!("m2"), &json!({})));
        // A refused turn changes nothing.
        assert_eq!(take_turn(&db, "c", "p", "m", &params, turn(9, json!([next]))).unwrap_err().0, StatusCode::CONFLICT);
        assert!(take_turn(&db, "c", "p", "m", &params, turn(2, json!([]))).is_err());
        assert!(take_turn(&db, "missing", "p", "m", &params, turn(0, json!([next]))).is_err());
        assert_eq!(unpack(db.query_one("SELECT * FROM conversations", []).unwrap().unwrap()), row);
        let last = Turn { last_only: true, ..turn(3, json!([])) };
        assert_eq!(take_turn(&db, "c", "p", "m", &json!({}), last).unwrap(), [edited]);
    }

    #[test]
    fn same_model_on_two_vms_has_disjoint_histories() {
        let db = db::Db::open(std::path::Path::new(":memory:")).unwrap();
        for (id, p) in [("a", "gcp-vm-a"), ("b", "gcp-vm-b"), ("other", "provider")] {
            db.exec(
                "INSERT INTO conversations(id,title,model,provider_id) VALUES(?1,'test','same',?2)",
                [id, p],
            )
            .unwrap();
        }
        for (scope, id) in [
            (Some("gcp-vm-a"), "a"),
            (Some("gcp-vm-b"), "b"),
            (None, "other"),
        ] {
            let rows = db
                .query(
                    &format!("SELECT id FROM conversations WHERE {FILTER}"),
                    [scope],
                )
                .unwrap();
            assert_eq!(rows, vec![json!({"id":id})]);
        }
        assert_eq!(
            db.exec(
                &format!("DELETE FROM conversations WHERE {FILTER} AND id=?2"),
                ["gcp-vm-b", "a"]
            )
            .unwrap(),
            0
        );
        let target = ("gcp-vm-a".into(), "same".into());
        let mut body = Conversation::default();
        bind(&mut body, Some(&target)).unwrap();
        assert_eq!(body.model.as_deref(), Some("same"));
        assert!(bind(&mut body, None).is_err());
        assert!(check_binding(Some(&target), Some("gcp-vm-b"), None).is_err());
        assert!(check_binding(Some(&target), None, Some("other")).is_err());
    }
}
