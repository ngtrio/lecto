use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};

use crate::config::AppConfig;
use crate::db::DbPool;
use crate::llm::LlmClient;
use crate::storage::LocalFsStore;
use crate::translation::TranslationService;

/// Max concurrent LLM requests shared by background jobs and interactive calls.
const LLM_CONCURRENCY: usize = 2;

#[derive(Clone)]
pub struct AppState {
    pub db: DbPool,
    pub storage: Arc<LocalFsStore>,
    pub config: AppConfig,
    pub translation: Arc<TranslationService>,
    pub invites: Arc<Mutex<HashMap<String, DateTime<Utc>>>>,
}

impl AppState {
    /// Builds the shared state and starts the background translation worker.
    pub fn new(db: DbPool, config: AppConfig) -> Self {
        let storage = Arc::new(LocalFsStore::new(&config.data_dir));
        let llm = LlmClient::new(config.llm_retry_base_delay);
        let translation = TranslationService::start(db.clone(), Arc::clone(&storage), llm, config.secret_key, LLM_CONCURRENCY);
        let invites = Arc::new(Mutex::new(HashMap::new()));
        Self { db, storage, config, translation, invites }
    }
}
