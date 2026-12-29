# syntax=docker/dockerfile:1
#
# HomeBracket - multi-stage image
#   web-builder  -> builds the React/Vite 2.5D Comic-Pop shell into /app/web/dist
#   rust-builder -> copies that web/dist BEFORE cargo build so crates/hb-server/build.rs
#                   embeds the shell; the binary ships SQLite + UI, nothing else needed
#   runtime      -> debian:bookworm-slim, non-root uid 10001, /data volume, PORT-driven port

# ---------------------------------------------------------------------------
# Stage 1 - web shell (package-lock.json present -> npm ci)
# ---------------------------------------------------------------------------
FROM node:22-slim AS web-builder
WORKDIR /app/web

COPY web/package*.json ./
RUN npm ci --no-audit --no-fund

COPY web/ ./
# package.json "build": "tsc --noEmit && vite build" -> /app/web/dist
RUN npm run build

# ---------------------------------------------------------------------------
# Stage 2 - server binary
# bookworm base keeps glibc aligned with the runtime stage. gcc + libc6-dev
# are required to compile libsqlite3-sys's bundled SQLite (rusqlite feature
# "bundled"); they never reach the runtime image.
# ---------------------------------------------------------------------------
FROM rust:1-slim-bookworm AS rust-builder
RUN apt-get update \
    && apt-get install -y --no-install-recommends gcc libc6-dev \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
# web/dist must exist BEFORE cargo build: crates/hb-server/build.rs walks
# /app/web/dist (= crates/hb-server/../../web/dist) and embeds every file via
# include_bytes!, so the compiled binary serves the shell with no external web/dist.
COPY --from=web-builder /app/web/dist ./web/dist
RUN cargo build --release --locked --bin homebracket

# ---------------------------------------------------------------------------
# Stage 3 - minimal runtime
# ---------------------------------------------------------------------------
FROM debian:bookworm-slim AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --system --gid 10001 homebracket \
    && useradd --system --uid 10001 --gid 10001 --no-create-home \
       --home-dir /nonexistent --shell /usr/sbin/nologin homebracket

WORKDIR /app
# The web shell is compiled INTO the binary (build.rs embedded web/dist at build time),
# so the runtime carries no web/dist and needs no HB_WEB_DIST. --web-dist / HB_WEB_DIST
# can still override at runtime if an operator points at a different shell.
COPY --from=rust-builder /app/target/release/homebracket /usr/local/bin/homebracket

# All mutable state lives in /data: SQLite database plus -wal / -shm sidecars.
RUN mkdir -p /data && chown -R 10001:10001 /data

# PORT overrides only the port of HB_BIND_ADDR (config.rs: with --addr unset, HB_BIND_ADDR
# or this default supplies the host and PORT replaces the port), so
#   docker run -e PORT=8787 -p 8787:8787 homebracket:local
# binds 0.0.0.0:8787 with no other changes.
ENV HB_BIND_ADDR=0.0.0.0:8080 \
    HB_DB_PATH=/data/homebracket.db

EXPOSE 8080
VOLUME ["/data"]

# Unauthenticated health endpoint: GET /api/health -> {"status":"OK",...}.
# Shell form so ${PORT:-8080} expands at healthcheck time: the check follows -e PORT.
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD curl -fsS "http://127.0.0.1:${PORT:-8080}/api/health" >/dev/null || exit 1

USER homebracket
ENTRYPOINT ["homebracket"]
