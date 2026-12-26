#!/usr/bin/env bash
# Servers over SSH end to end: containers with an sshd, reached through both SSH clients, with the standalone Linux
# duolo installed over the connection (crates/duolo-host/tests/ssh_host.rs). Run remote-host-containers.sh first, or
# give an archive of a Linux build. Uses a config and known_hosts of its own, never the ones in ~/.ssh.
#
#   scripts/ci/ssh-host-containers.sh [archive]
#   IMAGES="debian:bookworm-slim" scripts/ci/ssh-host-containers.sh target/remote-host/duolo-linux.tar.gz
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
archive=${1:-target/remote-host/duolo-linux.tar.gz}
images=${IMAGES:-ubuntu:22.04 debian:bookworm-slim}
logs=${LOGS:-target/remote-host/logs}
mkdir -p "$logs"
export DUOLO_WSL_ARCHIVE
DUOLO_WSL_ARCHIVE=$(cd "$(dirname "$archive")" && pwd)/$(basename "$archive")
export RUN_TEST=ssh_host
# This computer's own `duolo`, for the command line.
cargo build --locked -p duolo-cli --no-default-features
DUOLO_TEST_CLI=$(cd "${CARGO_TARGET_DIR:-target}/debug" && pwd)/duolo
export DUOLO_TEST_CLI

work=$(mktemp -d)
box=duolo-ssh-host
trap 'docker rm -f "$box" "$box-alpine" >/dev/null 2>&1 || true; rm -rf "$work"' EXIT
ssh-keygen -q -t ed25519 -N '' -f "$work/key"
export DUOLO_SSH_CONFIG=$work/config

port() { docker port "$1" 22/tcp | sed -n '1s/.*://p'; }

write_config() {
  rm -f "$work/known_hosts"
  cat > "$DUOLO_SSH_CONFIG" <<CONFIG
Host pass
  User dev
  PubkeyAuthentication no
Host key
  User dev
Host csh
  User csher
Host fish
  User fisher
Host both
  User both
  PubkeyAuthentication no
Host jump
  User dev
  HostName 127.0.0.1
  Port 22
  HostKeyAlias inner
  ProxyCommand ssh -F $DUOLO_SSH_CONFIG -W 127.0.0.1:22 key
Host *
  HostName 127.0.0.1
  Port ${1:-22}
  IdentityFile $work/key
  IdentityAgent none
  IdentitiesOnly yes
  StrictHostKeyChecking accept-new
  UserKnownHostsFile $work/known_hosts
  GlobalKnownHostsFile none
CONFIG
}

failed=0
for image in $images; do
  echo "::group::ssh: $image"
  docker rm -f "$box" >/dev/null 2>&1 || true
  docker run -d --init --name "$box" -p 127.0.0.1::22 "$image" sleep infinity >/dev/null
  docker cp "$work/key.pub" "$box:/tmp/key.pub"
  docker exec "$box" sh -euc '
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq && apt-get install -y -qq --no-install-recommends openssh-server csh fish >/dev/null
    useradd -m -s /bin/bash dev && useradd -m -s /bin/csh csher && useradd -m -s /usr/bin/fish fisher
    # Signs in with a password and then with what PAM asks.
    useradd -m -s /bin/bash both
    printf "Match User both\n  KbdInteractiveAuthentication yes\n  AuthenticationMethods password,keyboard-interactive\n" \
      > /tmp/both
    printf "dev:hunter2\nboth:hunter2\n" | chpasswd
    for user in dev csher fisher; do
      mkdir -p /home/$user/.ssh && cp /tmp/key.pub /home/$user/.ssh/authorized_keys
      chmod 700 /home/$user/.ssh && chmod 600 /home/$user/.ssh/authorized_keys && chown -R $user: /home/$user
    done
    # A login that greets, on both outputs.
    printf "echo Welcome; echo to dev >&2\n%s" "$(cat /home/dev/.bashrc)" > /home/dev/.bashrc
    mkdir -p /run/sshd
    printf "MaxStartups 100\nPerSourcePenalties no\n" > /tmp/more
    /usr/sbin/sshd -t -f /tmp/more 2>/dev/null && cat /tmp/more >> /etc/ssh/sshd_config
    cat /tmp/both >> /etc/ssh/sshd_config
    /usr/sbin/sshd'
  write_config "$(port "$box")"
  name=$(tr -c 'a-z0-9' '-' <<< "$image" | sed 's/-*$//')
  DUOLO_TEST_SSH_CONTAINER=$box "$here/lib/run-scenarios.sh" ssh_ "$logs/ssh-$name.log" || failed=1
  docker rm -f "$box" >/dev/null
  echo "::endgroup::"
done

echo "::group::ssh: alpine (refused)"
docker run -d --init --name "$box-alpine" -p 127.0.0.1::22 alpine:3.20 sleep infinity >/dev/null
docker cp "$work/key.pub" "$box-alpine:/tmp/key.pub"
docker exec "$box-alpine" sh -euc '
  apk add -q openssh-server && ssh-keygen -A >/dev/null
  mkdir -p /root/.ssh && cp /tmp/key.pub /root/.ssh/authorized_keys && chmod 700 /root/.ssh
  /usr/sbin/sshd'
write_config "$(port "$box-alpine")"
sed -i.bak '1i\
Host alpine\
  User root
' "$DUOLO_SSH_CONFIG"
"$here/lib/run-scenarios.sh" unsupported_ "$logs/ssh-alpine.log" || failed=1
echo "::endgroup::"
exit "$failed"
