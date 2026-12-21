use std::sync::Arc;

use crate::config::AppConfig;
use crate::db::DbPool;
use crate::llm::LlmClient;
use crate::storage::StorageService;
use crate::translation::TranslationRuntime;

#[derive(Clone)]
pub struct AppState {
    pub db: DbPool,
    pub storage: Arc<StorageService>,
    pub(crate) llm: LlmClient,
    pub(crate) config: AppConfig,
    pub(crate) translation: Arc<TranslationRuntime>,
}

impl AppState {
    pub fn init(db: DbPool, config: AppConfig) -> anyhow::Result<Self> {
        let storage = Arc::new(StorageService::init(&config)?);
        Ok(Self {
            db,
            storage,
            llm: LlmClient::new(),
            config,
            translation: Arc::default(),
        })
    }
}
