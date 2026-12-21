#!/bin/sh
set -eu

width=${BROWSER_SIZE%x*}
height=${BROWSER_SIZE#*x}

Xvfb "$DISPLAY" -screen 0 "${width}x${height}x24" -nolisten tcp &

if [ "${LIVE_VIEW}" = "on" ]; then
    x11vnc -display "$DISPLAY" -forever -shared -nopw -quiet -rfbport 5900 -localhost &
    websockify --web /usr/share/novnc 6080 127.0.0.1:5900 &
fi

exec chromium \
    --no-first-run \
    --no-default-browser-check \
    --disable-dev-shm-usage \
    --disable-background-networking \
    --disable-sync \
    --disable-features=Translate,MediaRouter \
    --password-store=basic \
    --no-sandbox \
    --user-data-dir=/home/browser/profile \
    --window-position=0,0 \
    --window-size="${width},${height}" \
    --remote-debugging-address=127.0.0.1 \
    --remote-debugging-port=9222 \
    about:blank
