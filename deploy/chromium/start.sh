#!/bin/sh
set -eu

width=${BROWSER_SIZE%x*}
height=${BROWSER_SIZE#*x}

display=${DISPLAY#:}
rm -f "/tmp/.X${display}-lock" "/tmp/.X11-unix/X${display}" /home/browser/profile/Singleton*

Xvfb "$DISPLAY" -screen 0 "${width}x${height}x24" -nolisten tcp &

waited=0
until [ -S "/tmp/.X11-unix/X${display}" ]; do
    waited=$((waited + 1))
    [ "$waited" -le 100 ] || exit 1
    sleep 0.1
done

case "$LIVE_VIEW" in
    on)
        password=/run/secrets/xplory-vnc
        if ! LC_ALL=C awk 'NR != 1 || length != 8 || /[^[:alnum:]]/ {exit 1} END {if (NR != 1) exit 1}' "$password"; then
            echo 'Live view requires an eight-character alphanumeric xplory-vnc secret' >&2
            exit 1
        fi
        x11vnc -display "$DISPLAY" -forever -nevershared -dontdisconnect -noclipboard \
            -passwdfile "$password" -quiet -rfbport 5900 -localhost &
        websockify --web /usr/share/novnc 6080 127.0.0.1:5900 &
        ;;
    off) ;;
    *) echo 'LIVE_VIEW must be on or off' >&2; exit 1 ;;
esac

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
    --user-data-dir=/home/browser/profile \
    --window-position=0,0 \
    --window-size="${width},${height}" \
    --remote-debugging-address=127.0.0.1 \
    --remote-debugging-port=9222 \
    about:blank
