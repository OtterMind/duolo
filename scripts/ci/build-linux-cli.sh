#!/usr/bin/env bash
# Builds the standalone Linux duolo (no voice input) in Ubuntu 20.04, so it runs on glibc 2.31 and newer: the oldest
# systems people still keep in WSL (Ubuntu 20.04, Debian 11). Built on the job's own, newer system it would need that
# system's glibc and not start on them. The binary lands in target/glibc-2.31/<debug|release>/duolo.
#
#   build-linux-cli.sh [--release]
set -euo pipefail

image=ubuntu:20.04
profile=${1:-}
registry="${CARGO_HOME:-$HOME/.cargo}/registry"
mkdir -p "$registry" target/glibc-2.31
docker run --rm \
  -v "$PWD:/src" -w /src \
  -v "$registry:/cargo/registry" \
  -e CARGO_HOME=/cargo -e CARGO_TARGET_DIR=/src/target/glibc-2.31 \
  -e PROFILE="$profile" -e OWNER="$(id -u):$(id -g)" \
  -e DUOLO_VERSION="${DUOLO_VERSION:-}" \
  -e CARGO_PROFILE_RELEASE_DEBUG="${CARGO_PROFILE_RELEASE_DEBUG:-false}" \
  -e CARGO_PROFILE_RELEASE_STRIP="${CARGO_PROFILE_RELEASE_STRIP:-symbols}" \
  "$image" bash -euo pipefail -c '
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq
    # OpenSSL (the database plugin) and libdbus (the keyring) are compiled in: a C compiler, make and perl.
    apt-get install -y -qq --no-install-recommends build-essential perl curl ca-certificates >/dev/null
    curl -sSf https://sh.rustup.rs | sh -s -- -y -q --profile minimal --default-toolchain stable
    . /cargo/env
    ldd --version | sed -n 1p  # sed reads it all: head would stop ldd with SIGPIPE under pipefail
    cargo build --locked -p duolo-cli --no-default-features $PROFILE
    # Files the container made belong to the user running the job, not root.
    chown -R "$OWNER" /src/target/glibc-2.31 /cargo/registry'
