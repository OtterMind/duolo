#!/usr/bin/env bash
# The standalone Linux duolo as the desktop runs it in WSL, in fresh containers instead of distros: packed like the
# release archive, installed by the desktop's own install script, started with its own serve command and driven
# through the desktop's connection code (crates/duolo-host/tests/remote_host.rs). `docker exec` stands in for
# `wsl.exe`. Every image runs every container scenario; an Alpine (musl) container checks that a distro Duolo can't
# run on is refused with a reason.
#
#   scripts/ci/remote-host-containers.sh <duolo binary> [archive to write]
#   IMAGES="ubuntu:24.04" scripts/ci/remote-host-containers.sh target/glibc-2.31/debug/duolo
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
bin=${1:?usage: remote-host-containers.sh <duolo binary> [archive]}
archive=${2:-target/remote-host/duolo-linux.tar.gz}
images=${IMAGES:-ubuntu:22.04 ubuntu:24.04 debian:bookworm-slim}
logs=${LOGS:-target/remote-host/logs}

mkdir -p "$(dirname "$archive")" "$logs"
stage=$(mktemp -d)
cp "$bin" "$stage/duolo"
tar -czf "$archive" -C "$stage" duolo
rm -rf "$stage"
archive=$(cd "$(dirname "$archive")" && pwd)/$(basename "$archive")
export DUOLO_TEST_ARCHIVE=$archive
echo "archive: $archive ($(du -h "$archive" | cut -f1))"

# The test binary is built once, before any container starts.
cargo test --locked -p duolo-host --test remote_host --no-run

start() {
  docker rm -f "$1" >/dev/null 2>&1 || true
  docker run -d --name "$1" "$2" sleep infinity >/dev/null
  docker exec "$1" sh -c 'head -2 /etc/os-release; (ldd --version 2>&1 || true) | head -1'
}

results=()
failed=0
for image in $images; do
  name="duolo-remote-host-$(tr -c 'a-z0-9' '-' <<< "$image" | sed 's/-*$//')"
  echo
  echo "::group::$image"
  start "$name" "$image"
  # Straight from the archive first: a missing library shows here plainly.
  docker cp "$bin" "$name:/tmp/duolo-direct"
  if docker exec "$name" /tmp/duolo-direct --version; then direct=ok; else direct=FAILED; fi
  began=$SECONDS
  if DUOLO_TEST_CONTAINER="$name" "$here/lib/run-scenarios.sh" container_ "$logs/$name.log"; then flow=ok; else flow=FAILED; fi
  docker rm -f "$name" >/dev/null
  echo "::endgroup::"
  results+=("| $image | $direct | $flow | $((SECONDS - began))s |")
  if [ "$direct" != ok ] || [ "$flow" != ok ]; then
    echo "::error::$image: --version $direct, scenarios $flow"
    failed=1
  fi
done

echo
echo "::group::alpine (refused)"
start duolo-remote-host-alpine alpine:3.20
began=$SECONDS
if DUOLO_TEST_UNSUPPORTED_CONTAINER=duolo-remote-host-alpine \
  "$here/lib/run-scenarios.sh" unsupported_ "$logs/duolo-remote-host-alpine.log"; then refused=ok; else refused=FAILED; failed=1; fi
docker rm -f duolo-remote-host-alpine >/dev/null
echo "::endgroup::"
results+=("| alpine:3.20 (musl) | - | refused with a reason: $refused | $((SECONDS - began))s |")

table=$(printf '%s\n' "| image | duolo --version | every container scenario | time |" "|---|---|---|---|" "${results[@]}")
echo
echo "$table"
if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
  printf '### Remote host in fresh containers (%s)\n%s\n' "$(uname -m)" "$table" >> "$GITHUB_STEP_SUMMARY"
fi
exit "$failed"
