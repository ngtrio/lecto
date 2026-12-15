use std::path::{Path, PathBuf};

use rand::RngCore;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub data_dir: PathBuf,
    pub database_url: String,
    pub secret_key: [u8; 32],
    pub port: u16,
    pub cookie_secure: bool,
}

impl AppConfig {
    pub fn from_env() -> anyhow::Result<Self> {
        let data_dir = std::env::var("LECTO_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("./data"));
        std::fs::create_dir_all(&data_dir)?;

        let database_url = std::env::var("LECTO_DATABASE_URL")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| format!("sqlite://{}?mode=rwc", data_dir.join("lecto.db").display()));

        let secret_key = load_or_generate_secret_key(&data_dir)?;
        let port = std::env::var("LECTO_PORT").ok().and_then(|s| s.parse().ok()).unwrap_or(8765);
        let cookie_secure = std::env::var("LECTO_COOKIE_SECURE")
            .map(|v| matches!(v.as_str(), "1" | "true" | "TRUE"))
            .unwrap_or(false);

        Ok(Self { data_dir, database_url, secret_key, port, cookie_secure })
    }

    pub fn for_test(data_dir: PathBuf, database_url: String) -> Self {
        Self { data_dir, database_url, secret_key: [42u8; 32], port: 0, cookie_secure: false }
    }
}

fn load_or_generate_secret_key(data_dir: &Path) -> anyhow::Result<[u8; 32]> {
    if let Ok(env_key) = std::env::var("LECTO_SECRET_KEY") {
        let trimmed = env_key.trim();
        if !trimmed.is_empty() {
            return Ok(Sha256::digest(trimmed.as_bytes()).into());
        }
    }

    let key_file = data_dir.join(".secret_key");
    if key_file.exists() {
        let bytes = hex::decode(std::fs::read_to_string(&key_file)?.trim())?;
        if let Ok(arr) = <[u8; 32]>::try_from(bytes) {
            return Ok(arr);
        }
    }

    let mut arr = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut arr);
    std::fs::write(&key_file, hex::encode(arr))?;
    tracing::warn!(path = %key_file.display(), "LECTO_SECRET_KEY not set; generated persistent secret key file");
    Ok(arr)
}
