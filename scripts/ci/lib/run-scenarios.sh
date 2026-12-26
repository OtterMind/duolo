#!/usr/bin/env bash
# Runs the ignored remote host scenarios whose names start with a prefix, and fails unless every one of them ran and
# passed: an ignored test that matches nothing "passes" with 0 tests, which must not count (Orca checks its WSL e2e
# the same way). Each scenario's output is also kept in a log file for the job's artifacts.
#
#   [RUN_TEST=<test file>] run-scenarios.sh <prefix> <log file>
set -euo pipefail

prefix=${1:?usage: run-scenarios.sh <prefix> <log>}
log=${2:?usage: run-scenarios.sh <prefix> <log>}
suite=${RUN_TEST:-remote_host}
mkdir -p "$(dirname "$log")"

expected=$(cargo test --locked -p duolo-host --test "$suite" -- --list --ignored "$prefix" 2>/dev/null | grep -c ': test$' || true)
if [ "$expected" -eq 0 ]; then
  echo "::error::no scenario starts with $prefix"
  exit 1
fi
echo "running $expected scenarios starting with $prefix"
set +e
cargo test --locked -p duolo-host --test "$suite" -- --ignored --test-threads=1 --nocapture "$prefix" 2>&1 | tee "$log"
code=${PIPESTATUS[0]}
set -e
passed=$(sed -n 's/.*test result: [a-zA-Z]*\. \([0-9]*\) passed.*/\1/p' "$log" | tail -1)
if [ "$code" -ne 0 ] || [ "${passed:-0}" -ne "$expected" ]; then
  echo "::error::$prefix: ${passed:-0} of $expected scenarios passed"
  exit 1
fi
echo "$prefix: all $expected scenarios ran and passed"
