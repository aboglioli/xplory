set -euo pipefail

options=()
if [[ -n ${SOAK_ROUNDS:-} ]]; then
    [[ $SOAK_ROUNDS =~ ^[1-9][0-9]{0,3}$ ]] || exit 2
    options=(-e "SOAK_ROUNDS=$SOAK_ROUNDS")
fi
podman run --rm --network none "$1" check
server=$(podman run -d --network none \
    -e XPLORY_SERVER_LISTEN=127.0.0.1:8787 -e XPLORY_AUTH_REQUIRED=false \
    -e XPLORY_BROWSER_ENDPOINT=http://127.0.0.1:9222 \
    -e 'XPLORY_FETCH_ALLOW_PRIVATE=["127.0.0.1/32"]' -e 'XPLORY_FETCH_ALLOWED_PORTS=[8091]' "$1")
browser=
directory=$(mktemp -d)
password="$directory/password"
cleanup() {
    if [[ $? != 0 ]]; then
        podman logs "$server" >&2 || true
        if [[ -n "$browser" ]]; then podman logs "$browser" >&2 || true; fi
    fi
    if [[ -n "$browser" ]]; then podman rm -f "$browser"; fi
    podman rm -f "$server"
    rm -f "$password"
    rmdir "$directory"
}
trap cleanup EXIT
openssl rand -hex 4 > "$password"
chmod 444 "$password"
for view in on off; do
    browser=$(podman run -d --network "container:$server" -e PROXY_SERVER=127.0.0.1:8788 \
        -e LIVE_VIEW="$view" -v "$password:/run/secrets/xplory-vnc:ro,Z" "$2")
    podman exec -i "${options[@]}" "$browser" python3 - < .github/build/browser.py
    if [[ -n ${SOAK_ROUNDS:-} ]]; then
        podman stats --no-stream "$server" "$browser"
    fi
    podman logs "$server" 2>&1 | python3 -c '
import json, sys
blocked = 0
for line in sys.stdin:
    if line.startswith("{"):
        row = json.loads(line)
        if row.get("target") == "xplory::browser_proxy" and row["fields"].get("port") == 8092:
            blocked += row["fields"].get("outcome") == "refused"
assert blocked > 0
'
    podman rm -f "$browser"
    browser=
done
