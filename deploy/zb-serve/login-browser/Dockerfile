# syntax=docker/dockerfile:1

# Login browser for zb snapshot capture: headed Chromium on Xvfb, CDP for
# zb-serve and a noVNC view for the operator. Build context is this directory:
#   docker build deploy/zb-serve/login-browser

FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c
RUN --mount=type=cache,target=/var/cache/apt,sharing=locked \
    --mount=type=cache,target=/var/lib/apt/lists,sharing=locked \
    apt-get update && apt-get install -y --no-install-recommends \
      ca-certificates chromium curl iproute2 novnc socat websockify x11vnc xvfb
RUN groupadd --system --gid 10001 zb && \
    useradd --system --uid 10001 --gid zb --home-dir /config --no-create-home --shell /usr/sbin/nologin zb && \
    mkdir -p /config && chown zb:zb /config && chmod 0700 /config
COPY --chown=10001:10001 entrypoint.sh /usr/local/bin/login-browser-entrypoint.sh
COPY --chown=10001:10001 close-browser.py /usr/local/bin/login-browser-close.py
RUN chmod 0755 /usr/local/bin/login-browser-entrypoint.sh /usr/local/bin/login-browser-close.py && \
    printf '<!doctype html><meta http-equiv="refresh" content="0; url=vnc.html">\n' > /usr/share/novnc/index.html && \
    sed -i "s|UI.initSetting('path', 'websockify');|UI.initSetting('path', 'login-browser/websockify');|" /usr/share/novnc/app/ui.js && \
    sed -i 's|value="websockify"|value="login-browser/websockify"|' /usr/share/novnc/vnc.html
ENV HOME=/tmp \
    TMPDIR=/tmp \
    LOGIN_BROWSER_VNC_PASSWORD_FILE=/config/vnc-password \
    LOGIN_BROWSER_CDP_PORT=9222 \
    LOGIN_BROWSER_CDP_FORWARD_PORT=9223 \
    LOGIN_BROWSER_VNC_PORT=6080
USER 10001:10001
EXPOSE 9223 6080
LABEL org.opencontainers.image.source="https://github.com/FAZuH/ZuBug"
ENTRYPOINT ["/usr/local/bin/login-browser-entrypoint.sh"]
