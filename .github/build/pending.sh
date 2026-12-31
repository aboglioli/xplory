set -euo pipefail

pending=()
for name in xplory xplory-chromium; do
    target="ghcr.io/${GITHUB_REPOSITORY_OWNER,,}/$name:$VERSION"
    if podman pull --quiet "$target" > /dev/null 2>"$RUNNER_TEMP/pull-error"; then
        revision=$(podman image inspect --format '{{ index .Labels "org.opencontainers.image.revision" }}' "$target")
        if [[ "$revision" != "$GITHUB_SHA" ]]; then
            echo "Refusing to replace $target from another revision" >&2
            exit 1
        fi
        echo "$target already published for $GITHUB_SHA" >&2
        continue
    fi
    if ! grep -Eiq 'manifest unknown|name unknown' "$RUNNER_TEMP/pull-error"; then
        cat "$RUNNER_TEMP/pull-error" >&2
        exit 1
    fi
    pending+=("$name")
done
echo "pending=${pending[*]}"
