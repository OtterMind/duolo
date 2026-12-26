#!/usr/bin/env bash
# Moves a Linux program's symbols into a file of their own and strips the program, which then ships as small as
# before. The symbols give the addresses in error records back their function and line (docs/error-reporting.md).
# The two are matched by build ID.
#
#   split-symbols.sh <program> <symbols file>
set -euo pipefail

program=$1
symbols=$2
grep -q 'Build ID' <<< "$(readelf -n "$program")" || { echo "$program has no build ID" >&2; exit 1; }
grep -q '\.debug_line' <<< "$(readelf -SW "$program")" || { echo "$program was built without line tables" >&2; exit 1; }
mkdir -p "$(dirname "$symbols")"
objcopy --only-keep-debug "$program" "$symbols"
strip --strip-all "$program"
