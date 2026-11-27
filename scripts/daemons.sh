#!/usr/bin/env bash
#
# ForceCraft daemon smoke test: server, proxy, and broker.
#
# Starts a disposable server, then verifies that `fcc` can talk through the
# proxy and through the broker (no rules, so pass-through). This guards the
# greeting/pass-through regressions that unit tests cannot see.
#
# Usage: scripts/daemons.sh [--keep]
#
# Environment (optional): SERVER_BIN, PROXY_BIN, BROKER_BIN, FCC, PARITY_TMPDIR.

set -uo pipefail

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" >/dev/null 2>&1 && pwd)
REPO_ROOT=$(cd -- "$SCRIPT_DIR/.." >/dev/null 2>&1 && pwd)
export PATH="${HOME:-}/.cargo/bin:$PATH"

SERVER_BIN=${SERVER_BIN:-"$REPO_ROOT/target/release/forcecraft"}
PROXY_BIN=${PROXY_BIN:-"$REPO_ROOT/target/release/forcecraft-proxy"}
BROKER_BIN=${BROKER_BIN:-"$REPO_ROOT/target/release/forcecraft-broker"}
FCC_BIN=${FCC:-"$REPO_ROOT/target/release/fcc"}
SANDBOX_BASE=${PARITY_TMPDIR:-/tmp}
KEEP=0

for arg in "$@"; do
    case $arg in
        --keep) KEEP=1 ;;
        --help|-h)
            sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            echo "daemons: unknown option $arg" >&2
            exit 2
            ;;
    esac
done

for bin in "$SERVER_BIN" "$PROXY_BIN" "$BROKER_BIN" "$FCC_BIN"; do
    if [[ ! -x $bin ]]; then
        echo "daemons: missing binary $bin (build with cargo build --release)" >&2
        exit 2
    fi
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

SANDBOX=$(mktemp -d "$SANDBOX_BASE/forcecraft-daemons.XXXXXX") || exit 1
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

USER_NAME="smoke-$RANDOM$RANDOM"
CLIENT_NAME="smoke-ws"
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

env FORCECRAFT_PORT="$SERVER_PORT" FORCECRAFT_ROOT="$SANDBOX/root" \
    FORCECRAFT_BIND=127.0.0.1 FORCECRAFT_SUPERUSER="$USER_NAME" \
    "$SERVER_BIN" >"$SANDBOX/server.log" 2>&1 &
SERVER_PID=$!
wait_port "$SERVER_PORT" || fail "server did not start (see $SANDBOX/server.log)"

client() {
    (cd "$WS" && "$FCC_BIN" -p "$1" -u "$USER_NAME" -c "$CLIENT_NAME" "${@:2}")
}

client "127.0.0.1:$SERVER_PORT" client -o >"$SANDBOX/client.spec" 2>/dev/null ||
    fail "client spec"
client "127.0.0.1:$SERVER_PORT" client -i <"$SANDBOX/client.spec" >/dev/null ||
    fail "client registration"
printf 'smoke\n' >"$WS/file.txt"
client "127.0.0.1:$SERVER_PORT" add file.txt >/dev/null || fail "add"
client "127.0.0.1:$SERVER_PORT" submit -d smoke >/dev/null || fail "submit"

# Proxy -> server.
"$PROXY_BIN" -p "127.0.0.1:$PROXY_PORT" -t "127.0.0.1:$SERVER_PORT" \
    -r "$SANDBOX/proxy" >"$SANDBOX/proxy.log" 2>&1 &
PROXY_PID=$!
wait_port "$PROXY_PORT" || fail "proxy did not start (see $SANDBOX/proxy.log)"
proxy_info=$(client "127.0.0.1:$PROXY_PORT" info) || fail "info through proxy"
grep -q "User name: $USER_NAME" <<<"$proxy_info" || fail "info through proxy"
proxy_files=$(client "127.0.0.1:$PROXY_PORT" files //depot/file.txt) ||
    fail "files through proxy"
grep -q "//depot/file.txt#1" <<<"$proxy_files" || fail "files through proxy"
rm -f "$WS/file.txt"
client "127.0.0.1:$PROXY_PORT" sync -f //depot/file.txt >/dev/null ||
    fail "sync through proxy"
[[ $(cat "$WS/file.txt" 2>/dev/null) == "smoke" ]] || fail "proxy content mismatch"

# Broker -> server (no rules: transparent pass-through).
cat >"$SANDBOX/broker.cfg" <<EOF
target = 127.0.0.1:$SERVER_PORT;
listen = 127.0.0.1:$BROKER_PORT;
directory = $SANDBOX/broker;
logfile = broker.log;
debug-level = server=1;
admin-name = "Smoke";
admin-phone = "1";
admin-email = "smoke@example.com";
server.id = smoke;
EOF
"$BROKER_BIN" -c "$SANDBOX/broker.cfg" -f >"$SANDBOX/broker.out" 2>&1 &
BROKER_PID=$!
wait_port "$BROKER_PORT" || fail "broker did not start (see $SANDBOX/broker.out)"
broker_info=$(client "127.0.0.1:$BROKER_PORT" info) || fail "info through broker"
grep -q "User name: $USER_NAME" <<<"$broker_info" || fail "info through broker"
broker_files=$(client "127.0.0.1:$BROKER_PORT" files //depot/file.txt) ||
    fail "files through broker"
grep -q "//depot/file.txt#1" <<<"$broker_files" || fail "files through broker"
grep -q "command=info .*decision=pass" "$SANDBOX/broker/broker.log" ||
    fail "broker did not audit the info command"

echo "PASS  server, proxy, and broker pass-through"
