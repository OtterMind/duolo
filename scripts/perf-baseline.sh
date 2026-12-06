#!/usr/bin/env bash
# The performance baseline (docs/design/wsl-host.md, section 6): what the 250 ms snapshot loop costs for 30 projects of
# 20 tasks, the snapshot's size, and calls to a remote host over the protocol, in release mode. Fails when a
# measurement is more than a quarter slower than scripts/perf/baseline-<system>-<machine>.json. Run it before a
# release, on the machine the baseline was stored on.
#
#   scripts/perf-baseline.sh            # measure and compare
#   scripts/perf-baseline.sh --update   # measure and store as the baseline
#
# What it doesn't measure (the desktop app has to run for it): cold start to window, idle CPU and memory. Check those
# by hand as docs/release.md says.
set -euo pipefail

cd "$(dirname "$0")/.."
export DUOLO_PERF_BASELINE="$PWD/scripts/perf/baseline-$(uname -s)-$(uname -m).json"
if [ "${1:-}" = "--update" ]; then
  export DUOLO_PERF_UPDATE=1
fi
echo "baseline: $DUOLO_PERF_BASELINE"
cargo test --release --locked -p duolo-host --lib -- --ignored --exact --nocapture --test-threads=1 \
  view::tests::perf_baseline client::tests::perf_baseline_remote 2>&1 |
  grep -vE '^(running|test |$)|Finished|Running|Compiling'
