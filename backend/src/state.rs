use std::sync::Arc;

use sea_orm::DatabaseConnection;

use crate::config::AppConfig;
use crate::llm::{BisectionOptions, LlmAdapter, OpenAiCompatibleAdapter};
use crate::storage::BlobStore;
use crate::translation::TranslationService;

#[derive(Clone)]
pub struct AppState {
    pub db: DatabaseConnection,
    pub storage: Arc<dyn BlobStore>,
    pub config: AppConfig,
    pub llm: Arc<dyn LlmAdapter>,
    pub translation: Arc<TranslationService>,
}

impl AppState {
    pub fn new(db: DatabaseConnection, storage: Arc<dyn BlobStore>, config: AppConfig) -> Self {
        let llm: Arc<dyn LlmAdapter> = Arc::new(OpenAiCompatibleAdapter::new());
        Self::with_llm(db, storage, config, llm, 2, BisectionOptions::default())
    }

    pub fn with_llm(
        db: DatabaseConnection,
        storage: Arc<dyn BlobStore>,
        config: AppConfig,
        llm: Arc<dyn LlmAdapter>,
        max_concurrency: usize,
        bisection_opts: BisectionOptions,
    ) -> Self {
        let translation = TranslationService::with_options(
            db.clone(),
            Arc::clone(&storage),
            Arc::clone(&llm),
            config.secret_key,
            max_concurrency,
            bisection_opts,
        );
        Self {
            db,
            storage,
            config,
            llm,
            translation,
        }
    }
}
