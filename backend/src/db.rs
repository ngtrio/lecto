use std::str::FromStr;
use std::time::Duration;

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;

use crate::error::{AppError, AppResult};

pub type DbPool = SqlitePool;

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

pub async fn ensure_book_exists(db: &DbPool, book_id: &str) -> AppResult<()> {
    let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM books WHERE id = ?")
        .bind(book_id)
        .fetch_optional(db)
        .await?;
    exists.map(|_| ()).ok_or_else(|| AppError::NotFound("书籍不存在".to_string()))
}

pub fn normalize_bilingual_mode(raw: &str) -> String {
    match raw {
        "original" | "dual" | "translated" => raw.to_string(),
        "mask" => "dual".to_string(),
        _ => "original".to_string(),
    }
}
