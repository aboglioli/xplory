set -euo pipefail

units=$(mktemp -d)
QUADLET_UNIT_DIRS="$PWD/deploy/quadlets" /usr/lib/systemd/system-generators/podman-system-generator --user "$units"
for name in chromium data-volume migrate pod postgres postgres-volume searxng server; do
    test -s "$units/xplory-$name.service"
done

build() {
    podman build -t "localhost/$1:$GITHUB_SHA" -f "$2" \
        --label "org.opencontainers.image.source=$GITHUB_SERVER_URL/$GITHUB_REPOSITORY" \
        --label "org.opencontainers.image.revision=$GITHUB_SHA" \
        --label "org.opencontainers.image.version=${VERSION:-$GITHUB_SHA}" "$3"
}

build xplory deploy/Containerfile .
build xplory-chromium deploy/chromium/Containerfile deploy/chromium
bash .github/build/smoke.sh "localhost/xplory:$GITHUB_SHA" "localhost/xplory-chromium:$GITHUB_SHA"

mkdir -p "$RUNNER_TEMP/verified"
for name in xplory xplory-chromium; do
    archive="$RUNNER_TEMP/verified/$name.tar"
    podman save --format docker-archive -o "$archive" "localhost/$name:$GITHUB_SHA"
    podman run --rm -v "$archive:/image.tar:ro,Z" docker.io/aquasec/trivy:0.77.0 image \
        --input /image.tar --scanners vuln --severity HIGH,CRITICAL --ignore-unfixed --exit-code 1
done
