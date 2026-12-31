export DOCKER_HOST := env_var_or_default("DOCKER_HOST", "unix:///run/user/" + `id -u` + "/podman/podman.sock")
export TESTCONTAINERS_RYUK_DISABLED := "true"

default:
    @just --list

fmt:
    cargo fmt --all

fmt-check:
    cargo fmt --all --check

lint:
    cargo clippy --locked --workspace --all-targets --all-features -- -D warnings

arch:
    cargo test --locked -p xplory --test architecture

test:
    cargo test --locked --workspace --all-features --no-fail-fast

t pattern:
    cargo test --locked --workspace --all-features -- "{{pattern}}" --nocapture

endurance:
    cargo test --locked --workspace --all-features --bin xplory -- concurrent_readers_can_page_through_the_same_snapshot --ignored --nocapture

pull-test-images:
    podman pull docker.io/library/postgres:18.7-alpine docker.io/chromedp/headless-shell:162.0.8222.0

check: fmt-check lint test

audit:
    cargo audit

licences:
    cargo tree --locked -p xplory-server --edges normal,build --prefix none --format '{p} {l}' | awk '!seen[$1,$2]++' | sort

serve:
    cargo run --locked -p xplory-server -- serve

version $value:
    python3 .github/build/version.py --set "$value"

version-check:
    python3 .github/build/version.py

images:
    #!/usr/bin/env bash
    set -euo pipefail
    version=$(python3 .github/build/version.py)
    podman build -t "ghcr.io/aboglioli/xplory:$version" -f deploy/Containerfile .
    podman build -t "ghcr.io/aboglioli/xplory-chromium:$version" deploy/chromium

soak $rounds="10":
    #!/usr/bin/env bash
    set -euo pipefail
    version=$(python3 .github/build/version.py)
    SOAK_ROUNDS="$rounds" bash .github/build/smoke.sh "ghcr.io/aboglioli/xplory:$version" "ghcr.io/aboglioli/xplory-chromium:$version"

rehearse:
    #!/usr/bin/env bash
    set -euo pipefail
    version=$(python3 .github/build/version.py)
    bash .github/build/rehearse.sh "ghcr.io/aboglioli/xplory:$version" "ghcr.io/aboglioli/xplory-chromium:$version"
