# syntax=docker/dockerfile:1

# Frontend stage: build the React/Vite SPA into /build/crates/cli/web-dist, which the
# Rust stage embeds with rust-embed. Build context is the repo root:
#   docker build -f deploy/zb-serve/Dockerfile .

FROM node:22-alpine AS frontend
WORKDIR /build/web
COPY web/package.json web/package-lock.json ./
RUN --mount=type=secret,id=npmrc,target=/root/.npmrc,required=false \
    --mount=type=cache,target=/root/.npm \
    npm ci
COPY web ./
RUN npm run build

# Rust stage: manifests first, then source; BuildKit cache mounts keep the
# registry, git sources, and compiled dependencies across builds. The
# binary is copied out of the target cache mount into a layer file (/zb).
FROM rust:1.95-slim-bookworm AS build
ENV CARGO_TARGET_DIR=/src/target
WORKDIR /src
ARG ZB_BIN_SHA256=""
COPY Cargo.toml Cargo.lock ./
COPY crates/cli/Cargo.toml ./crates/cli/
COPY crates/core/Cargo.toml ./crates/core/
COPY crates/http/Cargo.toml ./crates/http/
COPY crates/mcp/Cargo.toml ./crates/mcp/
COPY crates/server/Cargo.toml ./crates/server/
COPY crates/cli/src ./crates/cli/src
COPY crates/core/src ./crates/core/src
COPY crates/http/src ./crates/http/src
COPY crates/mcp/src ./crates/mcp/src
COPY crates/mcp/ui ./crates/mcp/ui
COPY crates/server/src ./crates/server/src
COPY --from=frontend --link /build/crates/cli/web-dist ./crates/cli/web-dist
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked --manifest-path Cargo.toml --bin zb && \
    cp -p /src/target/release/zb /zb && \
    if [ -n "$ZB_BIN_SHA256" ]; then printf '%s  %s\n' "$ZB_BIN_SHA256" /zb | sha256sum -c -; fi

# Runtime stage: slim Debian with the tools zb serve shells out to (git
# smart-HTTP routes run git; the healthcheck probe uses curl; the video check
# runs ffmpeg and ffprobe).
FROM debian:bookworm-slim AS runtime
RUN --mount=type=cache,target=/var/cache/apt,sharing=locked \
    --mount=type=cache,target=/var/lib/apt/lists,sharing=locked \
    apt-get update && apt-get install -y --no-install-recommends ca-certificates curl ffmpeg git
RUN groupadd --system --gid 10001 zb && \
    useradd --system --uid 10001 --gid zb --home-dir /data --no-create-home --shell /usr/sbin/nologin zb && \
    mkdir -p /data && chown zb:zb /data && chmod 0750 /data
COPY --from=build --link --chown=10001:10001 /zb /usr/local/bin/zb
# Defaults keep the historical layout under /data. Runtime env can relocate
# ZUBUG_DATA, ZUBUG_CONFIG_DIR/XDG_CONFIG_HOME, ZUBUG_CACHE/XDG_CACHE_HOME,
# ZUBUG_WEB_DATA_DIR, ZUBUG_SNAPSHOT, ZUBUG_SERVE_TOKEN_FILE, and
# ZUBUG_ADMIN_TOKEN_FILE.
ENV HOME=/data \
    ZUBUG_DATA=/data \
    ZUBUG_SERVE_BIND=0.0.0.0 \
    ZUBUG_SERVE_PORT=7700
WORKDIR /data
USER zb
EXPOSE 7700
LABEL org.opencontainers.image.source="https://github.com/FAZuH/ZuBug"
ENTRYPOINT ["/bin/sh","-ec","exec zb serve --root \"${ZUBUG_DATA:-/data}\" --bind \"${ZUBUG_SERVE_BIND:-0.0.0.0}\" --port \"${ZUBUG_SERVE_PORT:-7700}\" --token-file \"${ZUBUG_SERVE_TOKEN_FILE:-${ZUBUG_DATA:-/data}/serve-token}\" --admin-token-file \"${ZUBUG_ADMIN_TOKEN_FILE:-${ZUBUG_DATA:-/data}/admin-token}\" \"$@\"","--"]
