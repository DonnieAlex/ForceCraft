#!/usr/bin/env bash
#
# ForceCraft topology smoke test: client -> broker -> proxy -> server.
#
# Starts a disposable server, a caching proxy in front of it, and a no-rule
# broker in front of the proxy, then drives a workspace through the full chain.
# Checks submit, files, a cold sync, and a warm cache hit.
#
# Usage: scripts/topology.sh [--keep]
#
# Environment (optional): SERVER_BIN, PROXY_BIN, BROKER_BIN, FCC, P4BIN,
# PARITY_TMPDIR.

set -uo pipefail

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" >/dev/null 2>&1 && pwd)
REPO_ROOT=$(cd -- "$SCRIPT_DIR/.." >/dev/null 2>&1 && pwd)
export PATH="${HOME:-}/.cargo/bin:$PATH"

SERVER_BIN=${SERVER_BIN:-"$REPO_ROOT/target/release/forcecraft"}
PROXY_BIN=${PROXY_BIN:-"$REPO_ROOT/target/release/forcecraft-proxy"}
BROKER_BIN=${BROKER_BIN:-"$REPO_ROOT/target/release/forcecraft-broker"}
FCC_BIN=${FCC:-"$REPO_ROOT/target/release/fcc"}
P4_BIN=${P4BIN:-$(command -v p4 2>/dev/null || true)}
SANDBOX_BASE=${PARITY_TMPDIR:-/tmp}
KEEP=0

for arg in "$@"; do
    case $arg in
        --keep) KEEP=1 ;;
        --help|-h)
            sed -n '2,11p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            echo "topology: unknown option $arg" >&2
            exit 2
            ;;
    esac
done

for bin in "$SERVER_BIN" "$PROXY_BIN" "$BROKER_BIN" "$FCC_BIN"; do
    [[ -x $bin ]] || {
        echo "topology: missing binary $bin (build with cargo build --release)" >&2
        exit 2
    }
done

free_port() {
    python3 - <<'PY'
import socket
s = socket.socket()
s.bind(("127.0.0.1", 0))
print(s.getsockname()[1])
s.close()
PY
}

SANDBOX=$(mktemp -d "$SANDBOX_BASE/forcecraft-topology.XXXXXX") || exit 1
SERVER_PID=""
PROXY_PID=""
BROKER_PID=""
cleanup() {
    trap - EXIT INT TERM
    for pid in "$BROKER_PID" "$PROXY_PID" "$SERVER_PID"; do
        [[ -n $pid ]] && kill "$pid" 2>/dev/null
    done
    wait 2>/dev/null
    [[ $KEEP -eq 1 ]] || rm -rf "$SANDBOX"
}
trap cleanup EXIT INT TERM

USER_NAME="topo-$RANDOM$RANDOM"
CLIENT_NAME="topo-ws"
SERVER_PORT=$(free_port)
PROXY_PORT=$(free_port)
BROKER_PORT=$(free_port)
WS="$SANDBOX/ws"
mkdir -p "$WS" "$SANDBOX/proxy" "$SANDBOX/broker"

wait_port() {
    local port=$1 tries=100
    while (( tries-- > 0 )); do
        (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null && return 0
        sleep 0.05
    done
    return 1
}

fail() {
    echo "FAIL  $*" >&2
    exit 1
}

client() {
    (cd "$WS" && "$FCC_BIN" -p "$1" -u "$USER_NAME" -c "$CLIENT_NAME" "${@:2}")
}

env FORCECRAFT_PORT="$SERVER_PORT" FORCECRAFT_ROOT="$SANDBOX/root" \
    FORCECRAFT_BIND=127.0.0.1 FORCECRAFT_SUPERUSER="$USER_NAME" \
    "$SERVER_BIN" >"$SANDBOX/server.log" 2>&1 &
SERVER_PID=$!
wait_port "$SERVER_PORT" || fail "server did not start"

"$PROXY_BIN" -p "127.0.0.1:$PROXY_PORT" -t "127.0.0.1:$SERVER_PORT" \
    -r "$SANDBOX/proxy" -v1 >"$SANDBOX/proxy.log" 2>&1 &
PROXY_PID=$!
wait_port "$PROXY_PORT" || fail "proxy did not start"

cat >"$SANDBOX/broker.cfg" <<EOF
target = 127.0.0.1:$PROXY_PORT;
listen = 127.0.0.1:$BROKER_PORT;
directory = $SANDBOX/broker;
logfile = broker.log;
debug-level = server=1;
admin-name = "Topology";
admin-phone = "1";
admin-email = "topology@example.com";
server.id = topology;
EOF
"$BROKER_BIN" -c "$SANDBOX/broker.cfg" -f >"$SANDBOX/broker.out" 2>&1 &
BROKER_PID=$!
wait_port "$BROKER_PORT" || fail "broker did not start"

CHAIN="127.0.0.1:$BROKER_PORT"
info=$(client "$CHAIN" client -o) || fail "client spec through chain"
printf '%s\n' "$info" >"$SANDBOX/client.spec"
client "$CHAIN" client -i <"$SANDBOX/client.spec" >/dev/null || fail "client register through chain"
printf 'topology\n' >"$WS/file.txt"
client "$CHAIN" add file.txt >/dev/null || fail "add through chain"
client "$CHAIN" submit -d topology >/dev/null || fail "submit through chain"
client "$CHAIN" files //depot/file.txt | grep -q '//depot/file.txt#1' || fail "files through chain"

# Cold sync populates the proxy cache.
rm -f "$WS/file.txt"
client "$CHAIN" sync -f //depot/file.txt >/dev/null || fail "cold sync through chain"
[[ $(cat "$WS/file.txt" 2>/dev/null) == topology ]] || fail "cold sync content"

# Warm sync must be served from cache and still be correct.
rm -f "$WS/file.txt"
client "$CHAIN" sync -f //depot/file.txt >/dev/null || fail "warm sync through chain"
[[ $(cat "$WS/file.txt" 2>/dev/null) == topology ]] || fail "warm sync content"
grep -q 'cache hit' "$SANDBOX/proxy.log" || fail "proxy did not report a cache hit"

grep -q 'decision=pass' "$SANDBOX/broker/broker.log" || fail "broker did not audit the chain"

# Official p4 through the same chain when available (no tickets on this server).
if [[ -n $P4_BIN && -x $P4_BIN ]]; then
    (cd "$WS" && "$P4_BIN" -p "$CHAIN" -u "$USER_NAME" -c "$CLIENT_NAME" files //depot/file.txt) |
        grep -q '//depot/file.txt#1' || fail "official p4 files through chain"
fi

echo "PASS  client -> broker -> proxy -> server (submit, cold sync, cache hit)"
