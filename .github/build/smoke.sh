set -euo pipefail

podman run --rm --network none "$1" check
server=$(podman run -d --network none \
    -e XPLORY_SERVER__LISTEN=127.0.0.1:8787 -e XPLORY_AUTH__REQUIRED=false \
    -e XPLORY_BROWSER__ENDPOINT=http://127.0.0.1:9222 \
    -e 'XPLORY_FETCH__ALLOW_PRIVATE=["127.0.0.1/32"]' -e 'XPLORY_FETCH__ALLOWED_PORTS=[8091]' "$1")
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
    podman exec -i "$browser" python3 - < .github/build/browser.py
    podman logs "$server" 2>&1 | python3 -c '
import json, sys
entries = [json.loads(line) for line in sys.stdin if line.startswith("{")]
assert any(row["fields"].get("port") == 8092 and row["fields"].get("outcome") == "refused"
           for row in entries if row.get("target") == "xplory::browser_proxy")
'
    podman rm -f "$browser"
    browser=
done
