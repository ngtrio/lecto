use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

use crate::config::AppConfig;
use crate::epub::{
    self, escape_xml, normalize_rel_href, BookManifest, BookPreflight, ChapterContent, EpubError,
    TranslatableBlock,
};

const MAX_CACHED_META: usize = 32;
type TranslationKey = (String, String);
type AsyncLock = Arc<tokio::sync::Mutex<()>>;

/// Cross-OS directory/filename sanitizer: strips path separators and reserved characters,
/// collapses whitespace, caps at 120 UTF-8 bytes, and trims trailing dots/spaces.
fn safe_name(raw: &str, fallback: &str) -> String {
    let s: String = raw
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let s = s[..s.floor_char_boundary(120)].trim_matches([' ', '.']);
    if s.is_empty() { fallback.into() } else { s.into() }
}

fn author_dir_name(authors: &str) -> String { safe_name(authors, "Unknown Author") }
fn book_dir_name(title: &str) -> String { safe_name(title, "Untitled Book") }
pub fn epub_file_name(title: &str) -> String { format!("{}.epub", safe_name(title, "book")) }

/// Write-only standard OPF 2.0 / Dublin Core `metadata.opf` sidecar for external ebook tools.
#[derive(Debug, Clone, Copy)]
pub struct OpfSidecar<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub authors: &'a str,
    pub language: &'a str,
    pub description: &'a str,
    pub publisher: &'a str,
    pub isbn: &'a str,
    pub created_at: DateTime<Utc>,
    pub cover_filename: Option<&'a str>,
}

impl OpfSidecar<'_> {
    pub fn to_xml(&self) -> String {
        let mut out = String::with_capacity(768);
        out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        out.push_str("<package xmlns=\"http://www.idpf.org/2007/opf\" unique-identifier=\"lecto_id\" version=\"2.0\">\n");
        out.push_str("  <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:opf=\"http://www.idpf.org/2007/opf\">\n");
        if !self.id.is_empty() {
            out.push_str(&format!("    <dc:identifier id=\"lecto_id\">{}</dc:identifier>\n", escape_xml(self.id)));
        }
        if !self.isbn.trim().is_empty() {
            out.push_str(&format!("    <dc:identifier opf:scheme=\"ISBN\">{}</dc:identifier>\n", escape_xml(self.isbn.trim())));
        }
        out.push_str(&format!("    <dc:title>{}</dc:title>\n", escape_xml(self.title.trim())));
        for author in self.authors.split(',').map(str::trim).filter(|a| !a.is_empty()) {
            out.push_str(&format!("    <dc:creator>{}</dc:creator>\n", escape_xml(author)));
        }
        for (tag, val) in [("language", self.language), ("publisher", self.publisher), ("description", self.description)] {
            if !val.trim().is_empty() {
                out.push_str(&format!("    <dc:{tag}>{}</dc:{tag}>\n", escape_xml(val.trim())));
            }
        }
        out.push_str(&format!("    <dc:date>{}</dc:date>\n", self.created_at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)));
        out.push_str("  </metadata>\n");
        if let Some(cf) = self.cover_filename.filter(|s| !s.is_empty()) {
            out.push_str(&format!("  <guide>\n    <reference type=\"cover\" title=\"Cover\" href=\"{}\"/>\n  </guide>\n", escape_xml(cf)));
        }
        out.push_str("</package>\n");
        out
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GlossaryEntry {
    #[serde(default)]
    pub id: String,
    pub source_term: String,
    pub target_term: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredBlock {
    pub i: i32,
    pub h: String,
    pub t: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BookTranslationDoc {
    #[serde(default)]
    pub glossary: Vec<GlossaryEntry>,
    #[serde(default)]
    pub chapters: BTreeMap<String, Vec<StoredBlock>>,
}

impl BookTranslationDoc {
    pub fn is_empty(&self) -> bool {
        self.glossary.is_empty() && self.chapters.values().all(Vec::is_empty)
    }

    pub fn cached_chapters_count(&self) -> usize {
        self.chapters.values().filter(|v| !v.is_empty()).count()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("文件不存在")]
    NotFound,
    #[error("章节不存在: {0}")]
    MissingChapter(String),
    #[error("禁止访问的资源: {0}")]
    ForbiddenAsset(String),
    #[error("解析电子书失败: {0}")]
    Epub(String),
    #[error("存储读写失败: {0}")]
    Io(String),
}

impl From<std::io::Error> for StorageError {
    fn from(e: std::io::Error) -> Self {
        if e.kind() == std::io::ErrorKind::NotFound { Self::NotFound } else { Self::Io(e.to_string()) }
    }
}

impl From<EpubError> for StorageError {
    fn from(e: EpubError) -> Self {
        match e {
            EpubError::MissingEntry(m) => Self::MissingChapter(m),
            EpubError::ForbiddenAsset(m) => Self::ForbiddenAsset(m),
            EpubError::Io(io) if io.kind() == std::io::ErrorKind::NotFound => Self::NotFound,
            other => Self::Epub(other.to_string()),
        }
    }
}

pub type StorageResult<T> = Result<T, StorageError>;

#[derive(Debug, Clone, Copy)]
pub struct BookRef<'a> {
    pub id: &'a str,
    pub storage_dir: &'a str,
    pub epub_filename: &'a str,
    pub cover_filename: Option<&'a str>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct DiskFileStamp {
    mtime: Option<SystemTime>,
    len: u64,
    #[cfg(unix)]
    ino: u64,
}

fn disk_file_stamp(path: &Path) -> Option<DiskFileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(DiskFileStamp {
        mtime: meta.modified().ok(),
        len: meta.len(),
        #[cfg(unix)]
        ino: std::os::unix::fs::MetadataExt::ino(&meta),
    })
}

static EMPTY_TRANSLATION_DOC: OnceLock<Arc<BookTranslationDoc>> = OnceLock::new();

fn empty_translation_doc() -> Arc<BookTranslationDoc> {
    Arc::clone(EMPTY_TRANSLATION_DOC.get_or_init(Default::default))
}

/// Pure filesystem storage engine (`books/<Author>/<Title>/`) with atomic writes and bounded stamp-checked caches.
pub struct StorageService {
    books_dir: PathBuf,
    translation_locks: Mutex<HashMap<TranslationKey, AsyncLock>>,
    manifest_cache: Mutex<HashMap<String, Arc<BookManifest>>>,
    preflight_cache: Mutex<HashMap<String, Arc<BookPreflight>>>,
    translation_cache: Mutex<HashMap<TranslationKey, (DiskFileStamp, Arc<BookTranslationDoc>)>>,
    chapter_count_cache: Mutex<HashMap<TranslationKey, (DiskFileStamp, usize)>>,
}

impl StorageService {
    pub fn init(config: &AppConfig) -> anyhow::Result<Arc<Self>> {
        std::fs::create_dir_all(&config.books_dir)?;
        Ok(Arc::new(Self {
            books_dir: config.books_dir.clone(),
            translation_locks: Mutex::new(HashMap::new()),
            manifest_cache: Mutex::new(HashMap::new()),
            preflight_cache: Mutex::new(HashMap::new()),
            translation_cache: Mutex::new(HashMap::new()),
            chapter_count_cache: Mutex::new(HashMap::new()),
        }))
    }

    pub fn cover_url(&self, book: BookRef<'_>) -> Option<String> {
        let cf = book.cover_filename.filter(|s| !s.is_empty())?;
        let ver = std::fs::metadata(self.books_dir.join(book.storage_dir).join(cf))
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or_else(|| cf.to_string(), |d| format!("{:x}", d.as_millis()));
        Some(format!("/api/v1/books/{}/cover?v={ver}", book.id))
    }

    fn translation_lock(&self, book_id: &str, lang: &str) -> AsyncLock {
        let mut g = self.translation_locks.lock().unwrap();
        Arc::clone(g.entry((book_id.to_string(), lang.to_string())).or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))))
    }

    fn books_tr_path(&self, storage_dir: &str, lang: &str) -> PathBuf {
        self.books_dir.join(storage_dir).join("translations").join(format!("{lang}.json"))
    }

    async fn atomic_write(target: &Path, bytes: &[u8]) -> StorageResult<()> {
        let parent = target.parent().ok_or_else(|| StorageError::Io("无效的目标路径".into()))?;
        tokio::fs::create_dir_all(parent).await?;
        let name = target.file_name().and_then(|s| s.to_str()).unwrap_or("file");
        let tmp = parent.join(format!(".{name}.{}.tmp", Uuid::now_v7()));
        let mut f = tokio::fs::File::create(&tmp).await?;
        f.write_all(bytes).await?;
        f.sync_all().await?;
        drop(f);
        tokio::fs::rename(&tmp, target).await?;
        Ok(())
    }

    async fn remove_if_exists(path: &Path) -> StorageResult<()> {
        match tokio::fs::remove_file(path).await {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(StorageError::from(e)),
        }
    }

    // ========================================================================
    // Standard Book Directory (`books/<Author>/<Title>/`) Operations
    // ========================================================================

    pub fn allocate_book_dir(&self, authors: &str, title: &str) -> String {
        let (author_seg, base_title) = (author_dir_name(authors), book_dir_name(title));
        for n in 1..1000usize {
            let title_seg = if n == 1 { base_title.clone() } else { format!("{base_title} ({n})") };
            let rel = format!("{author_seg}/{title_seg}");
            if !std::fs::read_dir(self.books_dir.join(&rel)).is_ok_and(|mut rd| rd.next().is_some()) {
                return rel;
            }
        }
        format!("{author_seg}/{base_title} ({})", &Uuid::now_v7().to_string()[..8])
    }

    pub async fn write_new_book_bundle(
        &self,
        storage_dir: &str,
        opf: &OpfSidecar<'_>,
        epub_filename: &str,
        epub_bytes: &[u8],
        cover: Option<(&str, &[u8])>,
    ) -> StorageResult<()> {
        let dir = self.books_dir.join(storage_dir);
        Self::atomic_write(&dir.join(epub_filename), epub_bytes).await?;
        if let Some((cf, cb)) = cover {
            Self::atomic_write(&dir.join(cf), cb).await?;
        }
        Self::atomic_write(&dir.join("metadata.opf"), opf.to_xml().as_bytes()).await
    }

    pub async fn update_book_metadata_and_maybe_rename(
        &self,
        book: BookRef<'_>,
        opf: &OpfSidecar<'_>,
    ) -> StorageResult<String> {
        let cur_dir = book.storage_dir;
        let mut final_dir = cur_dir.to_string();
        let desired_base = format!("{}/{}", author_dir_name(opf.authors), book_dir_name(opf.title));
        if cur_dir != desired_base && !cur_dir.starts_with(&format!("{desired_base} (")) {
            let target_dir = self.allocate_book_dir(opf.authors, opf.title);
            if target_dir != cur_dir {
                let dst = self.books_dir.join(&target_dir);
                if let Some(p) = dst.parent() {
                    let _ = tokio::fs::create_dir_all(p).await;
                }
                if tokio::fs::rename(self.books_dir.join(cur_dir), &dst).await.is_ok() {
                    if let Some(old_author) = cur_dir.split('/').next() {
                        let _ = tokio::fs::remove_dir(self.books_dir.join(old_author)).await;
                    }
                    final_dir = target_dir;
                }
            }
        }
        Self::atomic_write(&self.books_dir.join(&final_dir).join("metadata.opf"), opf.to_xml().as_bytes()).await?;
        Ok(final_dir)
    }

    pub async fn replace_book_cover(
        &self,
        storage_dir: &str,
        old_cover: Option<&str>,
        new_cover_filename: &str,
        cover_bytes: &[u8],
        opf: &OpfSidecar<'_>,
    ) -> StorageResult<()> {
        let dir = self.books_dir.join(storage_dir);
        Self::atomic_write(&dir.join(new_cover_filename), cover_bytes).await?;
        Self::atomic_write(&dir.join("metadata.opf"), opf.to_xml().as_bytes()).await?;
        if let Some(old) = old_cover.filter(|o| *o != new_cover_filename) {
            let _ = Self::remove_if_exists(&dir.join(old)).await;
        }
        Ok(())
    }

    pub async fn delete_book_bundle(&self, book: BookRef<'_>) -> StorageResult<()> {
        if !book.storage_dir.is_empty() {
            let _ = tokio::fs::remove_dir_all(self.books_dir.join(book.storage_dir)).await;
            if let Some(author) = book.storage_dir.split('/').next() {
                let _ = tokio::fs::remove_dir(self.books_dir.join(author)).await;
            }
        }
        self.manifest_cache.lock().unwrap().remove(book.id);
        self.preflight_cache.lock().unwrap().remove(book.id);
        self.translation_cache.lock().unwrap().retain(|(id, _), _| id != book.id);
        self.chapter_count_cache.lock().unwrap().retain(|(id, _), _| id != book.id);
        self.translation_locks.lock().unwrap().retain(|(id, _), _| id != book.id);
        Ok(())
    }

    fn epub_file_path(&self, book: BookRef<'_>) -> PathBuf {
        self.books_dir.join(book.storage_dir).join(book.epub_filename)
    }

    pub async fn read_book_epub_bytes(&self, book: BookRef<'_>) -> StorageResult<Vec<u8>> {
        Ok(tokio::fs::read(self.epub_file_path(book)).await?)
    }

    pub async fn read_book_cover_bytes(&self, book: BookRef<'_>) -> StorageResult<(Vec<u8>, String)> {
        let name = book.cover_filename.ok_or(StorageError::NotFound)?.to_string();
        let bytes = tokio::fs::read(self.books_dir.join(book.storage_dir).join(&name)).await?;
        Ok((bytes, name))
    }

    // ========================================================================
    // Cached Manifest/Preflight & Direct On-Demand Chapter/Asset Reading
    // ========================================================================

    async fn with_epub_path<T, F>(&self, book: BookRef<'_>, f: F) -> StorageResult<T>
    where
        T: Send + 'static,
        F: FnOnce(&Path) -> Result<T, EpubError> + Send + 'static,
    {
        let path = self.epub_file_path(book);
        tokio::task::spawn_blocking(move || f(&path))
            .await
            .map_err(|e| StorageError::Io(format!("读取电子书任务异常: {e}")))?
            .map_err(StorageError::from)
    }

    pub async fn get_manifest(&self, book: BookRef<'_>) -> StorageResult<Arc<BookManifest>> {
        if let Some(hit) = self.manifest_cache.lock().unwrap().get(book.id).cloned() {
            return Ok(hit);
        }
        let arc = Arc::new(self.with_epub_path(book, epub::read_manifest).await?);
        let mut g = self.manifest_cache.lock().unwrap();
        if g.len() >= MAX_CACHED_META { g.clear(); }
        g.insert(book.id.to_string(), Arc::clone(&arc));
        Ok(arc)
    }

    pub async fn get_preflight(&self, book: BookRef<'_>) -> StorageResult<Arc<BookPreflight>> {
        if let Some(hit) = self.preflight_cache.lock().unwrap().get(book.id).cloned() {
            return Ok(hit);
        }
        let arc = Arc::new(self.with_epub_path(book, epub::preflight).await?);
        let mut g = self.preflight_cache.lock().unwrap();
        if g.len() >= MAX_CACHED_META { g.clear(); }
        g.insert(book.id.to_string(), Arc::clone(&arc));
        Ok(arc)
    }

    pub async fn read_chapter_content(&self, book: BookRef<'_>, raw_href: &str) -> StorageResult<ChapterContent> {
        let manifest = self.get_manifest(book).await?;
        let (spine, book_id, href) = (manifest.spine.clone(), book.id.to_string(), raw_href.to_string());
        self.with_epub_path(book, move |p| epub::read_chapter(p, &spine, &book_id, &href)).await
    }

    pub async fn read_chapter_blocks(&self, book: BookRef<'_>, raw_href: &str) -> StorageResult<Vec<TranslatableBlock>> {
        let href = raw_href.to_string();
        self.with_epub_path(book, move |p| epub::read_chapter_blocks(p, &href)).await
    }

    pub async fn read_book_asset(&self, book: BookRef<'_>, raw_asset_path: &str) -> StorageResult<(Vec<u8>, String)> {
        let asset = raw_asset_path.to_string();
        self.with_epub_path(book, move |p| epub::read_asset(p, &asset)).await
    }

    // ========================================================================
    // Bilingual Sidecar (`translations/<lang>.json`)
    // ========================================================================

    async fn write_books_tr_doc(
        &self,
        storage_dir: &str,
        lang: &str,
        doc: &BookTranslationDoc,
    ) -> StorageResult<Option<DiskFileStamp>> {
        let path = self.books_tr_path(storage_dir, lang);
        if doc.is_empty() {
            Self::remove_if_exists(&path).await?;
            if let Some(tr_dir) = path.parent() {
                let _ = tokio::fs::remove_dir(tr_dir).await;
            }
            Ok(None)
        } else {
            let bytes = serde_json::to_vec_pretty(doc).map_err(|e| StorageError::Io(e.to_string()))?;
            Self::atomic_write(&path, &bytes).await?;
            Ok(disk_file_stamp(&path))
        }
    }

    async fn read_tr_doc_from_disk(path: &Path) -> StorageResult<Option<BookTranslationDoc>> {
        match tokio::fs::read(path).await {
            Ok(raw) => serde_json::from_slice::<BookTranslationDoc>(&raw)
                .map(Some)
                .map_err(|e| StorageError::Io(format!("解析译文文件失败 ({}): {e}", path.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(StorageError::from(e)),
        }
    }

    fn cache_tr_doc(&self, key: TranslationKey, stamp: Option<DiskFileStamp>, doc: Option<Arc<BookTranslationDoc>>) {
        match (stamp, doc) {
            (Some(s), Some(arc)) => {
                let cnt = arc.cached_chapters_count();
                self.chapter_count_cache.lock().unwrap().insert(key.clone(), (s, cnt));
                let mut g = self.translation_cache.lock().unwrap();
                if g.len() >= MAX_CACHED_META && !g.contains_key(&key) {
                    g.clear();
                }
                g.insert(key, (s, arc));
            }
            _ => {
                self.translation_cache.lock().unwrap().remove(&key);
                self.chapter_count_cache.lock().unwrap().remove(&key);
            }
        }
    }

    pub async fn cached_chapters_count(&self, book: BookRef<'_>, lang: &str) -> StorageResult<usize> {
        let books_path = self.books_tr_path(book.storage_dir, lang);
        let Some(stamp) = disk_file_stamp(&books_path) else { return Ok(0) };
        let key = (book.id.to_string(), lang.to_string());
        if let Some(&(s, cnt)) = self.chapter_count_cache.lock().unwrap().get(&key)
            && s == stamp
        {
            return Ok(cnt);
        }
        let Some(doc) = Self::read_tr_doc_from_disk(&books_path).await? else { return Ok(0) };
        let cnt = doc.cached_chapters_count();
        self.chapter_count_cache.lock().unwrap().insert(key, (stamp, cnt));
        Ok(cnt)
    }

    pub async fn load_translation_doc(&self, book: BookRef<'_>, lang: &str) -> StorageResult<Arc<BookTranslationDoc>> {
        let key = (book.id.to_string(), lang.to_string());
        let books_path = self.books_tr_path(book.storage_dir, lang);
        let Some(stamp) = disk_file_stamp(&books_path) else {
            self.cache_tr_doc(key, None, None);
            return Ok(empty_translation_doc());
        };

        if let Some((s, doc)) = self.translation_cache.lock().unwrap().get(&key).cloned()
            && s == stamp
        {
            return Ok(doc);
        }

        let Some(doc) = Self::read_tr_doc_from_disk(&books_path).await? else {
            self.cache_tr_doc(key, None, None);
            return Ok(empty_translation_doc());
        };
        let arc = Arc::new(doc);
        self.cache_tr_doc(key, Some(stamp), Some(Arc::clone(&arc)));
        Ok(arc)
    }

    pub async fn mutate_translation_doc<F, R, E>(&self, book: BookRef<'_>, lang: &str, mutate: F) -> Result<R, E>
    where
        F: FnOnce(&mut BookTranslationDoc) -> Result<R, E>,
        E: From<StorageError>,
    {
        let lock = self.translation_lock(book.id, lang);
        let _guard = lock.lock().await;

        let mut doc = (*self.load_translation_doc(book, lang).await?).clone();
        let result = mutate(&mut doc)?;
        let stamp = self.write_books_tr_doc(book.storage_dir, lang, &doc).await?;
        let key = (book.id.to_string(), lang.to_string());
        self.cache_tr_doc(key, stamp, stamp.map(|_| Arc::new(doc)));
        Ok(result)
    }

    pub async fn upsert_chapter_blocks(
        &self,
        book: BookRef<'_>,
        spine_href: &str,
        lang: &str,
        blocks: &[StoredBlock],
    ) -> StorageResult<()> {
        if blocks.is_empty() {
            return Ok(());
        }
        let norm_href = normalize_rel_href(spine_href);
        self.mutate_translation_doc(book, lang, move |doc| {
            let list = doc.chapters.entry(norm_href).or_default();
            let mut by_idx: BTreeMap<i32, StoredBlock> = std::mem::take(list).into_iter().map(|b| (b.i, b)).collect();
            for b in blocks {
                by_idx.insert(b.i, b.clone());
            }
            *list = by_idx.into_values().collect();
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_name_strips_path_separators_caps_utf8_bytes_and_trims_dots() {
        assert_eq!(
            safe_name("TCP/IP Illustrated, Vol. 1: The Protocols...", "Untitled"),
            "TCP IP Illustrated, Vol. 1 The Protocols"
        );
        assert_eq!(safe_name("  ...   ", "Fallback"), "Fallback");
        let out = safe_name(&"三体".repeat(40), "Untitled");
        assert!(out.len() <= 120 && out.chars().count() == 40);
    }

    #[test]
    fn opf_sidecar_emits_valid_standard_dublin_core_xml() {
        let now = DateTime::parse_from_rfc3339("2026-12-20T06:00:00Z").unwrap().with_timezone(&Utc);
        let xml = OpfSidecar {
            id: "e3b0c44298fc1c14",
            title: "Designing Data-Intensive Applications & More",
            authors: "Martin Kleppmann, Alice <Bob>",
            language: "en",
            description: "Deep dive into distributed systems.",
            publisher: "O'Reilly Media",
            isbn: "9781449373320",
            created_at: now,
            cover_filename: Some("cover.jpg"),
        }
        .to_xml();

        assert!(xml.contains("<dc:title>Designing Data-Intensive Applications &amp; More</dc:title>"));
        assert!(xml.contains("<dc:creator>Martin Kleppmann</dc:creator>"));
        assert!(xml.contains("<dc:creator>Alice &lt;Bob&gt;</dc:creator>"));
        assert!(xml.contains("<dc:publisher>O'Reilly Media</dc:publisher>"));
        assert!(xml.contains("<dc:date>2026-12-20T06:00:00Z</dc:date>"));
        assert!(xml.contains("href=\"cover.jpg\""));
        assert!(!xml.contains("lecto:"), "sidecar must contain zero custom lecto tags");
    }
}
