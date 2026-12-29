//! LLM Test Dashboard — server Rust (axum) untuk menguji model LLM
//! (Hugging Face, vLLM, Ollama, OpenAI-compatible) dengan kontrol daya VM GCP.

mod answers;
mod api;
mod auth;
mod cloud_auth;
mod cloud_oauth;
mod cloud_projects;
mod cloud_run;
mod compute;
mod config;
mod db;
mod gcp;
mod hf_hub;
mod instances;
mod providers;
mod release;
mod system;
mod vm_check;
mod vm_plan;

use axum::{
    Json,
    extract::State,
    http::{HeaderValue, StatusCode, Uri, header},
    middleware,
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rust_embed::RustEmbed;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

pub struct AppState {
    pub cfg: config::Config,
    pub db: db::Db,
    pub http: reqwest::Client,
    /// For provider URLs that users enter. Refuses cloud metadata addresses.
    pub model_http: reqwest::Client,
    pub gcp: gcp::Gcp,
    pub cloud_auth: cloud_auth::Credentials,
    pub tunnels: compute::Tunnels,
    pub oauth: cloud_oauth::OAuthState,
    pub logins: Mutex<auth::LoginGuard>,
    pub sys: Mutex<sysinfo::System>,
    pub answers: Arc<answers::Answers>,
    pub latest: release::Latest,
}

pub type Shared = Arc<AppState>;

/// Error API → JSON {"error": "..."}
#[derive(Debug)]
pub struct AppError(pub StatusCode, pub String);

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<rusqlite::Error> for AppError {
    fn from(e: rusqlite::Error) -> Self {
        tracing::error!("db error: {e}");
        AppError(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Database error: {e}"),
        )
    }
}

pub fn bad(msg: impl Into<String>) -> AppError {
    AppError(StatusCode::BAD_REQUEST, msg.into())
}

pub fn not_found(msg: impl Into<String>) -> AppError {
    AppError(StatusCode::NOT_FOUND, msg.into())
}

pub type ApiResult<T> = Result<T, AppError>;

#[derive(RustEmbed)]
#[folder = "static/"]
struct Assets;

async fn static_handler(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    if path.starts_with("api/") {
        return AppError(StatusCode::NOT_FOUND, "Endpoint tidak ditemukan".into()).into_response();
    }
    let (file, name) = match Assets::get(path) {
        Some(f) if !path.is_empty() => (f, path.to_string()),
        _ => match Assets::get("index.html") {
            Some(f) => (f, "index.html".to_string()),
            None => return (StatusCode::NOT_FOUND, "index.html tidak ada").into_response(),
        },
    };
    let mime = mime_guess::from_path(&name).first_or_octet_stream();
    let cache = if name.starts_with("vendor/") || name.starts_with("fonts/") {
        "public, max-age=3600"
    } else {
        "no-cache"
    };
    (
        [
            (header::CONTENT_TYPE, mime.as_ref().to_string()),
            (header::CACHE_CONTROL, cache.to_string()),
        ],
        file.data.into_owned(),
    )
        .into_response()
}

/// Inline scripts stay blocked except for the import map in index.html.
fn content_policy() -> HeaderValue {
    let page = Assets::get("index.html").map(|f| f.data.into_owned()).unwrap_or_default();
    let page = String::from_utf8_lossy(&page);
    let import_map = page
        .split_once("<script type=\"importmap\">")
        .and_then(|(_, rest)| rest.split_once("</script>"))
        .map(|(map, _)| STANDARD.encode(Sha256::digest(map.as_bytes())))
        .unwrap_or_default();
    // The spec estimator reads public model files from Hugging Face in the browser.
    // Remote images are blocked, so a model reply cannot send chat text elsewhere.
    HeaderValue::from_str(&format!(
        "default-src 'self'; script-src 'self' 'sha256-{import_map}'; style-src 'self' 'unsafe-inline'; \
         img-src 'self' data: blob:; connect-src 'self' https://huggingface.co https://*.huggingface.co https://*.hf.co; \
         object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'"
    ))
    .expect("content security policy")
}

async fn security_headers(
    State((policy, https)): State<(HeaderValue, bool)>,
    mut response: Response,
) -> Response {
    let headers = response.headers_mut();
    if https {
        headers.insert(
            header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static("max-age=31536000"),
        );
    }
    headers.insert(header::CONTENT_SECURITY_POLICY, policy);
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers
        .entry(header::REFERRER_POLICY)
        .or_insert(HeaderValue::from_static("same-origin"));
    response
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "llm_dashboard=info".into()),
        )
        .init();

    let cfg = config::Config::from_env();
    let addr: SocketAddr = cfg.bind.parse().expect("BIND tidak valid");
    if !cfg.auth_enabled() && !addr.ip().is_loopback() {
        eprintln!("Isi APP_PASSWORD sebelum membuka dashboard ke jaringan ({addr}). Tanpa kata sandi, gunakan BIND=127.0.0.1:8080.");
        std::process::exit(1);
    }
    if cfg.auth_enabled() && !cfg.private() && cfg.app_password.trim().chars().count() < auth::MIN_PASSWORD {
        eprintln!("APP_PASSWORD minimal {} karakter untuk dashboard yang dibuka ke jaringan. Ganti di .env, lalu jalankan ulang.", auth::MIN_PASSWORD);
        std::process::exit(1);
    }
    let db = db::Db::open(&cfg.data_dir.join("dashboard.db")).expect("gagal membuka database");

    let client = || {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(cfg.request_timeout_s))
            // Chat replaces the total above with a longer one. A silent server still ends here.
            .read_timeout(Duration::from_secs(cfg.request_timeout_s))
            .connect_timeout(Duration::from_secs(cfg.connect_timeout_s))
            .user_agent(concat!("llm-dashboard/", env!("CARGO_PKG_VERSION")))
    };
    let http = client().build().expect("gagal membuat HTTP client");
    let model_http = client()
        .dns_resolver(Arc::new(providers::GuardedDns))
        .build()
        .expect("gagal membuat HTTP client");

    let mut sys = sysinfo::System::new().expect("sysinfo");
    sys.refresh_cpu_usage();

    let state: Shared = Arc::new(AppState {
        gcp: gcp::Gcp::new(cfg.gcp_fake),
        cloud_auth: cloud_auth::Credentials::new(),
        tunnels: Default::default(),
        oauth: cloud_oauth::OAuthState::new(),
        cfg,
        db,
        http,
        model_http,
        logins: Default::default(),
        sys: Mutex::new(sys),
        answers: Default::default(),
        latest: Default::default(),
    });

    providers::protect_stored_data(&state.db, &state.cfg.secret_key).expect("gagal melindungi kredensial provider");
    providers::seed_builtin(&state).expect("gagal seed provider");
    cloud_run::init(&state).expect("gagal menyiapkan deployment Cloud Run");
    compute::init(&state).expect("gagal menyiapkan deployment Compute Engine");

    if !state.cfg.auth_enabled() {
        tracing::warn!("APP_PASSWORD kosong → dashboard TANPA login. Jangan expose ke internet!");
    }

    tokio::spawn(gcp::autostop_loop(state.clone()));

    // Our own proxy with a secure cookie means a public HTTPS domain.
    let https = state.cfg.cookie_secure && state.cfg.trust_proxy;
    let app = api::router()
        .fallback(static_handler)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_auth,
        ))
        .layer(middleware::map_response_with_state((content_policy(), https), security_headers))
        .with_state(state.clone());

    tracing::info!("{} berjalan di http://{addr}", state.cfg.app_name);
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("gagal bind port");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown({
        let state = state.clone();
        async move {
            let _ = tokio::signal::ctrl_c().await;
            state.answers.stop_all();
        }
    })
    .await
    .unwrap();
    state.answers.finished().await;
}
