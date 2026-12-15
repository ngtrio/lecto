use std::sync::Arc;

use crate::config::AppConfig;
use crate::db::DbPool;
use crate::llm::{BisectionOptions, LlmClient};
use crate::storage::LocalFsStore;
use crate::translation::TranslationService;

#[derive(Clone)]
pub struct AppState {
    pub db: DbPool,
    pub storage: Arc<LocalFsStore>,
    pub config: AppConfig,
    pub llm: Arc<LlmClient>,
    pub translation: Arc<TranslationService>,
}

impl AppState {
    pub fn new(db: DbPool, storage: Arc<LocalFsStore>, config: AppConfig) -> Self {
        Self::with_options(db, storage, config, 2, BisectionOptions::default())
    }

    pub fn with_options(
        db: DbPool,
        storage: Arc<LocalFsStore>,
        config: AppConfig,
        max_concurrency: usize,
        bisection_opts: BisectionOptions,
    ) -> Self {
        let llm = Arc::new(LlmClient::new());
        let translation = TranslationService::new(
            db.clone(),
            Arc::clone(&storage),
            Arc::clone(&llm),
            config.secret_key,
            max_concurrency,
            bisection_opts,
        );
        Self { db, storage, config, llm, translation }
    }
}
