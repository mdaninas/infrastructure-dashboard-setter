//! Usage history of one VM, read from Cloud Monitoring. Nothing is stored here.
use super::*;
use crate::cloud_projects::google_json;
use axum::http::StatusCode;
use futures_util::{StreamExt, stream};

const COMPUTE: &str = "https://compute.googleapis.com/compute/v1";
const MONITORING: &str = "https://monitoring.googleapis.com/v3";

/// Key, metric type with extra filter, aligner, reducer.
/// Compute Engine reports the first group for every VM and `balloon` for E2 only.
/// The `agent` group exists only on VMs that run the Ops Agent.
const METRICS: &[(&str, &str, &str, &str)] = &[
    (
        "cpu",
        r#"metric.type="compute.googleapis.com/instance/cpu/utilization""#,
        "ALIGN_MEAN",
        "REDUCE_MEAN",
    ),
    (
        "received",
        r#"metric.type="compute.googleapis.com/instance/network/received_bytes_count""#,
        "ALIGN_RATE",
        "REDUCE_SUM",
    ),
    (
        "sent",
        r#"metric.type="compute.googleapis.com/instance/network/sent_bytes_count""#,
        "ALIGN_RATE",
        "REDUCE_SUM",
    ),
    (
        "disk_read",
        r#"metric.type="compute.googleapis.com/instance/disk/read_bytes_count""#,
        "ALIGN_RATE",
        "REDUCE_SUM",
    ),
    (
        "disk_write",
        r#"metric.type="compute.googleapis.com/instance/disk/write_bytes_count""#,
        "ALIGN_RATE",
        "REDUCE_SUM",
    ),
    (
        "memory_used",
        r#"metric.type="compute.googleapis.com/instance/memory/balloon/ram_used""#,
        "ALIGN_MEAN",
        "REDUCE_SUM",
    ),
    (
        "memory_size",
        r#"metric.type="compute.googleapis.com/instance/memory/balloon/ram_size""#,
        "ALIGN_MEAN",
        "REDUCE_SUM",
    ),
    (
        "agent_memory",
        r#"metric.type="agent.googleapis.com/memory/percent_used" AND metric.labels.state="used""#,
        "ALIGN_MEAN",
        "REDUCE_MEAN",
    ),
    // Snap packages mount read-only loop devices that are always 100% full.
    (
        "disk",
        r#"metric.type="agent.googleapis.com/disk/percent_used" AND metric.labels.state="used" AND metric.labels.device!=monitoring.regex.full_match(".*loop.*")"#,
        "ALIGN_MEAN",
        "REDUCE_MAX",
    ),
    (
        "gpu",
        r#"metric.type="agent.googleapis.com/gpu/utilization""#,
        "ALIGN_MEAN",
        "REDUCE_MEAN",
    ),
];

#[derive(Deserialize)]
pub struct Target {
    project: String,
    zone: String,
    name: String,
    hours: Option<u32>,
}

/// Seconds between points, so each range draws 60 to 96 of them.
fn step(hours: u32) -> ApiResult<u32> {
    match hours {
        1 => Ok(60),
        6 => Ok(300),
        24 => Ok(900),
        168 => Ok(7200),
        _ => Err(bad("Rentang waktu tidak didukung.")),
    }
}

fn validate(input: &Target) -> ApiResult<()> {
    let matches = |pattern: &str, value: &str| regex::Regex::new(pattern).unwrap().is_match(value);
    if !cloud_projects::valid_project(&input.project)
        || !matches(r"^[a-z]+-[a-z]+[0-9]+-[a-z]$", &input.zone)
        || !matches(r"^[a-z]([a-z0-9-]{0,61}[a-z0-9])?$", &input.name)
    {
        return Err(bad("Project, zona, atau nama VM tidak valid."));
    }
    Ok(())
}

fn last(value: &Value) -> &str {
    value
        .as_str()
        .and_then(|s| s.rsplit('/').next())
        .unwrap_or_default()
}

fn describe(project: &str, vm: &Value, machine: &Value) -> Value {
    let network = &vm["networkInterfaces"][0];
    json!({
        "name": vm["name"], "zone": last(&vm["zone"]), "status": vm["status"],
        "machine": last(&vm["machineType"]),
        "cpus": machine["guestCpus"], "memory_mb": machine["memoryMb"],
        "created": vm["creationTimestamp"], "started": vm["lastStartTimestamp"],
        "internal_ip": network["networkIP"], "external_ip": network["accessConfigs"][0]["natIP"],
        // True for VMs created here with the Ops Agent option.
        "agent": vm["serviceAccounts"].as_array().into_iter().flatten()
            .any(|a| a["email"] == crate::compute::monitoring::account(project)),
        "disk_gb": vm["disks"].as_array().map(|disks| disks.iter()
            .filter_map(|d| d["diskSizeGb"].as_str()?.parse::<u64>().ok()).sum::<u64>()),
        "gpus": vm["guestAccelerators"].as_array().into_iter().flatten()
            .map(|g| format!("{}× {}", g["acceleratorCount"], last(&g["acceleratorType"])))
            .collect::<Vec<_>>()
    })
}

/// Google sends the newest point first. Charts read left to right.
fn points(body: &Value) -> Vec<(String, f64)> {
    let mut rows: Vec<_> = body["timeSeries"][0]["points"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let value = &p["value"];
            let number = value["doubleValue"]
                .as_f64()
                .or_else(|| value["int64Value"].as_str()?.parse().ok())?;
            Some((p["interval"]["endTime"].as_str()?.to_owned(), number))
        })
        .collect();
    rows.reverse();
    rows
}

fn percent(used: &[(String, f64)], total: &[(String, f64)]) -> Vec<(String, f64)> {
    let total: std::collections::HashMap<_, _> = total.iter().map(|(t, v)| (t, *v)).collect();
    used.iter()
        .filter_map(|(t, v)| {
            let size = total.get(t).filter(|size| **size > 0.0)?;
            Some((t.clone(), v / size * 100.0))
        })
        .collect()
}

struct Google<'a> {
    http: &'a reqwest::Client,
    compute: &'a str,
    monitoring: &'a str,
    token: &'a str,
}

impl Google<'_> {
    async fn instance(&self, input: &Target) -> ApiResult<(String, Value)> {
        let zone = format!(
            "{}/projects/{}/zones/{}",
            self.compute, input.project, input.zone
        );
        let vm = google_json(
            self.http.get(format!(
                "{zone}/instances/{}?fields=id,name,zone,status,machineType,creationTimestamp,lastStartTimestamp,networkInterfaces(networkIP,accessConfigs/natIP),disks/diskSizeGb,guestAccelerators,serviceAccounts/email",
                input.name
            )),
            self.token,
        )
        .await?;
        let id = vm["id"]
            .as_str()
            .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
            .ok_or_else(invalid)?
            .to_owned();
        // Only labels depend on the machine size, so a failure here is not fatal.
        let machine = google_json(
            self.http.get(format!(
                "{zone}/machineTypes/{}?fields=guestCpus,memoryMb",
                last(&vm["machineType"])
            )),
            self.token,
        )
        .await
        .unwrap_or(Value::Null);
        Ok((id, describe(&input.project, &vm, &machine)))
    }

    /// The numeric ID keeps out history of a deleted VM that had the same name.
    async fn series(
        &self,
        project: &str,
        id: &str,
        start: &str,
        end: &str,
        step: u32,
    ) -> ApiResult<Value> {
        let requests = METRICS.iter().map(|(key, metric, aligner, reducer)| async move {
            let mut url = reqwest::Url::parse(&format!(
                "{}/projects/{project}/timeSeries",
                self.monitoring
            ))
            .map_err(|_| invalid())?;
            url.query_pairs_mut().extend_pairs([
                (
                    "filter",
                    format!(r#"{metric} AND resource.type="gce_instance" AND resource.labels.instance_id="{id}""#).as_str(),
                ),
                ("interval.startTime", start),
                ("interval.endTime", end),
                ("aggregation.alignmentPeriod", &format!("{step}s")),
                ("aggregation.perSeriesAligner", aligner),
                ("aggregation.crossSeriesReducer", reducer),
                ("fields", "timeSeries.points"),
            ]);
            let send = || {
                let request = self.http.get(url.clone()).header("x-goog-user-project", project);
                google_json(request, self.token)
            };
            let mut result = send().await;
            // A dropped connection is often temporary.
            if matches!(&result, Err(e) if e.0 == StatusCode::BAD_GATEWAY) {
                result = send().await;
            }
            match result {
                Ok(body) => Ok((*key, Ok(points(&body)))),
                // The project has never received this metric.
                Err(e) if e.0 == StatusCode::NOT_FOUND => Ok((*key, Ok(vec![]))),
                // Permission and API errors apply to every metric.
                Err(e) if e.0.is_client_error() => Err(e),
                Err(e) => Ok((*key, Err(e))),
            }
        });
        // Collected first: a lazy closure stream does not satisfy the handler's Send bound.
        let requests: Vec<_> = requests.collect();
        let results: Vec<ApiResult<_>> = stream::iter(requests).buffered(4).collect().await;
        let mut found = std::collections::HashMap::new();
        let mut failed = vec![];
        let mut failure = None;
        for result in results {
            match result? {
                (key, Ok(rows)) => {
                    found.insert(key, rows);
                }
                (key, Err(e)) => {
                    failed.push(key);
                    failure = Some(e);
                }
            }
        }
        if found.is_empty()
            && let Some(e) = failure
        {
            return Err(e);
        }
        let mut take = |key: &str| found.remove(key).unwrap_or_default();
        let scale =
            |rows: Vec<(String, f64)>| rows.into_iter().map(|(t, v)| (t, v * 100.0)).collect();
        let cpu: Vec<_> = scale(take("cpu"));
        let agent = take("agent_memory");
        let balloon = percent(&take("memory_used"), &take("memory_size"));
        Ok(json!({
            "cpu": cpu, "memory": if agent.is_empty() { balloon } else { agent },
            "disk": take("disk"), "gpu": take("gpu"),
            "received": take("received"), "sent": take("sent"),
            "disk_read": take("disk_read"), "disk_write": take("disk_write"),
            "failed": failed, "failure": failure.map(|e| e.1)
        }))
    }
}

pub async fn read(State(st): State<Shared>, Query(input): Query<Target>) -> ApiResult<Json<Value>> {
    validate(&input)?;
    let hours = input.hours.unwrap_or(1);
    let step = step(hours)?;
    let shell = shell_project();
    let token = if let Some(project) = &shell {
        if !st.cfg.auth_enabled() {
            return Err(bad(
                "Aktifkan login dashboard untuk membaca VM Cloud Shell.",
            ));
        }
        if *project != input.project {
            return Err(bad("Project berbeda dari Cloud Shell."));
        }
        st.cloud_auth.token(None).await
    } else {
        cloud_auth::access_token(&st).await
    }
    .map_err(|e| AppError(StatusCode::SERVICE_UNAVAILABLE, e))?;
    let google = Google {
        http: &st.http,
        compute: COMPUTE,
        monitoring: MONITORING,
        token: &token,
    };
    let (id, vm) = google.instance(&input).await?;
    let end = crate::db::now() as i64 / 60 * 60;
    let start = end - i64::from(hours) * 3600;
    let range = st.db.query_one(
        "SELECT strftime('%Y-%m-%dT%H:%M:%SZ', ?, 'unixepoch') AS start,
            strftime('%Y-%m-%dT%H:%M:%SZ', ?, 'unixepoch') AS end",
        [start, end],
    )?;
    let range = range.ok_or_else(invalid)?;
    let text = |key: &str| range[key].as_str().unwrap_or_default();
    let mut series = google
        .series(&input.project, &id, text("start"), text("end"), step)
        .await;
    let mut take = |key: &str| {
        let series = series.as_mut().ok().and_then(Value::as_object_mut);
        series.and_then(|s| s.remove(key)).unwrap_or(Value::Null)
    };
    let (failed, failure) = (take("failed"), take("failure"));
    // VM details stay useful when Cloud Monitoring is off or not permitted.
    let error = series
        .as_ref()
        .err()
        .map(|e| e.1.clone())
        .or_else(|| failure.as_str().map(str::to_owned));
    let disabled = error.as_ref().is_some_and(|e| e.contains("it is disabled"));
    Ok(Json(json!({
        "vm": vm, "start": start, "end": end, "step": step,
        "series": series.as_ref().ok(), "failed": failed, "error": error,
        "disabled": disabled, "can_enable": disabled && shell.is_some()
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, extract::Query, http::HeaderMap, routing::get};
    use std::collections::HashMap;

    fn target() -> Target {
        Target {
            project: "demo-project".into(),
            zone: "asia-southeast2-a".into(),
            name: "web".into(),
            hours: None,
        }
    }

    async fn serve(app: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        base
    }

    #[test]
    fn rejects_values_that_could_change_the_request() {
        assert!(validate(&target()).is_ok());
        for (zone, name) in [
            ("asia-southeast2-a/../b", "web"),
            ("asia-southeast2", "web"),
            ("asia-southeast2-a", "web?x=1"),
            ("asia-southeast2-a", "\" OR \""),
            ("asia-southeast2-a", ""),
        ] {
            let input = Target {
                zone: zone.into(),
                name: name.into(),
                ..target()
            };
            assert!(validate(&input).is_err(), "{zone} {name}");
        }
        assert!(step(2).is_err());
    }

    #[tokio::test]
    async fn reads_one_vm_and_keeps_metrics_it_does_not_have_empty() {
        let app = Router::new()
            .route("/projects/demo-project/zones/asia-southeast2-a/instances/web", get(|| async {
                Json(json!({"id":"42","name":"web","zone":"zones/asia-southeast2-a","status":"RUNNING",
                    "machineType":"machineTypes/e2-medium","disks":[{"diskSizeGb":"10"},{"diskSizeGb":"20"}],
                    "serviceAccounts":[{"email":"llmd-monitoring@demo-project.iam.gserviceaccount.com"}],
                    "networkInterfaces":[{"networkIP":"10.0.0.2","accessConfigs":[{}]}],
                    "guestAccelerators":[{"acceleratorCount":1,"acceleratorType":"x/nvidia-tesla-t4"}]}))
            }))
            .route("/projects/demo-project/zones/asia-southeast2-a/machineTypes/e2-medium", get(|| async {
                Json(json!({"guestCpus":2,"memoryMb":4096}))
            }))
            .route("/projects/demo-project/timeSeries", get(|headers: HeaderMap,
                Query(q): Query<HashMap<String, String>>| async move {
                assert_eq!(headers["authorization"], "Bearer fake");
                assert_eq!(headers["x-goog-user-project"], "demo-project");
                assert_eq!(q["aggregation.alignmentPeriod"], "60s");
                let filter = &q["filter"];
                assert!(filter.contains(r#"resource.labels.instance_id="42""#));
                let value = |v: Value| Ok(Json(json!({"timeSeries":[{"points":[
                    {"interval":{"endTime":"2026-01-01T00:02:00Z"},"value":v},
                    {"interval":{"endTime":"2026-01-01T00:01:00Z"},"value":{"doubleValue":0.5}}]}]})));
                if filter.contains("cpu/utilization") { value(json!({"doubleValue":0.25})) }
                else if filter.contains("ram_used") { value(json!({"int64Value":"1"})) }
                else if filter.contains("ram_size") { value(json!({"doubleValue":4.0})) }
                else if filter.contains("agent.googleapis.com") {
                    Err((StatusCode::NOT_FOUND, Json(json!({"error":{"message":"Cannot find metric"}}))))
                } else { Ok(Json(json!({}))) }
            }));
        let base = serve(app).await;
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let google = Google {
            http: &http,
            compute: &base,
            monitoring: &base,
            token: "fake",
        };
        let (id, vm) = google.instance(&target()).await.unwrap();
        assert_eq!(
            (&vm["cpus"], &vm["disk_gb"], &vm["gpus"][0]),
            (&json!(2), &json!(30), &json!("1× nvidia-tesla-t4"))
        );
        assert!(vm["external_ip"].is_null() && vm["agent"] == true);
        let series = google
            .series("demo-project", &id, "a", "b", 60)
            .await
            .unwrap();
        assert_eq!(
            series["cpu"],
            json!([
                ["2026-01-01T00:01:00Z", 50.0],
                ["2026-01-01T00:02:00Z", 25.0]
            ])
        );
        assert_eq!(series["memory"][1], json!(["2026-01-01T00:02:00Z", 25.0]));
        assert_eq!(series["disk"], json!([]));
        assert_eq!(series["received"], json!([]));
    }

    #[tokio::test]
    async fn retries_dropped_requests_and_keeps_the_other_charts() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static CPU: AtomicUsize = AtomicUsize::new(0);
        let app = Router::new().route(
            "/projects/demo-project/timeSeries",
            get(|Query(q): Query<HashMap<String, String>>| async move {
                let filter = &q["filter"];
                let down = filter.contains("sent_bytes")
                    || filter.contains("cpu/") && CPU.fetch_add(1, Ordering::SeqCst) == 0;
                if down {
                    return Err(StatusCode::SERVICE_UNAVAILABLE);
                }
                Ok(Json(json!({"timeSeries":[{"points":[
                    {"interval":{"endTime":"t"},"value":{"doubleValue":0.5}}]}]})))
            }),
        );
        let base = serve(app).await;
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let mut google = Google {
            http: &http,
            compute: &base,
            monitoring: &base,
            token: "fake",
        };
        let series = google
            .series("demo-project", "42", "a", "b", 60)
            .await
            .unwrap();
        assert_eq!(series["cpu"], json!([["t", 50.0]]));
        assert_eq!(series["failed"], json!(["sent"]));
        assert!(series["failure"].is_string());
        // Port 9 has no listener, so nothing loads and the message names the host.
        google.monitoring = "http://127.0.0.1:9";
        let error = google
            .series("demo-project", "42", "a", "b", 60)
            .await
            .unwrap_err();
        assert!(
            error.1.starts_with("Gagal menghubungi 127.0.0.1: "),
            "{}",
            error.1
        );
        assert!(!error.1.contains("filter"), "{}", error.1);
    }
}
