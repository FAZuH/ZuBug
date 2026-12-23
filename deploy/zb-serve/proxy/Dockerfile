# syntax=docker/dockerfile:1

# The one open port of compose.yaml, with its settings inside. Build context is this directory:
#   docker build deploy/zb-serve/proxy

FROM caddy:2.11.9-alpine
# The image's caddy binary carries a file capability and does not start with all
# capabilities dropped. A plain copy does not carry it. /run/board holds the
# board's socket: an empty volume takes this owner if the proxy creates it.
RUN cp /usr/bin/caddy /usr/local/bin/caddy && rm /usr/bin/caddy && \
    mkdir -p /run/board && chown 10001:10001 /run/board && chmod 0750 /run/board
COPY Caddyfile /etc/caddy/Caddyfile
ENV PROXY_PORT=7700 \
    ZB_UPSTREAM=zb-serve:7700
USER 10001:10001
LABEL org.opencontainers.image.source="https://github.com/FAZuH/ZuBug"
CMD ["caddy", "run", "--config", "/etc/caddy/Caddyfile", "--adapter", "caddyfile"]
