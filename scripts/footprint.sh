#!/usr/bin/env bash
set -euo pipefail

binary="${1:?usage: footprint.sh BINARY [INTERVAL] [SECONDS]}"
interval="${2:-10s}"
seconds="${3:-60}"

workdir="$(mktemp -d)"
trap 'rm -rf "$workdir"' EXIT

cat > "$workdir/sysora.toml" <<CONFIG
[agent]
interval = "$interval"

[models]
enabled = false

[status]
enabled = false
CONFIG

cpu_ticks() {
  local fields
  read -r -a fields <<< "$(sed 's/^.*) //' "/proc/$1/stat")"
  echo $(( fields[11] + fields[12] ))
}

status_value() {
  awk -v key="$2:" '$1 == key { print $2 }' "/proc/$1/status"
}

"$binary" --config "$workdir/sysora.toml" run > /dev/null 2>&1 &
pid=$!

sleep 2
start_ticks="$(cpu_ticks "$pid")"
sleep "$seconds"
end_ticks="$(cpu_ticks "$pid")"
rss_kib="$(status_value "$pid" VmRSS)"
peak_kib="$(status_value "$pid" VmHWM)"
threads="$(status_value "$pid" Threads)"

kill -TERM "$pid"
wait "$pid"

awk -v interval="$interval" -v seconds="$seconds" -v hz="$(getconf CLK_TCK)" \
  -v ticks="$(( end_ticks - start_ticks ))" -v rss="$rss_kib" -v peak="$peak_kib" -v threads="$threads" \
  'BEGIN {
    printf "interval=%s seconds=%s cpu=%.2f%% rss=%.1fMiB peak=%.1fMiB threads=%s\n",
      interval, seconds, 100 * ticks / hz / seconds, rss / 1024, peak / 1024, threads
  }'
