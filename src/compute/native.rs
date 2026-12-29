//! Plain Compute Engine VMs without a model. They share the inference VM queue and lifecycle.
use super::*;

const MIN_DISK: u32 = 10;
const MAX_DISK: u32 = 1000;
/// Image family (also the public ID), label, image project.
const IMAGES: &[(&str, &str, &str)] = &[
    (
        "ubuntu-2604-lts-amd64",
        "Ubuntu 26.04 LTS",
        "ubuntu-os-cloud",
    ),
    (
        "ubuntu-2404-lts-amd64",
        "Ubuntu 24.04 LTS",
        "ubuntu-os-cloud",
    ),
    ("ubuntu-2204-lts", "Ubuntu 22.04 LTS", "ubuntu-os-cloud"),
    ("debian-13", "Debian 13", "debian-cloud"),
    ("debian-12", "Debian 12", "debian-cloud"),
];

pub(super) fn image(id: &str) -> Option<(&'static str, &'static str)> {
    IMAGES.iter().find(|i| i.0 == id).map(|i| (i.2, i.0))
}

pub async fn list(State(st): State<Shared>) -> Reply {
    let host = identity(&st).await.ok();
    let mut rows = st.db.query(
        &format!(
            "{PUBLIC} WHERE project=? AND account=? AND task='native' ORDER BY created_at DESC"
        ),
        params![host.as_ref().map(|a| &a.0), host.as_ref().map(|a| &a.1)],
    )?;
    offer_zones(&mut rows);
    Ok(Json(json!({
        "project": host.as_ref().map(|a| &a.0), "account": host.as_ref().map(|a| &a.1),
        "deployments": rows, "options": vm_plan::native(),
        "disk": {"min": MIN_DISK, "max": MAX_DISK},
        "images": IMAGES.iter().map(|(id,name,_)| json!({"id":id,"name":name})).collect::<Vec<_>>(),
        "regions": REGIONS.iter().map(|(id,name,_)| json!({"id":id,"name":name})).collect::<Vec<_>>()
    })))
}

#[derive(Deserialize)]
pub struct Create {
    project: String,
    name: String,
    zone: String,
    machine: String,
    disk: u32,
    image: String,
    #[serde(default)]
    monitoring: bool,
    #[serde(default)]
    max_run: u32,
    #[serde(default)]
    spot: bool,
    confirm: bool,
}

fn validate(input: &Create) -> ApiResult<()> {
    if !input.confirm {
        return Err(bad("Konfirmasikan pembuatan VM, aktivasi API, dan biaya."));
    }
    check_names(&input.project, &input.name)?;
    check_limit(input.max_run)?;
    vm_plan::machine(&input.machine, &input.zone)?;
    if image(&input.image).is_none() {
        return Err(bad("Sistem operasi tidak didukung."));
    }
    if !(MIN_DISK..=MAX_DISK).contains(&input.disk) {
        return Err(bad(format!(
            "Pilih disk antara {MIN_DISK} dan {MAX_DISK} GB."
        )));
    }
    Ok(())
}

fn enqueue(db: &db::Db, input: &Create, account: &str) -> ApiResult<Value> {
    validate(input)?;
    let id = db::new_id();
    let count = db.exec(
        "INSERT INTO vm_models(id,project,account,name,zone,machine,disk,model,secret,created_at,task,image,monitoring,max_run,spot)
        VALUES(?,?,?,?,?,?,?,'','',?,'native',?,?,?,?) ON CONFLICT(project,zone,name) DO NOTHING",
        params![
            id,
            input.project,
            account,
            input.name,
            input.zone,
            input.machine,
            input.disk,
            db::now(),
            input.image,
            input.monitoring,
            input.max_run,
            input.spot
        ],
    )?;
    if count == 0 {
        return Err(bad("Nama VM sudah terdaftar di zona ini."));
    }
    db.query_one(&format!("{PUBLIC} WHERE id=?"), [&id])?
        .ok_or_else(|| not_found("VM tidak ditemukan."))
}

pub async fn create(State(st): State<Shared>, Json(input): Json<Create>) -> Reply {
    validate(&input)?;
    let (project, account) = identity(&st).await?;
    if input.project != project {
        return Err(host_error());
    }
    crate::vm_check::require_gpu(&st, &project, &input.zone, &input.machine, input.spot).await?;
    enqueue(&st.db, &input, &account).map(Json)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> Create {
        Create {
            project: "sandbox-project".into(),
            name: "web-server".into(),
            zone: "asia-southeast2-a".into(),
            machine: "e2-micro".into(),
            disk: 10,
            image: "debian-13".into(),
            monitoring: false,
            max_run: 0,
            spot: false,
            confirm: true,
        }
    }
    fn queued(db: &db::Db, input: &Create) -> Value {
        let public = enqueue(db, input, "dev@example.com").unwrap();
        lookup(db, s(&public, "id")).unwrap()
    }
    fn database() -> db::Db {
        let db = db::Db::open(std::path::Path::new(":memory:")).unwrap();
        schema(&db).unwrap();
        db
    }

    #[test]
    fn rejects_unconfirmed_or_unsupported_specs() {
        assert!(validate(&input()).is_ok());
        for invalid in [
            Create {
                confirm: false,
                ..input()
            },
            Create { disk: 9, ..input() },
            Create {
                disk: 1001,
                ..input()
            },
            Create {
                name: "--flags".into(),
                ..input()
            },
            Create {
                image: "debian-13 --scopes=all".into(),
                ..input()
            },
            Create {
                machine: "m3-ultramem-128".into(),
                ..input()
            },
            // G2 is not offered in Jakarta.
            Create {
                machine: "g2-standard-4".into(),
                ..input()
            },
        ] {
            assert!(validate(&invalid).is_err());
        }
    }

    #[test]
    fn instance_has_the_chosen_image_and_no_inference_setup() {
        let db = database();
        let args = instance_args(&queued(&db, &input()), None).unwrap();
        for expected in [
            "--machine-type=e2-micro",
            "--boot-disk-size=10GB",
            "--image-project=debian-cloud",
            "--image-family=debian-13",
            "--no-service-account",
        ] {
            assert!(args.iter().any(|a| a == expected), "{expected}");
        }
        assert!(!args.iter().any(|a| a.contains("startup-script")
            || a.contains("--accelerator")
            || a.contains("guest-attributes")));

        let monitored = Create {
            name: "monitored".into(),
            monitoring: true,
            ..input()
        };
        let row = queued(&db, &monitored);
        let args = instance_args(&row, Some(std::path::Path::new("agent.sh"))).unwrap();
        for expected in [
            "--service-account=llmd-monitoring@sandbox-project.iam.gserviceaccount.com",
            "--scopes=https://www.googleapis.com/auth/monitoring.write",
            "--metadata=block-project-ssh-keys=TRUE",
            "--metadata-from-file=startup-script=agent.sh",
        ] {
            assert!(args.iter().any(|a| a == expected), "{expected}");
        }
        assert!(!args.iter().any(|a| a.starts_with("--no-s")));

        let gpu = Create {
            name: "gpu-box".into(),
            machine: "n1-standard-4".into(),
            image: "ubuntu-2404-lts-amd64".into(),
            ..input()
        };
        let args = instance_args(&queued(&db, &gpu), None).unwrap();
        assert!(args.contains(&"--accelerator=type=nvidia-tesla-t4,count=1".into()));
        assert!(args.contains(&"--maintenance-policy=TERMINATE".into()));
        assert!(args.contains(&"--image-project=ubuntu-os-cloud".into()));
    }

    #[test]
    fn running_vm_never_becomes_a_chat_provider() {
        let db = database();
        // A database from an earlier release still has the previous trigger.
        db.exec("DROP TRIGGER vm_chat_provider", []).unwrap();
        db.exec(
            "CREATE TRIGGER vm_chat_provider AFTER UPDATE OF status ON vm_models
            WHEN NEW.status='ready' AND NEW.task!='speech' BEGIN
            INSERT INTO providers(id,name,base_url,models,enabled,builtin,created_at)
            VALUES('gcp-vm-'||NEW.id,NEW.name,'iap://x/v1',NEW.model,1,1,0); END",
            [],
        )
        .unwrap();
        schema(&db).unwrap();
        let row = queued(&db, &input());
        progress(&db, &row, "watch", "ready", "IP publik 192.0.2.1", 0.0).unwrap();
        assert!(
            db.query_one("SELECT 1 FROM providers WHERE id LIKE 'gcp-vm-%'", [])
                .unwrap()
                .is_none()
        );
        let public = db
            .query_one(&format!("{PUBLIC} WHERE id=?"), [s(&row, "id")])
            .unwrap()
            .unwrap();
        assert!(public["provider_id"].is_null());
        assert_eq!(public["image"], "debian-13");
        assert!(enqueue(&db, &input(), "dev@example.com").is_err());
    }

    #[test]
    fn shared_core_machines_cost_a_fraction_of_two_cpus() {
        let machine = |name| vm_plan::machine(name, "us-central1-a").unwrap();
        assert_eq!(machine("e2-micro").cores, 0.25);
        assert_eq!(machine("e2-medium").cores, 1.0);
        assert_eq!(machine("e2-standard-4").cores, 4.0);
        assert!(
            vm_plan::native()
                .iter()
                .all(|c| c.disk >= MIN_DISK && !c.zones.is_empty())
        );
    }
}
