use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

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

impl BlobKind {
    fn dir_name(self) -> &'static str {
        match self {
            BlobKind::Book => "blobs",
            BlobKind::Cover => "covers",
        }
    }
}

/// Real Seam: LocalFsStore in MVP, S3Store in Phase 2, MemoryStore in tests.
#[async_trait::async_trait]
pub trait BlobStore: Send + Sync {
    async fn put_immutable(&self, kind: BlobKind, key: &str, bytes: &[u8]) -> StorageResult<()>;
    async fn get_bytes(&self, kind: BlobKind, key: &str) -> StorageResult<Vec<u8>>;
    async fn exists(&self, kind: BlobKind, key: &str) -> StorageResult<bool>;
    async fn delete(&self, kind: BlobKind, key: &str) -> StorageResult<()>;
}

pub struct LocalFsStore {
    root: PathBuf,
}

impl LocalFsStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn object_path(&self, kind: BlobKind, key: &str) -> PathBuf {
        let clean: String = key
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '_' || *c == '-')
            .collect();
        let (p1, p2) = if clean.len() >= 4 {
            (&clean[0..2], &clean[2..4])
        } else {
            ("00", "00")
        };
        self.root.join(kind.dir_name()).join(p1).join(p2).join(clean)
    }

    async fn atomic_write(path: &Path, bytes: &[u8]) -> StorageResult<()> {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let tmp_name = format!(
            ".{}.{}.tmp",
            path.file_name().and_then(|s| s.to_str()).unwrap_or("obj"),
            uuid::Uuid::now_v7()
        );
        let tmp_path = path.with_file_name(tmp_name);

        let mut file = tokio::fs::File::create(&tmp_path).await?;
        file.write_all(bytes).await?;
        file.sync_all().await?;
        drop(file);

        tokio::fs::rename(&tmp_path, path).await?;
        Ok(())
    }
}

#[async_trait::async_trait]
impl BlobStore for LocalFsStore {
    async fn put_immutable(&self, kind: BlobKind, key: &str, bytes: &[u8]) -> StorageResult<()> {
        let path = self.object_path(kind, key);
        if tokio::fs::try_exists(&path).await? {
            return Ok(());
        }
        Self::atomic_write(&path, bytes).await
    }

    async fn get_bytes(&self, kind: BlobKind, key: &str) -> StorageResult<Vec<u8>> {
        let path = self.object_path(kind, key);
        match tokio::fs::read(&path).await {
            Ok(b) => Ok(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err(StorageError::NotFound(key.to_string()))
            }
            Err(e) => Err(StorageError::Io(e)),
        }
    }

    async fn exists(&self, kind: BlobKind, key: &str) -> StorageResult<bool> {
        let path = self.object_path(kind, key);
        Ok(tokio::fs::try_exists(&path).await?)
    }

    async fn delete(&self, kind: BlobKind, key: &str) -> StorageResult<()> {
        let path = self.object_path(kind, key);
        match tokio::fs::remove_file(&path).await {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(StorageError::Io(e)),
        }
    }
}

#[derive(Default)]
pub struct MemoryStore {
    inner: RwLock<HashMap<(u8, String), Vec<u8>>>,
}

impl MemoryStore {
    fn tag(kind: BlobKind) -> u8 {
        match kind {
            BlobKind::Book => 1,
            BlobKind::Cover => 2,
        }
    }
}

#[async_trait::async_trait]
impl BlobStore for MemoryStore {
    async fn put_immutable(&self, kind: BlobKind, key: &str, bytes: &[u8]) -> StorageResult<()> {
        let mut guard = self.inner.write().expect("memory store lock");
        guard
            .entry((Self::tag(kind), key.to_string()))
            .or_insert_with(|| bytes.to_vec());
        Ok(())
    }

    async fn get_bytes(&self, kind: BlobKind, key: &str) -> StorageResult<Vec<u8>> {
        let guard = self.inner.read().expect("memory store lock");
        guard
            .get(&(Self::tag(kind), key.to_string()))
            .cloned()
            .ok_or_else(|| StorageError::NotFound(key.to_string()))
    }

    async fn exists(&self, kind: BlobKind, key: &str) -> StorageResult<bool> {
        let guard = self.inner.read().expect("memory store lock");
        Ok(guard.contains_key(&(Self::tag(kind), key.to_string())))
    }

    async fn delete(&self, kind: BlobKind, key: &str) -> StorageResult<()> {
        let mut guard = self.inner.write().expect("memory store lock");
        guard.remove(&(Self::tag(kind), key.to_string()));
        Ok(())
    }
}
