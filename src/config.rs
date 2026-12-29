//! Konfigurasi dari environment variable (file .env dibaca otomatis bila ada).

use std::{
    env, fs,
    io::{self, Write},
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct Config {
    pub app_name: String,
    pub bind: String,
    /// The address where Docker publishes the proxy. Inside a container `bind` cannot tell.
    pub published_on: String,
    pub data_dir: PathBuf,
    pub app_password: String,
    pub secret_key: String,
    pub session_hours: u64,
    pub cookie_secure: bool,
    pub trust_proxy: bool,
    pub request_timeout_s: u64,
    pub connect_timeout_s: u64,

    pub hf_base_url: String,
    pub hf_default_models: String,
    pub hf_token_set: bool,
    pub vllm_base_url: String,
    pub openai_base_url: String,
    pub openai_key_set: bool,

    pub gcp_enable_power: bool,
    pub gcp_fake: bool,
    pub starter_url: String,
    pub auto_stop_default_min: u64,
}

fn s(name: &str, default: &str) -> String {
    env::var(name)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| default.to_string())
}

fn b(name: &str, default: bool) -> bool {
    match env::var(name) {
        Ok(v) if !v.trim().is_empty() => {
            matches!(
                v.trim().to_lowercase().as_str(),
                "1" | "true" | "yes" | "on" | "y"
            )
        }
        _ => default,
    }
}

fn n(name: &str, default: u64) -> u64 {
    env::var(name)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

/// The key that protects stored credentials. A new one is made only when there is none yet,
/// because replacing it makes everything encrypted with the old key unreadable.
fn stored_key(file: &Path) -> io::Result<String> {
    match fs::read_to_string(file) {
        Ok(key) if !key.trim().is_empty() => return Ok(key.trim().to_string()),
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let key = hex::encode(rand::random::<[u8; 32]>());
    // Written next to it first, so a full disk or a crash cannot leave half a key.
    let draft = file.with_extension("new");
    let _ = fs::remove_file(&draft);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut out = options.open(&draft)?;
    out.write_all(key.as_bytes())?;
    out.sync_all()?;
    fs::rename(&draft, file)?;
    Ok(key)
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let _ = dotenvy::dotenv();
        let data_dir = PathBuf::from(s("DATA_DIR", "./data"));
        // A new folder is private. An existing one can be shared, so it keeps its mode.
        let mut folder = fs::DirBuilder::new();
        folder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
        folder
            .create(&data_dir)
            .map_err(|e| format!("Folder data {} tidak bisa dibuat: {e}", data_dir.display()))?;

        // Secret untuk tanda tangan cookie: dari env, atau dibuat sekali lalu disimpan.
        let mut secret_key = s("SECRET_KEY", "");
        if secret_key.is_empty() {
            let file = data_dir.join(".secret_key");
            secret_key = stored_key(&file).map_err(|e| {
                format!("Kunci {} tidak bisa dibaca atau disimpan: {e}. Perbaiki berkas itu atau kembalikan \
                         dari cadangan. Tanpa kunci yang sama, API key yang tersimpan tidak bisa dibuka.", file.display())
            })?;
        }

        Ok(Config {
            app_name: s("APP_NAME", "LMV"),
            bind: s("BIND", "127.0.0.1:8080"),
            published_on: s("PUBLISHED_ON", ""),
            data_dir,
            app_password: s("APP_PASSWORD", ""),
            secret_key,
            session_hours: n("SESSION_HOURS", 168),
            cookie_secure: b("COOKIE_SECURE", false),
            trust_proxy: b("TRUST_PROXY", false),
            request_timeout_s: n("REQUEST_TIMEOUT", 600),
            connect_timeout_s: n("CONNECT_TIMEOUT", 15),

            hf_base_url: s("HF_BASE_URL", "https://router.huggingface.co/v1"),
            hf_default_models: s(
                "HF_DEFAULT_MODELS",
                "openai/gpt-oss-20b,Qwen/Qwen3-8B,meta-llama/Llama-3.1-8B-Instruct,deepseek-ai/DeepSeek-R1",
            ),
            hf_token_set: !s("HF_TOKEN", "").is_empty(),
            vllm_base_url: s("VLLM_BASE_URL", ""),
            openai_base_url: s("OPENAI_BASE_URL", "https://api.openai.com/v1"),
            openai_key_set: !s("OPENAI_API_KEY", "").is_empty(),

            gcp_enable_power: b("GCP_ENABLE_POWER", true),
            gcp_fake: b("GCP_FAKE", false),
            starter_url: s("STARTER_URL", ""),
            auto_stop_default_min: n("AUTO_STOP_DEFAULT_MIN", 60),
        })
    }

    /// True when only this machine can reach the dashboard.
    pub fn private(&self) -> bool {
        let local = |ip: IpAddr| ip.is_loopback();
        match self.published_on.parse::<IpAddr>() {
            Ok(ip) => local(ip),
            Err(_) => self.bind.parse::<SocketAddr>().is_ok_and(|a| local(a.ip())),
        }
    }

    pub fn auth_enabled(&self) -> bool {
        !self.app_password.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unreadable_key_is_never_replaced() {
        let dir = env::temp_dir().join(format!("llmd-key-{}", rand::random::<u64>()));
        fs::create_dir(&dir).unwrap();
        let file = dir.join(".secret_key");
        let key = stored_key(&file).unwrap();
        assert_eq!(key.len(), 64);
        assert_eq!(stored_key(&file).unwrap(), key);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&file).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let damaged = [0xff, 0xfe, 0x00];
        fs::write(&file, damaged).unwrap();
        assert!(stored_key(&file).is_err());
        assert_eq!(fs::read(&file).unwrap(), damaged);
        // A key that cannot be saved would be lost at the next start.
        assert!(stored_key(&dir.join("missing").join(".secret_key")).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
