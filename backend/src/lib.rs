pub mod auth;
pub mod config;
pub mod db;
pub mod epub;
pub mod error;
pub mod library;
pub mod llm;
pub mod reader;
pub mod state;
pub mod storage;
pub mod translation;
pub mod web_assets;

use axum::extract::DefaultBodyLimit;
use axum::routing::{get, patch, post, put};
use axum::Router;
use tower_http::trace::TraceLayer;

use crate::state::AppState;

const MAX_UPLOAD_BYTES: usize = 200 * 1024 * 1024;

pub fn build_router(state: AppState) -> Router {
    let api = Router::new()
        // Auth & Onboarding
        .route("/auth/status", get(auth::auth_status))
        .route("/auth/setup", post(auth::auth_setup))
        .route("/auth/login", post(auth::auth_login))
        .route("/auth/logout", post(auth::auth_logout))
        .route("/auth/me", patch(auth::update_me))
        .route("/invites/{token}", get(auth::check_invite))
        .route("/invites/{token}/accept", post(auth::accept_invite))
        // Personal Settings
        .route("/settings/reader", get(auth::get_reader_prefs).put(auth::update_reader_prefs))
        // Library, Streaming Reader, Reading State & Highlights
        .route("/books", get(library::list_books))
        .route("/books/{id}", get(library::get_book_detail))
        .route("/books/{id}/file", get(library::get_book_file))
        .route("/books/{id}/cover", get(library::get_book_cover))
        .route("/books/{id}/manifest", get(reader::get_book_manifest))
        .route("/books/{id}/chapters/content", get(reader::get_chapter_content))
        .route("/books/{id}/assets/{*path}", get(reader::get_book_asset))
        .route("/books/{id}/state", put(library::upsert_reading_state))
        .route("/books/{id}/highlights", get(reader::list_highlights).post(reader::create_highlight))
        .route("/books/{id}/highlights/export.md", get(reader::export_highlights_md))
        .route("/highlights/{id}", patch(reader::update_highlight).delete(reader::delete_highlight))
        // Bilingual Cache, Contextual Lookup & Book Glossary
        .route("/books/{id}/chapters/translations", get(translation::get_chapter_translations))
        .route("/books/{id}/lookup", post(reader::lookup_selection_sse))
        .route("/books/{id}/glossary", get(translation::list_glossary).post(translation::create_glossary_entry))
        .route("/books/{id}/glossary/{entry_id}", patch(translation::update_glossary_entry).delete(translation::delete_glossary_entry))
        // Admin Backend
        .route("/admin/users", get(auth::list_users).post(auth::create_user))
        .route("/admin/users/{id}", patch(auth::update_user))
        .route("/admin/invites", post(auth::create_invite))
        .route("/admin/settings/ai", get(llm::get_admin_ai_config).put(llm::update_admin_ai_config))
        .route("/admin/settings/ai/test", post(llm::test_admin_ai_config))
        .route("/admin/books/upload", post(library::upload_books).layer(DefaultBodyLimit::max(MAX_UPLOAD_BYTES)))
        .route("/admin/books/{id}/translation-workbench", get(translation::get_book_translation_workbench))
        .route("/admin/books/{id}/chapters/proof", get(translation::get_chapter_proof))
        .route("/admin/books/{id}/chapters/retry-block", post(translation::retry_chapter_block))
        .route("/admin/books/{id}/glossary/extract", post(translation::extract_book_glossary))
        .route("/admin/books/{id}", patch(library::update_book).delete(library::delete_book))
        .route("/admin/books/{id}/cover", put(library::replace_book_cover).layer(DefaultBodyLimit::max(16 * 1024 * 1024)))
        .route("/admin/translation-jobs", post(translation::create_translation_job))
        .route("/admin/translation-jobs/{book_id}/stop", post(translation::stop_translation_job));

    Router::new()
        .nest("/api/v1", api)
        .fallback(web_assets::serve_spa)
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
