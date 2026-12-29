//! LLM Test Dashboard — server Rust (axum) untuk menguji model LLM
//! (Hugging Face, vLLM, Ollama, OpenAI-compatible) dengan kontrol daya VM GCP.

mod answers;
mod api;
mod assets;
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
    http::{HeaderValue, StatusCode, header},
    middleware,
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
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
            "Data dashboard gagal dibaca atau disimpan. Periksa ruang disk dan log server.".into(),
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

/// Inline scripts stay blocked except for the import map in index.html.
fn content_policy() -> HeaderValue {
    let page = assets::Assets::get("index.html")
        .map(|f| f.data.into_owned())
        .unwrap_or_default();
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
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers
        .entry(header::REFERRER_POLICY)
        .or_insert(HeaderValue::from_static("same-origin"));
    response
}

/// Ctrl+C, a container or service that stops, or a terminal that closes.
async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).expect("SIGTERM");
        // nohup starts a program with this signal ignored. Keep that choice.
        let keeps_running = std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| {
                let mask = s
                    .lines()
                    .find_map(|l| l.strip_prefix("SigIgn:"))?
                    .trim()
                    .to_owned();
                u64::from_str_radix(&mask, 16).ok()
            })
            .is_some_and(|mask| mask & 1 == 1);
        let mut closed = signal(SignalKind::hangup()).expect("SIGHUP");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
            _ = closed.recv(), if !keeps_running => {}
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}

/// Ends the program with a message for the operator instead of a panic.
fn quit(message: &str) -> ! {
    eprintln!("{message}");
    std::process::exit(1);
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "llm_dashboard=info".into()),
        )
        .init();

    let cfg = config::Config::from_env().unwrap_or_else(|e| quit(&e));
    let addr: SocketAddr = cfg.bind.parse().unwrap_or_else(|_| {
        quit(&format!(
            "BIND={} tidak valid. Isi alamat IP dan port, misalnya 127.0.0.1:8080.",
            cfg.bind
        ))
    });
    if !cfg.auth_enabled() && !addr.ip().is_loopback() {
        quit(&format!(
            "Isi APP_PASSWORD sebelum membuka dashboard ke jaringan ({addr}). Tanpa kata sandi, gunakan BIND=127.0.0.1:8080."
        ));
    }
    if cfg.auth_enabled()
        && !cfg.private()
        && cfg.app_password.trim().chars().count() < auth::MIN_PASSWORD
    {
        quit(&format!(
            "APP_PASSWORD minimal {} karakter untuk dashboard yang dibuka ke jaringan. Ganti di .env, lalu jalankan ulang.",
            auth::MIN_PASSWORD
        ));
    }
    let file = cfg.data_dir.join("dashboard.db");
    let db = db::Db::open(&file).unwrap_or_else(|e| {
        quit(&format!(
            "Database {} tidak bisa dibuka: {e}",
            file.display()
        ))
    });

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

    providers::protect_stored_data(&state.db, &state.cfg.secret_key)
        .expect("gagal melindungi kredensial provider");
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
        .fallback(assets::serve)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_auth,
        ))
        .layer(middleware::map_response_with_state(
            (content_policy(), https),
            security_headers,
        ))
        .with_state(state.clone());

    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .unwrap_or_else(|e| quit(&format!("Alamat {addr} tidak bisa dipakai: {e}. Hentikan program lain di port itu atau ubah BIND.")));
    tracing::info!("{} berjalan di http://{addr}", state.cfg.app_name);
    let stopping = Arc::new(tokio::sync::Notify::new());
    let serving = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown({
        let (state, stopping) = (state.clone(), stopping.clone());
        async move {
            stop_signal().await;
            state.answers.stop_all();
            stopping.notify_one();
        }
    });
    // Docker kills a container after 10 seconds, so a slow request cannot hold the exit.
    let limit = async {
        stopping.notified().await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    };
    tokio::select! {
        result = serving.into_future() => result.unwrap(),
        _ = limit => {}
    }
    state.answers.finished().await;
}
