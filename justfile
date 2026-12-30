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

test:
    cargo test --locked --workspace --all-features --no-fail-fast

t pattern:
    cargo test --locked --workspace --all-features -- "{{pattern}}" --nocapture

pull-test-images:
    podman pull docker.io/library/postgres:18.7-alpine docker.io/chromedp/headless-shell:162.0.8222.0

check: fmt-check lint test

audit:
    cargo audit

serve:
    cargo run --locked -p xplory-server -- serve

images version="0.1.0":
    podman build -t ghcr.io/aboglioli/xplory:{{version}} -f deploy/Containerfile .
    podman build -t ghcr.io/aboglioli/xplory-chromium:{{version}} deploy/chromium
