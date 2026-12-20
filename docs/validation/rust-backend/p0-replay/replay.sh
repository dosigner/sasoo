#!/bin/bash
# Run from a clean checkout. Input bundles contain data, never executables.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
cd "$here"
samples=$1
costs=$2
python=$3
frontend_root=$4
out=$(mktemp -d /private/tmp/sasoo-p0.XXXXXX)
echo "Output $out"
git rev-parse HEAD > "$out/commit"
"$python" -B prepare.py "$samples" "$costs" "$out"
bash build.sh "$out"
run_cost() {
    for src in "$out"/cost/P??; do
        mkdir "$src/out"
        (
            cd "$src/out"
            env -i HOME="$PWD" PATH=/usr/bin:/bin sandbox-exec -p '(version 1)(allow default)(deny network-outbound)(allow network-outbound (remote ip "localhost:*"))' "$python" -B "$here/cost_replay.py" "$src"
        ) > "$src/cost.log" 2>&1 || return 1
    done
}
run_group() {
    local group=$1
    "$python" -B run.py "$out" "$group" python > "$out/$group.python.log" 2>&1 &
    local py_pid=$!
    "$python" -B run.py "$out" "$group" rust > "$out/$group.rust.log" 2>&1 &
    local rs_pid=$!
    local failed=0
    wait "$py_pid" || failed=1
    wait "$rs_pid" || failed=1
    if [ "$failed" -ne 0 ]; then echo "$group failed, see $out"; return 1; fi
    echo "$group finished"
}
run_cost &
pids=($!)
for group in raw robot previous; do
    run_group "$group" &
    pids+=($!)
done
failed=0
for pid in "${pids[@]}"; do wait "$pid" || failed=1; done
if [ "$failed" -ne 0 ]; then echo "Replay failed, see $out"; exit 2; fi
for group in raw robot; do
    python3 -B render.py "$out/$group" "$frontend_root"
done
"$python" -B verify.py "$out"
