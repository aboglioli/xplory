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

check: fmt-check lint test

serve:
    cargo run --locked -p xplory-server -- serve
