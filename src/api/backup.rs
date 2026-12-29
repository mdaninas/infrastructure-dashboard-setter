//! One encrypted file with the chats, providers and deployment records of this dashboard.
//! Restoring only adds what is missing. Nothing in this dashboard is overwritten.

use super::*;
use crate::{cloud_run, compute, db::Outcome, hf_hub};
use aws_lc_rs::{aead, pbkdf2};
use axum::body::Bytes;
use rusqlite::Connection;
use std::num::NonZeroU32;

/// File layout: MAGIC, salt, nonce, then the sealed JSON. The last digits are the version.
const MAGIC: &[u8] = b"LMVBAK01";
const SALT: usize = 16;
const HEAD: usize = MAGIC.len() + SALT + aead::NONCE_LEN;
const ROUNDS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();
/// A file above the upload limit could never be restored, so it is not created either.
pub(super) const LIMIT: usize = 256 * 1024 * 1024;
const SHORT: &str = "Password cadangan minimal 12 karakter.";

#[derive(Deserialize)]
pub(super) struct Password {
    password: String,
}

/// The backup holds every key, so a session alone cannot create one.
#[derive(Deserialize)]
pub(super) struct Create {
    password: String,
    login_password: Option<String>,
}

fn cipher(password: &str, salt: &[u8]) -> aead::LessSafeKey {
    let mut key = [0; 32];
    let algorithm = pbkdf2::PBKDF2_HMAC_SHA256;
    pbkdf2::derive(algorithm, ROUNDS, salt, password.as_bytes(), &mut key);
    aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, &key).expect("32 byte key"))
}

fn seal(password: &str, mut data: Vec<u8>) -> ApiResult<Vec<u8>> {
    let salt = rand::random::<[u8; SALT]>();
    let nonce = rand::random::<[u8; aead::NONCE_LEN]>();
    cipher(password, &salt)
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(MAGIC),
            &mut data,
        )
        .map_err(|_| bad("Gagal mengenkripsi cadangan."))?;
    Ok([MAGIC, &salt, &nonce, &data].concat())
}

fn open(password: &str, file: &[u8]) -> ApiResult<Vec<u8>> {
    if file.len() < HEAD || !file.starts_with(&MAGIC[..6]) {
        return Err(bad("File ini bukan cadangan dashboard."));
    }
    if !file.starts_with(MAGIC) {
        return Err(bad(
            "Cadangan ini dibuat dashboard versi lebih baru. Perbarui dashboard ini lalu coba lagi.",
        ));
    }
    let (head, sealed) = file.split_at(HEAD);
    let (salt, nonce) = head[MAGIC.len()..].split_at(SALT);
    let nonce = aead::Nonce::try_assume_unique_for_key(nonce).expect("12 byte nonce");
    let mut data = sealed.to_vec();
    let size = cipher(password, salt)
        .open_in_place(nonce, aead::Aad::from(MAGIC), &mut data)
        .map_err(|_| bad("Password salah atau file cadangan rusak."))?
        .len();
    data.truncate(size);
    Ok(data)
}

/// Provider keys are included in readable form because every dashboard has its own secret.
/// The Google sign-in is left out. It belongs to the address of this dashboard.
fn collect(st: &Shared) -> ApiResult<Value> {
    let mut providers = providers::list(st)?;
    // Built-in entries exist everywhere. Only their keys are worth keeping.
    providers.retain(|p| !p.is_managed() && !(p.builtin && p.api_key.is_empty()));
    let rows = |sql| st.db.query(sql, []);
    Ok(json!({
        "created_at": db::now(),
        "conversations": rows("SELECT * FROM conversations ORDER BY created_at")?,
        "providers": providers,
        // Without a uid, Google Cloud never confirmed that the machine exists.
        "vm_models": rows("SELECT * FROM vm_models WHERE uid!='' ORDER BY created_at")?,
        "cloud_models": rows("SELECT * FROM cloud_models WHERE uid!='' ORDER BY created_at")?,
        "cloud_owner": st.db.get_setting("cloud_owner"),
        "hub_token": hf_hub::saved_token(st),
    }))
}

/// Encryption and large files would block the other requests.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> ApiResult<T> + Send + 'static,
) -> ApiResult<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| bad("Cadangan gagal diproses."))?
}

pub(super) async fn create(
    State(st): State<Shared>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Create>,
) -> ApiResult<Response> {
    if body.password.chars().count() < 12 {
        return Err(bad(SHORT));
    }
    let ip = auth::client_ip(&st, addr, &headers);
    auth::confirm_password(&st, ip, body.login_password.as_deref())?;
    let file = blocking(move || {
        let data = serde_json::to_vec(&collect(&st)?).map_err(|e| bad(e.to_string()))?;
        if data.len() > LIMIT - 8192 {
            return Err(bad(
                "Data lebih dari 256 MB. Hapus percakapan bergambar yang tidak diperlukan, lalu coba lagi.",
            ));
        }
        seal(&body.password, data)
    })
    .await?;
    Ok(([(header::CONTENT_TYPE, "application/octet-stream")], file).into_response())
}

fn restore_conversation(conn: &Connection, row: &Value) -> rusqlite::Result<Outcome> {
    let mut parsed = row.clone();
    db::parse_json_fields(&mut parsed, &["params", "messages"]);
    parsed["pinned"] = json!(parsed["pinned"] == 1);
    let valid = row["id"].as_str().is_some_and(|id| !id.is_empty())
        && row["title"].is_string()
        && serde_json::from_value::<history::Conversation>(parsed)
            .is_ok_and(|c| c.validate().is_ok());
    if !valid {
        return Ok(Outcome::Invalid);
    }
    db::insert_missing(conn, "conversations", row)
}

/// Applies the same rules as the provider form.
fn restore_provider(st: &Shared, saved: providers::Provider) -> ApiResult<Outcome> {
    let same_server = |p: &providers::Provider| {
        p.base_url.trim_end_matches('/') == saved.base_url.trim_end_matches('/')
    };
    if let Some(mut current) = providers::get(st, &saved.id)? {
        // Built-in entries exist before anything is restored, and a key from another
        // dashboard cannot be read. Both only miss the key.
        if !current.api_key.is_empty() || saved.api_key.is_empty() || !same_server(&current) {
            return Ok(Outcome::Kept);
        }
        current.api_key = saved.api_key;
        current.extra_headers = saved.extra_headers;
        current.enabled = saved.enabled;
        if current.builtin {
            current.models = saved.models;
        }
        providers::save(st, &current, false)?;
        return Ok(Outcome::Added);
    }
    let input = ProviderInput {
        id: Some(saved.id),
        name: Some(saved.name),
        base_url: Some(saved.base_url),
        models: Some(saved.models),
        enabled: Some(saved.enabled),
        use_stream_usage: Some(saved.use_stream_usage),
        api_key: Some(saved.api_key),
        api_key_env: None,
        extra_headers: Some(saved.extra_headers),
    };
    match new_provider(input) {
        Ok(p) => providers::save(st, &p, true)?,
        Err(_) => return Ok(Outcome::Invalid),
    }
    Ok(Outcome::Added)
}

#[derive(Default)]
struct Count {
    added: usize,
    kept: usize,
    invalid: usize,
}

impl Count {
    fn add(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Added => self.added += 1,
            Outcome::Kept => self.kept += 1,
            Outcome::Invalid => self.invalid += 1,
        }
    }
}

/// Records of machines and services. Each module decides what it accepts.
fn restore_rows(db: &db::Db, data: &Value) -> ApiResult<[Count; 3]> {
    let rows = |name: &str| data[name].as_array().cloned().unwrap_or_default();
    db.transaction(|conn| {
        let mut counts: [Count; 3] = Default::default();
        for row in rows("conversations") {
            counts[0].add(restore_conversation(conn, &row)?);
        }
        for row in rows("vm_models") {
            counts[1].add(compute::restore(conn, row)?);
        }
        let known = cloud_run::adopt(conn, &data["cloud_owner"])?;
        for row in rows("cloud_models") {
            counts[2].add(if known {
                cloud_run::restore(conn, row)?
            } else {
                Outcome::Invalid
            });
        }
        Ok(counts)
    })
}

/// The body is one line of JSON with the password, followed by the file.
pub(super) async fn restore(State(st): State<Shared>, body: Bytes) -> Reply {
    let line = body.iter().take(4096).position(|b| *b == b'\n');
    let (first, file) = line
        .map(|end| (body.slice(..end), body.slice(end + 1..)))
        .ok_or_else(|| bad("Permintaan pemulihan tidak lengkap."))?;
    let Password { password } =
        serde_json::from_slice(&first).map_err(|_| bad("Isi password cadangan."))?;
    drop(body);
    blocking(move || {
        let damaged = || bad("Isi cadangan tidak dapat dibaca.");
        let data: Value =
            serde_json::from_slice(&open(&password, &file)?).map_err(|_| damaged())?;
        let saved: Vec<providers::Provider> =
            serde_json::from_value(data["providers"].clone()).map_err(|_| damaged())?;
        let mut keys = Count::default();
        for saved in saved {
            keys.add(restore_provider(&st, saved)?);
        }
        if let Some(token) = data["hub_token"].as_str()
            && hf_hub::saved_token(&st).is_none()
        {
            hf_hub::save_token(&st, token)?;
        }
        let [chats, vms, services] = restore_rows(&st.db, &data)?;
        let sum = |field: fn(&Count) -> usize| {
            [&chats, &keys, &vms, &services]
                .into_iter()
                .map(field)
                .sum::<usize>()
        };
        Ok(Json(json!({
            "conversations": chats.added,
            "providers": keys.added,
            "vms": vms.added,
            "services": services.added,
            "kept": sum(|c| c.kept),
            "invalid": sum(|c| c.invalid),
        })))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_password_opens_a_backup() {
        let file = seal("a long password", b"private-chat".to_vec()).unwrap();
        assert_eq!(open("a long password", &file).unwrap(), b"private-chat");
        assert!(!file.windows(12).any(|w| w == b"private-chat"));
        // The same data never gives the same file.
        assert_ne!(
            file,
            seal("a long password", b"private-chat".to_vec()).unwrap()
        );

        let message = |file: &[u8], password| open(password, file).unwrap_err().1;
        assert!(message(&file, "another password").contains("Password salah"));
        let mut damaged = file.clone();
        *damaged.last_mut().unwrap() ^= 1;
        assert!(message(&damaged, "a long password").contains("rusak"));
        assert!(message(&file[..HEAD + 3], "a long password").contains("rusak"));
        assert!(message(b"PK\x03\x04", "a long password").contains("bukan cadangan"));
        let mut newer = file;
        newer[7] = b'2';
        assert!(message(&newer, "a long password").contains("versi lebih baru"));
    }

    #[test]
    fn restored_chats_never_replace_existing_ones() {
        let db = db::Db::open(std::path::Path::new(":memory:")).unwrap();
        let chat = |id: &str, title: &str, messages: &str| {
            json!({"id":id,"title":title,"messages":messages,"params":"{}","pinned":1,
                "updated_at":5.5,"provider_id":null,"column_of_a_newer_release":"x"})
        };
        let add = |row: &Value| db.transaction(|c| restore_conversation(c, row)).unwrap();
        assert_eq!(add(&chat("a", "First", "[]")), Outcome::Added);
        assert_eq!(add(&chat("a", "Second", "[]")), Outcome::Kept);
        for messages in ["{", r#"[{"content":"no role"}]"#] {
            assert_eq!(add(&chat("b", "Damaged", messages)), Outcome::Invalid);
        }
        assert_eq!(add(&chat("", "No id", "[]")), Outcome::Invalid);
        let rows = db.query("SELECT * FROM conversations", []).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["title"], "First");
        assert_eq!(
            (&rows[0]["pinned"], &rows[0]["updated_at"]),
            (&json!(1), &json!(5.5))
        );

        // A failure in the middle leaves nothing behind.
        let failed: ApiResult<()> = db.transaction(|c| {
            restore_conversation(c, &chat("c", "Lost", "[]"))?;
            Err(bad("stop"))
        });
        assert!(failed.is_err());
        assert_eq!(
            db.query("SELECT * FROM conversations", []).unwrap().len(),
            1
        );
    }
}
