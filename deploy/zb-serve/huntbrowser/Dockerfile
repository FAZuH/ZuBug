# syntax=docker/dockerfile:1

# Clean browser for agents: Playwright MCP + Chromium, egress only through
# egress-proxy. Build context is this directory:
#   docker build deploy/zb-serve/huntbrowser

FROM mcr.microsoft.com/playwright:v1.66.0-noble@sha256:34fd38488e4367bb217f88795119f8f07eb2822ee8684d7f24d3430945319bbe AS deps
WORKDIR /app
COPY package.json package-lock.json ./
RUN --mount=type=cache,target=/root/.npm \
    npm ci --omit=dev --ignore-scripts

FROM mcr.microsoft.com/playwright:v1.66.0-noble@sha256:34fd38488e4367bb217f88795119f8f07eb2822ee8684d7f24d3430945319bbe AS runtime
RUN groupadd --system --gid 10001 zb && \
    useradd --system --uid 10001 --gid zb --home-dir /tmp --no-create-home --shell /usr/sbin/nologin zb && \
    mkdir -p /app /etc/playwright-mcp && chown -R zb:zb /app /etc/playwright-mcp
WORKDIR /app
COPY --from=deps /app/node_modules ./node_modules
COPY package.json ./
COPY config.json /etc/playwright-mcp/config.json
COPY entrypoint.sh /usr/local/bin/huntbrowser-entrypoint.sh
RUN chmod 0755 /usr/local/bin/huntbrowser-entrypoint.sh
ENV HOME=/tmp \
    TMPDIR=/tmp \
    NODE_ENV=production
USER 10001:10001
EXPOSE 8931
LABEL org.opencontainers.image.source="https://github.com/FAZuH/ZuBug"
ENTRYPOINT ["/usr/local/bin/huntbrowser-entrypoint.sh"]
