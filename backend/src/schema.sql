CREATE TABLE IF NOT EXISTS users (
    id TEXT NOT NULL PRIMARY KEY,
    username TEXT NOT NULL UNIQUE,
    display_name TEXT NOT NULL,
    password_hash TEXT NOT NULL,
    role TEXT NOT NULL DEFAULT 'member',
    is_active BOOLEAN NOT NULL DEFAULT TRUE,
    reader_prefs_json TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sessions (
    token_hash TEXT NOT NULL PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    expires_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sessions_user ON sessions(user_id);

CREATE TABLE IF NOT EXISTS books (
    id TEXT NOT NULL PRIMARY KEY,
    sha256 TEXT NOT NULL UNIQUE,
    original_filename TEXT NOT NULL,
    file_size INTEGER NOT NULL,
    title TEXT NOT NULL,
    authors TEXT NOT NULL DEFAULT '',
    language TEXT NOT NULL DEFAULT '',
    description TEXT NOT NULL DEFAULT '',
    publisher TEXT NOT NULL DEFAULT '',
    isbn TEXT NOT NULL DEFAULT '',
    cover_hash TEXT,
    toc_json TEXT NOT NULL,
    chapter_count INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS user_book_states (
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    book_id TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    status TEXT NOT NULL DEFAULT 'unread',
    anchor TEXT,
    spine_href TEXT,
    progression REAL NOT NULL DEFAULT 0.0,
    total_progression REAL NOT NULL DEFAULT 0.0,
    bilingual_mode TEXT NOT NULL DEFAULT 'original',
    last_read_at TEXT,
    PRIMARY KEY (user_id, book_id)
);
CREATE INDEX IF NOT EXISTS idx_ubs_user_last_read ON user_book_states(user_id, last_read_at);

CREATE TABLE IF NOT EXISTS highlights (
    id TEXT NOT NULL PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    book_id TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    spine_href TEXT NOT NULL,
    chapter_title TEXT NOT NULL DEFAULT '',
    anchor TEXT NOT NULL,
    block_index INTEGER,
    quoted_text TEXT NOT NULL,
    prefix_context TEXT NOT NULL DEFAULT '',
    suffix_context TEXT NOT NULL DEFAULT '',
    color TEXT NOT NULL DEFAULT 'yellow',
    note TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_highlights_user_book ON highlights(user_id, book_id);

CREATE TABLE IF NOT EXISTS ai_configs (
    id INTEGER NOT NULL PRIMARY KEY CHECK (id = 1),
    base_url TEXT NOT NULL,
    api_key_encrypted TEXT NOT NULL,
    translate_model TEXT NOT NULL,
    lookup_model TEXT,
    target_lang TEXT NOT NULL DEFAULT 'zh-CN',
    system_prompt TEXT
);

CREATE TABLE IF NOT EXISTS book_glossaries (
    id TEXT NOT NULL PRIMARY KEY,
    book_id TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    source_term TEXT NOT NULL,
    target_term TEXT NOT NULL,
    note TEXT NOT NULL DEFAULT '',
    UNIQUE (book_id, source_term)
);

CREATE TABLE IF NOT EXISTS chapter_translations (
    book_id TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    spine_href TEXT NOT NULL,
    target_lang TEXT NOT NULL,
    block_index INTEGER NOT NULL,
    source_hash TEXT NOT NULL,
    translated_text TEXT NOT NULL,
    PRIMARY KEY (book_id, spine_href, target_lang, block_index)
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS translation_jobs (
    book_id TEXT NOT NULL PRIMARY KEY REFERENCES books(id) ON DELETE CASCADE,
    target_lang TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'queued',
    total_chapters INTEGER NOT NULL DEFAULT 0,
    completed_chapters INTEGER NOT NULL DEFAULT 0,
    skipped_chapters_json TEXT NOT NULL,
    failed_blocks_count INTEGER NOT NULL DEFAULT 0,
    actual_input_tokens INTEGER NOT NULL DEFAULT 0,
    actual_output_tokens INTEGER NOT NULL DEFAULT 0,
    pause_reason TEXT,
    created_at TEXT NOT NULL
);
