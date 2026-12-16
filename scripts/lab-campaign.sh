#!/usr/bin/env bash
set -euo pipefail

usage() {
  echo "usage: lab-campaign.sh BINARY OUTDIR [RUNS_PER_FAULT] [FAULT_FREE_RUNS]" >&2
  echo "runs each fault RUNS_PER_FAULT times (default 5), then FAULT_FREE_RUNS runs with no fault (default 3)" >&2
  echo "set SYSORA_LAB_FAULTS to the faults to run, separated by spaces (default: cpu-burn memory-cgroup)" >&2
  echo "set SYSORA_LAB_INTERVAL to the agent interval in seconds, from 1 to 60 (default 1)" >&2
  echo "every run is made by lab-run.sh, next to this script, in OUTDIR/FAULT-N" >&2
  echo "OUTDIR must not exist, or must be empty" >&2
  echo "set SYSORA_LAB_CONDITIONS to a file of [[condition]] tables to append to every timeline" >&2
  exit 2
}

refuse() {
  echo "lab-campaign.sh: $1" >&2
  exit 2
}

[ "$#" -ge 2 ] && [ "$#" -le 4 ] || usage
binary="$1"
outdir="$2"
runs_per_fault="${3:-5}"
fault_free_runs="${4:-3}"

at_least() {
  if [ "$1" -gt "$2" ]; then echo "$1"; else echo "$2"; fi
}

interval="${SYSORA_LAB_INTERVAL:-1}"
[[ "$interval" =~ ^([1-9]|[1-5][0-9]|60)$ ]] || refuse "SYSORA_LAB_INTERVAL must be an integer from 1 to 60: $interval"
lead="$(at_least $((36 * interval)) 120)"
duration="$(at_least $((30 * interval)) 90)"
tail_seconds="$(at_least $((18 * interval)) 90)"

read -r -a faults <<< "${SYSORA_LAB_FAULTS:-cpu-burn memory-cgroup}"
for fault in "${faults[@]}"; do
  case "$fault" in
    cpu-burn | memory-cgroup | memory-leak | io-saturation) ;;
    *) refuse "SYSORA_LAB_FAULTS names a fault that lab-run.sh does not inject: $fault" ;;
  esac
done
count_pattern='^(0|[1-9][0-9]{0,3})$'

[[ "$runs_per_fault" =~ $count_pattern ]] || refuse "RUNS_PER_FAULT must be an integer from 0 to 9999: $runs_per_fault"
[[ "$fault_free_runs" =~ $count_pattern ]] || refuse "FAULT_FREE_RUNS must be an integer from 0 to 9999: $fault_free_runs"
total=$((${#faults[@]} * runs_per_fault + fault_free_runs))
[ "$total" -gt 0 ] || refuse "there is nothing to run: both counts are zero"

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
lab_run="$script_dir/lab-run.sh"

[ -f "$binary" ] && [ -x "$binary" ] || refuse "BINARY is not an executable file: $binary"
[ -f "$lab_run" ] && [ -x "$lab_run" ] || refuse "lab-run.sh is not an executable file next to this script: $lab_run"

conditions="${SYSORA_LAB_CONDITIONS:-}"
if [ -n "$conditions" ]; then
  [ -f "$conditions" ] && [ -r "$conditions" ] || refuse "SYSORA_LAB_CONDITIONS is not a readable file: $conditions"
fi

if [ -e "$outdir" ]; then
  [ -d "$outdir" ] || refuse "OUTDIR exists and is not a directory: $outdir"
  shopt -s nullglob dotglob
  existing=("$outdir"/*)
  shopt -u nullglob dotglob
  [ "${#existing[@]}" -eq 0 ] || refuse "OUTDIR is not empty: $outdir"
fi
mkdir -p "$outdir"
outdir="$(cd "$outdir" && pwd)"

now() { date -u +%FT%TZ; }

failures=()
position=0
current=""

stop() {
  trap - INT TERM
  if [ -n "$current" ]; then
    kill -TERM "$current" 2> /dev/null || true
    wait "$current" 2> /dev/null || true
  fi
  echo "campaign interrupted $(now) after starting $position of $total runs" >&2
  exit "$1"
}
trap 'stop 130' INT
trap 'stop 143' TERM

run_one() {
  local fault="$1" name="$1-$2" status=0
  position=$((position + 1))
  echo "start $name run $position of $total $(now)"
  "$lab_run" "$binary" "$fault" "$outdir/$name" "$lead" "$duration" "$tail_seconds" &
  current=$!
  wait "$current" || status=$?
  current=""
  echo "exit $status $name"
  if [ "$status" -ne 0 ]; then
    failures+=("$name")
  fi
}

echo "campaign start $(now) runs $total at $interval s each at least $((lead + duration + tail_seconds)) seconds output $outdir"
for ((number = 1; number <= runs_per_fault; number++)); do
  for fault in "${faults[@]}"; do
    run_one "$fault" "$number"
  done
done
for ((number = 1; number <= fault_free_runs; number++)); do
  run_one none "$number"
done

echo "campaign finished $(now) runs $total failed ${#failures[@]}"
if [ "${#failures[@]}" -gt 0 ]; then
  echo "failed runs: ${failures[*]}" >&2
  exit 1
fi
