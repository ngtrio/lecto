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

Named after the Latin verb *lēctō* — "to read attentively, to read again" (from *legō*, meaning both *to gather* and *to read*) — Lecto brings your personal EPUB collection and English–Chinese close reading into one quiet, lightweight self-hosted space. No Calibre required, low memory footprint (<100 MB idle), and all state stays in a single data directory.

## Features

- **Single-container & multi-user**: First-run admin setup, invite-only accounts, centralized library management (`/admin`), and personal shelves, progress, and highlights for each reader.
- **Non-destructive EPUB library**: Automatic deduplication without modifying original files, automatic metadata, table of contents, and cover extraction, plus language and token estimates before translating.
- **Distraction-free reader**: Fast, responsive reading on desktop and mobile with single-column and side-by-side bilingual layouts, 4 reading themes, inline footnotes, image lightbox, and cross-device progress sync.
- **Bilingual translation workflow**: Instant switching between original, bilingual, and translated views; shared translations across all users; per-book glossary managed by admins; background chapter translation with pause, resume, and retry.
- **Highlights, AI lookup & Obsidian export**: 5 highlight colors, contextual word and sentence lookup, and one-click Markdown export with YAML frontmatter.
- **Bring your own AI**: Works with OpenAI, DeepSeek, Qwen, Gemini, Ollama, and any OpenAI-compatible provider, with API keys encrypted at rest.

## Quick Start

Prebuilt multi-arch images (`linux/amd64`, `linux/arm64`) are published to GHCR as `ghcr.io/ngtrio/lecto:latest` (stable releases) and `:edge` (`main` branch).

```bash
mkdir -p lecto/data && cd lecto
curl -fsSLO https://raw.githubusercontent.com/ngtrio/lecto/main/docker-compose.yml
docker compose up -d
```

Open `http://localhost:8765` to create the initial admin account, then visit `/admin` to configure an AI provider and upload EPUB files.

> The container runs as non-root user `lecto` (UID/GID `1000`) and stores all state under `/data` (`lecto.db`, `.secret_key`, `staging/`, and `books/<Author>/<Title>/`).

To build from source instead:

```bash
git clone https://github.com/ngtrio/lecto.git
cd lecto && mkdir -p data
docker compose -f docker-compose.yml -f docker-compose.build.yml up -d --build
```

## Configuration

| Variable | Default | Description |
| :--- | :--- | :--- |
| `LECTO_DATA_DIR` | `./data` (`/data` in Docker) | Local data directory for SQLite (`lecto.db`), `.secret_key`, and translation staging (`staging/`) |
| `LECTO_BOOKS_DIR` | `<LECTO_DATA_DIR>/books` | Book library directory (`<Author>/<Title>/` with `.epub`, `metadata.opf`, `cover.*`, `translations/<lang>.json`; can be an `rclone` / NFS mount) |
| `LECTO_PORT` | `8765` | HTTP listen port |
| `LECTO_DATABASE_URL` | `sqlite://<LECTO_DATA_DIR>/lecto.db?mode=rwc` | Custom SQLite connection URL |
| `LECTO_SECRET_KEY` | Auto-generated in `<LECTO_DATA_DIR>/.secret_key` | Master key for session signing and encrypted API keys |
| `LECTO_COOKIE_SECURE` | `false` | Set to `true` or `1` when serving over HTTPS |
| `RUST_LOG` | `lecto_backend=info,tower_http=info` | Rust `tracing` log filter |

**Reverse proxy note**: When running behind HTTPS (Nginx, Caddy, Traefik), set `LECTO_COOKIE_SECURE=true` and disable response buffering for SSE endpoints (e.g. `proxy_buffering off;` in Nginx).

## Upgrading

Use the included upgrade script to pull the latest image, back up your database safely, restart the container, and verify its healthcheck:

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
