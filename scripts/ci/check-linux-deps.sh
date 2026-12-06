#!/usr/bin/env bash
# What the standalone Linux duolo needs from the system it runs on (docs/design/wsl-host.md): the desktop installs it
# in WSL distros that may have nothing but the base system. Fails if it links a library a fresh distro lacks, or
# needs a newer glibc than MAX_GLIBC (2.31 by default: Ubuntu 20.04 and Debian 11, where it is built, see
# build-linux-cli.sh; the desktop refuses older ones with that number, `duolo_host::wsl::MIN_GLIBC`).
set -euo pipefail

bin=${1:?usage: check-linux-deps.sh <duolo binary>}
max_glibc=${MAX_GLIBC:-2.31}
# Sound, TLS and the keyring are built in or left out; none of these may be needed at run time.
forbidden='libasound|libssl|libcrypto|libdbus|libgtk|libwebkit|libsoup'

echo "== $bin"
file "$bin"
ls -lh "$bin"
echo "== needed libraries (readelf -d)"
needed=$(readelf -d "$bin" | sed -n 's/.*Shared library: \[\(.*\)\]/\1/p')
echo "$needed"
echo "== ldd"
ldd "$bin" || true
glibc=$(objdump -T "$bin" | grep -o 'GLIBC_[0-9][0-9.]*' | sed 's/GLIBC_//' | sort -uV | tail -1)
echo "== newest glibc symbol: $glibc (allowed: $max_glibc)"

status=0
if bad=$(grep -E "$forbidden" <<< "$needed"); then
  echo "::error::the standalone duolo links libraries a fresh distro may not have: $(tr '\n' ' ' <<< "$bad")"
  status=1
fi
if [ "$(printf '%s\n%s\n' "$glibc" "$max_glibc" | sort -V | tail -1)" != "$max_glibc" ]; then
  echo "::error::the standalone duolo needs glibc $glibc, newer than $max_glibc"
  status=1
fi
if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
  {
    echo "### Standalone Linux duolo"
    echo "- size: $(du -h "$bin" | cut -f1)"
    echo "- newest glibc symbol: $glibc (allowed $max_glibc)"
    echo "- needed: $(tr '\n' ' ' <<< "$needed")"
  } >> "$GITHUB_STEP_SUMMARY"
fi
[ "$status" = 0 ] && echo "OK"
exit "$status"
