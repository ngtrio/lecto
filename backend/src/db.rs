use std::str::FromStr;
use std::time::Duration;

use chrono::{DateTime, Utc};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{FromRow, SqlitePool};

use crate::error::{AppError, AppResult};
use crate::storage::{BookRef, OpfSidecar};

pub type DbPool = SqlitePool;

#[derive(Debug, Clone, FromRow)]
pub struct BookRow {
    pub id: String,
    pub storage_dir: String,
    pub epub_filename: String,
    pub cover_filename: Option<String>,
    pub original_filename: String,
    pub file_size: i64,
    pub title: String,
    pub authors: String,
    pub language: String,
    pub description: String,
    pub publisher: String,
    pub isbn: String,
    pub chapter_count: i32,
    pub created_at: DateTime<Utc>,
}

impl BookRow {
    pub fn as_ref(&self) -> BookRef<'_> {
        BookRef {
            id: &self.id,
            storage_dir: &self.storage_dir,
            epub_filename: &self.epub_filename,
            cover_filename: self.cover_filename.as_deref(),
        }
    }

    pub(crate) fn opf_sidecar(&self) -> OpfSidecar<'_> {
        OpfSidecar {
            id: &self.id,
            title: &self.title,
            authors: &self.authors,
            language: &self.language,
            description: &self.description,
            publisher: &self.publisher,
            isbn: &self.isbn,
            created_at: self.created_at,
            cover_filename: self.cover_filename.as_deref(),
        }
    }
}

pub async fn load_book(db: &DbPool, id: &str) -> AppResult<BookRow> {
    sqlx::query_as("SELECT * FROM books WHERE id = ?")
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| AppError::NotFound("书籍不存在".into()))
}

pub async fn init_db(database_url: &str) -> anyhow::Result<DbPool> {
    let opts = SqliteConnectOptions::from_str(database_url)?.create_if_missing(true);
    // Single-connection pool prevents SQLite BEGIN DEFERRED -> write upgrade SQLITE_BUSY races.
    let db = SqlitePoolOptions::new()
        .max_connections(1)
        .min_connections(1)
        .acquire_timeout(Duration::from_secs(10))
        .connect_with(opts)
        .await?;

    sqlx::raw_sql(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA busy_timeout = 5000;
         PRAGMA foreign_keys = ON;",
    )
    .execute(&db)
    .await?;

    sqlx::raw_sql(include_str!("schema.sql")).execute(&db).await?;
    Ok(db)
}
