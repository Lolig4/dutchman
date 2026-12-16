#!/usr/bin/env bash
# Run inside a network namespace in CI; keep per-file timeout evidence as artifacts.
set -u
root=$(cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"
logs=${1:-.lane/script-tests}
mkdir -p "$logs"
logs=$(cd "$logs" && pwd)
export TMPDIR="$logs/tmp" PYTHONDONTWRITEBYTECODE=1
mkdir -p "$TMPDIR"
failed=0
: > "$logs/results.txt"
for file in scripts/tests/test_*.py; do
    start=$SECONDS
    timeout --kill-after=2s 60s python3 -m unittest discover -s scripts/tests -p "${file##*/}" -v > "$logs/${file##*/}.log" 2>&1
    code=$?
    echo "$file exit=$code seconds=$((SECONDS-start))" | tee -a "$logs/results.txt"
    if [ "$code" -ne 0 ]; then
        cat "$logs/${file##*/}.log"
        failed=1
    fi
done
start=$SECONDS
timeout --kill-after=2s 120s python3 -m unittest discover -s scripts/tests -v > "$logs/discover.log" 2>&1
code=$?
echo "discover exit=$code seconds=$((SECONDS-start))" | tee -a "$logs/results.txt"
cat "$logs/discover.log"
if [ "$code" -ne 0 ]; then failed=1; fi
exit "$failed"
