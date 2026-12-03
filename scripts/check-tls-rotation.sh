#!/usr/bin/env bash
#
# Opt-in live check for TLS certificate rotation.
#
# Starts a throwaway ForceCraft server with a self-signed certificate, reads the
# served fingerprint, restarts it with a rotated certificate on the same paths,
# then asserts that the served fingerprint changed. The check is intentionally
# not part of the test suite because it needs a built server binary and the
# openssl command-line tool.
#
# Usage:
#   SERVER_BIN=target/release/forcecraft scripts/check-tls-rotation.sh
#   scripts/check-tls-rotation.sh --port 17666
#
# Environment:
#   SERVER_BIN   server binary (default: target/release/forcecraft, then
#                target/debug/forcecraft)
#   TIMEOUT      per-command handshake timeout in seconds (default: 10)
#
# The script writes only inside a private temporary directory and removes it on
# exit. It does not change the wire protocol and does not touch a running
# deployment.

set -uo pipefail

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" >/dev/null 2>&1 && pwd)
REPO_ROOT=$(cd -- "$SCRIPT_DIR/.." >/dev/null 2>&1 && pwd)

SERVER_BIN=${SERVER_BIN:-}
if [[ -z $SERVER_BIN ]]; then
    if [[ -x $REPO_ROOT/target/release/forcecraft ]]; then
        SERVER_BIN=$REPO_ROOT/target/release/forcecraft
    else
        SERVER_BIN=$REPO_ROOT/target/debug/forcecraft
    fi
fi

PORT=0
TIMEOUT=${TIMEOUT:-10}
SERVER_PID=""
SANDBOX=""

log() { printf '%s\n' "$*" >&2; }
die() { log "check-tls-rotation: error: $*"; exit 2; }

usage() {
    cat <<'EOF'
Usage: scripts/check-tls-rotation.sh [--port PORT] [--timeout SECS]

Start the server twice with rotated self-signed certificates and verify that
the served fingerprint changes. Requires a built server binary and openssl.

Environment:
  SERVER_BIN   server binary (default: target/release/forcecraft, then
               target/debug/forcecraft)
  TIMEOUT      per-command handshake timeout in seconds (default: 10)
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --port) [[ $# -ge 2 ]] || die "--port needs a value"; PORT=$2; shift 2 ;;
        --timeout) [[ $# -ge 2 ]] || die "--timeout needs a value"; TIMEOUT=$2; shift 2 ;;
        -h|--help) usage; exit 0 ;;
        *) die "unknown option: $1 (try --help)" ;;
    esac
done

[[ -x $SERVER_BIN ]] || die "server binary not found or not executable: $SERVER_BIN"
command -v openssl >/dev/null 2>&1 || die "openssl is not installed"

cleanup() {
    if [[ -n $SERVER_PID ]] && kill -0 "$SERVER_PID" 2>/dev/null; then
        kill "$SERVER_PID" 2>/dev/null || true
        wait "$SERVER_PID" 2>/dev/null || true
    fi
    if [[ -n $SANDBOX ]]; then
        rm -rf "$SANDBOX"
    fi
}
trap cleanup EXIT INT TERM

SANDBOX=$(mktemp -d "${TMPDIR:-/tmp}/forcecraft-tls-rotate.XXXXXX") \
    || die "cannot create a temporary directory"
chmod 700 "$SANDBOX"
ROOT=$SANDBOX/root
mkdir -p "$ROOT"
chmod 700 "$ROOT"

if [[ $PORT == 0 ]]; then
    PORT=$(python3 - <<'PY'
import socket
with socket.socket() as s:
    s.bind(("127.0.0.1", 0))
    print(s.getsockname()[1])
PY
) || die "cannot choose a free port"
fi

CERT=$ROOT/ssl-cert.pem
KEY=$ROOT/ssl-key.pem

write_pair() {
    local tag=$1
    local subject="/CN=forcecraft-tls-rotation-$tag"
    timeout "$TIMEOUT" openssl req -x509 -newkey rsa:2048 -nodes -days 1 \
        -subj "$subject" -keyout "$KEY" -out "$CERT" >/dev/null 2>&1 \
        || die "openssl could not generate certificate pair $tag"
    chmod 600 "$KEY"
}

start_server() {
    local log_file=$1
    FORCECRAFT_ROOT=$ROOT \
    FORCECRAFT_BIND=127.0.0.1 \
    FORCECRAFT_PORT=$PORT \
    FORCECRAFT_SSL=1 \
    FORCECRAFT_SSL_CERT=$CERT \
    FORCECRAFT_SSL_KEY=$KEY \
    FORCECRAFT_ADMISSION_STATS_SECS=0 \
    "$SERVER_BIN" >"$log_file" 2>&1 &
    SERVER_PID=$!

    local i
    for ((i = 0; i < 100; i++)); do
        if ! kill -0 "$SERVER_PID" 2>/dev/null; then
            log "server exited during startup:"
            sed -n '1,40p' "$log_file" >&2
            return 1
        fi
        if timeout "$TIMEOUT" openssl s_client -connect "127.0.0.1:$PORT" \
            -servername localhost </dev/null >/dev/null 2>&1; then
            return 0
        fi
        sleep 0.1
    done
    log "server did not accept a TLS connection on 127.0.0.1:$PORT"
    sed -n '1,40p' "$log_file" >&2
    return 1
}

stop_server() {
    [[ -n $SERVER_PID ]] || return 0
    kill "$SERVER_PID" 2>/dev/null || true
    wait "$SERVER_PID" 2>/dev/null || true
    SERVER_PID=""
}

fingerprint() {
    timeout "$TIMEOUT" openssl s_client -connect "127.0.0.1:$PORT" \
        -servername localhost </dev/null 2>/dev/null \
        | openssl x509 -noout -fingerprint -sha256 2>/dev/null
}

write_pair A
start_server "$SANDBOX/first.log" || die "first server start failed"
FIRST=$(fingerprint)
[[ -n $FIRST ]] || die "could not read the first served certificate"
stop_server

write_pair B
start_server "$SANDBOX/second.log" || die "second server start failed"
SECOND=$(fingerprint)
[[ -n $SECOND ]] || die "could not read the rotated served certificate"
stop_server

[[ $FIRST != "$SECOND" ]] || die "served certificate did not change after rotation"

printf 'first  %s\nsecond %s\n' "$FIRST" "$SECOND"
printf 'tls rotation check: ok\n'
