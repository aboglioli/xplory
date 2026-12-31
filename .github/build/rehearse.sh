set -euo pipefail
umask 077
server_image=$1
browser_image=$2
work=$(mktemp -d)
containers=()
volumes=()
cleanup() {
    for id in "${containers[@]}"; do podman rm -fv "$id" >/dev/null || true; done
    for volume in "${volumes[@]}"; do
        if podman volume exists "$volume"; then podman volume rm "$volume" >/dev/null; fi
    done
    podman unshare rm -rf "$work"
}
trap cleanup EXIT

quadlet() {
    awk -v key="$2=" 'index($0,key)==1 {print substr($0,length(key)+1)}' "deploy/quadlets/xplory-$1.container"
}

python3 deploy/init.py "$work"
for role in postgres migrate server searxng; do
    file=$(quadlet "$role" EnvironmentFile)
    case "$role" in
        server|migrate) expected=database ;;
        *) expected=$role ;;
    esac
    test "${file##*/}" = "$expected.env"
    test "$(stat -c %a "$work/$expected.env")" = 600
    quadlet "$role" Environment | tr ' ' '\n' > "$work/$role.settings"
done

pg=$(podman run -d --network none --env-file "$work/postgres.env" --env-file "$work/postgres.settings" \
    --tmpfs /var/lib/postgresql "$(quadlet postgres Image)")
containers+=("$pg")
network="container:$pg"
mkdir "$work/search"
cp deploy/searxng/settings.yml "$work/search/"
search=$(podman run -d --network "$network" --env-file "$work/searxng.env" --env-file "$work/searxng.settings" \
    -v "$work/search:/etc/searxng:Z" "$(quadlet searxng Image)")
containers=("$search" "${containers[@]}")
browser=$(podman run -d --network "$network" -e PROXY_SERVER=127.0.0.1:8788 "$browser_image")
containers=("$browser" "${containers[@]}")
podman cp .github/build/installation.py "$browser:/tmp/installation.py"
for _ in {1..60}; do
    if podman exec "$pg" pg_isready -q -h 127.0.0.1 -U xplory; then break; fi
    sleep 1
done

start() {
    podman run --rm --network "$network" --env-file "$work/database.env" "$server_image" migrate
    server=$(podman run -d --network "$network" --env-file "$work/database.env" --env-file "$work/server.settings" \
        -e 'XPLORY_FETCH_ALLOW_PRIVATE=["127.0.0.1/32"]' -e 'XPLORY_FETCH_ALLOWED_PORTS=[8091]' \
        -v "$data:/var/lib/xplory" "$server_image")
    containers=("$server" "${containers[@]}")
}

data=$(podman volume create)
volumes+=("$data")
start
printf '[]' | podman exec -i "$server" xplory profile import shop -
podman exec "$server" xplory key create --name fixture --capability read,render,profile --profile shop \
    | awk '/^token: / {print $2}' > "$work/token"
test -s "$work/token"
version=$(python3 .github/build/version.py)
read_id=$(podman exec -i "$browser" python3 /tmp/installation.py "${version/_/+}" < "$work/token")
test -n "$read_id"
podman stop "$server" >/dev/null
podman exec "$pg" pg_dump -U xplory -Fc xplory > "$work/database.dump"
podman volume export "$data" > "$work/data.tar"

podman exec "$pg" createdb -U xplory restored
podman exec -i "$pg" pg_restore -U xplory -d restored --exit-on-error < "$work/database.dump"
python3 - "$work/database.env" <<'PY'
from pathlib import Path
import sys
path = Path(sys.argv[1])
path.write_text(path.read_text().replace(":5432/xplory", ":5432/restored"))
PY
data=$(podman volume create)
volumes+=("$data")
podman volume import "$data" "$work/data.tar"
start
podman exec -i "$browser" python3 /tmp/installation.py "${version/_/+}" "$read_id" < "$work/token"
echo 'Verified authenticated installation, backup and restore'
