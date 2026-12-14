#!/usr/bin/env bash
set -euo pipefail

usage() {
  echo "usage: lab-run.sh BINARY FAULT OUTDIR [LEAD_SECONDS FAULT_SECONDS TAIL_SECONDS]" >&2
  echo "faults: none, cpu-burn, memory-cgroup" >&2
  echo "set SYSORA_LAB_CONDITIONS to a file of [[condition]] tables to append to the timeline" >&2
  exit 2
}

[ "$#" -ge 3 ] || usage
binary="$1"
fault="$2"
outdir="$3"
lead="${4:-120}"
duration="${5:-90}"
tail_seconds="${6:-90}"

before_seconds=15
after_seconds=120
cgroup_limit_mib=256
cgroup_hold_mib=240

case "$fault" in
  none | cpu-burn | memory-cgroup) ;;
  *) usage ;;
esac

conditions="${SYSORA_LAB_CONDITIONS:-}"
if [ -n "$conditions" ] && ! { [ -f "$conditions" ] && [ -r "$conditions" ]; }; then
  echo "lab-run.sh: SYSORA_LAB_CONDITIONS is not a readable file: $conditions" >&2
  exit 2
fi

mkdir -p "$outdir"
outdir="$(cd "$outdir" && pwd)"
unit="sysora-lab-$$"
shm_file="/dev/shm/$unit"
agent_pid=""
burners=()

cleanup() {
  for pid in "${burners[@]:-}"; do
    [ -n "$pid" ] && kill "$pid" 2> /dev/null || true
  done
  systemctl --user stop "$unit.service" > /dev/null 2>&1 || true
  rm -f "$shm_file"
  if [ -n "$agent_pid" ]; then
    kill -TERM "$agent_pid" 2> /dev/null || true
    wait "$agent_pid" 2> /dev/null || true
  fi
}
trap cleanup EXIT

now_ms() { date +%s%3N; }

cgroup_paths='[]'
if [ "$fault" = memory-cgroup ]; then
  user_id="$(id -u)"
  cgroup_paths="[\"user.slice/user-$user_id.slice/user@$user_id.service/app.slice/$unit.service\"]"
  holder="sleep $lead; date +%s%3N > '$outdir/onset'"
  holder="$holder; dd if=/dev/zero of='$shm_file' bs=1M count=$cgroup_hold_mib status=none"
  holder="$holder; sleep $duration; rm -f '$shm_file'; date +%s%3N > '$outdir/end'"
  holder="$holder; sleep $((tail_seconds + 60))"
  rm -f "$outdir/onset" "$outdir/end"
  systemd-run --user --quiet --collect --unit="$unit" \
    -p MemoryMax="${cgroup_limit_mib}M" -p MemorySwapMax=0 bash -c "$holder" > /dev/null
fi

cat > "$outdir/sysora.toml" <<CONFIG
[agent]
interval = "1s"

[models]
enabled = false

[status]
enabled = false

[recorder]
enabled = true
path = "$outdir/trace.jsonl"
max_bytes = 67108864
keep = 1

[collectors.cgroup]
paths = $cgroup_paths
CONFIG

rm -f "$outdir/trace.jsonl" "$outdir/trace.jsonl.1"
"$binary" --config "$outdir/sysora.toml" run > /dev/null 2> "$outdir/agent.log" &
agent_pid=$!

case "$fault" in
  memory-cgroup) ;;
  *) sleep "$lead" ;;
esac

onset="$(now_ms)"
case "$fault" in
  cpu-burn)
    workers=$(( $(nproc) * 3 ))
    for _ in $(seq "$workers"); do
      nice -n 19 bash -c 'while :; do :; done' &
      burners+=("$!")
    done
    sleep "$duration"
    for pid in "${burners[@]}"; do kill "$pid" 2> /dev/null || true; done
    wait "${burners[@]}" 2> /dev/null || true
    burners=()
    ;;
  memory-cgroup)
    sleep $((lead + duration + 3))
    onset="$(cat "$outdir/onset")"
    end="$(cat "$outdir/end")"
    ;;
  none)
    sleep "$duration"
    ;;
esac
if [ "$fault" != memory-cgroup ]; then end="$(now_ms)"; fi

sleep "$tail_seconds"

kill -TERM "$agent_pid"
wait "$agent_pid" 2> /dev/null || true
agent_pid=""

case "$fault" in
  cpu-burn) domains='["cpu"]' mechanism="cpu_saturation" ;;
  memory-cgroup) domains='["container"]' mechanism="cgroup_memory_limit" ;;
  none) domains='[]' mechanism="none" ;;
esac

{
  echo "schema = 1"
  echo
  echo "[tolerance]"
  echo "before_seconds = $before_seconds"
  echo "after_seconds = $after_seconds"
  if [ "$fault" != none ]; then
    echo
    echo "[[fault]]"
    echo "id = \"$fault\""
    echo "mechanism = \"$mechanism\""
    echo "onset = $onset"
    echo "end = $end"
    echo "domains = $domains"
  fi
  if [ -n "$conditions" ]; then
    echo
    cat "$conditions"
  fi
} > "$outdir/timeline.toml"

"$binary" replay --format json "$outdir/trace.jsonl" > "$outdir/alerts.jsonl" 2> "$outdir/replay.log"
echo "ok $fault $outdir"
