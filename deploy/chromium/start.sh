#!/bin/sh
set -eu

width=${BROWSER_SIZE%x*}
height=${BROWSER_SIZE#*x}

Xvfb "$DISPLAY" -screen 0 "${width}x${height}x24" -nolisten tcp &

if [ "${LIVE_VIEW}" = "on" ]; then
    x11vnc -display "$DISPLAY" -forever -shared -nopw -quiet -rfbport 5900 -localhost &
    websockify --web /usr/share/novnc 6080 127.0.0.1:5900 &
fi

set --
if [ -n "${PROXY_SERVER:-}" ]; then
    set -- "--proxy-server=${PROXY_SERVER}" "--proxy-bypass-list=<-loopback>"
fi

exec chromium \
    "$@" \
    --disable-quic \
    --force-webrtc-ip-handling-policy=disable_non_proxied_udp \
    --webrtc-ip-handling-policy=disable_non_proxied_udp \
    --no-first-run \
    --no-default-browser-check \
    --disable-dev-shm-usage \
    --disable-background-networking \
    --disable-component-update \
    --disable-extensions \
    --disable-sync \
    --disable-features=Translate,MediaRouter,AutofillServerCommunication \
    --password-store=basic \
    --no-sandbox \
    --user-data-dir=/home/browser/profile \
    --window-position=0,0 \
    --window-size="${width},${height}" \
    --remote-debugging-address=127.0.0.1 \
    --remote-debugging-port=9222 \
    about:blank
