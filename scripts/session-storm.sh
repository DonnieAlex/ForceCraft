#!/usr/bin/env bash
#
# ForceCraft connection-storm benchmark.
#
# Starts a fresh server and opens thousands of concurrent protocol connections
# from one process (fccload), runs a read command on each, and reports latency,
# errors, server peak RSS and server thread count.
#
# Usage: scripts/session-storm.sh [--sessions N] [--iterations N]
#          [--command FUNC] [--arg VALUE]... [--keep] [--timeout SECONDS]
#
# Examples:
#   scripts/session-storm.sh --sessions 1000
#   scripts/session-storm.sh --sessions 500 --iterations 10
#   scripts/session-storm.sh --sessions 1000 --mixed
#   scripts/session-storm.sh --command user-fstat --arg //depot/a.txt
#
# Environment: SERVER_BIN, FCCLOAD, PARITY_TMPDIR.

set -uo pipefail

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" >/dev/null 2>&1 && pwd)
REPO_ROOT=$(cd -- "$SCRIPT_DIR/.." >/dev/null 2>&1 && pwd)
export PATH="${HOME:-}/.cargo/bin:$PATH"

SERVER_BIN=${SERVER_BIN:-"$REPO_ROOT/target/release/forcecraft"}
FCCLOAD=${FCCLOAD:-"$REPO_ROOT/target/release/fccload"}
SANDBOX_BASE=${PARITY_TMPDIR:-/tmp}

SESSIONS=1000
ITERATIONS=1
COMMAND=user-files
CLIENT=storm
MIXED=0
COMMAND_ARGS=("//depot/...")
ARGS_SET=0
KEEP=0
TIMEOUT=120

while (($#)); do
    case $1 in
        --sessions) shift; SESSIONS=${1:-} ;;
        --iterations) shift; ITERATIONS=${1:-} ;;
        --command) shift; COMMAND=${1:-} ;;
        --client) shift; CLIENT=${1:-} ;;
        --mixed) MIXED=1 ;;
        --arg)
            shift
            if [[ $ARGS_SET -eq 0 ]]; then COMMAND_ARGS=(); ARGS_SET=1; fi
            COMMAND_ARGS+=("${1:-}")
            ;;
        --keep) KEEP=1 ;;
        --timeout) shift; TIMEOUT=${1:-120} ;;
        -h|--help)
            sed -n '2,20p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *) echo "session-storm: unknown option $1" >&2; exit 2 ;;
    esac
    shift
done

for bin in "$SERVER_BIN" "$FCCLOAD"; do
    [[ -x $bin ]] || {
        echo "session-storm: missing binary $bin (build with cargo build --release)" >&2
        exit 2
    }
done

# Each session needs a socket; raise the descriptor limit when permitted.
NEEDED=$((SESSIONS * 2 + 256))
CURRENT=$(ulimit -n)
if [[ $CURRENT != unlimited && $CURRENT -lt $NEEDED ]]; then
    ulimit -n "$NEEDED" 2>/dev/null || {
        echo "session-storm: warning: fd limit is $CURRENT (< $NEEDED); raise it with ulimit -n" >&2
    }
fi

# Every session in this benchmark comes from the loopback address, so the
# default per-source-address admission cap would reject storms above 256
# connections. The disposable benchmark server disables that cap unless the
# caller asks for a specific value; production servers keep their default.
export FORCECRAFT_MAX_CONNECTIONS_PER_IP=${FORCECRAFT_MAX_CONNECTIONS_PER_IP:-0}

SANDBOX=$(mktemp -d "$SANDBOX_BASE/forcecraft-storm.XXXXXX") || exit 1
ROOT="$SANDBOX/root"
HOME_DIR="$SANDBOX/home"
mkdir -p "$ROOT" "$HOME_DIR"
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
        echo "session-storm: kept sandbox at $SANDBOX"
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
    echo "session-storm: server failed to start" >&2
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

WS="$SANDBOX/ws"
mkdir -p "$WS"
P4=$(command -v p4 2>/dev/null || true)
if [[ -n $P4 ]]; then
    export P4PORT="127.0.0.1:$PORT" P4USER=load P4CLIENT="$CLIENT" P4CONFIG="$HOME_DIR/none"
    SPEC="$SANDBOX/client.spec"
    "$P4" client -o "$CLIENT" >"$SPEC"
    python3 - "$SPEC" "$WS" "$CLIENT" <<'PY'
import re, sys
path, root, client = sys.argv[1:4]
lines = open(path).read().splitlines()
out = []
in_view = False
for line in lines:
    if line.startswith("View:"):
        out += ["View:", f"\t//depot/... //{client}/..."]
        in_view = True
        continue
    if in_view and (line.startswith("\t") or line.startswith("    ")):
        continue
    in_view = False
    out.append(line)
spec = "\n".join(out) + "\n"
def put(spec, field, value):
    line = f"{field}:\t{value}"
    if re.search(rf"(?m)^{re.escape(field)}:", spec):
        return re.sub(rf"(?m)^{re.escape(field)}:.*$", line, spec, count=1)
    return spec + line + "\n"
spec = put(spec, "Client", client)
spec = put(spec, "Owner", "load")
spec = put(spec, "Root", root)
open(path, "w").write(spec)
PY
    "$P4" client -i <"$SPEC" >/dev/null
    # A seeded file makes read commands meaningful and lets `files` match.
    printf 'session storm seed\n' >"$WS/seed.txt"
    ( cd "$WS" && "$P4" add seed.txt >/dev/null && "$P4" submit -d storm-seed >/dev/null )
fi

OUT="$SANDBOX/report.json"
LOAD_ARGS=()
for arg in "${COMMAND_ARGS[@]}"; do
    LOAD_ARGS+=(--arg "$arg")
done
HOME="$HOME_DIR" P4PORT="127.0.0.1:$PORT" P4USER=load P4CONFIG="$HOME_DIR/none" \
    timeout "$TIMEOUT" "$FCCLOAD" \
        --server "127.0.0.1:$PORT" \
        --user load \
        --cwd "$WS" \
        --sessions "$SESSIONS" \
        --iterations "$ITERATIONS" \
        --command "$COMMAND" \
        --client "$CLIENT" \
        $([[ $MIXED -eq 1 ]] && echo --mixed) \
        "${LOAD_ARGS[@]}" \
        --out "$OUT"
RC=$?

PEAK_RSS=$(awk 'NF>=1 && $1+0>max {max=$1+0} END {print max+0}' "$RSS_LOG" 2>/dev/null)
THREADS=$(awk 'NF>=2 && $2+0>max {max=$2+0} END {print max+0}' "$RSS_LOG" 2>/dev/null)
FILES=$(sqlite3 "$ROOT/metadata.db" 'select count(*) from files;' 2>/dev/null || echo "?")
CHANGES=$(sqlite3 "$ROOT/metadata.db" 'select count(*) from changes;' 2>/dev/null || echo "?")
CLIENTS=$(sqlite3 "$ROOT/metadata.db" "select count(*) from specs where kind='clients';" 2>/dev/null || echo "?")

echo
echo "session-storm: sessions=$SESSIONS iterations=$ITERATIONS command=$COMMAND$([[ $MIXED -eq 1 ]] && echo ' (mixed read/add)')"
echo "session-storm: fccload exit=$RC server peak RSS=$((PEAK_RSS / 1024)) MiB"
echo "session-storm: server threads=$THREADS files=$FILES changes=$CHANGES clients=$CLIENTS"
if [[ -s $OUT ]]; then
    echo "session-storm: report at $SANDBOX/report.json (kept with --keep)"
    if [[ $KEEP -eq 1 ]]; then
        echo "----- report -----"
        cat "$OUT"
        echo "------------------"
    fi
fi
if [[ $MIXED -eq 1 && -n $P4 ]]; then
    P4PORT="127.0.0.1:$PORT" P4USER=load P4CLIENT="$CLIENT" P4CONFIG="$HOME_DIR/none" \
        "$P4" revert //... >/dev/null 2>&1 || true
fi
if grep -qiE 'panic|fatal' "$LOG"; then
    echo "session-storm: server log problems:" >&2
    grep -iE 'panic|fatal' "$LOG" | head -5 >&2
fi

exit "$RC"
