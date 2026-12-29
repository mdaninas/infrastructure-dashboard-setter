//! Read-only inventory, separate from power controls on the dashboard host.
use crate::{ApiResult, AppError, Shared, bad, cloud_auth, cloud_projects};
use axum::{
    Json,
    extract::{Query, State},
    http::StatusCode,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashSet;

pub mod metrics;

const COMPUTE: &str = "https://compute.googleapis.com/compute/v1";

#[derive(Deserialize)]
pub struct Inventory {
    project: Option<String>,
}

/// Cloud Shell keeps its own gcloud login, which the dashboard uses instead of OAuth.
pub fn in_cloud_shell() -> bool {
    std::env::var("CLOUD_SHELL").as_deref() == Ok("true") || shell_project().is_some()
}

pub fn shell_project() -> Option<String> {
    // Older Cloud Shell launchers pass through Google's standard environment only.
    std::env::var("LLM_CLOUDSHELL_PROJECT")
        .ok()
        .filter(|p| cloud_projects::valid_project(p))
        .or_else(|| {
            if std::env::var("CLOUD_SHELL").as_deref() != Ok("true") {
                return None;
            }
            std::env::var("GOOGLE_CLOUD_PROJECT")
                .ok()
                .filter(|p| cloud_projects::valid_project(p))
        })
}

fn invalid() -> AppError {
    AppError(
        StatusCode::BAD_GATEWAY,
        "Respons daftar VM tidak lengkap. Coba segarkan.".into(),
    )
}

fn no_token(message: String) -> AppError {
    AppError(StatusCode::SERVICE_UNAVAILABLE, message)
}

fn summarize(vm: &Value) -> ApiResult<Value> {
    let last = |key: &str| {
        vm[key]
            .as_str()
            .and_then(|s| s.rsplit('/').next())
            .filter(|s| !s.is_empty())
            .ok_or_else(invalid)
    };
    let items = |key: &str| vm[key].as_array().into_iter().flatten();
    Ok(json!({
        "name": last("name")?, "zone": last("zone")?,
        "machine": last("machineType")?, "status": last("status")?,
        "created": vm["creationTimestamp"].as_str(),
        "started": vm["lastStartTimestamp"].as_str(),
        "max_run": crate::compute::run_limit(vm),
        "deletes": vm["scheduling"]["instanceTerminationAction"] == "DELETE",
        // The rest is only used to estimate the cost.
        "spot": vm["scheduling"]["provisioningModel"] == "SPOT" || vm["scheduling"]["preemptible"] == true,
        "disk_gb": items("disks").filter_map(|d| {
            d["diskSizeGb"].as_u64().or_else(|| d["diskSizeGb"].as_str()?.parse().ok())
        }).sum::<u64>(),
        "public_ip": items("networkInterfaces").any(|n| n["accessConfigs"].as_array()
            .is_some_and(|a| a.iter().any(|c| c["natIP"].is_string()))),
        "gpus": items("guestAccelerators").map(|g| format!("{} {}", g["acceleratorCount"],
            g["acceleratorType"].as_str().unwrap_or_default().rsplit('/').next().unwrap_or_default()))
            .collect::<Vec<_>>()
    }))
}

async fn read_all(
    http: &reqwest::Client,
    compute: &str,
    project: &str,
    access: &str,
) -> ApiResult<Vec<Value>> {
    let mut url = reqwest::Url::parse(&format!(
        "{compute}/projects/{project}/aggregated/instances"
    ))
    .map_err(|_| invalid())?;
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    let mut page = String::new();
    loop {
        url.query_pairs_mut().clear().append_pair(
            "fields",
            "nextPageToken,items/*/instances(name,zone,machineType,status,creationTimestamp,lastStartTimestamp,scheduling,disks/diskSizeGb,networkInterfaces/accessConfigs/natIP,guestAccelerators)",
        );
        if !page.is_empty() {
            url.query_pairs_mut().append_pair("pageToken", &page);
        }
        let body = cloud_projects::google_json(http.get(url.clone()), access).await?;
        if let Some(zones) = body["items"].as_object() {
            for zone in zones.values() {
                if let Some(instances) = zone["instances"].as_array() {
                    for vm in instances {
                        rows.push(summarize(vm)?);
                    }
                }
            }
        }
        page = body["nextPageToken"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if page.is_empty() {
            return Ok(rows);
        }
        if !seen.insert(page.clone()) {
            return Err(invalid());
        }
    }
}

pub async fn list(
    State(st): State<Shared>,
    Query(query): Query<Inventory>,
) -> ApiResult<Json<Value>> {
    if let Some(ref p) = query.project
        && !cloud_projects::valid_project(p)
    {
        return Err(bad("Project ID Google Cloud tidak valid."));
    }
    let (project, source, mut instances) = if let Some(project) = shell_project() {
        if !st.cfg.auth_enabled() {
            return Err(bad(
                "Aktifkan login dashboard untuk membaca VM Cloud Shell.",
            ));
        }
        // Asking gcloud for the list starts a new Python process each time. Its token is cached.
        let access = st.cloud_auth.token(None).await.map_err(no_token)?;
        let rows = read_all(&st.http, COMPUTE, &project, &access).await.map_err(|e| {
            if e.0 != StatusCode::FORBIDDEN {
                return e;
            }
            AppError(e.0, format!(
                "Tidak dapat membaca VM di {project}. Periksa otorisasi Cloud Shell, Compute Engine API, dan izin compute.instances.list. {}", e.1
            ))
        })?;
        (project, "shell", rows)
    } else {
        let project = match query.project {
            Some(p) => p,
            None => match st.cloud_auth.home_project().await {
                Some(home) => home.id,
                None => {
                    return Ok(Json(
                        json!({"source":"select","project":null,"instances":[]}),
                    ));
                }
            },
        };
        let access = cloud_auth::access_token(&st).await.map_err(no_token)?;
        let rows = read_all(&st.http, COMPUTE, &project, &access).await?;
        (project, "compute", rows)
    };
    instances.sort_by(|a, b| b["created"].as_str().cmp(&a["created"].as_str()));
    Ok(Json(
        json!({"project":project,"source":source,"instances":instances}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_returns_inventory_fields() {
        let vm = json!({"name":"demo","zone":"zones/asia-southeast2-a",
            "machineType":"machineTypes/e2-medium","status":"TERMINATED",
            "scheduling":{"maxRunDuration":{"seconds":"7200"},"instanceTerminationAction":"STOP"},
            "disks":[{"diskSizeGb":"10","source":"private"},{"diskSizeGb":"20"}],
            "guestAccelerators":[{"acceleratorCount":1,"acceleratorType":"zones/z/acceleratorTypes/nvidia-tesla-t4"}],
            "metadata":{"items":["private"]},"networkInterfaces":[{"networkIP":"private"}]});
        assert_eq!(
            summarize(&vm).unwrap(),
            json!({"name":"demo", "zone":"asia-southeast2-a",
            "machine":"e2-medium", "status":"TERMINATED", "created":null, "started":null,
            "max_run":7200, "deletes":false, "spot":false, "disk_gb":30, "public_ip":false,
            "gpus":["1 nvidia-tesla-t4"]})
        );
        assert!(summarize(&json!({})).is_err());
    }

    #[tokio::test]
    async fn reads_every_page_of_the_inventory() {
        use axum::{Router, http::HeaderMap, routing::get};
        use std::collections::HashMap;
        let app = Router::new().route("/projects/demo-project/aggregated/instances", get(
            |headers: HeaderMap, Query(q): Query<HashMap<String, String>>| async move {
                assert_eq!(headers["authorization"], "Bearer fake");
                let vm = |name: &str| json!({"name":name,"zone":"zones/z-a","machineType":"t/e2-medium","status":"RUNNING"});
                Json(if q.contains_key("pageToken") {
                    json!({"items":{"zones/b":{"instances":[vm("second")]}}})
                } else {
                    json!({"nextPageToken":"next","items":{"zones/a":{"instances":[vm("first")]},"zones/empty":{"warning":{}}}})
                })
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let rows = read_all(&http, &base, "demo-project", "fake")
            .await
            .unwrap();
        let names: Vec<_> = rows.iter().map(|r| r["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["first", "second"]);
    }
}
