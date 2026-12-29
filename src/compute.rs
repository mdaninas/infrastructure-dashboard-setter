//! Cloud Shell managed Compute Engine hosts. Only the dashboard worker changes resources.
use crate::{
    ApiResult, AppError, Shared, auth, bad, cloud_auth::HostIdentity, cloud_projects, db,
    instances, not_found,
};
use axum::{
    Json,
    extract::{ConnectInfo, Path, State},
    http::{HeaderMap, StatusCode},
};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashMap, net::SocketAddr, process::Stdio, sync::Arc, time::Duration};
use tokio::{
    process::{Child, Command},
    sync::Mutex,
    time::{sleep, timeout},
};

pub mod monitoring;
pub mod native;

const BASE: &str = "https://compute.googleapis.com/compute/v1/projects";
const PUBLIC: &str = "SELECT id,project,name,zone,machine,disk,model,task,image,status,message,created_at,monitoring,max_run,started,context,idle,spot,
    uid!='' AS provisioned, status='failed' AND action='watch' AND misses>0 AS retrying, CASE WHEN status='ready' AND task NOT IN ('speech','native') THEN 'gcp-vm-'||id END AS provider_id FROM vm_models";
use crate::vm_plan::{self, CPUS, PRESETS as MODELS, REGIONS};
type Reply = ApiResult<Json<Value>>;
type Tunnel = Arc<Mutex<Option<(Child, u16)>>>;

/// One IAP tunnel per VM. Each has its own lock, so a VM that is slow to open does not
/// hold up the others.
#[derive(Default)]
pub struct Tunnels(std::sync::Mutex<HashMap<String, Tunnel>>);

impl Tunnels {
    fn slot(&self, id: &str) -> Tunnel {
        self.0.lock().unwrap().entry(id.into()).or_default().clone()
    }
    /// The process ends with its last user. One that is still opening is dropped when done.
    fn close(&self, id: &str) {
        self.0.lock().unwrap().remove(id);
    }
}

fn schema(db: &db::Db) -> rusqlite::Result<()> {
    db.exec(
        "CREATE TABLE IF NOT EXISTS vm_models (
        id TEXT PRIMARY KEY, project TEXT NOT NULL, account TEXT NOT NULL, name TEXT NOT NULL,
        zone TEXT NOT NULL, machine TEXT NOT NULL, disk INTEGER NOT NULL, model TEXT NOT NULL,
        secret TEXT NOT NULL, uid TEXT NOT NULL DEFAULT '', status TEXT NOT NULL DEFAULT 'creating',
        action TEXT NOT NULL DEFAULT 'create', message TEXT NOT NULL DEFAULT '',
        touched INTEGER NOT NULL DEFAULT 0, stage_since REAL NOT NULL DEFAULT 0,
        rev INTEGER NOT NULL DEFAULT 0, next REAL NOT NULL DEFAULT 0, created_at REAL NOT NULL,
        UNIQUE(project,zone,name))",
        [],
    )?;
    // Columns added after the first release, oldest first.
    for (name, kind) in [
        ("revision", "TEXT NOT NULL DEFAULT ''"),
        ("gated", "INTEGER NOT NULL DEFAULT 0"),
        ("task", "TEXT NOT NULL DEFAULT 'chat'"),
        ("projector", "TEXT"),
        ("image", "TEXT NOT NULL DEFAULT ''"),
        ("monitoring", "INTEGER NOT NULL DEFAULT 0"),
        // Seconds a VM may run before Google stops it. Zero means no limit.
        ("max_run", "INTEGER NOT NULL DEFAULT 0"),
        ("started", "TEXT NOT NULL DEFAULT ''"),
        // Consecutive checks that could not reach Google Cloud or the VM.
        ("misses", "INTEGER NOT NULL DEFAULT 0"),
        // Tokens of chat history. Zero is a VM from before this was a choice.
        ("context", "INTEGER NOT NULL DEFAULT 0"),
        // Seconds without requests before the VM powers off. Null when it cannot.
        ("idle", "INTEGER"),
        // Cheaper capacity that Google can take back at any time.
        ("spot", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        if db
            .query_one(
                "SELECT 1 FROM pragma_table_info('vm_models') WHERE name=?",
                [name],
            )?
            .is_none()
        {
            db.exec(
                &format!("ALTER TABLE vm_models ADD COLUMN {name} {kind}"),
                [],
            )?;
        }
    }
    // Older databases registered every ready VM as a chat provider.
    db.exec("DROP TRIGGER IF EXISTS vm_provider", [])?;
    // Recreated on every start so that existing databases also skip plain VMs.
    db.exec("DROP TRIGGER IF EXISTS vm_chat_provider", [])?;
    db.exec("CREATE TRIGGER vm_chat_provider AFTER UPDATE OF status ON vm_models
        WHEN NEW.status='ready' AND NEW.task NOT IN ('speech','native') BEGIN
        INSERT INTO providers(id,name,base_url,models,enabled,builtin,created_at)
        VALUES('gcp-vm-'||NEW.id,'VM · '||NEW.name,'iap://'||NEW.name||'/v1',NEW.model,1,1,NEW.created_at)
        ON CONFLICT(id) DO UPDATE SET enabled=1 WHERE providers.builtin=1; END", [])?;
    db.exec(
        "CREATE TRIGGER IF NOT EXISTS vm_pause AFTER UPDATE OF status ON vm_models
        WHEN NEW.status!='ready' BEGIN UPDATE providers SET enabled=0
        WHERE id='gcp-vm-'||NEW.id AND builtin=1; END",
        [],
    )?;
    db.exec(
        "CREATE TRIGGER IF NOT EXISTS vm_remove AFTER DELETE ON vm_models
        BEGIN DELETE FROM providers WHERE id='gcp-vm-'||OLD.id AND builtin=1; END",
        [],
    )?;
    Ok(())
}

fn s<'a>(r: &'a Value, key: &str) -> &'a str {
    r[key].as_str().unwrap_or_default()
}
/// A problem that can pass without the user, such as a dropped connection.
fn unavailable(msg: impl Into<String>) -> AppError {
    AppError(StatusCode::SERVICE_UNAVAILABLE, msg.into())
}
fn host_error() -> AppError {
    bad("Jalankan dashboard dengan login di Cloud Shell pada project dan akun pembuat VM.")
}
pub(crate) async fn identity(st: &Shared) -> ApiResult<(String, String)> {
    let project = instances::shell_project()
        .filter(|_| st.cfg.auth_enabled())
        .ok_or_else(host_error)?;
    let Some(HostIdentity::Gcloud(account)) = st.cloud_auth.host().await else {
        return Err(host_error());
    };
    Ok((project, account))
}
async fn authorize(st: &Shared, row: &Value) -> ApiResult<()> {
    let (project, account) = identity(st).await?;
    if row["project"] != project || row["account"] != account {
        return Err(host_error());
    }
    Ok(())
}

pub async fn list(State(st): State<Shared>) -> Reply {
    let host = identity(&st).await.ok();
    let mut rows = st.db.query(
        &format!(
            "{PUBLIC} WHERE project=? AND account=? AND task!='native' ORDER BY created_at DESC"
        ),
        params![host.as_ref().map(|a| &a.0), host.as_ref().map(|a| &a.1)],
    )?;
    offer_zones(&mut rows);
    Ok(Json(json!({
        "project": host.as_ref().map(|a| &a.0), "account": host.as_ref().map(|a| &a.1),
        "deployments": rows, "cpus": CPUS,
        "models": MODELS.iter().map(|(id,params,min,_)| json!({"id":id,"params":params,"min":min})).collect::<Vec<_>>(),
        "regions": REGIONS.iter().map(|(id,name,rate)| json!({"id":id,"name":name,"rate":rate})).collect::<Vec<_>>()
    })))
}

#[derive(Deserialize)]
pub struct Create {
    project: String,
    name: String,
    zone: String,
    cpu: u32,
    disk: u32,
    model: String,
    #[serde(default)]
    machine: String,
    #[serde(default)]
    revision: String,
    task: Option<String>,
    #[serde(default)]
    monitoring: bool,
    #[serde(default)]
    max_run: u32,
    /// Zero lets the planner choose.
    #[serde(default)]
    context: u32,
    #[serde(default)]
    idle: u32,
    #[serde(default)]
    spot: bool,
    confirm: bool,
}
/// Google accepts limits from 30 seconds to 120 days.
fn check_limit(seconds: u32) -> ApiResult<()> {
    if seconds != 0 && !(30..=10_368_000).contains(&seconds) {
        return Err(bad(
            "Batas waktu menyala harus antara 30 detik dan 120 hari.",
        ));
    }
    Ok(())
}
fn check_idle(seconds: u32) -> ApiResult<()> {
    if seconds != 0 && !(300..=86_400).contains(&seconds) {
        return Err(bad("Waktu tidak dipakai harus antara 5 menit dan 24 jam."));
    }
    Ok(())
}
fn check_names(project: &str, name: &str) -> ApiResult<()> {
    if !cloud_projects::valid_project(project)
        || !regex::Regex::new(r"^[a-z]([a-z0-9-]{0,61}[a-z0-9])?$")
            .unwrap()
            .is_match(name)
    {
        return Err(bad("Project atau nama VM tidak valid."));
    }
    Ok(())
}

/// Adds a VM from a backup. The action that was running then is not repeated. The worker
/// reads the real state from Google Cloud first.
pub(crate) fn restore(
    conn: &rusqlite::Connection,
    mut row: Value,
) -> rusqlite::Result<db::Outcome> {
    let matches = |key, pattern: &str| regex::Regex::new(pattern).unwrap().is_match(s(&row, key));
    if check_names(s(&row, "project"), s(&row, "name")).is_err()
        || !matches("id", "^[0-9a-f]{16}$")
        || !matches("uid", "^[0-9]{1,20}$")
        || !matches("zone", "^[a-z]+-[a-z]+[0-9]+-[a-z]$")
    {
        return Ok(db::Outcome::Invalid);
    }
    row["action"] = json!("watch");
    row["status"] = json!("checking");
    row["message"] = json!("");
    for key in ["rev", "next", "stage_since", "misses"] {
        row[key] = json!(0);
    }
    db::insert_missing(conn, "vm_models", &row)
}

fn validate(input: &Create, plan: &vm_plan::Plan) -> ApiResult<String> {
    if let Some(access) = &plan.access
        && !access.allowed
    {
        return Err(bad(access.message.clone()));
    }
    if !input.confirm {
        return Err(bad("Konfirmasikan pembuatan VM, aktivasi API, dan biaya."));
    }
    check_names(&input.project, &input.name)?;
    if input.revision != plan.revision || input.task.as_deref().is_some_and(|t| t != plan.task) {
        return Err(bad(
            "Revisi atau dukungan model berubah. Baca ulang model untuk memperbarui estimasi.",
        ));
    }
    let machine = if input.machine.is_empty() {
        format!("e2-standard-{}", input.cpu)
    } else {
        input.machine.clone()
    };
    if !plan.options.iter().any(|c| {
        c.machine == machine
            && c.cpu == input.cpu
            && c.zones.contains(&input.zone)
            && (c.disk..=200).contains(&input.disk)
    }) {
        return Err(bad(
            "Mesin, zona atau disk tidak cocok dengan kebutuhan model.",
        ));
    }
    Ok(machine)
}

fn enqueue(db: &db::Db, input: &Create, account: &str, plan: &vm_plan::Plan) -> ApiResult<Value> {
    let machine = validate(input, plan)?;
    check_limit(input.max_run)?;
    check_idle(input.idle)?;
    let id = db::new_id();
    let count = db.exec(
        "INSERT INTO vm_models(id,project,account,name,zone,machine,disk,model,secret,created_at,revision,gated,task,projector,monitoring,max_run,context,idle,spot)
        VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(project,zone,name) DO NOTHING",
        params![
            id,
            input.project,
            account,
            input.name,
            input.zone,
            machine,
            input.disk,
            plan.model,
            hex::encode(rand::random::<[u8; 32]>()),
            db::now(), plan.revision, plan.access.is_some(), plan.task, plan.projector, input.monitoring, input.max_run, plan.context, input.idle, input.spot
        ],
    )?;
    if count == 0 {
        return Err(bad("Nama VM sudah terdaftar di zona ini."));
    }
    db.query_one(&format!("{PUBLIC} WHERE id=?"), [&id])?
        .ok_or_else(|| not_found("VM tidak ditemukan."))
}
pub async fn create(State(st): State<Shared>, Json(input): Json<Create>) -> Reply {
    if !input.confirm {
        return Err(bad("Konfirmasikan pembuatan VM, aktivasi API, dan biaya."));
    }
    let (project, account) = identity(&st).await?;
    if input.project != project {
        return Err(host_error());
    }
    let plan = vm_plan::resolve(&st, &input.model, input.context).await?;
    let machine = validate(&input, &plan)?;
    crate::vm_check::require_gpu(&st, &project, &input.zone, &machine, input.spot).await?;
    enqueue(&st.db, &input, &account, &plan).map(Json)
}

#[derive(Deserialize)]
pub struct EnableChecks {
    project: String,
    confirm: bool,
}

pub async fn enable_checks(State(st): State<Shared>, Json(input): Json<EnableChecks>) -> Reply {
    if !input.confirm {
        return Err(bad(
            "Konfirmasikan aktivasi Cloud Billing API dan Compute Engine API.",
        ));
    }
    enable_services(
        &st,
        &input.project,
        &[
            "services",
            "enable",
            "cloudbilling.googleapis.com",
            "compute.googleapis.com",
        ],
    )
    .await
}

pub async fn enable_quota_api(State(st): State<Shared>, Json(input): Json<EnableChecks>) -> Reply {
    if !input.confirm {
        return Err(bad("Konfirmasikan aktivasi Cloud Quotas API."));
    }
    enable_services(
        &st,
        &input.project,
        &["services", "enable", "cloudquotas.googleapis.com"],
    )
    .await
}

pub async fn enable_monitoring(State(st): State<Shared>, Json(input): Json<EnableChecks>) -> Reply {
    if !input.confirm {
        return Err(bad("Konfirmasikan aktivasi Cloud Monitoring API."));
    }
    enable_services(
        &st,
        &input.project,
        &["services", "enable", "monitoring.googleapis.com"],
    )
    .await
}

async fn enable_services(st: &Shared, requested: &str, args: &[&str]) -> Reply {
    let (project, account) = identity(st).await?;
    if requested != project {
        return Err(host_error());
    }
    run(&json!({"project":project, "account":account}), args).await?;
    Ok(Json(json!({"enabled":true})))
}

#[derive(Deserialize)]
pub struct Confirm {
    confirm: bool,
    name: String,
    max_run: Option<u32>,
    idle: Option<u32>,
    /// Another zone for a VM that was never created.
    zone: Option<String>,
}
fn lookup(db: &db::Db, id: &str) -> ApiResult<Value> {
    db.query_one("SELECT * FROM vm_models WHERE id=?", [id])?
        .ok_or_else(|| not_found("VM tidak ditemukan."))
}

pub async fn chat_target(st: &Shared, id: &str, sending: bool) -> ApiResult<(String, String)> {
    let row = lookup(&st.db, id)?;
    authorize(st, &row).await?;
    if row["task"] == "speech" {
        return Err(bad("VM ini khusus transkripsi suara."));
    }
    if is_native(&row) {
        return Err(bad("VM ini tidak menjalankan model."));
    }
    if sending && row["status"] != "ready" {
        return Err(bad("VM belum siap. Periksa status di Daftar VM."));
    }
    Ok((format!("gcp-vm-{id}"), s(&row, "model").to_owned()))
}
fn queue_action(db: &db::Db, row: &Value, action: &str, input: Confirm) -> ApiResult<()> {
    if !input.confirm || input.name != row["name"] {
        return Err(bad("Konfirmasikan nama VM."));
    }
    let status = s(row, "status");
    let (action, next) = match action {
        "delete" if status != "deleting" => ("delete", "deleting"),
        "start" if status == "stopped" => ("start", "starting"),
        "stop"
            if !s(row, "uid").is_empty()
                && !matches!(status, "stopped" | "stopping" | "deleting") =>
        {
            ("stop", "stopping")
        }
        "retry" if status == "failed" && row["action"] == "create" => ("create", "creating"),
        "retry" if status == "failed" => ("watch", "checking"),
        _ => return Err(bad("Aksi tidak tersedia untuk status ini.")),
    };
    // Changing the schedule of a Spot VM can turn it into a standard one, so its limit is fixed.
    let limit = input.max_run.filter(|_| action == "start" && !is_spot(row));
    check_limit(limit.unwrap_or(0))?;
    // VMs from before this option have no script that could power them off.
    let idle = input
        .idle
        .filter(|_| action == "start" && !row["idle"].is_null());
    check_idle(idle.unwrap_or(0))?;
    let zone = input.zone.filter(|_| action == "create");
    if let Some(zone) = &zone {
        if row["message"] != NO_STOCK || !s(row, "uid").is_empty() {
            return Err(bad("Zona hanya bisa diganti kalau VM belum dibuat."));
        }
        vm_plan::machine(s(row, "machine"), zone)?;
        let taken = db.query_one(
            "SELECT 1 FROM vm_models WHERE project=? AND zone=? AND name=? AND id!=?",
            params![s(row, "project"), zone, s(row, "name"), s(row, "id")],
        )?;
        if taken.is_some() {
            return Err(bad("Nama VM sudah terdaftar di zona ini."));
        }
    }
    if db.exec("UPDATE vm_models SET action=?,status=?,message='',rev=rev+1,next=0,stage_since=0,misses=0,max_run=COALESCE(?,max_run),idle=COALESCE(?,idle),zone=COALESCE(?,zone) WHERE id=? AND rev=? AND status=?",
        params![action,next,limit,idle,zone,s(row,"id"),row["rev"].as_i64(),status])? == 0 {
        return Err(bad("Status VM berubah. Segarkan halaman."));
    }
    Ok(())
}
pub async fn action(
    State(st): State<Shared>,
    Path((id, action)): Path<(String, String)>,
    Json(input): Json<Confirm>,
) -> Reply {
    let row = lookup(&st.db, &id)?;
    authorize(&st, &row).await?;
    queue_action(&st.db, &row, &action, input)?;
    Ok(Json(json!({"queued":true})))
}

#[derive(Deserialize)]
pub struct KeyRequest {
    login_password: Option<String>,
}

/// The VM key, sent only on request and after the dashboard password. It works only through an IAP tunnel, which Google opens
/// for accounts with access to this VM.
pub async fn api_key(
    State(st): State<Shared>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(input): Json<KeyRequest>,
) -> Reply {
    let row = lookup(&st.db, &id)?;
    authorize(&st, &row).await?;
    let ip = auth::client_ip(&st, addr, &headers);
    auth::confirm_password(&st, ip, input.login_password.as_deref())?;
    if is_native(&row) {
        return Err(bad("VM ini tidak menjalankan model."));
    }
    Ok(Json(json!({"key": row["secret"]})))
}

/// Google has no free machine of this type in the zone. More quota would not help.
const NO_STOCK: &str = "Google sedang kehabisan mesin ini di zona yang dipilih. Ini bukan masalah kuota. Coba zona lain, atau coba lagi nanti.";
const NO_STOCK_START: &str = "VM belum menyala karena Google sedang kehabisan mesin ini di zonanya. Coba nyalakan lagi nanti. Disk tetap tersimpan dan ditagih.";
const PREEMPTED: &str = "Google mengambil kembali kapasitas VM Spot ini. Nyalakan lagi untuk melanjutkan. Disk tetap tersimpan dan ditagih.";
const DISK_BILLED: &str = "Disk tetap tersimpan dan ditagih.";

fn out_of_stock(stderr: &str) -> bool {
    let text = stderr.to_ascii_lowercase();
    [
        "resource_pool_exhausted",
        "does not have enough resources available",
        "is currently unavailable in the",
    ]
    .iter()
    .any(|sign| text.contains(sign))
}

/// Adds the other zones that offer the machine to a VM that found no stock.
fn offer_zones(rows: &mut [Value]) {
    for row in rows {
        if row["status"] != "failed" || row["provisioned"] != 0 || row["message"] != NO_STOCK {
            continue;
        }
        let mut zones = vm_plan::zones(s(row, "machine"));
        zones.retain(|zone| zone["id"] != row["zone"]);
        row["zones"] = json!(zones);
    }
}

fn gcloud(row: &Value, args: &[&str]) -> Command {
    let mut cmd = Command::new("gcloud");
    cmd.args(args)
        .arg(format!("--project={}", s(row, "project")))
        .arg(format!("--account={}", s(row, "account")))
        .args(["--quiet", "--format=none"])
        .env("CLOUDSDK_CORE_DISABLE_PROMPTS", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .kill_on_drop(true);
    cmd
}
async fn run(row: &Value, args: &[&str]) -> ApiResult<()> {
    let output = timeout(Duration::from_secs(300), gcloud(row, args).output())
        .await
        .map_err(|_| bad("Google Cloud belum merespons. Periksa status VM sebelum mencoba lagi."))?
        .map_err(|_| bad("gcloud tidak tersedia."))?;
    if !output.status.success() {
        let mut message = String::from_utf8_lossy(&output.stderr).into_owned();
        if out_of_stock(&message) {
            return Err(bad(NO_STOCK));
        }
        if !s(row, "secret").is_empty() {
            message = message.replace(s(row, "secret"), "[redacted]");
        }
        return Err(bad(message.chars().take(800).collect::<String>()));
    }
    Ok(())
}
fn compute_url(row: &Value) -> String {
    format!(
        "{BASE}/{}/zones/{}/instances/{}",
        s(row, "project"),
        s(row, "zone"),
        s(row, "name")
    )
}
async fn read(st: &Shared, url: String) -> ApiResult<Option<Value>> {
    let token = st.cloud_auth.token(None).await.map_err(unavailable)?;
    match cloud_projects::google_json(st.http.get(url), &token).await {
        Ok(body) => Ok(Some(body)),
        Err(e) if e.0 == StatusCode::NOT_FOUND => Ok(None),
        Err(e) => Err(e),
    }
}
/// Whether Google stopped this VM to use its capacity since the last start.
async fn preempted(st: &Shared, row: &Value, vm: &Value) -> bool {
    let url = format!(
        "{BASE}/{}/zones/{}/operations?filter={}&fields=items(targetId,insertTime)",
        s(row, "project"),
        s(row, "zone"),
        "operationType%3D%22compute.instances.preempted%22"
    );
    // Only the message depends on it.
    let found = read(st, url).await.ok().flatten().unwrap_or_default();
    was_preempted(&found, vm)
}
fn was_preempted(operations: &Value, vm: &Value) -> bool {
    // Google writes both times in the same zone and format.
    operations["items"].as_array().is_some_and(|all| {
        all.iter().any(|op| {
            op["targetId"] == vm["id"] && s(op, "insertTime") > s(vm, "lastStartTimestamp")
        })
    })
}

/// The last part of the serial console, where the startup script writes.
pub async fn log(State(st): State<Shared>, Path(id): Path<String>) -> Reply {
    let row = lookup(&st.db, &id)?;
    authorize(&st, &row).await?;
    let missing = || not_found("VM ini belum dibuat atau sudah dihapus di Google Cloud.");
    let url = compute_url(&row);
    let vm = read(&st, format!("{url}?fields=id,labels"))
        .await?
        .ok_or_else(missing)?;
    if !owned(&row, &vm) {
        return Err(missing());
    }
    let output = read(&st, format!("{url}/serialPort?port=1&start=-{LOG_BYTES}"))
        .await?
        .ok_or_else(missing)?;
    Ok(Json(
        json!({"lines": log_lines(s(&output, "contents"), s(&row, "secret"))}),
    ))
}
const LOG_BYTES: u32 = 250_000;

/// Readable lines without terminal codes, the VM key, or signed download links.
fn log_lines(raw: &str, secret: &str) -> Vec<String> {
    let codes = regex::Regex::new(r"\x1b\[[0-9;?]*[A-Za-z]|\x1b[()][A-Z0-9]|\x1b.").unwrap();
    let signed = regex::Regex::new(r#"(https?://[^\s?"']+)\?[^\s"']+"#).unwrap();
    let mut text = codes.replace_all(raw, "").into_owned();
    if !secret.is_empty() {
        text = text.replace(secret, "[redacted]");
    }
    let text = signed.replace_all(&text, "$1?[redacted]");
    text.lines()
        // A progress bar rewrites its line. Only the last state matters.
        .map(|line| line.trim_end().rsplit('\r').next().unwrap_or_default())
        .map(|line| {
            line.chars()
                .filter(|c| !c.is_control() || *c == '\t')
                .collect::<String>()
        })
        .filter(|line| !line.trim().is_empty())
        .collect()
}
fn owned(row: &Value, vm: &Value) -> bool {
    vm["labels"]["llmd-vm"] == row["id"]
        && !s(vm, "id").is_empty()
        && (s(row, "uid").is_empty() || vm["id"] == row["uid"])
}
/// The firewall rules of one VM: its name suffix and gcloud arguments. The default network
/// of Google opens SSH to the internet at priority 65534. The second rule closes it for this
/// VM, and rules that the user adds at the usual priority still win.
fn firewall_rules(row: &Value) -> [(&'static str, [&'static str; 3]); 2] {
    let allow = if is_native(row) {
        "--allow=tcp:22"
    } else {
        "--allow=tcp:11435"
    };
    [
        (
            "",
            [allow, "--source-ranges=35.235.240.0/20", "--priority=1000"],
        ),
        (
            "-ssh",
            ["--action=DENY", "--rules=tcp:22", "--priority=65000"],
        ),
    ]
}
async fn firewall(st: &Shared, row: &Value, remove: bool) -> ApiResult<()> {
    let tag = format!("llmd-{}", s(row, "id"));
    for (suffix, args) in firewall_rules(row) {
        let name = format!("{tag}{suffix}");
        let url = format!("{BASE}/{}/global/firewalls/{name}", s(row, "project"));
        if let Some(rule) = read(st, url).await? {
            if rule["targetTags"] != json!([tag]) || rule["description"] != tag {
                return Err(bad("Aturan firewall ini bukan milik deployment."));
            }
            if remove {
                run(row, &["compute", "firewall-rules", "delete", &name]).await?;
            }
        } else if !remove {
            let target = format!("--target-tags={tag}");
            let description = format!("--description={tag}");
            let mut command = vec![
                "compute",
                "firewall-rules",
                "create",
                &name,
                "--network=default",
                "--direction=INGRESS",
                &target,
                &description,
            ];
            command.extend(args);
            run(row, &command).await?;
        }
    }
    Ok(())
}

/// A plain VM has no inference server or chat provider.
fn is_native(row: &Value) -> bool {
    row["task"] == "native"
}
fn is_spot(row: &Value) -> bool {
    row["spot"] == 1
}
fn gpu(row: &Value) -> bool {
    !s(row, "machine").starts_with("e2-")
}
fn context(row: &Value) -> u64 {
    match row["context"].as_u64() {
        Some(tokens) if tokens > 0 => tokens,
        _ => vm_plan::shortest(s(row, "task")).into(),
    }
}
fn startup(row: &Value) -> String {
    include_str!("vm-startup.sh")
        .replace("@PROJECTOR@", s(row, "projector"))
        .replace("@VISION_PROBE@", include_str!("vm-vision.py"))
        .replace("@TASK@", s(row, "task"))
        .replace(
            "@OPS_AGENT@",
            if monitoring::enabled(row) {
                monitoring::SCRIPT
            } else {
                "exit 0"
            },
        )
        .replace("@TRANSFORMERS@", include_str!("vm-transformers.py"))
        .replace("@GATED@", if row["gated"] == 1 { "yes" } else { "no" })
        .replace(
            "@RECEIVER@",
            if row["gated"] == 1 {
                include_str!("vm-receive.py")
            } else {
                ""
            },
        )
        .replace("@MODEL@", s(row, "model"))
        .replace("@CONTEXT@", &context(row).to_string())
        .replace("@IDLE@", include_str!("vm-idle.sh"))
        .replace("@GPU@", if gpu(row) { "yes" } else { "no" })
        .replace("@REVISION@", s(row, "revision"))
        .replace("@KEY@", s(row, "secret"))
        .replace("@IMAGE@", crate::cloud_run::IMAGE)
}
/// Read by vm-idle.sh every minute, so the choice can change between runs.
fn idle_metadata(row: &Value) -> String {
    format!("llmd-idle={}", row["idle"].as_u64().unwrap_or(0))
}
fn instance_args(row: &Value, startup: Option<&std::path::Path>) -> ApiResult<Vec<String>> {
    let id = s(row, "id");
    let mut args = vec![
        "compute".into(),
        "instances".into(),
        "create".into(),
        s(row, "name").into(),
        format!("--zone={}", s(row, "zone")),
        format!("--machine-type={}", s(row, "machine")),
        "--network=default".into(),
        "--boot-disk-type=pd-balanced".into(),
        "--boot-disk-auto-delete".into(),
        format!("--boot-disk-size={}GB", row["disk"]),
        format!("--labels=llmd-vm={id}"),
        format!("--tags=llmd-{id}"),
    ];
    if monitoring::enabled(row) {
        args.push(format!(
            "--service-account={}",
            monitoring::account(s(row, "project"))
        ));
        args.push(format!("--scopes={}", monitoring::SCOPE));
    } else {
        args.push("--no-service-account".into());
        args.push("--no-scopes".into());
    }
    // Only model VMs report their setup stage through guest attributes.
    if startup.is_some() && !is_native(row) {
        args.push(format!(
            "--metadata=enable-guest-attributes=TRUE,block-project-ssh-keys=TRUE,{}",
            idle_metadata(row)
        ));
    } else {
        args.push("--metadata=block-project-ssh-keys=TRUE".into());
    }
    if let Some(file) = startup {
        args.push(format!(
            "--metadata-from-file=startup-script={}",
            file.display()
        ));
    }
    let limit = row["max_run"].as_u64().filter(|n| *n > 0);
    if let Some(limit) = limit {
        args.push(format!("--max-run-duration={limit}s"));
    }
    if is_spot(row) {
        args.push("--provisioning-model=SPOT".into());
    }
    if limit.is_some() || is_spot(row) {
        // Keeps the disk, so the VM can start again.
        args.push("--instance-termination-action=STOP".into());
    }
    let (project, family) = if is_native(row) {
        native::image(s(row, "image")).ok_or_else(|| bad("Sistem operasi tidak didukung."))?
    } else if gpu(row) {
        ("ubuntu-os-cloud", "ubuntu-2404-lts-amd64")
    } else {
        ("debian-cloud", "debian-12")
    };
    args.push(format!("--image-project={project}"));
    args.push(format!("--image-family={family}"));
    if gpu(row) {
        args.push("--maintenance-policy=TERMINATE".into());
        // G2 and A2 machines include a fixed accelerator. N1 requires an attachment.
        if s(row, "machine").starts_with("n1-") {
            args.push("--accelerator=type=nvidia-tesla-t4,count=1".into());
        }
    }
    Ok(args)
}
/// Seconds from the last start until Google stops the VM. The API sends int64 as text.
pub(crate) fn run_limit(vm: &Value) -> u64 {
    let seconds = &vm["scheduling"]["maxRunDuration"]["seconds"];
    seconds
        .as_u64()
        .or_else(|| seconds.as_str()?.parse().ok())
        .unwrap_or(0)
}
/// Scheduling changes to make before a start. Google accepts them only on a stopped VM.
fn limit_args(row: &Value, vm: &Value) -> Option<Vec<String>> {
    let wanted = row["max_run"].as_u64().unwrap_or(0);
    if wanted == run_limit(vm) || is_spot(row) {
        return None;
    }
    let mut args = if wanted > 0 {
        vec![
            format!("--max-run-duration={wanted}s"),
            "--instance-termination-action=STOP".into(),
        ]
    } else {
        vec![
            "--clear-max-run-duration".into(),
            "--clear-instance-termination-action".into(),
        ]
    };
    if gpu(row) {
        // The request replaces the maintenance policy, and GPU machines cannot migrate.
        args.push("--maintenance-policy=TERMINATE".into());
    }
    Some(args)
}
async fn create_instance(row: &Value, startup: Option<&std::path::Path>) -> ApiResult<()> {
    let args = instance_args(row, startup)?;
    run(row, &args.iter().map(String::as_str).collect::<Vec<_>>()).await
}
async fn provision(st: &Shared, row: &Value) -> ApiResult<()> {
    let script = if !is_native(row) {
        startup(row)
    } else if monitoring::enabled(row) {
        monitoring::SCRIPT.to_owned()
    } else {
        return create_instance(row, None).await;
    };
    let id = s(row, "id");
    let file = st
        .cfg
        .data_dir
        .join(format!("startup-{id}-{}.sh", db::new_id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    use std::io::Write;
    options
        .open(&file)
        .and_then(|mut f| f.write_all(script.as_bytes()))
        .map_err(|_| bad("Tidak dapat menyiapkan skrip VM."))?;
    let result = create_instance(row, Some(&file)).await;
    let _ = std::fs::remove_file(file);
    result
}

// Only gcloud can open the forward. Never accept a provider URL from a VM or browser.
async fn forward(st: &Shared, row: &Value) -> ApiResult<u16> {
    let slot = st.tunnels.slot(s(row, "id"));
    let mut tunnel = slot.lock().await;
    if let Some((child, port)) = tunnel.as_mut()
        && matches!(child.try_wait(), Ok(None))
    {
        return Ok(*port);
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0")
        .map_err(|_| unavailable("Port IAP tidak tersedia."))?;
    let addr = listener
        .local_addr()
        .map_err(|_| unavailable("Port IAP tidak tersedia."))?;
    drop(listener);
    let mut child = gcloud(
        row,
        &[
            "compute",
            "start-iap-tunnel",
            s(row, "name"),
            "11435",
            &format!("--zone={}", s(row, "zone")),
            &format!("--local-host-port={addr}"),
        ],
    )
    .stderr(Stdio::null())
    .spawn()
    .map_err(|_| unavailable("Gagal menjalankan tunnel IAP."))?;
    for _ in 0..80 {
        if !matches!(child.try_wait(), Ok(None)) {
            break;
        }
        if tokio::net::TcpStream::connect(addr).await.is_ok() {
            *tunnel = Some((child, addr.port()));
            return Ok(addr.port());
        }
        sleep(Duration::from_millis(250)).await;
    }
    Err(unavailable(
        "Tunnel IAP gagal. Periksa izin IAP-secured Tunnel User dan akses firewall IAP ke port 11435.",
    ))
}
fn local_request(
    port: u16,
    row: &Value,
    method: reqwest::Method,
    path: &str,
) -> ApiResult<reqwest::RequestBuilder> {
    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        // Chat sets its own total. This ends a request when nothing arrives.
        .read_timeout(Duration::from_secs(600))
        .build()
        .map_err(|_| bad("Klien IAP gagal."))?;
    Ok(http
        .request(method, format!("http://127.0.0.1:{port}/v1{path}"))
        .bearer_auth(s(row, "secret")))
}
fn whisper_body(model: &str, audio: &[u8], boundary: &str) -> ApiResult<Vec<u8>> {
    if !(46..=4_000_000).contains(&audio.len())
        || !audio.starts_with(b"RIFF")
        || &audio[8..16] != b"WAVEfmt "
        || &audio[36..40] != b"data"
        || audio[20..28] != [1, 0, 1, 0, 128, 62, 0, 0]
        || audio[34..36] != [16, 0]
        || u32::from_le_bytes(audio[40..44].try_into().unwrap()) as usize != audio.len() - 44
    {
        return Err(bad("Gunakan rekaman WAV mono 16 kHz hingga dua menit."));
    }
    let mut body=format!("--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\n{model}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"voice.wav\"\r\nContent-Type: audio/wav\r\n\r\n").into_bytes();
    body.extend_from_slice(audio);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    Ok(body)
}

pub async fn transcribe(
    State(st): State<Shared>,
    Path(id): Path<String>,
    audio: axum::body::Bytes,
) -> Reply {
    let row = lookup(&st.db, &id)?;
    authorize(&st, &row).await?;
    if row["task"] != "speech" || row["status"] != "ready" {
        return Err(bad("VM transkripsi belum siap."));
    }
    let boundary = format!("llmd-{}", db::new_id());
    let body = whisper_body(s(&row, "model"), &audio, &boundary)?;
    let port = forward(&st, &row).await?;
    let response = local_request(port, &row, reqwest::Method::POST, "/audio/transcriptions")?
        .header(
            "Content-Type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(body)
        .send()
        .await
        .map_err(|_| bad("VM transkripsi tidak dapat dihubungi."))?;
    if !response.status().is_success() {
        return Err(bad("Model gagal memproses rekaman."));
    }
    let result: Value = response
        .json()
        .await
        .map_err(|_| bad("Respons transkripsi tidak valid."))?;
    let text = result["text"]
        .as_str()
        .filter(|t| !t.trim().is_empty())
        .ok_or_else(|| bad("Suara belum terdeteksi."))?;
    Ok(Json(json!({"text":text})))
}

pub async fn request(
    st: &Shared,
    id: &str,
    method: reqwest::Method,
    path: &str,
) -> Result<reqwest::RequestBuilder, String> {
    let row = lookup(&st.db, id).map_err(|e| e.1)?;
    authorize(st, &row).await.map_err(|e| e.1)?;
    if row["status"] != "ready" || !matches!(path, "/models" | "/chat/completions") {
        return Err("VM belum siap.".into());
    }
    let port = forward(st, &row).await.map_err(|e| e.1)?;
    local_request(port, &row, method, path).map_err(|e| e.1)
}

fn progress(
    db: &db::Db,
    row: &Value,
    action: &str,
    status: &str,
    message: &str,
    delay: f64,
) -> ApiResult<()> {
    db.exec(
        "UPDATE vm_models SET action=?, status=?,message=?,next=?,misses=0,
         stage_since=CASE WHEN stage_since=0 OR status!=? THEN ? ELSE stage_since END
         WHERE id=? AND rev=?",
        params![
            action,
            status,
            message,
            db::now() + delay,
            status,
            db::now(),
            s(row, "id"),
            row["rev"].as_i64()
        ],
    )?;
    Ok(())
}

/// Failed checks in a row before the card reports a problem.
const GRACE: i64 = 3;

/// Record a failed step. A dropped connection must not lock a healthy VM, so it is
/// checked again. Other errors wait for the user.
fn settle(db: &db::Db, row: &Value, error: &AppError) -> ApiResult<()> {
    let action = s(row, "action");
    let passing = error.0.is_server_error() || error.0 == StatusCode::TOO_MANY_REQUESTS;
    if !passing {
        return progress(db, row, action, "failed", &error.1, 300.0);
    }
    let misses = row["misses"].as_i64().unwrap_or(0) + 1;
    if misses >= GRACE {
        progress(db, row, action, "failed", &error.1, 60.0)?;
    }
    db.exec(
        "UPDATE vm_models SET misses=?1,
         next=CASE WHEN ?1<?2 THEN ?3 ELSE next END,
         message=CASE WHEN ?1<?2 THEN 'Koneksi terganggu. Memeriksa ulang…' ELSE message END
         WHERE id=?4 AND rev=?5",
        params![
            misses,
            GRACE,
            db::now() + 5.0 * misses as f64,
            s(row, "id"),
            row["rev"].as_i64()
        ],
    )?;
    Ok(())
}

fn answering(st: &Shared, id: &str) -> bool {
    st.answers.uses(&format!("gcp-vm-{id}"))
}

async fn check_deployment_quota(st: &Shared, row: &Value) -> ApiResult<()> {
    crate::vm_check::require_gpu(
        st,
        s(row, "project"),
        s(row, "zone"),
        s(row, "machine"),
        is_spot(row),
    )
    .await
}

async fn step(st: &Shared, row: &Value) -> ApiResult<()> {
    authorize(st, row).await.map_err(|e| unavailable(e.1))?;
    let db = &st.db;
    let id = s(row, "id");
    let name = s(row, "name");
    let zone = format!("--zone={}", s(row, "zone"));
    let action = s(row, "action");
    let url = compute_url(row);
    // No infrastructure was requested if validation or API activation failed.
    if action == "delete" && row["touched"] == 0 && s(row, "uid").is_empty() {
        db.exec(
            "DELETE FROM vm_models WHERE id=? AND action='delete' AND touched=0",
            [id],
        )?;
        return Ok(());
    }
    if action == "create" {
        progress(
            db,
            row,
            "create",
            "creating",
            "Memeriksa Compute Engine API dan IAP API…",
            0.0,
        )?;
        run(
            row,
            &[
                "services",
                "enable",
                "compute.googleapis.com",
                "iap.googleapis.com",
            ],
        )
        .await?;
        if lookup(db, id)?["rev"] != row["rev"] {
            return Ok(());
        }
    }
    let inspect = || {
        read(
            st,
            format!(
                "{url}?fields=id,status,labels,lastStartTimestamp,scheduling/maxRunDuration/seconds,networkInterfaces/accessConfigs/natIP"
            ),
        )
    };
    let mut result = inspect().await;
    if action == "create" {
        // Service enablement can take time to propagate to Compute.
        for seconds in [3, 6, 12] {
            if !matches!(&result,Err(e) if e.0 == StatusCode::FORBIDDEN) {
                break;
            }
            sleep(Duration::from_secs(seconds)).await;
            if lookup(db, id)?["rev"] != row["rev"] {
                return Ok(());
            }
            result = inspect().await;
        }
    }
    let vm = result?;
    if let Some(ref instance) = vm {
        if !owned(row, instance) {
            if action == "delete" && s(row, "uid").is_empty() {
                // A name collision must never let us remove somebody else's VM.
                firewall(st, row, true).await?;
                db.exec("DELETE FROM vm_models WHERE id=? AND action='delete'", [id])?;
                return Ok(());
            }
            return Err(bad(
                "Nama dipakai VM lain atau label/ID berubah. VM tersebut tidak disentuh.",
            ));
        }
        db.exec(
            "UPDATE vm_models SET uid=? WHERE id=? AND uid=''",
            params![s(instance, "id"), id],
        )?;
    }
    if action == "delete" {
        st.tunnels.close(id);
        if vm.is_some() {
            run(
                row,
                &[
                    "compute",
                    "instances",
                    "delete",
                    name,
                    &zone,
                    "--delete-disks=boot",
                ],
            )
            .await?;
        }
        firewall(st, row, true).await?;
        db.exec("DELETE FROM vm_models WHERE id=? AND action='delete'", [id])?;
        return Ok(());
    }
    if action == "create" && vm.is_none() && s(row, "uid").is_empty() {
        // Quota can change while queued. This also covers retries.
        check_deployment_quota(st, row).await?;
        if row["gated"] == 1 {
            // Verify the pinned files before incurring charges, including after a retry.
            // Generate fresh signed links only when the receiver is ready.
            crate::hf_hub::manifest(
                st,
                s(row, "model"),
                s(row, "revision"),
                row["projector"].as_str(),
            )
            .await?;
        }
        if monitoring::enabled(row) {
            progress(
                db,
                row,
                "create",
                "creating",
                "Menyiapkan service account monitoring…",
                0.0,
            )?;
            monitoring::prepare(row).await?;
        }
        if db.exec(
            "UPDATE vm_models SET touched=1 WHERE id=? AND rev=?",
            params![id, row["rev"].as_i64()],
        )? == 0
        {
            return Ok(());
        }
        progress(
            db,
            row,
            "create",
            "creating",
            "Menyiapkan akses privat IAP…",
            0.0,
        )?;
        firewall(st, row, false).await?;
        if lookup(db, id)?["rev"] != row["rev"] {
            return Ok(());
        }
        progress(
            db,
            row,
            "create",
            "creating",
            "Membuat VM Compute Engine…",
            0.0,
        )?;
        provision(st, row).await?;
        return progress(db, row, "watch", "creating", "Menunggu VM menyala…", 2.0);
    }
    let vm =
        vm.ok_or_else(|| bad("VM tidak ditemukan. Hapus catatan untuk membersihkan aturan IAP."))?;
    let state = s(&vm, "status");
    if action == "stop" && !matches!(state, "TERMINATED" | "STOPPING") {
        st.tunnels.close(id);
        run(row, &["compute", "instances", "stop", name, &zone]).await?;
        return progress(db, row, "watch", "stopped", DISK_BILLED, 60.0);
    }
    if action == "start" && state == "TERMINATED" {
        check_deployment_quota(st, row).await?;
        if lookup(db, id)?["rev"] != row["rev"] {
            return Ok(());
        }
        if let Some(args) = limit_args(row, &vm) {
            let mut command = vec!["compute", "instances", "set-scheduling", name, &zone];
            command.extend(args.iter().map(String::as_str));
            run(row, &command).await?;
        }
        if !row["idle"].is_null() {
            let metadata = format!("--metadata={}", idle_metadata(row));
            run(
                row,
                &[
                    "compute",
                    "instances",
                    "add-metadata",
                    name,
                    &zone,
                    &metadata,
                ],
            )
            .await?;
        }
        match run(row, &["compute", "instances", "start", name, &zone]).await {
            Err(e) if e.1 == NO_STOCK => {
                return progress(db, row, "watch", "stopped", NO_STOCK_START, 60.0);
            }
            result => result?,
        }
        return progress(
            db,
            row,
            "watch",
            "starting",
            if is_native(row) {
                "Menunggu VM menyala…"
            } else {
                "Menunggu server inferensi…"
            },
            5.0,
        );
    }
    if action == "watch" {
        // Limits can also be changed in the console, so show what Google enforces.
        db.exec(
            "UPDATE vm_models SET max_run=?,started=? WHERE id=? AND rev=? AND action='watch'",
            params![
                run_limit(&vm) as i64,
                s(&vm, "lastStartTimestamp"),
                id,
                row["rev"].as_i64()
            ],
        )?;
    }
    if state != "RUNNING" {
        st.tunnels.close(id);
        return match state {
            "TERMINATED" => {
                // Keep telling why the last start failed.
                let message = match s(row, "message") {
                    message @ (NO_STOCK_START | PREEMPTED) if row["status"] == "stopped" => message,
                    _ if is_spot(row)
                        && row["status"] != "stopped"
                        && preempted(st, row, &vm).await =>
                    {
                        PREEMPTED
                    }
                    _ => DISK_BILLED,
                };
                progress(db, row, "watch", "stopped", message, 60.0)
            }
            "STOPPING" => progress(db, row, "watch", "stopping", state, 5.0),
            _ => progress(db, row, "watch", "creating", state, 5.0),
        };
    }

    if is_native(row) {
        let message = vm["networkInterfaces"][0]["accessConfigs"][0]["natIP"]
            .as_str()
            .map(|ip| format!("IP publik {ip}"))
            .unwrap_or_default();
        return progress(db, row, "watch", "ready", &message, 45.0);
    }

    let attrs = read(
        st,
        format!("{url}/getGuestAttributes?queryPath=llmd%2Fstage"),
    )
    .await?;
    let stage = attrs
        .as_ref()
        .and_then(|a| a["queryValue"]["items"].as_array())
        .and_then(|arr| arr.iter().find(|item| item["key"] == "stage"))
        .and_then(|item| item["value"].as_str())
        .unwrap_or("");
    if s(row, "status") == "failed" && row["misses"] == 0 && stage != "ready" {
        // Setup failed and waits for the user. Keep looking only to notice when the VM stops.
        return progress(db, row, "watch", "failed", s(row, "message"), 300.0);
    }
    let since = row["stage_since"].as_f64().unwrap_or_default();
    if since > 0.0
        && (stage == row["status"] || (stage.is_empty() && row["status"] == "installing"))
        && matches!(
            stage,
            "" | "drivers" | "installing" | "starting" | "downloading"
        )
        && db::now() - since
            > if stage == "downloading" {
                2100.0
            } else {
                1200.0
            }
    {
        return Err(bad(
            "Tahap startup terlalu lama. Periksa guest attributes atau matikan dan nyalakan VM untuk mengulang instalasi.",
        ));
    }
    match stage {
        "authorizing" if row["gated"] == 1 => {
            if row["status"] == "authorizing" && since > 0.0 && db::now() - since > 600.0 {
                return Err(bad(
                    "Transfer izin model terlalu lama. Periksa koneksi IAP.",
                ));
            }
            progress(
                db,
                row,
                "watch",
                "authorizing",
                "Menyinkronkan file Hugging Face melalui IAP…",
                5.0,
            )?;
            let port = forward(st, row).await?;
            let manifest = crate::hf_hub::manifest(
                st,
                s(row, "model"),
                s(row, "revision"),
                row["projector"].as_str(),
            )
            .await?;
            if lookup(db, id)?["rev"] != row["rev"] {
                return Ok(());
            }
            let sent = local_request(port, row, reqwest::Method::POST, "/hub-files")?
                .timeout(Duration::from_secs(120))
                .json(&manifest)
                .send()
                .await;
            if !sent.is_ok_and(|r| r.status().is_success()) {
                st.tunnels.close(id);
                return progress(
                    db,
                    row,
                    "watch",
                    "authorizing",
                    "Menunggu koneksi unduhan melalui IAP…",
                    8.0,
                );
            }
            progress(
                db,
                row,
                "watch",
                "downloading",
                "Mengunduh model dari Hugging Face…",
                8.0,
            )
        }
        "failed-authorizing" => Err(bad(
            "Sinkronisasi Hugging Face belum selesai. Periksa token baca, lalu matikan dan nyalakan VM.",
        )),
        // An answer in progress proves the connection. A failed check would cut it off.
        "ready" if answering(st, id) => {
            progress(db, row, "watch", "ready", "Terhubung melalui IAP.", 45.0)
        }
        "ready" => {
            let port = forward(st, row).await?;
            let response = local_request(port, row, reqwest::Method::GET, "/models")?
                .timeout(Duration::from_secs(12))
                .send()
                .await;
            let mut found = false;
            if let Ok(response) = response
                && response.status().is_success()
                && let Ok(data) = response.json::<Value>().await
            {
                found = data["data"].as_array().is_some_and(|items| {
                    items
                        .iter()
                        .any(|m| s(m, "id").eq_ignore_ascii_case(s(row, "model")))
                });
            }
            if found {
                progress(db, row, "watch", "ready", "Terhubung melalui IAP.", 45.0)
            } else {
                st.tunnels.close(id);
                Err(unavailable(
                    "Model terpasang tetapi koneksi inferensi IAP belum siap. Coba lagi.",
                ))
            }
        }
        "drivers" | "installing" | "downloading" | "starting" => {
            progress(db, row, "watch", stage, "", 5.0)
        }
        "failed-drivers" => Err(bad(
            "Driver NVIDIA atau NVIDIA Container Toolkit gagal. Cek kuota dan kompatibilitas GPU.",
        )),
        "failed-installing" => Err(bad(
            "Instalasi Docker atau Ollama gagal. Periksa akses internet VM.",
        )),
        "failed-downloading" => Err(bad(
            "Unduhan model gagal. Periksa akses Hugging Face, jaringan, dan ruang disk.",
        )),
        "failed-starting" => Err(bad(
            "Model gagal dimuat. Periksa kompatibilitas runtime serta kapasitas RAM dan VRAM.",
        )),
        "failed-vision" => Err(bad(
            "Uji gambar gagal. Periksa kecocokan model GGUF dan proyektor mmproj serta kapasitas RAM VM.",
        )),
        _ => progress(
            db,
            row,
            "watch",
            "installing",
            "Menunggu skrip startup VM…",
            5.0,
        ),
    }
}
pub fn init(st: &Shared) -> rusqlite::Result<()> {
    schema(&st.db)?;
    st.db.exec(
        "UPDATE vm_models SET status='checking',next=0 WHERE status='ready'",
        [],
    )?;
    if instances::in_cloud_shell() && st.cfg.auth_enabled() {
        tokio::spawn(worker(st.clone()));
    }
    Ok(())
}
async fn worker(st: Shared) {
    let mut tasks = tokio::task::JoinSet::new();
    // VMs being checked, by task. A task that panics must release its VM too.
    let mut busy = HashMap::new();
    loop {
        while let Some(result) = tasks.try_join_next_with_id() {
            let task = match result {
                Ok((task, ())) => task,
                Err(e) => {
                    tracing::error!("VM check: {e}");
                    e.id()
                }
            };
            busy.remove(&task);
        }
        if let Ok((project, account)) = identity(&st).await {
            // Failed VMs are still observed, but only the user repeats a failed action.
            let rows = st.db.query(
                "SELECT * FROM vm_models WHERE next<=? AND project=? AND account=?
                AND (status!='failed' OR (action='watch' AND uid!='')) ORDER BY next",
                params![db::now(), project, account],
            );
            match rows {
                Ok(rows) => {
                    for row in rows {
                        if tasks.len() >= 4 {
                            break;
                        }
                        let id = s(&row, "id").to_owned();
                        if busy.values().any(|other| *other == id) {
                            continue;
                        }
                        let (st, vm) = (st.clone(), id.clone());
                        let task = tasks.spawn(async move {
                            if let Err(e) = step(&st, &row).await {
                                if !answering(&st, &id) {
                                    st.tunnels.close(&id);
                                }
                                if let Err(e) = settle(&st.db, &row, &e) {
                                    tracing::warn!("VM status: {}", e.1);
                                }
                            }
                        });
                        busy.insert(task.id(), vm);
                    }
                }
                Err(e) => tracing::warn!("VM queue: {e}"),
            }
        }
        sleep(Duration::from_secs(3)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn input() -> Create {
        Create {
            project: "sandbox-project".into(),
            name: "llm-test".into(),
            zone: "asia-southeast2-a".into(),
            cpu: 2,
            disk: 30,
            model: MODELS[0].0.into(),
            machine: String::new(),
            revision: String::new(),
            task: None,
            monitoring: false,
            max_run: 0,
            context: 0,
            idle: 0,
            spot: false,
            confirm: true,
        }
    }
    fn fixture() -> (db::Db, Value) {
        let db = db::Db::open(std::path::Path::new(":memory:")).unwrap();
        schema(&db).unwrap();
        let public = enqueue(
            &db,
            &input(),
            "dev@example.com",
            &vm_plan::preset(MODELS[0].0).unwrap(),
        )
        .unwrap();
        assert_eq!(public["status"], "creating");
        assert!(public.get("secret").is_none() && public.get("account").is_none());
        let row = lookup(&db, s(&public, "id")).unwrap();
        (db, row)
    }
    #[tokio::test]
    async fn a_slow_tunnel_does_not_hold_up_other_vms() {
        let tunnels = Tunnels::default();
        let slow = tunnels.slot("slow");
        let opening = slow.lock().await;
        assert!(tunnels.slot("other").try_lock().is_ok());
        // Two requests for one VM still share a single tunnel.
        assert!(tunnels.slot("slow").try_lock().is_err());
        // Stopping the VM does not wait for the tunnel either, and starts fresh.
        tunnels.close("slow");
        assert!(tunnels.slot("slow").try_lock().is_ok());
        drop(opening);
    }
    #[test]
    fn speech_deployments_accept_pcm_and_do_not_publish_chat_providers() {
        let (db, mut row) = fixture();
        db.exec("UPDATE vm_models SET task='speech',status='ready'", [])
            .unwrap();
        assert!(
            db.query_one("SELECT 1 FROM providers WHERE id LIKE 'gcp-vm-%'", [])
                .unwrap()
                .is_none()
        );
        row = lookup(&db, s(&row, "id")).unwrap();
        let script = startup(&row);
        assert!(script.contains("task='speech'") && !script.contains("@TRANSFORMERS@"));
        let mut audio=b"RIFF\x26\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\0\x7d\0\0\x02\0\x10\0data\x02\0\0\0\0\0".to_vec();
        let body = whisper_body("openai/whisper-small", &audio, "test").unwrap();
        assert!(body.ends_with(b"\r\n--test--\r\n"));
        audio[22] = 2;
        assert!(whisper_body("demo", &audio, "test").is_err());
        assert!(whisper_body("demo", b"", "test").is_err());
    }
    #[test]
    fn gated_vm_requires_access_and_embeds_only_the_receiver() {
        let (db, mut row) = fixture();
        let mut plan = vm_plan::preset(MODELS[0].0).unwrap();
        plan.access = Some(crate::hf_hub::Access::default());
        assert!(validate(&input(), &plan).is_err());
        plan.access.as_mut().unwrap().allowed = true;
        let mut create = input();
        create.name = "gated-model".to_owned();
        let public = enqueue(&db, &create, "dev@example.com", &plan).unwrap();
        assert!(!startup(&row).contains("class Receive"));
        row = lookup(&db, s(&public, "id")).unwrap();
        assert_eq!(row["gated"], 1);
        let script = startup(&row);
        assert!(script.contains("class Receive") && script.contains("gated='yes'"));
        assert!(!script.contains("HF_TOKEN") && !script.contains("@RECEIVER@"));
    }
    #[test]
    fn ssh_from_the_internet_is_closed_on_every_vm() {
        let (_, mut row) = fixture();
        for (task, port) in [("chat", "--allow=tcp:11435"), ("native", "--allow=tcp:22")] {
            row["task"] = json!(task);
            let [(_, open), (_, closed)] = firewall_rules(&row);
            assert_eq!(
                open,
                [port, "--source-ranges=35.235.240.0/20", "--priority=1000"]
            );
            // Below the IAP rule and above default-allow-ssh (65534).
            assert_eq!(
                closed,
                ["--action=DENY", "--rules=tcp:22", "--priority=65000"]
            );
        }
    }
    #[test]
    fn spot_vms_keep_their_disk_and_schedule() {
        let (db, _) = fixture();
        let plan = vm_plan::preset(MODELS[0].0).unwrap();
        let request = Create {
            name: "spot".into(),
            spot: true,
            ..input()
        };
        let public = enqueue(&db, &request, "dev@example.com", &plan).unwrap();
        assert_eq!(public["spot"], 1);
        let mut row = lookup(&db, s(&public, "id")).unwrap();
        for limit in [0, 3600] {
            row["max_run"] = json!(limit);
            let args = instance_args(&row, None).unwrap();
            assert!(args.contains(&"--provisioning-model=SPOT".into()));
            assert_eq!(
                args.iter()
                    .filter(|a| *a == "--instance-termination-action=STOP")
                    .count(),
                1
            );
            assert_eq!(args.contains(&"--max-run-duration=3600s".into()), limit > 0);
            assert!(limit_args(&row, &json!({})).is_none());
        }
        let vm = json!({"id":"7","lastStartTimestamp":"2026-12-29T01:00:00.000-08:00"});
        let at = |id: &str, time: &str| json!({"items":[{"targetId":id,"insertTime":time}]});
        assert!(was_preempted(
            &at("7", "2026-12-29T02:00:00.000-08:00"),
            &vm
        ));
        assert!(!was_preempted(
            &at("7", "2026-12-28T02:00:00.000-08:00"),
            &vm
        ));
        assert!(!was_preempted(
            &at("8", "2026-12-29T02:00:00.000-08:00"),
            &vm
        ));
        assert!(!was_preempted(&Value::Null, &vm));
    }
    #[test]
    fn the_startup_log_hides_keys_and_signed_links() {
        let raw = "\x1b[0;32m  OK  \x1b[0m Started nginx.\r\n\r\nstartup-script: Bearer abc123\n\
            10%\r50%\r100% done\ncurl https://cdn.hf.co/file?X-Amz-Signature=zzz&Expires=9 failed\n";
        assert_eq!(
            log_lines(raw, "abc123"),
            [
                "  OK   Started nginx.",
                "startup-script: Bearer [redacted]",
                "100% done",
                "curl https://cdn.hf.co/file?[redacted] failed",
            ]
        );
        assert_eq!(log_lines("a\n", ""), ["a"]);
    }
    #[test]
    fn validate_before_provisioning() {
        assert!(validate(&input(), &vm_plan::preset(MODELS[0].0).unwrap()).is_ok());
        for invalid in [
            Create {
                confirm: false,
                ..input()
            },
            Create { disk: 0, ..input() },
            Create {
                name: "--flags".into(),
                ..input()
            },
            Create {
                zone: "other-a".into(),
                ..input()
            },
            Create {
                model: "model; command".into(),
                ..input()
            },
            Create {
                model: MODELS[3].0.into(),
                ..input()
            },
        ] {
            assert!(
                vm_plan::preset(&invalid.model)
                    .is_none_or(|plan| validate(&invalid, &plan).is_err())
            );
        }
    }
    #[test]
    fn vision_deployment_keeps_its_projector_and_checks_the_image_path() {
        let (db, old) = fixture();
        assert!(old["projector"].is_null());
        let mut plan = vm_plan::preset(MODELS[0].0).unwrap();
        plan.model = "hf.co/owner/example-GGUF:example-Q4_K_M.gguf".into();
        plan.revision = "b".repeat(40);
        plan.task = "vision";
        plan.projector = Some("mmproj-F16.gguf".into());
        let mut request = input();
        request.name = "vision-test".into();
        request.revision = plan.revision.clone();
        request.task = Some("chat".into());
        assert!(validate(&request, &plan).is_err());
        request.task = Some("vision".into());
        let public = enqueue(&db, &request, "dev@example.com", &plan).unwrap();
        assert_eq!(public["task"], "vision");
        let row = lookup(&db, s(&public, "id")).unwrap();
        let script = startup(&row);
        assert!(script.contains("projector='mmproj-F16.gguf'"));
        assert!(script.contains("model='hf.co/owner/example-GGUF:example-Q4_K_M.gguf'"));
        assert!(script.contains("gpu='no'") && script.contains("-ngl 0 --no-mmproj-offload"));
        assert!(script.contains("$repo/resolve/$revision/$name"));
        assert!(script.contains("--mmproj \"/weights/$projector\""));
        assert!(script.contains("--alias \"$model\" --host 127.0.0.1 --port 11434"));
        assert!(
            script.find("Image inference failed").unwrap() < script.find("report ready").unwrap()
        );
        assert!(!script.contains("@VISION_PROBE@") && !script.contains("@PROJECTOR@"));
    }
    #[test]
    fn startup_and_identity_are_scoped_to_the_deployment() {
        let (db, mut row) = fixture();
        assert!(
            enqueue(
                &db,
                &input(),
                "dev@example.com",
                &vm_plan::preset(MODELS[0].0).unwrap()
            )
            .is_err()
        );
        let script = startup(&row);
        assert!(script.contains("hf.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF:Q4_K_M"));
        assert!(script.contains("127.0.0.1:11434") && script.contains("35.235.240.0/20"));
        assert!(script.contains(s(&row, "secret")) && !script.contains("@IMAGE@"));
        assert!(!script.contains("cloud-ops-agent") && !script.contains("@OPS_AGENT@"));
        row["monitoring"] = json!(1);
        assert!(startup(&row).contains("add-google-cloud-ops-agent-repo.sh"));
        let vm = json!({"id":"123","labels":{"llmd-vm":row["id"]}});
        assert!(owned(&row, &vm));
        assert!(!owned(&row, &json!({"id":"123","labels":{}})));
        row["uid"] = json!("456");
        assert!(!owned(&row, &vm));
    }
    #[test]
    fn provider_tracks_lifecycle_and_stale_checks_cannot_override_actions() {
        let (db, row) = fixture();
        let id = s(&row, "id");
        db.exec("UPDATE vm_models SET uid='123'", []).unwrap();
        let confirm = || Confirm {
            name: "llm-test".into(),
            confirm: true,
            max_run: None,
            idle: None,
            zone: None,
        };
        let enabled = || {
            db.query_one(
                "SELECT enabled FROM providers WHERE id=?",
                [format!("gcp-vm-{id}")],
            )
            .unwrap()
            .map(|r| r["enabled"].clone())
        };
        assert_eq!(enabled(), None);
        progress(&db, &row, "watch", "ready", "", 0.0).unwrap();
        let ready = lookup(&db, id).unwrap();
        assert_eq!(enabled(), Some(json!(1)));
        assert!(
            queue_action(
                &db,
                &ready,
                "delete",
                Confirm {
                    name: "wrong".into(),
                    confirm: true,
                    max_run: None,
                    idle: None,
                    zone: None,
                }
            )
            .is_err()
        );
        queue_action(&db, &ready, "stop", confirm()).unwrap();
        progress(&db, &ready, "watch", "ready", "", 0.0).unwrap();
        assert_eq!(lookup(&db, id).unwrap()["status"], "stopping");
        assert_eq!(enabled(), Some(json!(0)));
        progress(&db, &lookup(&db, id).unwrap(), "watch", "stopped", "", 0.0).unwrap();
        queue_action(&db, &lookup(&db, id).unwrap(), "start", confirm()).unwrap();
        progress(&db, &lookup(&db, id).unwrap(), "watch", "ready", "", 0.0).unwrap();
        assert_eq!(enabled(), Some(json!(1)));
        queue_action(&db, &lookup(&db, id).unwrap(), "delete", confirm()).unwrap();
        assert_eq!(enabled(), Some(json!(0)));
        db.exec("DELETE FROM vm_models WHERE id=? AND action='delete'", [id])
            .unwrap();
        assert_eq!(enabled(), None);
    }
    #[test]
    fn a_dropped_connection_does_not_lock_a_ready_vm() {
        let (db, row) = fixture();
        let id = s(&row, "id").to_owned();
        let now = || lookup(&db, &id).unwrap();
        let public = || {
            db.query_one(&format!("{PUBLIC} WHERE id=?"), [&id])
                .unwrap()
                .unwrap()
        };
        let enabled = || {
            db.query_one("SELECT enabled FROM providers WHERE id LIKE 'gcp-vm-%'", [])
                .unwrap()
                .unwrap()["enabled"]
                .clone()
        };
        db.exec("UPDATE vm_models SET uid='123'", []).unwrap();
        progress(&db, &now(), "watch", "ready", "", 0.0).unwrap();
        let dropped = unavailable("Tunnel IAP gagal.");
        for _ in 1..GRACE {
            settle(&db, &now(), &dropped).unwrap();
            assert_eq!(
                (now()["status"].clone(), enabled()),
                (json!("ready"), json!(1))
            );
        }
        // One good check starts the count again.
        progress(&db, &now(), "watch", "ready", "", 0.0).unwrap();
        assert_eq!(now()["misses"], 0);
        for _ in 0..GRACE {
            settle(&db, &now(), &dropped).unwrap();
        }
        assert_eq!(
            (now()["status"].clone(), enabled()),
            (json!("failed"), json!(0))
        );
        assert_eq!(now()["message"], "Tunnel IAP gagal.");
        assert_eq!(public()["retrying"], 1);
        // The next check that succeeds opens the chat again without the user.
        progress(&db, &now(), "watch", "ready", "", 0.0).unwrap();
        assert_eq!(
            (public()["retrying"].clone(), enabled()),
            (json!(0), json!(1))
        );

        // An error that needs the user is reported at once.
        settle(&db, &now(), &bad("VM tidak ditemukan.")).unwrap();
        assert_eq!(now()["status"], "failed");
        assert_eq!(public()["retrying"], 0);
        // A result from before the user's action is ignored.
        let stale = now();
        let retry = Confirm {
            name: "llm-test".into(),
            confirm: true,
            max_run: None,
            idle: None,
            zone: None,
        };
        queue_action(&db, &stale, "retry", retry).unwrap();
        settle(&db, &stale, &bad("Terlambat.")).unwrap();
        assert_eq!(now()["status"], "checking");
    }
    #[test]
    fn idle_and_context_reach_the_vm() {
        let (db, _) = fixture();
        let plan = vm_plan::preset(MODELS[0].0).unwrap();
        let create = |name: &str, idle| {
            let input = Create {
                name: name.into(),
                idle,
                ..input()
            };
            enqueue(&db, &input, "dev@example.com", &plan)
        };
        assert!(create("too-short", 60).is_err() && create("too-long", 90_000).is_err());
        let public = create("idle-vm", 1800).unwrap();
        assert_eq!(
            (public["idle"].clone(), public["context"].clone()),
            (json!(1800), json!(8192))
        );
        let id = s(&public, "id").to_owned();
        let now = || lookup(&db, &id).unwrap();
        let script = startup(&now());
        assert!(script.contains("context='8192'") && script.contains("OLLAMA_KEEP_ALIVE=-1"));
        assert!(script.contains("systemctl poweroff"));
        for marker in ["@IDLE@", "@CONTEXT@"] {
            assert!(!script.contains(marker));
        }
        let file = std::path::Path::new("start.sh");
        assert!(
            instance_args(&now(), Some(file))
                .unwrap()
                .iter()
                .any(|a| a.ends_with(",llmd-idle=1800"))
        );

        let start = |idle| Confirm {
            name: "idle-vm".into(),
            confirm: true,
            max_run: None,
            idle: Some(idle),
            zone: None,
        };
        let stopped = "UPDATE vm_models SET status='stopped',uid='1' WHERE id=?";
        db.exec(stopped, [&id]).unwrap();
        assert!(queue_action(&db, &now(), "start", start(5)).is_err());
        queue_action(&db, &now(), "start", start(0)).unwrap();
        assert_eq!(idle_metadata(&now()), "llmd-idle=0");
        // A VM from an earlier release has no idle check and keeps its fixed context.
        db.exec(stopped, [&id]).unwrap();
        db.exec("UPDATE vm_models SET idle=NULL,context=0", [])
            .unwrap();
        queue_action(&db, &now(), "start", start(1800)).unwrap();
        assert!(now()["idle"].is_null());
        assert_eq!(context(&now()), 2048);
        assert_eq!(context(&json!({"task":"vision","context":0})), 4096);
    }
    #[test]
    fn a_restored_vm_is_checked_before_anything_else() {
        let (source, _) = fixture();
        source
            .exec(
                "UPDATE vm_models SET uid='123',action='delete',status='deleting',rev=4,misses=2,idle=1800",
                [],
            )
            .unwrap();
        let row = source
            .query_one("SELECT * FROM vm_models", [])
            .unwrap()
            .unwrap();
        let target = db::Db::open(std::path::Path::new(":memory:")).unwrap();
        schema(&target).unwrap();
        let add = |row: &Value| target.transaction(|c| restore(c, row.clone())).unwrap();
        for (key, value) in [
            ("name", "--zone=x"),
            ("project", "Not a project"),
            ("zone", "us-central1-a/../b"),
            ("id", "../x"),
            ("uid", ""),
        ] {
            let mut invalid = row.clone();
            invalid[key] = json!(value);
            assert_eq!(add(&invalid), db::Outcome::Invalid, "{key}");
        }
        assert_eq!(add(&row), db::Outcome::Added);
        assert_eq!(add(&row), db::Outcome::Kept);
        let restored = lookup(&target, s(&row, "id")).unwrap();
        // The deletion that was pending must not run on its own.
        assert_eq!(
            (&restored["action"], &restored["status"]),
            (&json!("watch"), &json!("checking"))
        );
        assert_eq!(
            (&restored["rev"], &restored["misses"]),
            (&json!(0), &json!(0))
        );
        for key in ["secret", "uid", "idle", "model", "machine", "created_at"] {
            assert_eq!(restored[key], row[key], "{key}");
        }
        // The chat opens again once the check succeeds.
        progress(&target, &restored, "watch", "ready", "", 0.0).unwrap();
        let provider = target
            .query_one("SELECT id FROM providers WHERE enabled=1", [])
            .unwrap()
            .unwrap();
        assert_eq!(provider["id"], format!("gcp-vm-{}", s(&row, "id")));
    }
    /// Runs the real script with stand-ins for the metadata server and systemd.
    #[cfg(target_os = "linux")]
    #[test]
    fn idle_script_powers_off_only_an_unused_vm() {
        use std::{fs, os::unix::fs::PermissionsExt, process::Command};
        let dir = std::env::temp_dir().join(format!("llmd-idle-{}", db::new_id()));
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        for (name, body) in [
            ("curl", "cat \"$TEST_DIR/limit\""),
            ("ss", "cat \"$TEST_DIR/connections\""),
            ("systemctl", "echo \"$@\" >>\"$TEST_DIR/off\""),
        ] {
            let file = bin.join(name);
            fs::write(&file, format!("#!/bin/bash\n{body}\n")).unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let write = |name: &str, text: &str| fs::write(dir.join(name), text).unwrap();
        let old = |name: &str| {
            let file = fs::File::options()
                .create(true)
                .append(true)
                .open(dir.join(name))
                .unwrap();
            file.set_modified(std::time::SystemTime::now() - Duration::from_secs(4000))
                .unwrap();
        };
        let powers_off = || {
            let _ = fs::remove_file(dir.join("off"));
            let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
            let status = Command::new("bash")
                .args(["-c", include_str!("vm-idle.sh")])
                .env("PATH", path)
                .env("TEST_DIR", &dir)
                .env("LLMD_STATE", &dir)
                .env("LLMD_RUN", &dir)
                .status()
                .unwrap();
            assert!(status.success());
            fs::read_to_string(dir.join("off")).is_ok_and(|s| s.trim() == "poweroff")
        };
        write("limit", "3600");
        write("connections", "");
        assert!(!powers_off(), "a fresh boot counts as use");
        old("active");
        write("requests", "1");
        assert!(!powers_off(), "a recent request");
        old("requests");
        write("connections", "ESTAB 0 0 127.0.0.1:50000 127.0.0.1:11434");
        assert!(!powers_off(), "an answer in progress");
        write("connections", "");
        assert!(!powers_off(), "the answer just ended");
        old("active");
        let setup = fs::File::create(dir.join("setup")).unwrap();
        setup.lock().unwrap();
        assert!(!powers_off(), "setup is still running");
        drop(setup);
        old("active");
        for limit in ["0", "", "abc", "7200"] {
            write("limit", limit);
            assert!(!powers_off(), "limit {limit}");
        }
        write("limit", "3600");
        assert!(powers_off());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn run_limit_follows_the_form_the_start_dialog_and_google() {
        let (db, mut row) = fixture();
        let id = s(&row, "id").to_owned();
        assert!(
            !instance_args(&row, None)
                .unwrap()
                .iter()
                .any(|a| a.contains("max-run-duration") || a.contains("termination-action"))
        );
        let limited = Create {
            name: "limited".into(),
            max_run: 28800,
            ..input()
        };
        let plan = vm_plan::preset(MODELS[0].0).unwrap();
        let created = enqueue(&db, &limited, "dev@example.com", &plan).unwrap();
        let args = instance_args(&lookup(&db, s(&created, "id")).unwrap(), None).unwrap();
        assert!(args.contains(&"--max-run-duration=28800s".into()));
        assert!(args.contains(&"--instance-termination-action=STOP".into()));
        for max_run in [29, 10_368_001] {
            let name = "bad-limit".into();
            let bad = Create {
                name,
                max_run,
                ..input()
            };
            assert!(enqueue(&db, &bad, "dev@example.com", &plan).is_err());
        }

        db.exec(
            "UPDATE vm_models SET status='stopped',uid='1' WHERE id=?",
            [&id],
        )
        .unwrap();
        let start = |max_run| Confirm {
            name: "llm-test".into(),
            confirm: true,
            max_run,
            idle: Some(900),
            zone: None,
        };
        assert!(queue_action(&db, &lookup(&db, &id).unwrap(), "start", start(Some(5))).is_err());
        queue_action(&db, &lookup(&db, &id).unwrap(), "start", start(Some(7200))).unwrap();
        row = lookup(&db, &id).unwrap();
        assert_eq!(row["max_run"], 7200);
        let set = |vm: Value, row: &Value| limit_args(row, &vm).map(|a| a.join(" "));
        let current = |n: &str| json!({"scheduling":{"maxRunDuration":{"seconds":n}}});
        assert_eq!(set(current("7200"), &row), None);
        assert_eq!(
            set(json!({}), &row).unwrap(),
            "--max-run-duration=7200s --instance-termination-action=STOP"
        );
        row["max_run"] = json!(0);
        row["machine"] = json!("g2-standard-4");
        assert_eq!(set(json!({}), &row), None);
        assert_eq!(
            set(current("60"), &row).unwrap(),
            "--clear-max-run-duration --clear-instance-termination-action --maintenance-policy=TERMINATE"
        );
    }
    #[tokio::test]
    async fn inference_uses_only_loopback_with_dedicated_authorization() {
        use axum::{Router, http::HeaderMap, routing::post};
        let (_, row) = fixture();
        let key = format!("Bearer {}", s(&row, "secret"));
        let app = Router::new().route(
            "/v1/chat/completions",
            post(move |headers: HeaderMap| async move {
                assert_eq!(headers["authorization"], key);
                "inference-ok"
            }),
        );
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = socket.local_addr().unwrap().port();
        let handle = tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
        let reply = local_request(port, &row, reqwest::Method::POST, "/chat/completions")
            .unwrap()
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert_eq!(reply, "inference-ok");
        handle.abort();
    }

    #[test]
    fn a_vm_without_stock_can_move_to_another_zone() {
        for text in [
            "ERROR: The zone 'projects/p/zones/z' does not have enough resources available to fulfill the request.",
            "code: ZONE_RESOURCE_POOL_EXHAUSTED_WITH_DETAILS",
            "A n1-standard-4 VM instance with 1 nvidia-tesla-t4 accelerator(s) is currently unavailable in the us-central1-a zone.",
        ] {
            assert!(out_of_stock(text), "{text}");
        }
        assert!(!out_of_stock(
            "Quota 'GPUS_ALL_REGIONS' exceeded. Limit: 0.0 globally."
        ));

        let (db, row) = fixture();
        let id = s(&row, "id").to_owned();
        settle(&db, &row, &bad(NO_STOCK)).unwrap();
        let public = || db.query(&format!("{PUBLIC} WHERE id=?"), [&id]).unwrap();
        let mut rows = public();
        offer_zones(&mut rows);
        let zones = rows[0]["zones"].as_array().unwrap();
        assert_eq!(zones[0]["id"], "asia-southeast2-b");
        assert!(
            zones
                .iter()
                .all(|z| z["id"] != row["zone"] && z["rate"].as_f64() > Some(0.0))
        );

        let failed = lookup(&db, &id).unwrap();
        let retry = |zone: &str| Confirm {
            confirm: true,
            name: "llm-test".into(),
            max_run: None,
            idle: None,
            zone: Some(zone.into()),
        };
        assert!(queue_action(&db, &failed, "retry", retry("europe-west1-b")).is_err());
        queue_action(&db, &failed, "retry", retry("us-central1-a")).unwrap();
        let moved = lookup(&db, &id).unwrap();
        assert_eq!(
            (s(&moved, "zone"), s(&moved, "status")),
            ("us-central1-a", "creating")
        );

        // Other failures can leave a machine behind in the first zone.
        settle(&db, &moved, &bad("Other error")).unwrap();
        let mut rows = public();
        offer_zones(&mut rows);
        assert!(rows[0]["zones"].is_null());
        let failed = lookup(&db, &id).unwrap();
        assert!(queue_action(&db, &failed, "retry", retry("us-central1-b")).is_err());
    }
}
