# syntax=docker/dockerfile:1

# OptMem MCP HTTP server (optmem v0.1.0) for per-program agent memory.
# The release publishes only the memo CLI, so the server is built from the
# pinned optmem source tag. Build context is this directory.
ARG OPTMEM_VERSION=v0.1.0

FROM rust:1.95-slim-bookworm AS build
ARG OPTMEM_VERSION
RUN --mount=type=cache,target=/var/cache/apt,sharing=locked \
    --mount=type=cache,target=/var/lib/apt/lists,sharing=locked \
    apt-get update && apt-get install -y --no-install-recommends ca-certificates git
RUN git clone --depth 1 --branch "${OPTMEM_VERSION}" https://github.com/FAZuH/optmem /src
WORKDIR /src
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked --manifest-path Cargo.toml -p optmem-mcp && \
    cp -p /src/target/release/optmem-mcp /optmem-mcp

FROM debian:bookworm-slim AS runtime
RUN --mount=type=cache,target=/var/cache/apt,sharing=locked \
    --mount=type=cache,target=/var/lib/apt/lists,sharing=locked \
    apt-get update && apt-get install -y --no-install-recommends ca-certificates curl
RUN groupadd --system --gid 10001 optmem && \
    useradd --system --uid 10001 --gid optmem --home-dir /data --no-create-home --shell /usr/sbin/nologin optmem && \
    mkdir -p /data/memory && chown -R optmem:optmem /data && chmod 0750 /data
COPY --from=build --link --chown=10001:10001 /optmem-mcp /usr/local/bin/optmem-mcp
COPY --chown=10001:10001 entrypoint.sh /usr/local/bin/optmem-entrypoint.sh
RUN chmod 0755 /usr/local/bin/optmem-entrypoint.sh
ENV HOME=/data \
    OPTMEM_BIND=0.0.0.0:8787 \
    OPTMEM_TOKEN_FILE=/data/optmem-mcp-token \
    OPTMEM_MEMORY_DIR=/data/memory
WORKDIR /data
USER optmem
EXPOSE 8787
LABEL org.opencontainers.image.source="https://github.com/FAZuH/ZuBug"
ENTRYPOINT ["/usr/local/bin/optmem-entrypoint.sh"]
