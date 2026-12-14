# ==============================================================================
# Stage 1: Build Frontend SPA (Vite + React -> web/dist)
# ==============================================================================
FROM node:22-slim AS web-builder
WORKDIR /app/web

ENV COREPACK_ENABLE_DOWNLOAD_PROMPT=0
RUN corepack enable && corepack prepare pnpm@10.33.0 --activate

COPY web/package.json web/pnpm-lock.yaml ./
RUN pnpm install --frozen-lockfile

COPY web/ ./
RUN pnpm run build

# ==============================================================================
# Stage 2: Build Single-Binary Rust Server (embeds web/dist via rust-embed)
# Note: rust:1-slim-bookworm matches the glibc ABI of debian:bookworm-slim.
# ==============================================================================
FROM rust:1-slim-bookworm AS backend-builder
WORKDIR /app

# libsqlite3-sys (bundled SQLite via sqlx-sqlite) and ring require a C toolchain.
# Pure rustls is used for TLS (sea-orm & reqwest), so libssl-dev is not required.
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        build-essential \
        pkg-config \
    && rm -rf /var/lib/apt/lists/*

# Pre-compile and cache third-party dependencies independently from source edits
COPY Cargo.toml Cargo.lock ./
COPY backend/Cargo.toml ./backend/Cargo.toml
COPY backend/migration/Cargo.toml ./backend/migration/Cargo.toml

RUN mkdir -p backend/src/bin backend/migration/src \
    && echo "pub fn _dummy() {}" > backend/migration/src/lib.rs \
    && echo "pub fn _dummy() {}" > backend/src/lib.rs \
    && echo "fn main() {}" > backend/src/main.rs \
    && echo "fn main() {}" > backend/src/bin/gen_openapi.rs \
    && cargo build --release --locked --bin lecto \
    && cargo clean --release -p lecto-backend -p lecto-migration \
    && rm -rf backend/src backend/migration/src

# Copy real backend sources and compiled frontend bundle for rust-embed
COPY backend/ ./backend/
COPY --from=web-builder /app/web/dist ./web/dist

RUN cargo build --release --locked --bin lecto \
    && strip /app/target/release/lecto

# ==============================================================================
# Stage 3: Minimal Runtime Image (debian:bookworm-slim, non-root user)
# ==============================================================================
FROM debian:bookworm-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 1000 lecto \
    && useradd --uid 1000 --gid 1000 --home-dir /data --no-create-home --shell /usr/sbin/nologin lecto \
    && mkdir -p /data \
    && chown -R lecto:lecto /data

COPY --from=backend-builder /app/target/release/lecto /usr/local/bin/lecto

WORKDIR /data
VOLUME ["/data"]

ENV LECTO_DATA_DIR=/data \
    LECTO_PORT=8765

EXPOSE 8765

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD ["/bin/bash", "-c", "exec 3<>/dev/tcp/127.0.0.1/${LECTO_PORT:-8765} && printf \"GET /api/v1/auth/status HTTP/1.1\\r\\nHost: localhost\\r\\nConnection: close\\r\\n\\r\\n\" >&3 && IFS= read -r -t 4 status <&3 && [[ \"$status\" == *\" 200 \"* ]]"]

USER lecto

ENTRYPOINT ["/usr/local/bin/lecto"]
