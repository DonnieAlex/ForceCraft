#!/usr/bin/env bash
#
# Persistent-session lock contention benchmark.
#
# Starts a disposable server with state-lock instrumentation, creates a
# workspace, seeds one file and runs fccload from one process. fccload opens
# the requested number of protocol connections, holds them open until every
# peer has connected, then runs one command per connection per iteration, so
# the measurement excludes client-process startup.
#
# The server prints cumulative `lockstats` lines every second. This script
# takes the last sample before and after the fccload phase and reports the
# delta: acquisitions, blocked acquisitions, total/maximum wait and the deepest
# waiter queue for shared reads and exclusive writes.
#
# Usage:
#   scripts/lock-contention.sh --sessions 64 --iterations 20
#   scripts/lock-contention.sh --sessions 64 --iterations 20 --persistent
#   scripts/lock-contention.sh --sessions 64 --iterations 20 --write-every 1 --persistent
#   scripts/lock-contention.sh --sessions 128 --iterations 20 --command user-fstat \
#       --arg //depot/seed.txt --persistent
#
# Environment: SERVER_BIN, FCCLOAD, FCC, PARITY_TMPDIR.

set -uo pipefail

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" >/dev/null 2>&1 && pwd)
REPO_ROOT=$(cd -- "$SCRIPT_DIR/.." >/dev/null 2>&1 && pwd)
export PATH="${HOME:-}/.cargo/bin:$PATH"

TARGET_DIR=${CARGO_TARGET_DIR:-"$REPO_ROOT/target"}
SERVER_BIN=${SERVER_BIN:-"$TARGET_DIR/release/forcecraft"}
FCCLOAD=${FCCLOAD:-"$TARGET_DIR/release/fccload"}
FCC=${FCC:-"$TARGET_DIR/release/fcc"}
SANDBOX_BASE=${PARITY_TMPDIR:-/tmp}

SESSIONS=64
ITERATIONS=20
COMMAND=user-files
WRITE_EVERY=0
PERSISTENT=0
COMMAND_ARGS=("//depot/...")
ARGS_SET=0
KEEP=0
STATS=1
TIMEOUT=300

while (($#)); do
    case $1 in
        --sessions) shift; SESSIONS=${1:-} ;;
        --iterations) shift; ITERATIONS=${1:-} ;;
        --command) shift; COMMAND=${1:-} ;;
        --write-every) shift; WRITE_EVERY=${1:-0} ;;
        --persistent) PERSISTENT=1 ;;
        --arg)
            shift
            if [[ $ARGS_SET -eq 0 ]]; then COMMAND_ARGS=(); ARGS_SET=1; fi
            COMMAND_ARGS+=("${1:-}")
            ;;
        --keep) KEEP=1 ;;
        --no-stats) STATS=0 ;;
        --timeout) shift; TIMEOUT=${1:-300} ;;
        -h|--help)
            sed -n '2,30p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *) echo "lock-contention: unknown option $1" >&2; exit 2 ;;
    esac
    shift
done

for bin in "$SERVER_BIN" "$FCCLOAD" "$FCC"; do
    [[ -x $bin ]] || {
        echo "lock-contention: missing binary $bin (build with cargo build --release)" >&2
        exit 2
    }
done

NEEDED=$((SESSIONS * 2 + 256))
CURRENT=$(ulimit -n)
if [[ $CURRENT != unlimited && $CURRENT -lt $NEEDED ]]; then
    ulimit -n "$NEEDED" 2>/dev/null || {
        echo "lock-contention: warning: fd limit is $CURRENT (< $NEEDED)" >&2
    }
fi

export FORCECRAFT_MAX_CONNECTIONS_PER_IP=${FORCECRAFT_MAX_CONNECTIONS_PER_IP:-0}
if [[ $STATS -eq 1 ]]; then
    export FORCECRAFT_LOCK_STATS_SECS=${FORCECRAFT_LOCK_STATS_SECS:-1}
fi

SANDBOX=$(mktemp -d "$SANDBOX_BASE/forcecraft-lock.XXXXXX") || exit 1
ROOT="$SANDBOX/root"
HOME_DIR="$SANDBOX/home"
WS="$SANDBOX/ws"
mkdir -p "$ROOT" "$HOME_DIR" "$WS"
PORT=$(python3 - <<'PY'
import socket
s = socket.socket()
s.bind(("127.0.0.1", 0))
print(s.getsockname()[1])
s.close()
PY
)
LOG="$SANDBOX/server.log"
RSS_LOG="$SANDBOX/rss.log"
SERVER_PID=""
SAMPLER_PID=""

cleanup() {
    trap - EXIT INT TERM
    [[ -n $SAMPLER_PID ]] && kill "$SAMPLER_PID" 2>/dev/null
    [[ -n $SERVER_PID ]] && kill "$SERVER_PID" 2>/dev/null
    wait 2>/dev/null
    if [[ $KEEP -eq 1 ]]; then
        echo "lock-contention: kept sandbox at $SANDBOX"
    else
        rm -rf "$SANDBOX"
    fi
}
trap cleanup EXIT INT TERM

FORCECRAFT_PORT="$PORT" FORCECRAFT_ROOT="$ROOT" \
    "$SERVER_BIN" >"$LOG" 2>&1 &
SERVER_PID=$!

for _ in $(seq 1 100); do
    if python3 - "$PORT" <<'PY' 2>/dev/null
import socket, sys
s = socket.socket()
s.settimeout(0.2)
try:
    s.connect(("127.0.0.1", int(sys.argv[1])))
except OSError:
    raise SystemExit(1)
PY
    then break; fi
    sleep 0.05
done
kill -0 "$SERVER_PID" 2>/dev/null || {
    echo "lock-contention: server failed to start" >&2
    tail -20 "$LOG" >&2
    exit 2
}

(
    while kill -0 "$SERVER_PID" 2>/dev/null; do
        awk '/VmRSS:/ {rss=$2} /Threads:/ {thr=$2} END {if (rss != "") print rss, thr}' \
            "/proc/$SERVER_PID/status" 2>/dev/null
        sleep 0.02
    done
) >"$RSS_LOG" &
SAMPLER_PID=$!

export HOME="$HOME_DIR"
export P4PORT="127.0.0.1:$PORT" P4USER=load P4CLIENT=storm0
export P4CONFIG="$HOME_DIR/none" P4TICKETS="$HOME_DIR/tickets" P4ENVIRO="$HOME_DIR/enviro"

SPEC="$SANDBOX/client.spec"
"$FCC" client -o storm0 >"$SPEC" || {
    echo "lock-contention: cannot read the client form" >&2
    exit 2
}
python3 - "$SPEC" "$WS" <<'PY'
import re, sys
path, root = sys.argv[1:3]
text = open(path).read()
def put(text, field, value):
    line = f"{field}:\t{value}"
    if re.search(rf"(?m)^{re.escape(field)}:", text):
        return re.sub(rf"(?m)^{re.escape(field)}:.*$", line, text, count=1)
    return text + line + "\n"
text = put(text, "Client", "storm0")
text = put(text, "Owner", "load")
text = put(text, "Root", root)
text = re.sub(r"(?ms)^View:.*$", "View:\n\t//depot/... //storm0/...", text)
open(path, "w").write(text)
PY
"$FCC" client -i <"$SPEC" >/dev/null || exit 2
printf 'lock contention seed\n' >"$WS/seed.txt"
(cd "$WS" && "$FCC" add seed.txt >/dev/null && "$FCC" submit -d lock-seed >/dev/null) || {
    echo "lock-contention: cannot seed the workspace" >&2
    exit 2
}

# Let the periodic stats thread publish a fresh baseline line.
BEFORE=""
AFTER=""
if [[ $STATS -eq 1 ]]; then
    sleep 1.2
    BEFORE=$(grep 'forcecraft: lockstats ' "$LOG" | tail -1 | sed 's/^.*lockstats //')
    [[ -n $BEFORE ]] || {
        echo "lock-contention: no lockstats baseline; is FORCECRAFT_LOCK_STATS_SECS set?" >&2
        exit 2
    }
fi

OUT="$SANDBOX/report.json"
LOAD_ARGS=()
for arg in "${COMMAND_ARGS[@]}"; do
    LOAD_ARGS+=(--arg "$arg")
done
STARTED=$(date +%s.%N)
CPU_BEFORE=$(awk '{print $14+$15}' "/proc/$SERVER_PID/stat" 2>/dev/null || echo 0)
timeout "$TIMEOUT" "$FCCLOAD" \
    --server "127.0.0.1:$PORT" \
    --user load \
    --cwd "$WS" \
    --sessions "$SESSIONS" \
    --iterations "$ITERATIONS" \
    --command "$COMMAND" \
    --write-every "$WRITE_EVERY" \
    $([[ $PERSISTENT -eq 1 ]] && echo --persistent) \
    "${LOAD_ARGS[@]}" \
    --out "$OUT"
RC=$?
FINISHED=$(date +%s.%N)
CPU_AFTER=$(awk '{print $14+$15}' "/proc/$SERVER_PID/stat" 2>/dev/null || echo 0)

# Wait for the next periodic sample so the after-delta includes the last command.
if [[ $STATS -eq 1 ]]; then
    sleep 1.2
    AFTER=$(grep 'forcecraft: lockstats ' "$LOG" | tail -1 | sed 's/^.*lockstats //')
    [[ -n $AFTER ]] || AFTER=$BEFORE
fi

PEAK_RSS=$(awk 'NF>=1 && $1+0>max {max=$1+0} END {print max+0}' "$RSS_LOG" 2>/dev/null)
THREADS=$(awk 'NF>=2 && $2+0>max {max=$2+0} END {print max+0}' "$RSS_LOG" 2>/dev/null)

echo
echo "lock-contention: sessions=$SESSIONS iterations=$ITERATIONS command=$COMMAND write_every=$WRITE_EVERY persistent=$PERSISTENT"
echo "lock-contention: fccload exit=$RC elapsed=$(python3 -c "print(round($FINISHED-$STARTED, 3))")s server peak RSS=$((PEAK_RSS / 1024)) MiB threads=$THREADS server_cpu=$(python3 -c "import os; print(round(($CPU_AFTER-$CPU_BEFORE)/os.sysconf('SC_CLK_TCK'), 3))")s"
if [[ -s $OUT ]]; then
    python3 - "$OUT" <<'PY'
import json, sys
report = json.load(open(sys.argv[1]))
print(
    "lock-contention: ok={ok} errors={errors} p50={p50_ms:.3f}ms "
    "p95={p95_ms:.3f}ms p99={p99_ms:.3f}ms max={max_ms:.3f}ms "
    "req/s={throughput_per_s}".format(**report)
)
if report["sample_errors"]:
    print("lock-contention: sample errors: " + "; ".join(report["sample_errors"][:3]))
PY
fi

if [[ $STATS -eq 1 ]]; then
python3 - "$BEFORE" "$AFTER" <<'PY'
import json, sys
before = json.loads(sys.argv[1])
after = json.loads(sys.argv[2])
DELTA = (
    "read", "read_blocked", "read_wait_ms", "write", "write_blocked",
    "write_wait_ms", "read_held_ms", "write_held_ms",
)
delta = {key: after[key] - before[key] for key in DELTA}
delta["read_queue_max"] = after["read_queue_max"]
delta["write_queue_max"] = after["write_queue_max"]
delta["read_wait_max_ms"] = after["read_wait_max_ms"]
delta["write_wait_max_ms"] = after["write_wait_max_ms"]
delta["read_held_max_ms"] = after["read_held_max_ms"]
delta["write_held_max_ms"] = after["write_held_max_ms"]

def line(label, total, blocked, wait_ms, wait_max, queue_max, held_ms, held_max):
    rate = (blocked / total * 100.0) if total else 0.0
    average = (wait_ms / blocked) if blocked else 0.0
    hold_average = (held_ms / total) if total else 0.0
    print(
        f"lock-contention: {label} acquisitions={total} blocked={blocked} "
        f"({rate:.2f}%) wait_total={wait_ms:.3f}ms wait_avg={average:.3f}ms "
        f"wait_max={wait_max:.3f}ms queue_max={queue_max} "
        f"held_total={held_ms:.3f}ms held_avg={hold_average:.3f}ms "
        f"held_max={held_max:.3f}ms"
    )

line("read", delta["read"], delta["read_blocked"], delta["read_wait_ms"],
     delta["read_wait_max_ms"], delta["read_queue_max"],
     delta["read_held_ms"], delta["read_held_max_ms"])
line("write", delta["write"], delta["write_blocked"], delta["write_wait_ms"],
     delta["write_wait_max_ms"], delta["write_queue_max"],
     delta["write_held_ms"], delta["write_held_max_ms"])
PY
fi

if grep -qiE 'panic|fatal' "$LOG"; then
    echo "lock-contention: server log problems:" >&2
    grep -iE 'panic|fatal' "$LOG" | head -5 >&2
fi

if [[ $KEEP -eq 1 ]]; then
    echo "lock-contention: report at $OUT and server log at $LOG"
fi

exit "$RC"
