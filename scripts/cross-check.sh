#!/usr/bin/env bash
set -euo pipefail

binary="${1:?usage: cross-check.sh BINARY}"

for tool in free df vmstat jq awk ss; do
  command -v "$tool" > /dev/null || { echo "cross-check: $tool is required" >&2; exit 2; }
done

workdir="$(mktemp -d)"
trap 'rm -rf "$workdir"' EXIT

failures=0
checks=0
skipped=0

report() {
  local verdict="$1" name="$2" ours="$3" theirs="$4" tolerance="$5"
  printf '%-5s %-44s sysora=%-16s other=%-16s tolerance=%s\n' \
    "$verdict" "$name" "$ours" "$theirs" "$tolerance"
}

compare() {
  local name="$1" ours="$2" theirs="$3" absolute="$4" relative="${5:-0}"
  checks=$((checks + 1))
  if [ -z "$ours" ]; then
    failures=$((failures + 1))
    report MISS "$name" "-" "$theirs" "the metric is missing"
    return
  fi
  local verdict
  verdict="$(awk -v a="$ours" -v b="$theirs" -v abs="$absolute" -v rel="$relative" '
    BEGIN {
      diff = a - b; if (diff < 0) diff = -diff
      scale = b < 0 ? -b : b
      limit = abs; if (rel * scale > limit) limit = rel * scale
      print (diff <= limit) ? "ok" : "DIFF"
    }')"
  if [ "$verdict" = "DIFF" ]; then
    failures=$((failures + 1))
  fi
  local tolerance="$absolute"
  if [ "$relative" != "0" ]; then
    tolerance="$absolute or $(awk -v r="$relative" 'BEGIN { printf "%.1f%%", r * 100 }')"
  fi
  report "$verdict" "$name" "$ours" "$theirs" "$tolerance"
}

skip() {
  skipped=$((skipped + 1))
  printf '%-5s %s\n' skip "$1"
}

value() {
  local metric="$1" filter="${2:-true}"
  jq -s -r --arg metric "$metric" "map(select(.metric == \$metric and ($filter))) | .[0].value // empty" \
    "$workdir/snapshot.jsonl"
}

window=3
(vmstat "$window" 2 | tail -1 > "$workdir/vmstat.txt") &
vmstat_pid=$!
if command -v iostat > /dev/null; then
  (iostat -dxk "$window" 2 > "$workdir/iostat.txt") &
  iostat_pid=$!
else
  iostat_pid=""
fi
(timeout $((window + 1)) dd if=/dev/zero of="$workdir/blob" bs=4k count=200000 oflag=direct status=none 2> /dev/null || true) &
load_pid=$!
"$binary" snapshot --wait "${window}s" --format json > "$workdir/snapshot.jsonl"
free -b > "$workdir/free.txt"
df -B1 -x tmpfs -x devtmpfs -x squashfs -x overlay -x efivarfs --output=source,size,used,avail,target \
  > "$workdir/df.txt"
cp /proc/loadavg "$workdir/loadavg.txt"
cp /proc/uptime "$workdir/uptime.txt"
ss -H -tan state established | wc -l > "$workdir/established.txt"
wait "$vmstat_pid"
wait "$load_pid"
[ -z "$iostat_pid" ] || wait "$iostat_pid"

echo "memory (free)"
read -r _ total _ _ _ _ available < <(awk '$1 == "Mem:"' "$workdir/free.txt")
compare "mem.total_bytes" "$(value mem.total_bytes)" "$total" 0
compare "mem.available_bytes" "$(value mem.available_bytes)" "$available" 0 0.02
used_percent="$(awk -v t="$total" -v a="$available" 'BEGIN { printf "%.4f", (t - a) / t * 100 }')"
compare "mem.used_percent" "$(value mem.used_percent)" "$used_percent" 1
read -r _ swap_total swap_used _ < <(awk '$1 == "Swap:"' "$workdir/free.txt")
compare "swap.total_bytes" "$(value swap.total_bytes)" "$swap_total" 0
compare "swap.used_bytes" "$(value swap.used_bytes)" "$swap_used" 1048576

echo
echo "filesystems (df)"
while read -r source size used avail target; do
  filter=".labels.mount == \"$target\""
  ours_size="$(value fs.size_bytes "$filter")"
  if [ -z "$ours_size" ]; then
    skip "$target is not measured by sysora"
    continue
  fi
  compare "fs.size_bytes $target" "$ours_size" "$size" 0 0.001
  compare "fs.avail_bytes $target" "$(value fs.avail_bytes "$filter")" "$avail" 0 0.01
  theirs="$(awk -v u="$used" -v a="$avail" 'BEGIN { printf "%.4f", u / (u + a) * 100 }')"
  compare "fs.used_percent $target" "$(value fs.used_percent "$filter")" "$theirs" 0.5
done < <(tail -n +2 "$workdir/df.txt")

echo
echo "load and uptime (/proc)"
read -r one five fifteen _ < "$workdir/loadavg.txt"
compare "load.1m" "$(value load.1m)" "$one" 0.5
compare "load.5m" "$(value load.5m)" "$five" 0.2
compare "load.15m" "$(value load.15m)" "$fifteen" 0.1
compare "host.uptime_seconds" "$(value host.uptime_seconds)" "$(awk '{print $1}' "$workdir/uptime.txt")" 2

echo
echo "cpu (vmstat, three seconds, not aligned to the same instant)"
read -r _ _ _ _ _ _ _ _ _ _ _ _ us sy id wa st _ < "$workdir/vmstat.txt"
compare "cpu.usage_percent" "$(value cpu.usage_percent)" "$((100 - id))" 15
compare "cpu.system_percent" "$(value cpu.system_percent)" "$sy" 10
compare "cpu.iowait_percent" "$(value cpu.iowait_percent)" "$wa" 10
compare "cpu.steal_percent" "$(value cpu.steal_percent)" "$st" 5
compare "cpu.user_percent" "$(value cpu.user_percent)" "$us" 15

echo
echo "tcp (ss)"
established="$(cat "$workdir/established.txt")"
compare "net.tcp_established" "$(value net.tcp_established)" "$established" 5 0.2

echo
echo "block devices (iostat, three seconds, not aligned to the same instant)"
unmeasured=0
if [ -s "$workdir/iostat.txt" ]; then
  awk '
    /^Device/ { header = 1; delete column; for (i = 1; i <= NF; i++) column[$i] = i; block++; next }
    header && NF == 0 { header = 0 }
    header && block == 2 {
      printf "%s", $1
      n = split("r/s w/s rkB/s wkB/s r_await w_await aqu-sz %util", keys, " ")
      for (k = 1; k <= n; k++) printf " %s", (keys[k] in column) ? $(column[keys[k]]) : "-"
      printf "\n"
    }' "$workdir/iostat.txt" > "$workdir/devices.txt"
  while read -r device rps wps rkb wkb rawait wawait queue util; do
    filter=".labels.device == \"$device\""
    if [ -z "$(value disk.read_ops_per_second "$filter")" ]; then
      unmeasured=$((unmeasured + 1))
      continue
    fi
    compare "disk.read_ops_per_second $device" "$(value disk.read_ops_per_second "$filter")" "$rps" 20 0.3
    compare "disk.write_ops_per_second $device" "$(value disk.write_ops_per_second "$filter")" "$wps" 20 0.3
    compare "disk.read_bytes_per_second $device" \
      "$(value disk.read_bytes_per_second "$filter")" "$(awk -v k="$rkb" 'BEGIN { print k * 1024 }')" 262144 0.3
    compare "disk.write_bytes_per_second $device" \
      "$(value disk.write_bytes_per_second "$filter")" "$(awk -v k="$wkb" 'BEGIN { print k * 1024 }')" 262144 0.3
    [ "$util" = "-" ] || compare "disk.busy_percent $device" "$(value disk.busy_percent "$filter")" "$util" 15
  done < "$workdir/devices.txt"
  [ "$unmeasured" -eq 0 ] || skip "$unmeasured devices are not measured by sysora, such as loop devices"
else
  skip "iostat is not installed"
fi

echo
echo "$checks checks, $failures differ, $skipped skipped"
[ "$failures" -eq 0 ]
