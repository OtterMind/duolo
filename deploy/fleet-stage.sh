#!/usr/bin/env bash
# Build the committed server once and stage the same runtime on each x86-64 host.
set -euo pipefail
(( $# > 0 )) || { echo "Usage: fleet-stage.sh user@host [...]" >&2; exit 2; }
repo=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
release=$(git -C "$repo" rev-parse --short HEAD)
cache=${DUOLO_FLEET_CACHE_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/duolo/fleet}
mkdir -p "$cache"
bundle="$cache/$(git -C "$repo" rev-parse HEAD)-linux-amd64.tgz"
if [[ ! -f $bundle ]]; then
  scratch=$(mktemp -d "$cache/.build.XXXXXXXX")
  trap 'rm -rf "$scratch"' EXIT
  git -C "$repo" archive HEAD server locales | docker build --platform linux/amd64 \
    -f server/Dockerfile -t "duolo-server:$release" -
  docker run --rm --platform linux/amd64 --entrypoint tar "duolo-server:$release" \
    -cf - -C /usr/local/bin node -C / app | gzip -2 >"$scratch/server.tgz"
  # Retries and concurrent runs distribute the same completed archive.
  ln "$scratch/server.tgz" "$bundle" || test -f "$bundle"
fi
checksum=$(shasum -a 256 "$bundle" | cut -d ' ' -f 1)
ssh_args=(-T -o BatchMode=yes -o StrictHostKeyChecking=yes -o ConnectTimeout=10)
if [[ -n ${DUOLO_SSH_KEY:-} ]]; then ssh_args+=(-o IdentitiesOnly=yes -i "$DUOLO_SSH_KEY"); fi
stage_script=$(cat <<'REMOTE'
set -euo pipefail
release=$1
checksum=$2
install -d -m 755 /opt/duolo/releases
cd /opt/duolo/releases
exec 9>".stage-$release.lock"
flock 9
if [[ -e $release ]]; then
  test "$(cat "$release/.bundle-sha256")" = "$checksum"
  exit
fi
stage=$(mktemp -d .stage.XXXXXXXX)
trap 'rm -rf -- "$stage"' EXIT
cat >"$stage/server.tgz"
echo "$checksum  $stage/server.tgz" | sha256sum -c -
tar --no-same-owner -xzf "$stage/server.tgz" -C "$stage"
rm -- "$stage/server.tgz"
"$stage/node" --version
echo "$checksum" >"$stage/.bundle-sha256"
chmod 755 "$stage"
mv -T "$stage" "$release"
REMOTE
)
# Quote for the destination login shell; the archive travels over standard input.
remote_command=$(python3 -c 'import shlex, sys; print(shlex.join(sys.argv[1:]))' bash -c "$stage_script" stage "$release" "$checksum")
for host in "$@"; do
  ssh "${ssh_args[@]}" -- "$host" "$remote_command" <"$bundle"
done
printf 'Staged %s\n' "$release"
