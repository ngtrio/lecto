use std::path::{Path, PathBuf};

use rand::RngCore;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub data_dir: PathBuf,
    pub books_dir: PathBuf,
    pub database_url: String,
    pub secret_key: [u8; 32],
    pub port: u16,
    pub cookie_secure: bool,
}

fn env_non_empty(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.trim().is_empty())
}

impl AppConfig {
    pub fn from_env() -> anyhow::Result<Self> {
        let data_dir = env_non_empty("LECTO_DATA_DIR").map_or_else(|| PathBuf::from("./data"), PathBuf::from);
        let books_dir = env_non_empty("LECTO_BOOKS_DIR").map_or_else(|| data_dir.join("books"), PathBuf::from);
        std::fs::create_dir_all(&data_dir)?;
        std::fs::create_dir_all(&books_dir)?;

        let database_url = env_non_empty("LECTO_DATABASE_URL")
            .unwrap_or_else(|| format!("sqlite://{}?mode=rwc", data_dir.join("lecto.db").display()));
        let secret_key = load_or_generate_secret_key(&data_dir)?;
        let port = env_non_empty("LECTO_PORT").and_then(|s| s.parse().ok()).unwrap_or(8765);
        let cookie_secure = env_non_empty("LECTO_COOKIE_SECURE")
            .is_some_and(|v| matches!(v.as_str(), "1" | "true" | "TRUE"));

        Ok(Self { data_dir, books_dir, database_url, secret_key, port, cookie_secure })
    }

    pub fn for_test(data_dir: PathBuf) -> Self {
        let books_dir = data_dir.join("books");
        Self::for_test_with_books_dir(data_dir, books_dir)
    }

    pub fn for_test_with_books_dir(data_dir: PathBuf, books_dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&data_dir);
        let _ = std::fs::create_dir_all(&books_dir);
        Self { data_dir, books_dir, database_url: "sqlite::memory:".into(), secret_key: [42u8; 32], port: 0, cookie_secure: false }
    }
}

fn load_or_generate_secret_key(data_dir: &Path) -> anyhow::Result<[u8; 32]> {
    if let Some(env_key) = env_non_empty("LECTO_SECRET_KEY") {
        return Ok(Sha256::digest(env_key.trim().as_bytes()).into());
    }
    let key_file = data_dir.join(".secret_key");
    if key_file.exists() {
        // Never regenerate an existing key: every stored AI key is encrypted with it.
        let invalid = || anyhow::anyhow!("invalid secret key file {} (expected 64 hex chars)", key_file.display());
        let bytes = hex::decode(std::fs::read_to_string(&key_file)?.trim()).map_err(|_| invalid())?;
        return <[u8; 32]>::try_from(bytes).map_err(|_| invalid());
    }
    let mut arr = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut arr);
    std::fs::write(&key_file, hex::encode(arr))?;
    tracing::warn!(path = %key_file.display(), "LECTO_SECRET_KEY not set; generated persistent secret key file");
    Ok(arr)
}

#[cfg(test)]
mod tests {
    #[test]
    fn invalid_secret_key_file_is_a_hard_error_and_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let key_file = dir.path().join(".secret_key");
        for bad in ["not-hex", "abcd"] {
            std::fs::write(&key_file, bad).unwrap();
            assert!(super::load_or_generate_secret_key(dir.path()).is_err());
            assert_eq!(std::fs::read_to_string(&key_file).unwrap(), bad);
        }
    }
}
