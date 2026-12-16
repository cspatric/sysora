#!/usr/bin/env bash
set -euo pipefail

usage() {
  echo "usage: lab-run.sh BINARY FAULT OUTDIR [LEAD_SECONDS FAULT_SECONDS TAIL_SECONDS]" >&2
  echo "faults: none, cpu-burn, memory-cgroup, memory-leak, io-saturation" >&2
  echo "set SYSORA_LAB_INTERVAL to the agent interval in seconds, from 1 to 60 (default 1)" >&2
  echo "set SYSORA_LAB_CONDITIONS to a file of [[condition]] tables to append to the timeline" >&2
  exit 2
}

refuse() {
  echo "lab-run.sh: $1" >&2
  exit 2
}

at_least() {
  if [ "$1" -gt "$2" ]; then echo "$1"; else echo "$2"; fi
}

[ "$#" -ge 3 ] || usage
binary="$1"
fault="$2"
outdir="$3"

interval="${SYSORA_LAB_INTERVAL:-1}"
[[ "$interval" =~ ^([1-9]|[1-5][0-9]|60)$ ]] || refuse "SYSORA_LAB_INTERVAL must be an integer from 1 to 60: $interval"

lead="${4:-$(at_least $((36 * interval)) 120)}"
duration="${5:-$(at_least $((30 * interval)) 90)}"
tail_seconds="${6:-$(at_least $((18 * interval)) 90)}"
for value in "$lead" "$duration" "$tail_seconds"; do
  [[ "$value" =~ ^[1-9][0-9]{0,5}$ ]] || refuse "the lead, the fault and the tail must be positive integers of seconds: $value"
done

before_seconds="$(at_least $((2 * interval)) 15)"
after_seconds="$(at_least $((12 * interval)) 120)"
cgroup_limit_mib=256
cgroup_hold_mib=240
leak_percent="${SYSORA_LAB_LEAK_PERCENT:-40}"
io_read_mib=2048
io_readers=4
io_write_cap_mib="${SYSORA_LAB_IO_WRITE_MIB:-2048}"
io_write_step_kib=1024

[[ "$leak_percent" =~ ^([1-9]|[1-6][0-9]|70)$ ]] || refuse "SYSORA_LAB_LEAK_PERCENT must be an integer from 1 to 70: $leak_percent"
[[ "$io_write_cap_mib" =~ ^(0|[1-9][0-9]{0,5})$ ]] || refuse "SYSORA_LAB_IO_WRITE_MIB must be an integer from 0 to 999999: $io_write_cap_mib"

case "$fault" in
  none | cpu-burn | memory-cgroup | memory-leak | io-saturation) ;;
  *) usage ;;
esac

conditions="${SYSORA_LAB_CONDITIONS:-}"
if [ -n "$conditions" ] && ! { [ -f "$conditions" ] && [ -r "$conditions" ]; }; then
  refuse "SYSORA_LAB_CONDITIONS is not a readable file: $conditions"
fi

mkdir -p "$outdir"
outdir="$(cd "$outdir" && pwd)"
unit="sysora-lab-$$"
shm_file="/dev/shm/$unit"
io_read_file="$outdir/io-read.data"
io_write_file="$outdir/io-write.data"
agent_pid=""
burners=()

cleanup() {
  for pid in "${burners[@]:-}"; do
    [ -n "$pid" ] && kill "$pid" 2> /dev/null || true
  done
  systemctl --user stop "$unit.service" > /dev/null 2>&1 || true
  rm -f "$shm_file" "$io_read_file" "$io_write_file"
  if [ -n "$agent_pid" ]; then
    kill -TERM "$agent_pid" 2> /dev/null || true
    wait "$agent_pid" 2> /dev/null || true
  fi
}
trap cleanup EXIT

now_ms() { date +%s%3N; }

meminfo_mib() {
  awk -v key="$1:" '$1 == key { print int($2 / 1024) }' /proc/meminfo
}

memory_floor_mib() {
  at_least $(($(meminfo_mib MemTotal) / 10)) 2048
}

leak_size_mib() {
  local available shm_free floor size
  available="$(meminfo_mib MemAvailable)"
  shm_free="$(df --output=avail -m /dev/shm | tail -n 1 | tr -d ' ')"
  floor="$(memory_floor_mib)"
  size=$(($(meminfo_mib MemTotal) * leak_percent / 100))
  if [ $((available - floor)) -lt "$size" ]; then size=$((available - floor)); fi
  if [ $((shm_free - 256)) -lt "$size" ]; then size=$((shm_free - 256)); fi
  echo "$size"
}

start_memory_leak() {
  local size step floor grower
  size="$(leak_size_mib)"
  [ "$size" -ge 256 ] || refuse "not enough free memory for memory-leak: $size MiB above the floor"
  step=$(((size + duration - 1) / duration))
  floor="$(memory_floor_mib)"
  echo "$size" > "$outdir/fault-size-mib"
  grower="written=0; while [ \$written -lt $size ]; do"
  grower="$grower available=\$(awk '\$1 == \"MemAvailable:\" { print int(\$2 / 1024) }' /proc/meminfo);"
  grower="$grower if [ \$available -gt $floor ]; then"
  grower="$grower dd if=/dev/zero of='$shm_file' bs=1M count=$step oflag=append conv=notrunc status=none;"
  grower="$grower written=\$((written + $step)); fi; sleep 1; done; sleep infinity"
  systemd-run --user --quiet --collect --unit="$unit" \
    -p MemoryMax="$((size + 64))M" -p MemorySwapMax=0 bash -c "$grower" > /dev/null
}

prepare_io_saturation() {
  local free_mib
  free_mib="$(df --output=avail -m "$outdir" | tail -n 1 | tr -d ' ')"
  [ "$free_mib" -gt $((io_read_mib + io_write_cap_mib + 4096)) ] \
    || refuse "not enough free space in $outdir for io-saturation: $free_mib MiB"
  dd if=/dev/urandom of="$io_read_file" bs=1M count="$io_read_mib" conv=fsync status=none
}

start_io_saturation() {
  local readers="" chunk=$((io_read_mib / io_readers)) number writer
  for ((number = 0; number < io_readers; number++)); do
    readers="$readers (while :; do dd if='$io_read_file' of=/dev/null bs=1M"
    readers="$readers skip=$((number * chunk)) count=$chunk iflag=direct status=none; done) &"
  done
  writer="for ((step = 0; step < $((io_write_cap_mib * 1024 / io_write_step_kib)); step++)); do"
  writer="$writer dd if=/dev/zero of='$io_write_file' bs=4k count=$((io_write_step_kib / 4))"
  writer="$writer oflag=dsync conv=notrunc status=none; done"
  echo "$io_write_cap_mib" > "$outdir/fault-size-mib"
  systemd-run --user --quiet --collect --unit="$unit" bash -c "$readers $writer; wait" > /dev/null
}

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

if [ "$fault" = io-saturation ]; then
  prepare_io_saturation
fi

cat > "$outdir/sysora.toml" <<CONFIG
[agent]
interval = "${interval}s"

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
  memory-leak | io-saturation)
    "start_${fault//-/_}"
    sleep "$duration"
    systemctl --user stop "$unit.service" > /dev/null 2>&1 || true
    rm -f "$shm_file" "$io_read_file" "$io_write_file"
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
  memory-leak) domains='["memory"]' mechanism="memory_growth" ;;
  io-saturation) domains='["storage"]' mechanism="io_saturation" ;;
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
