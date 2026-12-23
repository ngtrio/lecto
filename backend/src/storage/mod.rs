use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

use crate::config::AppConfig;
use crate::db::BookRow;
use crate::epub::{self, escape_xml, normalize_rel_href, BookManifest, BookPreflight, ChapterContent, EpubResult, TranslatableBlock};
use crate::error::{AppError, AppResult};

const MAX_CACHED_META: usize = 32;
type TranslationKey = (String, String);
type AsyncLock = Arc<tokio::sync::Mutex<()>>;

/// Cross-OS directory/filename sanitizer: strips reserved chars, collapses whitespace, caps at 120 UTF-8 bytes.
fn safe_name(raw: &str, fallback: &str) -> String {
    let s: String = raw.chars()
        .map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() { ' ' } else { c })
        .collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    let s = s[..s.floor_char_boundary(120)].trim_matches([' ', '.']);
    if s.is_empty() { fallback.into() } else { s.into() }
}

pub(crate) fn epub_file_name(title: &str) -> String { format!("{}.epub", safe_name(title, "book")) }

/// Write-only standard OPF 2.0 / Dublin Core `metadata.opf` sidecar for external ebook tools.
fn render_opf_xml(b: &BookRow) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <package xmlns=\"http://www.idpf.org/2007/opf\" unique-identifier=\"lecto_id\" version=\"2.0\">\n\
         \x20\x20<metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:opf=\"http://www.idpf.org/2007/opf\">\n",
    );
    if !b.id.is_empty() { let _ = writeln!(out, "    <dc:identifier id=\"lecto_id\">{}</dc:identifier>", escape_xml(&b.id)); }
    if !b.isbn.trim().is_empty() { let _ = writeln!(out, "    <dc:identifier opf:scheme=\"ISBN\">{}</dc:identifier>", escape_xml(b.isbn.trim())); }
    let _ = writeln!(out, "    <dc:title>{}</dc:title>", escape_xml(b.title.trim()));
    for a in b.authors.split(',').map(str::trim).filter(|a| !a.is_empty()) {
        let _ = writeln!(out, "    <dc:creator>{}</dc:creator>", escape_xml(a));
    }
    for (tag, val) in [("language", &b.language), ("publisher", &b.publisher), ("description", &b.description)] {
        if !val.trim().is_empty() { let _ = writeln!(out, "    <dc:{tag}>{}</dc:{tag}>", escape_xml(val.trim())); }
    }
    let _ = writeln!(out, "    <dc:date>{}</dc:date>\n  </metadata>", b.created_at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
    if let Some(cf) = b.cover_filename.as_deref().filter(|s| !s.is_empty()) {
        let _ = writeln!(out, "  <guide>\n    <reference type=\"cover\" title=\"Cover\" href=\"{}\"/>\n  </guide>", escape_xml(cf));
    }
    out.push_str("</package>\n");
    out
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
    pub fn is_empty(&self) -> bool { self.glossary.is_empty() && self.chapters.values().all(Vec::is_empty) }
    pub fn cached_chapters_count(&self) -> usize { self.chapters.values().filter(|v| !v.is_empty()).count() }
    pub fn chapter_block_map(&self, href: &str) -> HashMap<i32, &StoredBlock> {
        self.chapters.get(&normalize_rel_href(href)).map(|list| list.iter().map(|b| (b.i, b)).collect()).unwrap_or_default()
    }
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
    Some(DiskFileStamp { mtime: meta.modified().ok(), len: meta.len(), #[cfg(unix)] ino: std::os::unix::fs::MetadataExt::ino(&meta) })
}

/// Pure filesystem storage engine (`books/<Author>/<Title>/`) with atomic writes and bounded stamp-checked caches.
pub struct StorageService {
    books_dir: PathBuf,
    translation_locks: Mutex<HashMap<TranslationKey, AsyncLock>>,
    manifest_cache: Mutex<HashMap<String, Arc<BookManifest>>>,
    preflight_cache: Mutex<HashMap<String, Arc<BookPreflight>>>,
    translation_cache: Mutex<HashMap<TranslationKey, (DiskFileStamp, Arc<BookTranslationDoc>)>>,
}

impl StorageService {
    pub fn init(config: &AppConfig) -> anyhow::Result<Self> {
        std::fs::create_dir_all(&config.books_dir)?;
        Ok(Self {
            books_dir: config.books_dir.clone(),
            translation_locks: Default::default(), manifest_cache: Default::default(),
            preflight_cache: Default::default(), translation_cache: Default::default(),
        })
    }

    pub(crate) fn cover_version(&self, book: &BookRow) -> Option<String> {
        let cf = book.cover_filename.as_deref().filter(|s| !s.is_empty())?;
        Some(
            std::fs::metadata(self.books_dir.join(&book.storage_dir).join(cf)).ok()
                .and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or_else(|| cf.into(), |d| format!("{:x}", d.as_millis())),
        )
    }

    fn translation_lock(&self, book_id: &str, lang: &str) -> AsyncLock {
        let mut g = self.translation_locks.lock().unwrap();
        Arc::clone(g.entry((book_id.into(), lang.into())).or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))))
    }

    fn books_tr_path(&self, storage_dir: &str, lang: &str) -> PathBuf {
        self.books_dir.join(storage_dir).join("translations").join(format!("{lang}.json"))
    }

    async fn atomic_write(target: &Path, bytes: &[u8]) -> AppResult<()> {
        let parent = target.parent().ok_or_else(|| AppError::internal("无效的目标路径"))?;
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

    async fn remove_if_exists(path: &Path) -> AppResult<()> {
        match tokio::fs::remove_file(path).await {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(AppError::from(e)),
        }
    }

    pub fn allocate_book_dir(&self, authors: &str, title: &str) -> String {
        let (author_seg, base_title) = (safe_name(authors, "Unknown Author"), safe_name(title, "Untitled Book"));
        for n in 1..1000usize {
            let rel = if n == 1 { format!("{author_seg}/{base_title}") } else { format!("{author_seg}/{base_title} ({n})") };
            if !std::fs::read_dir(self.books_dir.join(&rel)).is_ok_and(|mut rd| rd.next().is_some()) { return rel; }
        }
        format!("{author_seg}/{base_title} ({})", &Uuid::now_v7().to_string()[..8])
    }

    pub(crate) async fn write_new_book_bundle(&self, book: &BookRow, epub_bytes: &[u8], cover: Option<(&str, &[u8])>) -> AppResult<()> {
        let dir = self.books_dir.join(&book.storage_dir);
        Self::atomic_write(&dir.join(&book.epub_filename), epub_bytes).await?;
        if let Some((cf, cb)) = cover { Self::atomic_write(&dir.join(cf), cb).await?; }
        Self::atomic_write(&dir.join("metadata.opf"), render_opf_xml(book).as_bytes()).await
    }

    pub(crate) async fn update_book_metadata_and_maybe_rename(&self, book: &BookRow) -> AppResult<String> {
        let cur = book.storage_dir.as_str();
        let mut final_dir = cur.to_string();
        let desired = format!("{}/{}", safe_name(&book.authors, "Unknown Author"), safe_name(&book.title, "Untitled Book"));
        if cur != desired && !cur.starts_with(&format!("{desired} (")) {
            let target = self.allocate_book_dir(&book.authors, &book.title);
            if target != cur {
                let dst = self.books_dir.join(&target);
                if let Some(p) = dst.parent() { let _ = tokio::fs::create_dir_all(p).await; }
                if tokio::fs::rename(self.books_dir.join(cur), &dst).await.is_ok() {
                    if let Some(old_author) = cur.split('/').next() { let _ = tokio::fs::remove_dir(self.books_dir.join(old_author)).await; }
                    final_dir = target;
                }
            }
        }
        Self::atomic_write(&self.books_dir.join(&final_dir).join("metadata.opf"), render_opf_xml(book).as_bytes()).await?;
        Ok(final_dir)
    }

    pub(crate) async fn replace_book_cover(&self, book: &BookRow, old: Option<&str>, new: &str, bytes: &[u8]) -> AppResult<()> {
        let dir = self.books_dir.join(&book.storage_dir);
        Self::atomic_write(&dir.join(new), bytes).await?;
        Self::atomic_write(&dir.join("metadata.opf"), render_opf_xml(book).as_bytes()).await?;
        if let Some(old) = old.filter(|o| *o != new) { let _ = Self::remove_if_exists(&dir.join(old)).await; }
        Ok(())
    }

    pub async fn delete_book_bundle(&self, book: &BookRow) -> AppResult<()> {
        if !book.storage_dir.is_empty() {
            let _ = tokio::fs::remove_dir_all(self.books_dir.join(&book.storage_dir)).await;
            if let Some(author) = book.storage_dir.split('/').next() { let _ = tokio::fs::remove_dir(self.books_dir.join(author)).await; }
        }
        self.manifest_cache.lock().unwrap().remove(&book.id);
        self.preflight_cache.lock().unwrap().remove(&book.id);
        self.translation_cache.lock().unwrap().retain(|(id, _), _| id != &book.id);
        self.translation_locks.lock().unwrap().retain(|(id, _), _| id != &book.id);
        Ok(())
    }

    fn epub_file_path(&self, book: &BookRow) -> PathBuf { self.books_dir.join(&book.storage_dir).join(&book.epub_filename) }
    pub async fn read_book_epub_bytes(&self, book: &BookRow) -> AppResult<Vec<u8>> { Ok(tokio::fs::read(self.epub_file_path(book)).await?) }

    pub async fn read_book_cover_bytes(&self, book: &BookRow) -> AppResult<(Vec<u8>, String)> {
        let name = book.cover_filename.clone().ok_or_else(|| AppError::NotFound("文件不存在".into()))?;
        Ok((tokio::fs::read(self.books_dir.join(&book.storage_dir).join(&name)).await?, name))
    }

    async fn with_epub_path<T: Send + 'static>(&self, book: &BookRow, f: impl FnOnce(&Path) -> EpubResult<T> + Send + 'static) -> AppResult<T> {
        let path = self.epub_file_path(book);
        tokio::task::spawn_blocking(move || f(&path)).await
            .map_err(|e| AppError::internal(format!("读取电子书任务异常: {e}")))?.map_err(AppError::from)
    }

    async fn cached_epub<T: Send + Sync + 'static>(
        &self,
        cache: &Mutex<HashMap<String, Arc<T>>>,
        book: &BookRow,
        f: fn(&Path) -> EpubResult<T>,
    ) -> AppResult<Arc<T>> {
        if let Some(hit) = cache.lock().unwrap().get(&book.id).cloned() { return Ok(hit); }
        let arc = Arc::new(self.with_epub_path(book, f).await?);
        let mut g = cache.lock().unwrap();
        if g.len() >= MAX_CACHED_META { g.clear(); }
        g.insert(book.id.clone(), Arc::clone(&arc));
        Ok(arc)
    }

    pub async fn get_manifest(&self, book: &BookRow) -> AppResult<Arc<BookManifest>> {
        self.cached_epub(&self.manifest_cache, book, epub::read_manifest).await
    }

    pub async fn get_preflight(&self, book: &BookRow) -> AppResult<Arc<BookPreflight>> {
        self.cached_epub(&self.preflight_cache, book, epub::preflight).await
    }

    pub async fn read_chapter_content(&self, book: &BookRow, raw_href: &str, tr_doc: Option<Arc<BookTranslationDoc>>) -> AppResult<ChapterContent> {
        let manifest = self.get_manifest(book).await?;
        let (book_id, href) = (book.id.clone(), raw_href.to_string());
        self.with_epub_path(book, move |p| {
            let norm = normalize_rel_href(&href);
            let stored = tr_doc.as_deref().and_then(|d| d.chapters.get(&norm).map(Vec::as_slice));
            epub::read_chapter(p, &manifest.spine, &book_id, &href, stored)
        }).await
    }

    pub async fn read_chapter_blocks(&self, book: &BookRow, raw_href: &str) -> AppResult<Vec<TranslatableBlock>> {
        let href = raw_href.to_string();
        self.with_epub_path(book, move |p| epub::read_chapter_blocks(p, &href)).await
    }

    pub async fn read_book_asset(&self, book: &BookRow, raw_asset_path: &str) -> AppResult<(Vec<u8>, String)> {
        let asset = raw_asset_path.to_string();
        self.with_epub_path(book, move |p| epub::read_asset(p, &asset)).await
    }

    fn cache_tr_doc(&self, key: TranslationKey, entry: Option<(DiskFileStamp, Arc<BookTranslationDoc>)>) {
        let mut g = self.translation_cache.lock().unwrap();
        match entry {
            Some(val) => { if g.len() >= MAX_CACHED_META && !g.contains_key(&key) { g.clear(); } g.insert(key, val); }
            None => { g.remove(&key); }
        }
    }

    pub async fn cached_chapters_count(&self, book: &BookRow, lang: &str) -> AppResult<usize> {
        Ok(self.load_translation_doc(book, lang).await?.cached_chapters_count())
    }

    pub async fn load_translation_doc(&self, book: &BookRow, lang: &str) -> AppResult<Arc<BookTranslationDoc>> {
        let (key, path) = ((book.id.clone(), lang.to_string()), self.books_tr_path(&book.storage_dir, lang));
        let Some(stamp) = disk_file_stamp(&path) else { self.cache_tr_doc(key, None); return Ok(Arc::default()); };
        if let Some((s, doc)) = self.translation_cache.lock().unwrap().get(&key).cloned() && s == stamp { return Ok(doc); }
        let raw = match tokio::fs::read(&path).await {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => { self.cache_tr_doc(key, None); return Ok(Arc::default()); }
            Err(e) => return Err(AppError::from(e)),
        };
        let doc = Arc::new(serde_json::from_slice::<BookTranslationDoc>(&raw)
            .map_err(|e| AppError::internal(format!("解析译文文件失败 ({}): {e}", path.display())))?);
        self.cache_tr_doc(key, Some((stamp, Arc::clone(&doc))));
        Ok(doc)
    }

    pub async fn mutate_translation_doc<R>(
        &self,
        book: &BookRow,
        lang: &str,
        mutate: impl FnOnce(&mut BookTranslationDoc) -> AppResult<R>,
    ) -> AppResult<R> {
        let lock = self.translation_lock(&book.id, lang);
        let _guard = lock.lock().await;
        let mut doc = (*self.load_translation_doc(book, lang).await?).clone();
        let result = mutate(&mut doc)?;
        let path = self.books_tr_path(&book.storage_dir, lang);
        let stamp = if doc.is_empty() {
            Self::remove_if_exists(&path).await?;
            if let Some(d) = path.parent() { let _ = tokio::fs::remove_dir(d).await; }
            None
        } else {
            let bytes = serde_json::to_vec_pretty(&doc).map_err(|e| AppError::internal(e.to_string()))?;
            Self::atomic_write(&path, &bytes).await?;
            disk_file_stamp(&path)
        };
        self.cache_tr_doc((book.id.clone(), lang.into()), stamp.map(|s| (s, Arc::new(doc))));
        Ok(result)
    }

    pub async fn upsert_chapter_blocks(&self, book: &BookRow, spine_href: &str, lang: &str, blocks: &[StoredBlock]) -> AppResult<()> {
        if blocks.is_empty() { return Ok(()); }
        let norm = normalize_rel_href(spine_href);
        self.mutate_translation_doc(book, lang, move |doc| {
            let list = doc.chapters.entry(norm).or_default();
            let mut by_idx: BTreeMap<i32, StoredBlock> = std::mem::take(list).into_iter().map(|b| (b.i, b)).collect();
            for b in blocks { by_idx.insert(b.i, b.clone()); }
            *list = by_idx.into_values().collect();
            Ok(())
        }).await
    }
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, Utc};
    use super::*;

    #[test]
    fn safe_name_strips_path_separators_caps_utf8_bytes_and_trims_dots() {
        assert_eq!(safe_name("TCP/IP Illustrated, Vol. 1: The Protocols...", "Untitled"), "TCP IP Illustrated, Vol. 1 The Protocols");
        assert_eq!(safe_name("  ...   ", "Fallback"), "Fallback");
        let out = safe_name(&"三体".repeat(40), "Untitled");
        assert!(out.len() <= 120 && out.chars().count() == 40);
    }

    #[test]
    fn opf_sidecar_emits_valid_standard_dublin_core_xml() {
        let xml = render_opf_xml(&BookRow {
            id: "e3b0c44298fc1c14".into(), storage_dir: String::new(), epub_filename: "book.epub".into(),
            cover_filename: Some("cover.jpg".into()), original_filename: "book.epub".into(), file_size: 0,
            title: "Designing Data-Intensive Applications & More".into(), authors: "Martin Kleppmann, Alice <Bob>".into(),
            language: "en".into(), description: "Deep dive into distributed systems.".into(),
            publisher: "O'Reilly Media".into(), isbn: "9781449373320".into(), chapter_count: 1,
            created_at: DateTime::parse_from_rfc3339("2026-12-20T06:00:00Z").unwrap().with_timezone(&Utc),
        });
        for wanted in [
            "<dc:title>Designing Data-Intensive Applications &amp; More</dc:title>",
            "<dc:creator>Martin Kleppmann</dc:creator>", "<dc:creator>Alice &lt;Bob&gt;</dc:creator>",
            "<dc:publisher>O'Reilly Media</dc:publisher>", "<dc:date>2026-12-20T06:00:00Z</dc:date>", "href=\"cover.jpg\"",
        ] {
            assert!(xml.contains(wanted), "missing {wanted}");
        }
        assert!(!xml.contains("lecto:"), "sidecar must contain zero custom lecto tags");
    }
}
