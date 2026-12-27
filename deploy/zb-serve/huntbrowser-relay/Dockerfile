# syntax=docker/dockerfile:1

# Per-session relay between the ZuBug proxy and Playwright MCP (huntbrowser).
# Build context is this directory:
#   docker build deploy/zb-serve/huntbrowser-relay

FROM node:22-alpine@sha256:83d923b3c7447fd998cbada9d918d67f64efc7375a104f4ce681f0e8cd496400 AS deps
WORKDIR /app
COPY package.json package-lock.json ./
RUN --mount=type=cache,target=/root/.npm \
    npm ci --omit=dev --ignore-scripts

FROM node:22-alpine@sha256:83d923b3c7447fd998cbada9d918d67f64efc7375a104f4ce681f0e8cd496400
RUN addgroup -S -g 10001 zb && \
    adduser -S -u 10001 -G zb -h /tmp -H -s /sbin/nologin zb
WORKDIR /app
COPY --from=deps /app/node_modules ./node_modules
COPY --chown=10001:10001 package.json relay.mjs ./
ENV NODE_ENV=production \
    HOME=/tmp \
    TMPDIR=/tmp
USER 10001:10001
EXPOSE 8932
LABEL org.opencontainers.image.source="https://github.com/FAZuH/ZuBug"
CMD ["node", "relay.mjs"]
