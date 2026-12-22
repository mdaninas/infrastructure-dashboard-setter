//! Optional Ops Agent for new VMs, with an identity that can only write metrics.
use super::*;

pub const SCRIPT: &str = include_str!("../vm-ops-agent.sh");
pub const SCOPE: &str = "https://www.googleapis.com/auth/monitoring.write";
const NAME: &str = "llmd-monitoring";

pub fn enabled(row: &Value) -> bool {
    row["monitoring"] == 1
}

/// One account per project, shared by every VM with this option.
pub fn account(project: &str) -> String {
    format!("{NAME}@{project}.iam.gserviceaccount.com")
}

/// IAM reports a new account as missing for a while, and rejects overlapping policy edits.
fn temporary(message: &str) -> bool {
    message.contains("does not exist") || message.contains("concurrent policy changes")
}

pub(super) async fn prepare(row: &Value) -> ApiResult<()> {
    let explain = |e: AppError| {
        bad(format!(
            "Service account monitoring belum siap. Periksa izin IAM, atau buat VM tanpa Ops Agent. {}",
            e.1
        ))
    };
    run(
        row,
        &[
            "services",
            "enable",
            "iam.googleapis.com",
            "cloudresourcemanager.googleapis.com",
            "monitoring.googleapis.com",
        ],
    )
    .await
    .map_err(explain)?;
    match run(
        row,
        &[
            "iam",
            "service-accounts",
            "create",
            NAME,
            "--display-name=LMV monitoring",
        ],
    )
    .await
    {
        Err(e) if !e.1.contains("already exists") => return Err(explain(e)),
        _ => {}
    }
    let member = format!("--member=serviceAccount:{}", account(s(row, "project")));
    let bind = [
        "projects",
        "add-iam-policy-binding",
        s(row, "project"),
        &member,
        "--role=roles/monitoring.metricWriter",
        "--condition=None",
    ];
    let mut result = run(row, &bind).await;
    for seconds in [3, 6, 12, 20] {
        if !matches!(&result, Err(e) if temporary(&e.1)) {
            break;
        }
        sleep(Duration::from_secs(seconds)).await;
        result = run(row, &bind).await;
    }
    result.map_err(explain)
}
