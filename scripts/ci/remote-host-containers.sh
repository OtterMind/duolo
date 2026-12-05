#!/usr/bin/env bash
# The standalone Linux duolo as the desktop runs it in WSL, in fresh containers instead of distros: packed like the
# release archive, installed by the desktop's own install script, started with its own serve command, driven
# through the desktop's connection code, then disconnected (crates/duolo-host/tests/remote_host.rs). `docker exec`
# stands in for `wsl.exe`.
#
#   scripts/ci/remote-host-containers.sh <duolo binary> [archive to write]
#   IMAGES="ubuntu:24.04" scripts/ci/remote-host-containers.sh target/debug/duolo
set -euo pipefail

bin=${1:?usage: remote-host-containers.sh <duolo binary> [archive]}
archive=${2:-target/remote-host/duolo-linux.tar.gz}
images=${IMAGES:-ubuntu:22.04 ubuntu:24.04 debian:bookworm-slim}

mkdir -p "$(dirname "$archive")"
stage=$(mktemp -d)
cp "$bin" "$stage/duolo"
tar -czf "$archive" -C "$stage" duolo
rm -rf "$stage"
archive=$(cd "$(dirname "$archive")" && pwd)/$(basename "$archive")
echo "archive: $archive ($(du -h "$archive" | cut -f1))"

# The test binary is built once, before any container starts.
cargo test --locked -p duolo-host --test remote_host --no-run

results=()
failed=0
for image in $images; do
  name="duolo-remote-host-$(tr -c 'a-z0-9' '-' <<< "$image" | sed 's/-*$//')"
  echo
  echo "::group::$image"
  docker rm -f "$name" >/dev/null 2>&1 || true
  docker run -d --name "$name" "$image" sleep infinity >/dev/null
  docker exec "$name" sh -c 'head -2 /etc/os-release; ldd --version 2>&1 | head -1'
  # Straight from the archive first: a missing library shows here plainly.
  docker cp "$bin" "$name:/tmp/duolo-direct"
  if docker exec "$name" /tmp/duolo-direct --version; then direct=ok; else direct=FAILED; fi
  started=$SECONDS
  if DUOLO_TEST_CONTAINER="$name" DUOLO_TEST_ARCHIVE="$archive" \
    cargo test --locked -p duolo-host --test remote_host installs_and_serves_in_a_container \
    -- --ignored --exact --nocapture; then
    flow=ok
  else
    flow=FAILED
  fi
  docker rm -f "$name" >/dev/null
  echo "::endgroup::"
  results+=("| $image | $direct | $flow | $((SECONDS - started))s |")
  if [ "$direct" != ok ] || [ "$flow" != ok ]; then
    echo "::error::$image: --version $direct, install and serve $flow"
    failed=1
  fi
done

table=$(printf '%s\n' "| image | duolo --version | install + serve + disconnect | time |" "|---|---|---|---|" "${results[@]}")
echo
echo "$table"
if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
  printf '### Remote host in fresh containers\n%s\n' "$table" >> "$GITHUB_STEP_SUMMARY"
fi
exit "$failed"
