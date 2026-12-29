//! The web interface, embedded in the binary.
use crate::AppError;
use axum::{
    http::{HeaderMap, HeaderValue, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use flate2::{Compression, write::GzEncoder};
use rust_embed::RustEmbed;
use std::{
    collections::HashMap,
    io::Write,
    sync::{LazyLock, Mutex},
};

#[derive(RustEmbed)]
#[folder = "static/"]
pub struct Assets;

/// Compressed copies by content hash, so each file is compressed once.
static PACKED: LazyLock<Mutex<HashMap<[u8; 32], Vec<u8>>>> = LazyLock::new(Default::default);

fn gzip(hash: [u8; 32], data: &[u8]) -> Option<Vec<u8>> {
    let mut packed = PACKED.lock().unwrap();
    if let Some(copy) = packed.get(&hash) {
        return Some(copy.clone());
    }
    let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(data).ok()?;
    let copy = encoder.finish().ok()?;
    packed.insert(hash, copy.clone());
    Some(copy)
}

/// Fonts and photos are already compressed.
fn compressible(mime: &str) -> bool {
    mime.starts_with("text/")
        || mime == "image/svg+xml"
        || mime.ends_with("javascript")
        || mime.ends_with("json")
}

fn accepts_gzip(headers: &HeaderMap) -> bool {
    headers
        .get_all(header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|item| {
            let mut parts = item.split(';').map(str::trim);
            let gzip = parts
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case("gzip"));
            let refused = parts.any(|p| {
                p.strip_prefix("q=")
                    .is_some_and(|q| q.parse::<f32>().is_ok_and(|q| q == 0.0))
            });
            gzip && !refused
        })
}

/// Proxies may add or drop the weak mark.
fn unchanged(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|tag| tag.trim().trim_start_matches("W/") == etag.trim_start_matches("W/"))
}

pub async fn serve(uri: Uri, headers: HeaderMap) -> Response {
    let path = uri.path().trim_start_matches('/');
    if path.starts_with("api/") {
        return AppError(StatusCode::NOT_FOUND, "Endpoint tidak ditemukan".into()).into_response();
    }
    let (file, name) = match Assets::get(path) {
        Some(f) if !path.is_empty() => (f, path),
        _ => match Assets::get("index.html") {
            Some(f) => (f, "index.html"),
            None => return (StatusCode::NOT_FOUND, "index.html tidak ada").into_response(),
        },
    };
    let hash = file.metadata.sha256_hash();
    // Weak, because the plain and the compressed copy share it.
    let etag = format!("W/\"{}\"", hex::encode(&hash[..16]));
    let mime = mime_guess::from_path(name).first_or_octet_stream();
    let packable = compressible(mime.as_ref());
    let cache = if name.starts_with("vendor/") || name.starts_with("fonts/") {
        "public, max-age=3600"
    } else {
        // Browsers keep a copy but ask first, so an update shows at once.
        "no-cache"
    };
    let mut response = if unchanged(&headers, &etag) {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        let packed = (packable && accepts_gzip(&headers))
            .then(|| gzip(hash, &file.data))
            .flatten();
        let encoded = packed.is_some();
        let body = packed.unwrap_or_else(|| file.data.into_owned());
        let mut response = ([(header::CONTENT_TYPE, mime.as_ref())], body).into_response();
        if encoded {
            response
                .headers_mut()
                .insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        }
        response
    };
    let out = response.headers_mut();
    out.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    out.insert(
        header::ETAG,
        HeaderValue::from_str(&etag).expect("hex etag"),
    );
    if packable {
        out.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use std::io::Read;

    async fn get(
        path: &'static str,
        headers: &[(header::HeaderName, &str)],
    ) -> (StatusCode, HeaderMap, Vec<u8>) {
        let headers = headers
            .iter()
            .map(|(k, v)| (k.clone(), v.parse().unwrap()))
            .collect();
        let (parts, body) = serve(Uri::from_static(path), headers).await.into_parts();
        (
            parts.status,
            parts.headers,
            to_bytes(body, usize::MAX).await.unwrap().to_vec(),
        )
    }

    #[tokio::test]
    async fn text_is_compressed_only_for_browsers_that_ask() {
        let (_, plain_headers, plain) =
            get("/js/app.js", &[(header::ACCEPT_ENCODING, "br, gzip;q=0")]).await;
        assert!(!plain_headers.contains_key(header::CONTENT_ENCODING));
        let (_, headers, packed) =
            get("/js/app.js", &[(header::ACCEPT_ENCODING, "br, gzip")]).await;
        assert_eq!(headers[header::CONTENT_ENCODING], "gzip");
        assert_eq!(headers[header::VARY], "Accept-Encoding");
        assert!(packed.len() * 2 < plain.len());
        let mut text = Vec::new();
        flate2::read::GzDecoder::new(&packed[..])
            .read_to_end(&mut text)
            .unwrap();
        assert_eq!(text, plain);
        let (_, headers, _) = get("/img/orbit.webp", &[(header::ACCEPT_ENCODING, "gzip")]).await;
        assert!(!headers.contains_key(header::CONTENT_ENCODING));
    }

    #[tokio::test]
    async fn an_unchanged_file_is_not_sent_again() {
        let (_, headers, _) = get("/", &[]).await;
        assert_eq!(headers[header::CACHE_CONTROL], "no-cache");
        let etag = headers[header::ETAG].to_str().unwrap().to_owned();
        for tag in [etag.as_str(), etag.trim_start_matches("W/")] {
            let (status, headers, body) = get("/", &[(header::IF_NONE_MATCH, tag)]).await;
            assert_eq!((status, body.len()), (StatusCode::NOT_MODIFIED, 0));
            assert_eq!(headers[header::ETAG], etag.as_str());
        }
        let (status, _, body) = get("/js/app.js", &[(header::IF_NONE_MATCH, &etag)]).await;
        assert!(status == StatusCode::OK && !body.is_empty());
    }
}
