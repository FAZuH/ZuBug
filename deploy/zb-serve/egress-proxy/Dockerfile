# syntax=docker/dockerfile:1

# Filtering forward proxy for huntbrowser. Build context is this directory:
#   docker build deploy/zb-serve/egress-proxy

FROM node:22-alpine@sha256:83d923b3c7447fd998cbada9d918d67f64efc7375a104f4ce681f0e8cd496400
RUN addgroup -S -g 10001 zb && \
    adduser -S -u 10001 -G zb -h /tmp -H -s /sbin/nologin zb
WORKDIR /app
COPY --chown=10001:10001 proxy.mjs ./
ENV NODE_ENV=production \
    HOME=/tmp
USER 10001:10001
EXPOSE 3128
LABEL org.opencontainers.image.source="https://github.com/FAZuH/ZuBug"
CMD ["node", "proxy.mjs"]
