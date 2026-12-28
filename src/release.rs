//! The installed release and whether a newer one is published.
use crate::{Shared, instances};
use axum::{Json, extract::State};
use reqwest::header::LOCATION;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

const PAGE: &str = "https://github.com/mdaninas/infrastructure-dashboard-setter/releases";
/// Set by the release workflow. A local build has no release name and never asks GitHub.
const CURRENT: Option<&str> = option_env!("LLMD_RELEASE");

/// The last answer, kept so that opening the dashboard does not ask GitHub every time.
#[derive(Default)]
pub struct Latest(Mutex<Option<(Instant, Option<String>)>>);

/// Releases are named vm-RUN-ATTEMPT.
fn number(tag: &str) -> Option<(u64, u64)> {
    let (run, attempt) = tag.strip_prefix("vm-")?.split_once('-')?;
    Some((run.parse().ok()?, attempt.parse().ok()?))
}

fn newer(latest: &str, current: &str) -> bool {
    matches!((number(latest), number(current)), (Some(a), Some(b)) if a > b)
}

async fn latest(st: &Shared) -> Option<String> {
    let mut saved = st.latest.0.lock().await;
    if let Some((time, tag)) = &*saved {
        let keep = if tag.is_some() { 6 * 3600 } else { 600 };
        if time.elapsed() < Duration::from_secs(keep) {
            return tag.clone();
        }
    }
    // The page redirects to the newest tag. Unlike the API it has no hourly limit.
    let tag = async {
        let response = st
            .http
            .get(format!("{PAGE}/latest"))
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .ok()?;
        let target = response.headers().get(LOCATION)?.to_str().ok()?;
        let tag = target.rsplit('/').next()?;
        number(tag).map(|_| tag.to_owned())
    }
    .await;
    *saved = Some((Instant::now(), tag.clone()));
    tag
}

pub async fn status(State(st): State<Shared>) -> Json<Value> {
    let current = CURRENT.filter(|tag| number(tag).is_some());
    let latest = match current {
        Some(_) => latest(&st).await,
        None => None,
    };
    let update = matches!((&latest, current), (Some(l), Some(c)) if newer(l, c));
    Json(json!({
        "current": current, "latest": latest, "update": update,
        "cloud_shell": instances::in_cloud_shell(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn releases_compare_by_number() {
        assert!(newer("vm-16-1", "vm-9-1") && newer("vm-16-2", "vm-16-1"));
        assert!(!newer("vm-16-1", "vm-16-1") && !newer("vm-9-1", "vm-16-1"));
        assert!(!newer("latest", "vm-1-1") && !newer("vm-2", "vm-1-1"));
    }
}
