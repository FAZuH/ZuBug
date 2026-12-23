# syntax=docker/dockerfile:1

# The board: Vercel Board behind ZuBug's proxy. Build context is this directory:
#   docker build deploy/zb-serve/board

FROM node:24-alpine AS deps
WORKDIR /app
COPY package.json package-lock.json ./
RUN --mount=type=cache,target=/root/.npm \
    npm ci --omit=dev --ignore-scripts

FROM node:24-alpine AS runtime
RUN addgroup -S -g 10001 zb && \
    adduser -S -u 10001 -G zb -h /data -H -s /sbin/nologin zb && \
    mkdir -p /data /run/board && chown zb:zb /data /run/board && chmod 0750 /data /run/board
WORKDIR /app
COPY --from=deps /app/node_modules ./node_modules
COPY package.json server.mjs ./
ENV NODE_ENV=production \
    BOARD_DATA=/data \
    BOARD_SOCKET=/run/board/board.sock
USER zb
LABEL org.opencontainers.image.source="https://github.com/FAZuH/ZuBug"
CMD ["node", "--disable-warning=ExperimentalWarning", "server.mjs"]
