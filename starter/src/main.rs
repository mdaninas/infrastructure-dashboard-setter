use axum::{
    Json, Router,
    extract::{ConnectInfo, DefaultBodyLimit, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware,
    response::{Html, Response},
    routing::{get, post},
};
use reqwest::{Client, Url};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    env,
    error::Error,
    net::{IpAddr, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

const METADATA_TOKEN: &str =
    "http://metadata.google.internal/computeMetadata/v1/instance/service-accounts/default/token";

const FAIL_WINDOW: Duration = Duration::from_secs(600);
const MAX_FAILS: usize = 10;
/// All addresses together, against guesses spread over many of them.
const MAX_FAILS_TOTAL: usize = 100;
const MIN_PASSWORD: usize = 12;

struct App {
    logins: Mutex<LoginGuard>,
    password_hash: [u8; 32],
    dashboard: Url,
    instance: String,
    zone: String,
    instance_url: String,
    simulated_power: Option<AtomicBool>,
    client: Client,
    metadata: Client,
}

#[derive(Deserialize)]
struct Input {
    password: String,
    #[serde(default)]
    confirm: String,
}

type ApiError = (StatusCode, Json<Value>);
type ApiResult = Result<Json<Value>, ApiError>;

fn error(status: StatusCode, message: &str) -> ApiError {
    (status, Json(json!({ "error": message })))
}

/// Cloud Run appends the caller's address as the last X-Forwarded-For entry.
/// Earlier entries come from the caller and can be forged.
fn client_key(app: &App, peer: SocketAddr, headers: &HeaderMap) -> String {
    let forwarded = headers
        .get_all("x-forwarded-for")
        .iter()
        .next_back()
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit(',').next())
        .and_then(|v| v.trim().parse::<IpAddr>().ok())
        .filter(|_| app.simulated_power.is_none());
    match forwarded.unwrap_or(peer.ip()).to_canonical() {
        // One IPv6 subscriber usually controls a whole /64.
        IpAddr::V6(v6) => format!("{:x?}", &v6.segments()[..4]),
        v4 => v4.to_string(),
    }
}

#[derive(Default)]
struct LoginGuard {
    fails: HashMap<String, VecDeque<Instant>>,
    /// Addresses that signed in before.
    known: HashSet<String>,
}

#[derive(Debug, PartialEq)]
enum Attempt {
    Accepted,
    Wrong,
    Blocked,
}

impl LoginGuard {
    fn attempt(&mut self, client: &str, valid: bool, now: Instant) -> Attempt {
        self.fails.retain(|_, q| {
            while q
                .front()
                .is_some_and(|t| now.duration_since(*t) >= FAIL_WINDOW)
            {
                q.pop_front();
            }
            !q.is_empty()
        });
        let own = self.fails.get(client).map_or(0, VecDeque::len);
        let total: usize = self.fails.values().map(VecDeque::len).sum();
        // The owner's address stays usable while others are guessing.
        if own >= MAX_FAILS || (total >= MAX_FAILS_TOTAL && !self.known.contains(client)) {
            return Attempt::Blocked;
        }
        if !valid {
            self.fails.entry(client.into()).or_default().push_back(now);
            return Attempt::Wrong;
        }
        self.fails.remove(client);
        if self.known.len() < 1000 {
            self.known.insert(client.into());
        }
        Attempt::Accepted
    }
}

fn authorize(app: &App, client: String, input: &Input) -> Result<(), ApiError> {
    let hash: [u8; 32] = Sha256::digest(input.password.as_bytes()).into();
    let valid = bool::from(hash.ct_eq(&app.password_hash));
    let attempt = app
        .logins
        .lock()
        .unwrap()
        .attempt(&client, valid, Instant::now());
    match attempt {
        Attempt::Accepted => Ok(()),
        Attempt::Wrong => Err(error(StatusCode::UNAUTHORIZED, "Kata sandi salah.")),
        Attempt::Blocked => Err(error(
            StatusCode::TOO_MANY_REQUESTS,
            "Terlalu banyak percobaan. Coba lagi dalam 10 menit.",
        )),
    }
}

async fn security_headers(mut response: Response) -> Response {
    let headers = response.headers_mut();
    for (name, value) in [
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'self'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src 'self' data:; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'",
        ),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::REFERRER_POLICY, "no-referrer"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    response
}

impl App {
    async fn compute(&self, action: Option<&str>) -> Result<Value, ApiError> {
        let token = self
            .metadata
            .get(METADATA_TOKEN)
            .header("Metadata-Flavor", "Google")
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|_| {
                error(
                    StatusCode::BAD_GATEWAY,
                    "Token service account tidak tersedia.",
                )
            })?
            .json::<Value>()
            .await
            .map_err(|_| error(StatusCode::BAD_GATEWAY, "Respons token tidak valid."))?;
        let token = token["access_token"].as_str().ok_or_else(|| {
            error(
                StatusCode::BAD_GATEWAY,
                "Respons metadata tidak berisi access_token.",
            )
        })?;
        let request = match action {
            Some(action) => self
                .client
                .post(format!("{}/{action}", self.instance_url))
                .body(""),
            None => self.client.get(&self.instance_url),
        };
        let res = request.bearer_auth(token).send().await.map_err(|_| {
            error(
                StatusCode::BAD_GATEWAY,
                "Compute Engine tidak dapat dijangkau.",
            )
        })?;
        match res.status() {
            s if s.is_success() => res.json().await.map_err(|_| {
                error(
                    StatusCode::BAD_GATEWAY,
                    "Respons Compute Engine tidak valid.",
                )
            }),
            StatusCode::FORBIDDEN => Err(error(
                StatusCode::BAD_GATEWAY,
                "Periksa izin service account pada VM.",
            )),
            StatusCode::NOT_FOUND => Err(error(
                StatusCode::BAD_GATEWAY,
                "VM tidak ditemukan. Periksa project, zona, dan nama.",
            )),
            StatusCode::CONFLICT | StatusCode::BAD_REQUEST => Err(error(
                StatusCode::CONFLICT,
                "Compute Engine menolak permintaan. Periksa status VM dan kuota di Google Cloud.",
            )),
            _ => Err(error(
                StatusCode::BAD_GATEWAY,
                "Compute Engine gagal memproses permintaan.",
            )),
        }
    }

    async fn dashboard_ready(&self) -> bool {
        let url = self.dashboard.join("api/health").expect("dashboard URL");
        let res = self
            .client
            .get(url)
            .timeout(Duration::from_secs(4))
            .send()
            .await;
        match res {
            Ok(res) if res.status().is_success() => res
                .json::<Value>()
                .await
                .is_ok_and(|body| body["ok"].as_bool() == Some(true)),
            _ => false,
        }
    }
}

async fn status(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(input): Json<Input>,
) -> ApiResult {
    authorize(&app, client_key(&app, peer, &headers), &input)?;
    let state = if let Some(power) = &app.simulated_power {
        if power.load(Ordering::Relaxed) {
            "RUNNING"
        } else {
            "TERMINATED"
        }
        .to_owned()
    } else {
        app.compute(None).await?["status"]
            .as_str()
            .unwrap_or("UNKNOWN")
            .to_owned()
    };
    let ready = state == "RUNNING" && app.dashboard_ready().await;
    Ok(Json(json!({
        "instance": app.instance, "zone": app.zone, "status": state,
        "fake": app.simulated_power.is_some(), "ready": ready,
        "dashboard_url": if ready { Some(app.dashboard.as_str()) } else { None },
    })))
}

async fn change_power(app: Arc<App>, client: String, input: Input, action: &str) -> ApiResult {
    authorize(&app, client, &input)?;
    if action == "stop" && input.confirm != "STOP" {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "Konfirmasi STOP diperlukan.",
        ));
    }
    if let Some(power) = &app.simulated_power {
        power.store(action == "start", Ordering::Relaxed);
    } else {
        app.compute(Some(action)).await?;
    }
    Ok(Json(json!({"ok": true})))
}

async fn start(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(input): Json<Input>,
) -> ApiResult {
    let client = client_key(&app, peer, &headers);
    change_power(app, client, input, "start").await
}

async fn stop(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(input): Json<Input>,
) -> ApiResult {
    let client = client_key(&app, peer, &headers);
    change_power(app, client, input, "stop").await
}

fn required(key: &str) -> Result<String, String> {
    env::var(key)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("Isi {key} untuk menjalankan Starter."))
}

/// The sign-in page is public, so a short password is not enough.
fn strong(password: &str) -> Result<(), String> {
    if password.trim().chars().count() < MIN_PASSWORD {
        return Err(format!("STARTER_PASSWORD minimal {MIN_PASSWORD} karakter."));
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let fake = env::var("GCP_FAKE").is_ok_and(|s| s == "1");
    let password = required("STARTER_PASSWORD")?;
    strong(&password)?;
    let password_hash = Sha256::digest(password.as_bytes()).into();
    let dashboard = Url::parse(&required("DASHBOARD_URL")?)?;
    let local = matches!(
        dashboard.host_str(),
        Some("localhost" | "127.0.0.1" | "[::1]")
    );
    if !(dashboard.scheme() == "https" || (fake && local && dashboard.scheme() == "http"))
        || dashboard.host_str().is_none()
        || !dashboard.username().is_empty()
        || dashboard.password().is_some()
        || dashboard.query().is_some()
        || dashboard.fragment().is_some()
        || dashboard.path() != "/"
    {
        return Err("Gunakan origin HTTPS dashboard, atau HTTP localhost untuk simulasi.".into());
    }
    let setting = |key, fallback: &str| {
        if fake {
            Ok(fallback.to_owned())
        } else {
            required(key)
        }
    };
    let project = setting("GCP_PROJECT", "demo-project")?;
    let zone = setting("GCP_ZONE", "local")?;
    let instance = setting("GCP_INSTANCE", "demo-vm")?;
    let mut instance_url = Url::parse("https://compute.googleapis.com/compute/v1/")?;
    instance_url
        .path_segments_mut()
        .unwrap()
        .pop_if_empty()
        .extend(["projects", &project, "zones", &zone, "instances", &instance]);
    let app = Arc::new(App {
        logins: Mutex::default(),
        password_hash,
        dashboard,
        instance,
        zone,
        instance_url: instance_url.to_string(),
        simulated_power: fake.then(|| AtomicBool::new(false)),
        client: Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(12))
            .build()?,
        metadata: Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(3))
            .build()?,
    });
    let router = Router::new()
        .route(
            "/",
            get(|| async {
                (
                    [(header::CACHE_CONTROL, "no-store")],
                    Html(include_str!("../index.html")),
                )
            }),
        )
        .route("/api/status", post(status))
        .route("/api/start", post(start))
        .route("/api/stop", post(stop))
        .layer(DefaultBodyLimit::max(8192))
        .layer(middleware::map_response(security_headers))
        .with_state(app);
    let port: u16 = env::var("PORT").unwrap_or_else(|_| "8080".into()).parse()?;
    let addr = if fake { "127.0.0.1" } else { "0.0.0.0" };
    let listener = tokio::net::TcpListener::bind((addr, port)).await?;
    eprintln!("Starter berjalan pada {addr}:{port}");
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        App {
            logins: Mutex::default(),
            password_hash: Sha256::digest(b"correct horse battery").into(),
            dashboard: Url::parse("https://llm.example.org").unwrap(),
            instance: "vm".into(),
            zone: "zone".into(),
            instance_url: String::new(),
            simulated_power: None,
            client: Client::new(),
            metadata: Client::new(),
        }
    }

    fn input(password: &str) -> Input {
        Input {
            password: password.into(),
            confirm: String::new(),
        }
    }

    #[test]
    fn short_passwords_are_refused() {
        assert!(strong("elevenchars").is_err());
        assert!(strong("   short    ").is_err());
        assert!(strong("twelve chars").is_ok());
    }

    #[test]
    fn one_address_is_blocked_after_ten_wrong_passwords() {
        let app = app();
        let code = |client: &str, password| {
            authorize(&app, client.into(), &input(password)).map_err(|e| e.0)
        };
        for _ in 0..MAX_FAILS {
            assert_eq!(code("a", "wrong"), Err(StatusCode::UNAUTHORIZED));
        }
        let blocked = Err(StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(code("a", "correct horse battery"), blocked);
        assert_eq!(code("b", "correct horse battery"), Ok(()));
    }

    #[test]
    fn guesses_from_many_addresses_are_limited_together() {
        let mut guard = LoginGuard::default();
        let now = Instant::now();
        assert_eq!(guard.attempt("owner", true, now), Attempt::Accepted);
        for i in 0..MAX_FAILS_TOTAL {
            assert_eq!(guard.attempt(&i.to_string(), false, now), Attempt::Wrong);
        }
        assert_eq!(guard.attempt("new", true, now), Attempt::Blocked);
        assert_eq!(guard.attempt("owner", true, now), Attempt::Accepted);
        assert_eq!(
            guard.attempt("new", true, now + FAIL_WINDOW),
            Attempt::Accepted
        );
    }

    #[test]
    fn only_the_last_forwarded_address_counts() {
        let peer = "10.0.0.1:5000".parse().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            "1.2.3.4, 203.0.113.9".parse().unwrap(),
        );
        assert_eq!(client_key(&app(), peer, &headers), "203.0.113.9");
        assert_eq!(client_key(&app(), peer, &HeaderMap::new()), "10.0.0.1");
    }

    #[tokio::test]
    async fn stopping_needs_a_confirmation() {
        let mut app = app();
        app.simulated_power = Some(AtomicBool::new(true));
        let app = Arc::new(app);
        let mut request = input("correct horse battery");
        let refused = change_power(app.clone(), "a".into(), request, "stop").await;
        assert_eq!(refused.unwrap_err().0, StatusCode::BAD_REQUEST);
        request = input("correct horse battery");
        request.confirm = "STOP".into();
        assert!(
            change_power(app.clone(), "a".into(), request, "stop")
                .await
                .is_ok()
        );
        assert!(
            !app.simulated_power
                .as_ref()
                .unwrap()
                .load(Ordering::Relaxed)
        );
    }
}
