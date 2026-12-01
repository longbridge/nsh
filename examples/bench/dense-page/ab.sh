#!/bin/zsh
# Local bench only (#2066). Alternates fresh launches of the dense page in
# run mode (content culling and pacing on) with and without the visible-pace
# prototype, and once per round in test mode (culling off), printing the
# `nsh::fps` lines that hold the open.
#
#   NSH=<path to release nsh> ./ab.sh <rounds> [slices]
#
# Each line: label, the press time, then every fps line from the press on
# (`drain` max = longest main-thread batch, `frame` max = longest frame).
set -u
here=${0:A:h}
nsh=${NSH:-nsh}
rounds=${1:-6}
slices=${2:-3}
out=${OUT:-$here/ab-logs}
mkdir -p $out
export NSH_FPS=hidden

run_mode() { # <label> [env assignments]
  local label=$1; shift
  local log=$out/run-$label.log
  echo "uptime: $(uptime)" > $log
  (cd $here/auto && env "$@" $nsh run --target macos --release --fps -v >> $log 2>&1) &
  local pid=$!
  for i in {1..90}; do grep -q "@@dense press" $log && break; sleep 1; done
  sleep 4
  pkill -P $pid 2>/dev/null; kill $pid 2>/dev/null; sleep 1; pkill -9 -P $pid 2>/dev/null
  echo "== $label"; awk '/@@dense press/{p=1} p && /nsh::fps/' $log | head -4
}

test_mode() { # <label>
  local log=$out/test-$1.log
  echo "uptime: $(uptime)" > $log
  (cd $here && $nsh test open.test.tsx --target macos --release --fps -v >> $log 2>&1)
  echo "== test-$1"; awk '/@@dense press/{p=1} p && /nsh::fps/' $log | head -4
}

for r in $(seq 1 $rounds); do
  run_mode base$r
  run_mode pace$r NSH_PROTO_PACE_VISIBLE=$slices
  test_mode $r
done
