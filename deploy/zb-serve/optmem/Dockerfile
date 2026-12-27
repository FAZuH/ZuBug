# syntax=docker/dockerfile:1

# OptMem MCP HTTP server (optmem v0.1.1) for per-program agent memory.
# The release ships the x86-64 Linux server binary; the checksum pins it.
ARG OPTMEM_VERSION=v0.1.1
ARG OPTMEM_MCP_SHA256=212f309aab2afab58efc4a4f6cbf10c64d35765bd344dbcb355835dab3e8c722

FROM debian:bookworm-slim AS runtime
ARG OPTMEM_VERSION
ARG OPTMEM_MCP_SHA256
RUN --mount=type=cache,target=/var/cache/apt,sharing=locked \
    --mount=type=cache,target=/var/lib/apt/lists,sharing=locked \
    apt-get update && apt-get install -y --no-install-recommends ca-certificates curl
RUN groupadd --system --gid 10001 optmem && \
    useradd --system --uid 10001 --gid optmem --home-dir /data --no-create-home --shell /usr/sbin/nologin optmem && \
    mkdir -p /data/memory && chown -R optmem:optmem /data && chmod 0750 /data
ADD --checksum=sha256:${OPTMEM_MCP_SHA256} \
    --chown=10001:10001 \
    https://github.com/FAZuH/optmem/releases/download/${OPTMEM_VERSION}/optmem-mcp-linux-x64 \
    /usr/local/bin/optmem-mcp
COPY --chown=10001:10001 entrypoint.sh /usr/local/bin/optmem-entrypoint.sh
RUN chmod 0755 /usr/local/bin/optmem-mcp /usr/local/bin/optmem-entrypoint.sh
ENV HOME=/data \
    OPTMEM_BIND=0.0.0.0:8787 \
    OPTMEM_TOKEN_FILE=/data/optmem-mcp-token \
    OPTMEM_MEMORY_DIR=/data/memory
WORKDIR /data
USER optmem
EXPOSE 8787
LABEL org.opencontainers.image.source="https://github.com/FAZuH/ZuBug"
ENTRYPOINT ["/usr/local/bin/optmem-entrypoint.sh"]
