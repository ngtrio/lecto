use std::path::PathBuf;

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

        let database_url = match std::env::var("LECTO_DATABASE_URL") {
            Ok(v) if !v.trim().is_empty() => v,
            _ => {
                let db_path = data_dir.join("lecto.db");
                format!("sqlite://{}?mode=rwc", db_path.display())
            }
        };

        let secret_key = load_or_generate_secret_key(&data_dir)?;

        let port = std::env::var("LECTO_PORT")
            .ok()
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(8765);

        let cookie_secure = std::env::var("LECTO_COOKIE_SECURE")
            .map(|v| matches!(v.as_str(), "1" | "true" | "TRUE"))
            .unwrap_or(false);

        Ok(Self {
            data_dir,
            database_url,
            secret_key,
            port,
            cookie_secure,
        })
    }

    pub fn for_test(data_dir: PathBuf, database_url: String) -> Self {
        Self {
            data_dir,
            database_url,
            secret_key: [42u8; 32],
            port: 0,
            cookie_secure: false,
        }
    }
}

fn load_or_generate_secret_key(data_dir: &PathBuf) -> anyhow::Result<[u8; 32]> {
    if let Ok(env_key) = std::env::var("LECTO_SECRET_KEY") {
        let trimmed = env_key.trim();
        if !trimmed.is_empty() {
            let mut hasher = Sha256::new();
            hasher.update(trimmed.as_bytes());
            return Ok(hasher.finalize().into());
        }
    }

    let key_file = data_dir.join(".secret_key");
    if key_file.exists() {
        let raw = std::fs::read_to_string(&key_file)?;
        let bytes = hex::decode(raw.trim())?;
        if bytes.len() == 32 {
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&bytes);
            return Ok(arr);
        }
    }

    let mut arr = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut arr);
    std::fs::write(&key_file, hex::encode(arr))?;
    tracing::warn!(
        path = %key_file.display(),
        "LECTO_SECRET_KEY not set; generated persistent secret key file"
    );
    Ok(arr)
}
