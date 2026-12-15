# syntax=docker/dockerfile:1

# Frontend stage: build the React/Vite SPA into /zb/web-dist, which the
# Rust stage embeds with rust-embed. Build context is the repo root:
#   docker build -f deploy/zb-serve/Dockerfile .

FROM node:22-alpine AS frontend
WORKDIR /build/web
COPY tools/zb-web/web/package.json tools/zb-web/web/package-lock.json ./
RUN --mount=type=secret,id=npmrc,target=/root/.npmrc,required=false \
    --mount=type=cache,target=/root/.npm \
    npm ci
COPY tools/zb-web/web ./
RUN npm run build

# Rust stage: manifests first, then source; BuildKit cache mounts keep the
# registry, git sources, and compiled dependencies across builds. The
# binary is copied out of the target cache mount into a layer file (/zb).
FROM rust:1.95-slim-bookworm AS build
ENV CARGO_TARGET_DIR=/src/target
WORKDIR /src
ARG ZB_BIN_SHA256=""
COPY tools/zb/Cargo.toml tools/zb/Cargo.lock ./tools/zb/
COPY tools/zb/src ./tools/zb/src
COPY --from=frontend --link /zb/web-dist ./tools/zb/web-dist
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked --manifest-path tools/zb/Cargo.toml --bin zb && \
    cp -p /src/target/release/zb /zb && \
    if [ -n "$ZB_BIN_SHA256" ]; then printf '%s  %s\n' "$ZB_BIN_SHA256" /zb | sha256sum -c -; fi

# Runtime stage: slim Debian with the tools zb serve shells out to (git
# smart-HTTP routes run git; the healthcheck probe uses curl).
FROM debian:bookworm-slim AS runtime
RUN --mount=type=cache,target=/var/cache/apt,sharing=locked \
    --mount=type=cache,target=/var/lib/apt/lists,sharing=locked \
    apt-get update && apt-get install -y --no-install-recommends ca-certificates curl git
RUN groupadd --system --gid 10001 zb && \
    useradd --system --uid 10001 --gid zb --home-dir /data --no-create-home --shell /usr/sbin/nologin zb && \
    mkdir -p /data && chown zb:zb /data && chmod 0750 /data
COPY --from=build --link --chown=10001:10001 /zb /usr/local/bin/zb
ENV HOME=/data
WORKDIR /data
USER zb
EXPOSE 7700
LABEL org.opencontainers.image.source="https://github.com/FAZuH/ZuBug"
ENTRYPOINT ["zb", "serve", "--root", "/data", "--bind", "0.0.0.0", "--port", "7700", "--token-file", "/data/serve-token"]