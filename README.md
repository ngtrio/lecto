<p align="center">
  <img src="web/public/favicon.svg" width="76" height="76" alt="Lecto" />
</p>

<h1 align="center">Lecto</h1>

<p align="center">
  A lightweight, self-hosted EPUB library and bilingual English–Chinese reader in a single container.
</p>

<p align="center">
  <a href="https://github.com/ngtrio/lecto/actions/workflows/ci.yml"><img src="https://github.com/ngtrio/lecto/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <a href="https://github.com/ngtrio/lecto/releases"><img src="https://img.shields.io/github/v/release/ngtrio/lecto" alt="Release" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="License: MIT" /></a>
</p>

Lecto compiles its React frontend into a single Rust binary backed by SQLite (WAL) — no Calibre dependency, low memory footprint (<100 MB idle), and single-directory persistence.

## Features

- **Single-container & multi-user**: First-run admin setup, invite-only accounts, centralized library management (`/admin`), and isolated shelves, progress, and highlights per user.
- **Read-only EPUB storage**: SHA-256 deduplication without modifying original files, automatic OPF metadata/TOC/cover extraction, and language/token preflight checks.
- **Responsive DOM reader**: Fast chapter-by-chapter streaming reader for desktop and mobile with single-column and side-by-side bilingual layouts, 4 reading themes, footnotes, image lightbox, and cross-device progress sync.
- **Bilingual translation workflow**: Instant switching across original, bilingual, and translated views; shared translation cache across all users; per-book glossary extraction and editing; background translation workbench with pause/resume and retry.
- **Highlights, AI lookup & Obsidian export**: 5 highlight colors, contextual AI word/sentence lookup, and one-click Markdown export with YAML frontmatter.
- **OpenAI-compatible providers**: Works with OpenAI, DeepSeek, Qwen, Gemini, Ollama, and any `/v1/chat/completions` API. API keys are encrypted at rest with AES-256-GCM.

## Quick Start

Prebuilt multi-arch images (`linux/amd64`, `linux/arm64`) are published to GHCR as `ghcr.io/ngtrio/lecto:latest` (stable releases) and `:edge` (`main` branch).

```bash
mkdir -p lecto/data && cd lecto
curl -fsSLO https://raw.githubusercontent.com/ngtrio/lecto/main/docker-compose.yml
docker compose up -d
```

Open `http://localhost:8765` to create the initial admin account, then visit `/admin` to configure an AI provider and upload EPUB files.

> The container runs as non-root user `lecto` (UID/GID `1000`) and stores all state under `/data` (`lecto.db`, `.secret_key`, `blobs/`, `covers/`).

To build from source instead:

```bash
git clone https://github.com/ngtrio/lecto.git
cd lecto && mkdir -p data
docker compose -f docker-compose.yml -f docker-compose.build.yml up -d --build
```

## Configuration

| Variable | Default | Description |
| :--- | :--- | :--- |
| `LECTO_DATA_DIR` | `./data` (`/data` in Docker) | Persistent data directory for SQLite DB, keys, EPUBs, and covers |
| `LECTO_PORT` | `8765` | HTTP listen port |
| `LECTO_DATABASE_URL` | `sqlite://<LECTO_DATA_DIR>/lecto.db?mode=rwc` | Custom SQLite connection URL |
| `LECTO_SECRET_KEY` | Auto-generated in `<LECTO_DATA_DIR>/.secret_key` | Master key for session signing and AES-256-GCM API key encryption |
| `LECTO_COOKIE_SECURE` | `false` | Set to `true` or `1` when serving over HTTPS |
| `RUST_LOG` | `lecto_backend=info,tower_http=info` | Rust `tracing` log filter |

**Reverse proxy note**: When running behind HTTPS (Nginx, Caddy, Traefik), set `LECTO_COOKIE_SECURE=true` and disable response buffering for SSE endpoints (e.g. `proxy_buffering off;` in Nginx).

## Upgrading

Use the included upgrade script to pull the latest image, back up SQLite safely, restart the container, and verify its healthcheck:

```bash
./scripts/upgrade.sh /path/to/your/lecto
```

## Development

**Prerequisites**: Rust `1.91+` (with a C toolchain), Node.js `22+`, pnpm `10+`.

```bash
# Install frontend deps and build web/dist once (required at compile time by rust-embed)
pnpm --dir web install
pnpm --dir web run build

# Run frontend dev server (http://localhost:5173, proxies /api to :8765)
pnpm --dir web run dev

# In another terminal, run backend (http://127.0.0.1:8765)
cargo run --bin lecto
```

Run checks and tests:

```bash
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
pnpm --dir web test
```

Build a standalone release binary (`target/release/lecto`):

```bash
pnpm --dir web run build
cargo build --release --bin lecto
```

## License

Licensed under the [MIT License](LICENSE).
