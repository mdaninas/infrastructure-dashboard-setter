//! Login satu password + sesi yang tercatat di database, sehingga bisa dicabut.

use crate::{AppError, Shared};
use axum::{
    extract::{Request, State},
    http::{HeaderMap, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use std::{net::{IpAddr, SocketAddr}, time::{Duration, Instant}};

pub const COOKIE_NAME: &str = "llmdash_session";
const FAIL_WINDOW: Duration = Duration::from_secs(600);
const MAX_FAILS: usize = 10;

/// Only a keyed hash of the token is stored. The password is part of the hash,
/// so changing it ends every session.
fn token_hash(st: &Shared, token: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(st.cfg.secret_key.as_bytes()).expect("hmac key");
    for part in ["session/v2", token, &st.cfg.app_password] {
        mac.update(&(part.len() as u64).to_be_bytes());
        mac.update(part.as_bytes());
    }
    hex::encode(mac.finalize().into_bytes())
}

pub fn start_session(st: &Shared) -> rusqlite::Result<String> {
    let now = crate::db::now();
    let token = hex::encode(rand::random::<[u8; 32]>());
    let expires = now + st.cfg.session_hours as f64 * 3600.0;
    st.db.exec("DELETE FROM sessions WHERE expires_at<=?1", [now])?;
    st.db.exec(
        "INSERT INTO sessions(token_hash,expires_at) VALUES(?1,?2)",
        rusqlite::params![token_hash(st, &token), expires],
    )?;
    Ok(token)
}

pub fn end_session(st: &Shared, headers: &HeaderMap) -> rusqlite::Result<()> {
    if let Some(token) = cookie_value(headers, COOKIE_NAME) {
        st.db.exec("DELETE FROM sessions WHERE token_hash=?1", [token_hash(st, &token)])?;
    }
    Ok(())
}

fn active_session(st: &Shared, token: &str) -> bool {
    st.db
        .query_one(
            "SELECT 1 AS found FROM sessions WHERE token_hash=?1 AND expires_at>?2",
            rusqlite::params![token_hash(st, token), crate::db::now()],
        )
        .is_ok_and(|row| row.is_some())
}

/// Perbandingan waktu-konstan agar tidak bocor lewat timing.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all("cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_string())
}

pub fn is_authenticated(st: &Shared, headers: &HeaderMap) -> bool {
    if !st.cfg.auth_enabled() {
        return true;
    }
    cookie_value(headers, COOKIE_NAME)
        .is_some_and(|token| active_session(st, &token))
}

pub fn cloud_access_enabled(st: &Shared) -> bool {
    st.cfg.auth_enabled() || st.cfg.bind.parse::<SocketAddr>().is_ok_and(|addr| addr.ip().is_loopback())
}

fn local_host(host: &str) -> bool {
    host.parse::<axum::http::uri::Authority>().is_ok_and(|a| {
        let name = a.host().trim_start_matches('[').trim_end_matches(']');
        name.eq_ignore_ascii_case("localhost") || name.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
    })
}

fn cloud_origin_allowed(headers: &HeaderMap, host: &str, bind: &str) -> bool {
    // Web Preview can rewrite Host. Browsers set Fetch Metadata themselves.
    // Other previews can be same-site, so only trust same-origin.
    match headers.get("sec-fetch-site") {
        Some(site) if site == "same-origin" => return true,
        Some(site) if site != "none" => return false,
        _ => {}
    }
    let Some(origin) = headers.get("origin") else {
        return true;
    };
    let Ok(origin) = origin.to_str() else {
        return false;
    };
    // If the proxy strips Fetch Metadata, match only this session's preview URL.
    if crate::instances::in_cloud_shell()
        && let Ok(web_host) = std::env::var("WEB_HOST")
        && let Ok(addr) = bind.parse::<SocketAddr>()
        && origin.eq_ignore_ascii_case(&format!("https://{}-{web_host}", addr.port()))
    {
        return true;
    }
    origin.parse::<axum::http::Uri>().is_ok_and(|uri| {
        matches!(uri.scheme_str(), Some("http" | "https"))
            && uri.authority().is_some_and(|a| a.as_str().eq_ignore_ascii_case(host))
    })
}

/// Middleware: semua /api/* wajib login, kecuali /api/auth/* dan /api/health.
pub async fn require_auth(State(st): State<Shared>, req: Request, next: Next) -> Response {
    let path = req.uri().path();
    let open =
        !path.starts_with("/api/") || path.starts_with("/api/auth/") || path == "/api/health";
    if !open && !is_authenticated(&st, req.headers()) {
        return AppError(StatusCode::UNAUTHORIZED, "Silakan login dulu".into()).into_response();
    }
    let host = req.headers().get("host").and_then(|value| value.to_str().ok()).unwrap_or_default();
    if !open && !st.cfg.auth_enabled() && cloud_access_enabled(&st) && !local_host(host) {
        return AppError(StatusCode::FORBIDDEN, "Buka dashboard melalui alamat loopback atau aktifkan login.".into()).into_response();
    }
    // VM history and inference use the regular conversation routes with a query scope.
    let scoped_chat = req.uri().query().is_some()
        && (path == "/api/chat/stream" || path.starts_with("/api/conversations"));
    // A backup holds every key, so it follows the same rules.
    let sensitive = scoped_chat || path.starts_with("/api/cloud/") || path.starts_with("/api/backup");
    if sensitive {
        if !cloud_access_enabled(&st) {
            return AppError(StatusCode::FORBIDDEN, "Atur APP_PASSWORD untuk provisioning dari jaringan.".into()).into_response();
        }
        if !cloud_origin_allowed(req.headers(), host, &st.cfg.bind) {
            return AppError(StatusCode::FORBIDDEN, "Buka provisioning dari dashboard ini.".into()).into_response();
        }
    }
    let private = sensitive || path == "/oauth/google/callback";
    let mut response = next.run(req).await;
    if private {
        let headers = response.headers_mut();
        headers.insert("cache-control", axum::http::HeaderValue::from_static("no-store"));
        headers.insert("referrer-policy", axum::http::HeaderValue::from_static("no-referrer"));
    }
    response
}

/// One IPv6 subscriber usually controls a whole /64, so count it as one client.
fn client_key(ip: IpAddr) -> String {
    match ip.to_canonical() {
        IpAddr::V6(v6) => {
            let s = v6.segments();
            format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
        }
        v4 => v4.to_string(),
    }
}

pub fn check_login(st: &Shared, ip: IpAddr, password: &str) -> Result<(), AppError> {
    let ip = client_key(ip);
    let valid = ct_eq(password.as_bytes(), st.cfg.app_password.as_bytes());
    let mut map = st.login_fails.lock().unwrap();
    // Drop inactive IPs as well as expired attempts on the current IP.
    map.retain(|_, q| q.back().is_some_and(|last| last.elapsed() < FAIL_WINDOW));
    let q = map.entry(ip.clone()).or_default();
    while q.front().is_some_and(|t| t.elapsed() >= FAIL_WINDOW) {
        q.pop_front();
    }
    if q.len() >= MAX_FAILS {
        return Err(AppError(
            StatusCode::TOO_MANY_REQUESTS,
            "Terlalu banyak percobaan. Coba lagi dalam 10 menit.".into(),
        ));
    }
    if valid {
        map.remove(&ip);
        return Ok(());
    }
    q.push_back(Instant::now());
    Err(AppError(StatusCode::UNAUTHORIZED, "Password salah".into()))
}

#[cfg(test)]
mod tests {
    use super::client_key;

    #[test]
    fn login_limits_group_an_ipv6_network() {
        let key = |ip: &str| client_key(ip.parse().unwrap());
        assert_eq!(key("2001:db8:1:2::1"), key("2001:db8:1:2:ffff::9"));
        assert_ne!(key("2001:db8:1:2::1"), key("2001:db8:1:3::1"));
        assert_eq!(key("::ffff:192.0.2.1"), key("192.0.2.1"));
        assert_ne!(key("192.0.2.1"), key("192.0.2.2"));
    }
}
