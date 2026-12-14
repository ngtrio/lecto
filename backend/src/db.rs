use std::time::Duration;

use lecto_migration::{Migrator, MigratorTrait};
use sea_orm::{ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend};

pub async fn init_db(database_url: &str) -> anyhow::Result<DatabaseConnection> {
    let is_sqlite = database_url.starts_with("sqlite:");
    let mut opt = ConnectOptions::new(database_url.to_string());

    if is_sqlite {
        // SQLite WAL allows single writer; converging pool to 1 connection prevents
        // BEGIN DEFERRED -> write upgrade SQLITE_BUSY races across async tasks.
        opt.max_connections(1)
            .min_connections(1)
            .acquire_timeout(Duration::from_secs(10));
    } else {
        opt.max_connections(16)
            .min_connections(2)
            .acquire_timeout(Duration::from_secs(10));
    }
    opt.sqlx_logging(false);

    let db = Database::connect(opt).await?;

    if db.get_database_backend() == DbBackend::Sqlite {
        db.execute_unprepared("PRAGMA journal_mode = WAL;").await?;
        db.execute_unprepared("PRAGMA synchronous = NORMAL;").await?;
        db.execute_unprepared("PRAGMA busy_timeout = 5000;").await?;
        db.execute_unprepared("PRAGMA foreign_keys = ON;").await?;
    }

    Migrator::up(&db, None).await?;
    Ok(db)
}
