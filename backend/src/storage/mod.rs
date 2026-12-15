use std::path::{Path, PathBuf};

use tokio::io::AsyncWriteExt;

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("blob not found: {0}")]
    NotFound(String),
    #[error("storage io error: {0}")]
    Io(#[from] std::io::Error),
}

pub type StorageResult<T> = Result<T, StorageError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlobKind {
    Book,
    Cover,
}

#[derive(Debug, Clone)]
pub struct LocalFsStore {
    root: PathBuf,
}

impl LocalFsStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn object_path(&self, kind: BlobKind, key: &str) -> PathBuf {
        let dir = match kind {
            BlobKind::Book => "blobs",
            BlobKind::Cover => "covers",
        };
        let clean: String = key
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
            .collect();
        let (p1, p2) = if clean.len() >= 4 { (&clean[0..2], &clean[2..4]) } else { ("00", "00") };
        self.root.join(dir).join(p1).join(p2).join(clean)
    }

    async fn atomic_write(path: &Path, bytes: &[u8]) -> StorageResult<()> {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let stem = path.file_name().and_then(|s| s.to_str()).unwrap_or("obj");
        let tmp = path.with_file_name(format!(".{stem}.{}.tmp", uuid::Uuid::now_v7()));
        let mut file = tokio::fs::File::create(&tmp).await?;
        file.write_all(bytes).await?;
        file.sync_all().await?;
        drop(file);
        tokio::fs::rename(&tmp, path).await?;
        Ok(())
    }

    pub async fn put_immutable(&self, kind: BlobKind, key: &str, bytes: &[u8]) -> StorageResult<()> {
        let path = self.object_path(kind, key);
        if !tokio::fs::try_exists(&path).await? {
            Self::atomic_write(&path, bytes).await?;
        }
        Ok(())
    }

    pub async fn get_bytes(&self, kind: BlobKind, key: &str) -> StorageResult<Vec<u8>> {
        match tokio::fs::read(self.object_path(kind, key)).await {
            Ok(b) => Ok(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(StorageError::NotFound(key.into())),
            Err(e) => Err(StorageError::Io(e)),
        }
    }

    pub async fn exists(&self, kind: BlobKind, key: &str) -> StorageResult<bool> {
        Ok(tokio::fs::try_exists(self.object_path(kind, key)).await?)
    }

    pub async fn delete(&self, kind: BlobKind, key: &str) -> StorageResult<()> {
        match tokio::fs::remove_file(self.object_path(kind, key)).await {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(StorageError::Io(e)),
        }
    }
}
