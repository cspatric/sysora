#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
list="${1:-$root/crates/coder/mutations.tsv}"
only="${2:-.}"
read -r -a cargo <<< "${SYSORA_CARGO:-cargo}"
limit="${SYSORA_MUTATION_TIMEOUT:-600}"

for tool in perl grep sed sort timeout; do
  command -v "$tool" > /dev/null || { echo "mutations: $tool is required" >&2; exit 2; }
done
[ -f "$list" ] || { echo "mutations: $list does not exist" >&2; exit 2; }

workdir="$(mktemp -d)"
mutated=""
backup="$workdir/backup"

restore() {
  if [ -n "$mutated" ] && [ -f "$backup" ]; then
    cp "$backup" "$mutated"
    touch "$mutated"
    mutated=""
  fi
}

cleanup() {
  restore
  rm -rf "$workdir"
}
trap cleanup EXIT INT TERM

run_tests() {
  timeout --kill-after=15 "$limit" "${cargo[@]}" test -p "$1" --lib \
    --locked --offline --no-fail-fast -- --test-threads=4 < /dev/null > "$2" 2>&1
}

failing() {
  grep -E '^test .* \.\.\. FAILED$' "$1" | sed -e 's/^test //' -e 's/ \.\.\. FAILED$//' | sort -u
}

checked=""
baseline() {
  case " $checked " in *" $1 "*) return 0 ;; esac
  echo "mutations: baseline run of $1 on the unmodified code"
  if ! run_tests "$1" "$workdir/baseline-$1.log"; then
    echo "mutations: the tests of $1 fail before any change, so a failure would prove nothing" >&2
    failing "$workdir/baseline-$1.log" >&2
    exit 2
  fi
  checked="$checked $1"
}

total=0
caught=0
problems=0

while IFS=$'\t' read -r name file find replace expected package; do
  case "$name" in ''|name) continue ;; esac
  [[ "$name" =~ $only ]] || continue
  [ "$expected" = "-" ] && expected=""
  baseline "$package"
  total=$((total + 1))
  path="$root/$file"
  if [ ! -f "$path" ]; then
    printf 'BAD      %-44s %s does not exist\n' "$name" "$file"
    problems=$((problems + 1))
    continue
  fi
  count="$(FIND="$find" perl -0777 -ne 'my $n = () = /\Q$ENV{FIND}\E/g; print $n' "$path")"
  if [ "$count" != "1" ]; then
    printf 'BAD      %-44s the text to change appears %s times in %s\n' "$name" "$count" "$file"
    problems=$((problems + 1))
    continue
  fi
  cp "$path" "$backup"
  mutated="$path"
  FIND="$find" REPLACE="$replace" perl -0777 -pi -e 's/\Q$ENV{FIND}\E/$ENV{REPLACE}/' "$path"
  log="$workdir/$name.log"
  status=0
  run_tests "$package" "$log" || status=$?
  restore
  if [ "$status" -eq 0 ]; then
    printf 'SURVIVED %-44s every test still passes\n' "$name"
    problems=$((problems + 1))
    continue
  fi
  if [ "$status" -eq 124 ] || [ "$status" -eq 137 ]; then
    printf 'OTHER    %-44s the tests did not finish in %s s\n' "$name" "$limit"
    problems=$((problems + 1))
    continue
  fi
  if grep -q '^error' "$log" && ! grep -qE '^test .* \.\.\. (ok|FAILED)$' "$log"; then
    printf 'BAD      %-44s the changed code does not compile\n' "$name"
    problems=$((problems + 1))
    continue
  fi
  hit="$(failing "$log" | grep -F -- "$expected" | head -n 1 || true)"
  if [ -n "$hit" ]; then
    caught=$((caught + 1))
    printf 'CAUGHT   %-44s %s\n' "$name" "$hit"
  else
    printf 'OTHER    %-44s failed, but not %s: %s\n' "$name" "$expected" "$(failing "$log" | head -n 1)"
    problems=$((problems + 1))
  fi
done < "$list"

echo "mutations: $total changes tried, $caught caught by the test that names them, $problems problems"
[ "$problems" -eq 0 ]
