#!/usr/bin/env bash
# Activate a staged release on one Linux backend after draining it at the gateway.
set -euo pipefail
root=/opt/duolo
release=${1:?supply a staged release name}
[[ $release =~ ^[a-zA-Z0-9][a-zA-Z0-9._-]*$ ]]
target="$root/releases/$release"
test -x "$target/node"
test -r "$target/app/dist/main.js"
test -s "$root/shared/.env.production"
# shellcheck disable=SC1091
source "$root/shared/node.env"
url="http://${HOST:?}:${PORT:-8787}/health"
exec 9>"$root/shared/activate.lock"
flock -n 9
previous=$(readlink "$root/current" || true)

select_release() {
  ln -sfn "$1" "$root/.current-next"
  mv -Tf "$root/.current-next" "$root/current"
}

wait_healthy() {
  for _ in {1..30}; do
    if [[ $(curl --noproxy '*' --max-time 2 -fsS "$url" 2>/dev/null) == '{"ok":true}' ]]; then
      return 0
    fi
    sleep 1
  done
  return 1
}

select_release "$target"
if systemctl restart duolo-server && wait_healthy; then
  systemctl enable duolo-server
  exit 0
fi
if [[ -n $previous && $previous != "$target" ]]; then
  select_release "$previous"
  systemctl restart duolo-server
  wait_healthy
fi
exit 1
