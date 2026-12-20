use std::sync::Arc;

use crate::config::AppConfig;
use crate::db::DbPool;
use crate::llm::LlmClient;
use crate::storage::StorageService;
use crate::translation::TranslationService;

#[derive(Clone)]
pub struct AppState {
    pub db: DbPool,
    pub storage: Arc<StorageService>,
    pub config: AppConfig,
    pub translation: Arc<TranslationService>,
}

impl AppState {
    pub async fn init(db: DbPool, config: AppConfig) -> anyhow::Result<Self> {
        let storage = StorageService::init(&config).await?;
        let translation = TranslationService::start(Arc::clone(&storage), LlmClient::new());
        Ok(Self { db, storage, config, translation })
    }
}
