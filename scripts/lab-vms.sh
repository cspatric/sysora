#!/usr/bin/env bash
set -euo pipefail

usage() {
  echo "usage: lab-vms.sh BINARY OUTDIR [ROUNDS]" >&2
  echo "runs a Lab campaign in four multipass virtual machines, ROUNDS times (default 5)" >&2
  echo "in each slot of a round every machine runs a different fault, so only one saturates the disk" >&2
  echo "set SYSORA_LAB_FAULTS to four different faults of lab-run.sh (default: memory-leak io-saturation cpu-burn none)" >&2
  echo "set SYSORA_LAB_INTERVAL to the agent interval in seconds, from 1 to 60 (default 10)" >&2
  echo "set SYSORA_LAB_VM_PREFIX to name the machines PREFIX-1 to PREFIX-4 (default sysora-lab)" >&2
  echo "set SYSORA_LAB_IMAGE to the image of a machine that does not exist yet (default 24.04)" >&2
  echo "every run is made by lab-run.sh, next to this script, in OUTDIR/MACHINE-FAULT-ROUND" >&2
  echo "OUTDIR must not exist, or must be empty" >&2
  exit 2
}

refuse() {
  echo "lab-vms.sh: $1" >&2
  exit 2
}

[ "$#" -ge 2 ] && [ "$#" -le 3 ] || usage
command -v multipass > /dev/null || refuse "multipass is not installed"
binary="$(realpath "$1")"
lab_run="$(realpath "$(dirname "$0")/lab-run.sh")"
outdir="$2"
rounds="${3:-5}"
[ -x "$binary" ] || refuse "$1 is not an executable"
[[ "$rounds" =~ ^[1-9][0-9]*$ ]] || refuse "ROUNDS must be a positive integer: $rounds"
interval="${SYSORA_LAB_INTERVAL:-10}"
[[ "$interval" =~ ^([1-9]|[1-5][0-9]|60)$ ]] || refuse "SYSORA_LAB_INTERVAL must be an integer from 1 to 60: $interval"
read -r -a faults <<< "${SYSORA_LAB_FAULTS:-memory-leak io-saturation cpu-burn none}"
[ "${#faults[@]}" -eq 4 ] || refuse "SYSORA_LAB_FAULTS must name four faults, one for each machine"
[ "$(printf '%s\n' "${faults[@]}" | sort -u | wc -l)" -eq 4 ] \
  || refuse "SYSORA_LAB_FAULTS must name four different faults, so that no two runs share a name"
for fault in "${faults[@]}"; do
  case "$fault" in
    cpu-burn | memory-cgroup | memory-leak | io-saturation | none) ;;
    *) refuse "SYSORA_LAB_FAULTS names a fault that lab-run.sh does not inject: $fault" ;;
  esac
done
prefix="${SYSORA_LAB_VM_PREFIX:-sysora-lab}"
image="${SYSORA_LAB_IMAGE:-24.04}"
vms=("$prefix-1" "$prefix-2" "$prefix-3" "$prefix-4")
cpus=(2 2 4 4)
memory=(4G 4G 6G 6G)

if [ -e "$outdir" ] && [ -n "$(ls -A "$outdir")" ]; then
  refuse "$outdir is not empty"
fi
mkdir -p "$outdir"
outdir="$(cd "$outdir" && pwd)"
log="$outdir/campaign.log"
say() { echo "$(date -u +%FT%TZ) $*" | tee -a "$log"; }

prepare() {
  local index="$1" vm="${vms[$1]}"
  if ! multipass info "$vm" > /dev/null 2>&1; then
    say "launch $vm with ${cpus[$index]} cores and ${memory[$index]} of memory"
    multipass launch "$image" --name "$vm" --cpus "${cpus[$index]}" --memory "${memory[$index]}" --disk 20G > /dev/null
  fi
  multipass start "$vm"
  multipass exec "$vm" -- sudo loginctl enable-linger ubuntu
  multipass transfer "$binary" "$vm:/home/ubuntu/sysora"
  multipass transfer "$lab_run" "$vm:/home/ubuntu/lab-run.sh"
  multipass exec "$vm" -- chmod +x /home/ubuntu/sysora /home/ubuntu/lab-run.sh
  multipass exec "$vm" -- bash -c 'until [ -S /run/user/1000/bus ]; do sleep 1; done'
}

run_slot() {
  local index="$1" fault="$2" round="$3" vm="${vms[$1]}" name status=0
  name="$vm-$fault-$round"
  multipass exec "$vm" -- rm -rf "/home/ubuntu/runs/$name"
  multipass exec "$vm" -- env XDG_RUNTIME_DIR=/run/user/1000 SYSORA_LAB_INTERVAL="$interval" \
    /home/ubuntu/lab-run.sh /home/ubuntu/sysora "$fault" "/home/ubuntu/runs/$name" \
    > "$outdir/$name.out" 2>&1 || status=$?
  if [ "$status" -eq 0 ]; then
    multipass transfer --recursive "$vm:/home/ubuntu/runs/$name" "$outdir/" \
      && multipass exec "$vm" -- rm -rf "/home/ubuntu/runs/$name"
  fi
  echo "$status" > "$outdir/$name.status"
}

for index in "${!vms[@]}"; do prepare "$index"; done
say "campaign start: $rounds rounds, ${#vms[@]} machines, interval $interval s"

for ((round = 1; round <= rounds; round++)); do
  for ((slot = 0; slot < ${#faults[@]}; slot++)); do
    pids=()
    for index in "${!vms[@]}"; do
      fault="${faults[$(((slot + index) % ${#faults[@]}))]}"
      run_slot "$index" "$fault" "$round" &
      pids+=("$!")
    done
    wait "${pids[@]}"
    say "round $round slot $slot done"
  done
done

failed=$(grep -L '^0$' "$outdir"/*.status | wc -l)
say "campaign finished, $failed runs failed"
[ "$failed" -eq 0 ]
