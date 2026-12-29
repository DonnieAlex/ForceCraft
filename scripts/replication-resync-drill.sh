#!/usr/bin/env bash
#
# Repeatable reverse-resync drill for ForceCraft replication.
#
# Starts a master and standby, fences the old master, promotes the standby,
# starts a third standby, then rejoins the fenced old master as a standby with
# `fcc failover rejoin`. Verifies clean epoch/cursor reconciliation, restart of
# the rejoined standby, pull catch-up from the promoted commit, and a
# three-node topology registry with roles, epochs, cursor and lag.
#
# Usage: scripts/replication-resync-drill.sh [--keep]
#
# Environment (optional): SERVER_BIN, FCC, PARITY_TMPDIR (or REPL_C_WORK).
# Every server is stopped on exit; --keep leaves the sandbox and logs.

set -uo pipefail

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" >/dev/null 2>&1 && pwd)
REPO_ROOT=$(cd -- "$SCRIPT_DIR/.." >/dev/null 2>&1 && pwd)
export PATH="${HOME:-}/.cargo/bin:$PATH"

SERVER_BIN=${SERVER_BIN:-"$REPO_ROOT/target/release/forcecraft"}
FCC_BIN=${FCC:-"$REPO_ROOT/target/release/fcc"}
SANDBOX_BASE=${PARITY_TMPDIR:-${REPL_C_WORK:-/tmp}}
KEEP=0

for arg in "$@"; do
    case $arg in
        --keep) KEEP=1 ;;
        --help|-h)
            sed -n '2,16p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            echo "replication-resync-drill: unknown option $arg" >&2
            exit 2
            ;;
    esac
done

for bin in "$SERVER_BIN" "$FCC_BIN"; do
    [[ -x $bin ]] || {
        echo "replication-resync-drill: missing binary $bin (build with cargo build --release)" >&2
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

SANDBOX=$(mktemp -d "$SANDBOX_BASE/forcecraft-resync-drill.XXXXXX") || exit 1
MASTER_PID=""
STANDBY_PID=""
THIRD_PID=""
cleanup() {
    trap - EXIT INT TERM
    for pid in "$THIRD_PID" "$STANDBY_PID" "$MASTER_PID"; do
        if [[ -n $pid ]]; then
            kill "$pid" 2>/dev/null
            wait "$pid" 2>/dev/null
        fi
    done
    [[ $KEEP -eq 1 ]] || rm -rf "$SANDBOX"
}
trap cleanup EXIT INT TERM

fail() {
    echo "FAIL  $*" >&2
    exit 1
}

expect_contains() {
    local label=$1 text=$2 needle=$3
    grep -Fq -- "$needle" <<<"$text" || fail "$label: missing '$needle' in: $text"
}

expect_failure() {
    local label=$1
    shift
    local out rc=0
    out=$("$@" 2>&1) || rc=$?
    if [[ $rc -eq 0 ]]; then
        fail "$label: command unexpectedly succeeded: $out"
    fi
    printf '%s' "$out"
}

wait_port() {
    local port=$1 tries=200
    while (( tries-- > 0 )); do
        (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null && return 0
        sleep 0.05
    done
    return 1
}

stop_pid() {
    local pid=$1
    [[ -n $pid ]] || return 0
    kill "$pid" 2>/dev/null
    wait "$pid" 2>/dev/null
    return 0
}

SECRET="resync-drill-secret"
WORKER="-u alice -c resync-client"
WORKER_PROMOTED="-u alice -c resync-client-promoted"
WS="$SANDBOX/ws"
WS_PROMOTED="$SANDBOX/ws-promoted"
mkdir -p "$WS" "$WS_PROMOTED" "$SANDBOX/master" "$SANDBOX/standby" "$SANDBOX/third"
MASTER_PORT=""
STANDBY_PORT=""
THIRD_PORT=""

client() {
    local port=$1
    shift
    (cd "$WS" && "$FCC_BIN" -p "127.0.0.1:$port" $WORKER "$@")
}

client_promoted() {
    local port=$1
    shift
    (cd "$WS_PROMOTED" && "$FCC_BIN" -p "127.0.0.1:$port" $WORKER_PROMOTED "$@")
}

start_master() {
    MASTER_PORT=$(free_port)
    env FORCECRAFT_PORT="$MASTER_PORT" FORCECRAFT_ROOT="$SANDBOX/master" \
        FORCECRAFT_BIND=127.0.0.1 FORCECRAFT_SERVER_NAME=master-a \
        FORCECRAFT_SUPERUSER=alice FORCECRAFT_REPL_SECRET="$SECRET" \
        FORCECRAFT_ALLOW_PLAIN_REPLICATION=1 FORCECRAFT_FORWARD_USERS=alice \
        FORCECRAFT_JOURNAL_ID=resync-old-journal \
        FORCECRAFT_REGISTRATION_INTERVAL_SECONDS=1 \
        FORCECRAFT_TOPOLOGY_STALE_SECONDS=30 \
        "$SERVER_BIN" >>"$SANDBOX/master.log" 2>&1 &
    MASTER_PID=$!
    wait_port "$MASTER_PORT" || fail "old master did not start on $MASTER_PORT"
}

start_standby() {
    STANDBY_PORT=$(free_port)
    env FORCECRAFT_PORT="$STANDBY_PORT" FORCECRAFT_ROOT="$SANDBOX/standby" \
        FORCECRAFT_BIND=127.0.0.1 FORCECRAFT_SERVER_NAME=standby-b \
        FORCECRAFT_SUPERUSER=alice FORCECRAFT_REPL_SECRET="$SECRET" \
        FORCECRAFT_ALLOW_PLAIN_REPLICATION=1 FORCECRAFT_REPLICA=1 \
        FORCECRAFT_FORWARD_USERS=alice FORCECRAFT_JOURNAL_ID=resync-new-journal \
        FORCECRAFT_MASTER="127.0.0.1:$MASTER_PORT" \
        FORCECRAFT_COMMIT_SERVER="127.0.0.1:$MASTER_PORT" \
        FORCECRAFT_REGISTRATION_INTERVAL_SECONDS=1 \
        FORCECRAFT_TOPOLOGY_STALE_SECONDS=30 \
        "$SERVER_BIN" >>"$SANDBOX/standby.log" 2>&1 &
    STANDBY_PID=$!
    wait_port "$STANDBY_PORT" || fail "standby did not start on $STANDBY_PORT"
}

start_third() {
    THIRD_PORT=$(free_port)
    env FORCECRAFT_PORT="$THIRD_PORT" FORCECRAFT_ROOT="$SANDBOX/third" \
        FORCECRAFT_BIND=127.0.0.1 FORCECRAFT_SERVER_NAME=standby-c \
        FORCECRAFT_SUPERUSER=alice FORCECRAFT_REPL_SECRET="$SECRET" \
        FORCECRAFT_ALLOW_PLAIN_REPLICATION=1 FORCECRAFT_REPLICA=1 \
        FORCECRAFT_MASTER="127.0.0.1:$STANDBY_PORT" \
        FORCECRAFT_COMMIT_SERVER="127.0.0.1:$STANDBY_PORT" \
        FORCECRAFT_REGISTRATION_INTERVAL_SECONDS=1 \
        FORCECRAFT_TOPOLOGY_STALE_SECONDS=30 \
        "$SERVER_BIN" >>"$SANDBOX/third.log" 2>&1 &
    THIRD_PID=$!
    wait_port "$THIRD_PORT" || fail "third standby did not start on $THIRD_PORT"
}

wait_topology() {
    local port=$1 pattern=$2 tries=120 text=""
    while (( tries-- > 0 )); do
        text=$(client "$port" topology 2>/dev/null || true)
        if grep -Fq -- "$pattern" <<<"$text"; then
            printf '%s' "$text"
            return 0
        fi
        sleep 0.25
    done
    printf '%s' "$text"
    return 1
}

echo "STEP 1: start master master-a and standby standby-b"
start_master
start_standby
MASTER_ADDR="127.0.0.1:$MASTER_PORT"
echo "  master=$MASTER_ADDR standby=127.0.0.1:$STANDBY_PORT"

echo "STEP 2: seed submitted content and promote standby after fencing"
client "$MASTER_PORT" client -o >"$SANDBOX/client.spec" 2>/dev/null || fail "client spec read"
client "$MASTER_PORT" client -i <"$SANDBOX/client.spec" >/dev/null || fail "client spec save"
printf 'reverse resync seed\n' >"$WS/seed.txt"
client "$MASTER_PORT" add seed.txt >/dev/null || fail "add seed"
client "$MASTER_PORT" submit -d "resync drill seed" >/dev/null || fail "submit seed"
fenced=$(client "$MASTER_PORT" failover fence) || fail "fence failed"
expect_contains "fence" "$fenced" "Fenced master-a at epoch 1"
catchup=$(client "$STANDBY_PORT" failover catchup) || fail "catch-up failed"
expect_contains "catch-up" "$catchup" "Final catch-up verified from master-a at fenced epoch 1"
promoted=$(client "$STANDBY_PORT" failover promote) || fail "promotion failed"
expect_contains "promotion" "$promoted" "Promoted standby-b to commit server at new epoch 2"
echo "  standby-b promoted at epoch 2; old master master-a remains fenced at epoch 1"

echo "STEP 3: start third standby standby-c and rejoin the fenced old master"
start_third
rejoined=$(client "$MASTER_PORT" failover rejoin) || fail "rejoin failed"
expect_contains "rejoin" "$rejoined" "Rejoin complete: master-a is now a standby of standby-b at epoch 2"
expect_contains "rejoin" "$rejoined" "Installed verified snapshot"
expect_contains "rejoin" "$rejoined" "divergent commits kept=0 discarded=0"
expect_contains "rejoin" "$rejoined" "refuses client writes and lock decisions as a standby"
status=$(client "$MASTER_PORT" failover status) || fail "old master status"
expect_contains "rejoin status" "$status" "role=standby epoch=2 fenced=false promoted=false"
expect_contains "rejoin status" "$status" "Quarantine: pending=0 kept=0 discarded=0"
out=$(expect_failure "old master write after rejoin" client "$MASTER_PORT" property -a -n resync.write -v 1)
expect_contains "standby write refusal" "$out" "This server is a standby at epoch 2"
files=$(client "$MASTER_PORT" files //depot/...) || fail "old master read after rejoin"
expect_contains "rejoin files" "$files" "seed.txt"
echo "  old master returned as a standby at epoch 2, serves reads and refuses writes"

echo "STEP 4: three-node topology shows commit, returned standby and third standby"
topology=$(wait_topology "$STANDBY_PORT" "name=master-a role=standby") || fail "topology missing returned standby: $topology"
expect_contains "topology commit" "$topology" "name=standby-b role=commit"
expect_contains "topology commit" "$topology" "epoch=2"
expect_contains "topology third" "$topology" "name=standby-c role=standby"
expect_contains "topology returned" "$topology" "name=master-a role=standby"
expect_contains "topology returned" "$topology" "cursor=0 lag=0 health=live"
echo "  promoted topology lists all three nodes with roles, epoch, cursor and lag"

echo "STEP 5: restart the rejoined old master and confirm standby role persists"
stop_pid "$MASTER_PID"
MASTER_PID=""
start_master
status=$(client "$MASTER_PORT" failover status) || fail "status after rejoined restart"
expect_contains "rejoined restart" "$status" "role=standby epoch=2 fenced=false promoted=false"
files=$(client "$MASTER_PORT" files //depot/...) || fail "read after rejoined restart"
expect_contains "rejoined restart files" "$files" "seed.txt"
echo "  restarted old master keeps standby role, epoch and reconciled state"

echo "STEP 6: promoted commit takes a new write and the returned standby pulls it"
client_promoted "$STANDBY_PORT" client -o >"$SANDBOX/client-promoted.spec" 2>/dev/null || fail "promoted client spec read"
client_promoted "$STANDBY_PORT" client -i <"$SANDBOX/client-promoted.spec" >/dev/null || fail "promoted client spec save"
printf 'after rejoin promoted write\n' >"$WS_PROMOTED/after.txt"
client_promoted "$STANDBY_PORT" add after.txt >/dev/null || fail "promoted add"
client_promoted "$STANDBY_PORT" submit -d "resync drill after" >/dev/null || fail "promoted submit"
sleep 1.1
pulled=$(client "$MASTER_PORT" pull) || fail "returned standby pull failed: $pulled"
expect_contains "standby pull" "$pulled" "Pulled change"
files=$(client "$MASTER_PORT" files //depot/...) || fail "files after pull"
expect_contains "standby pull files" "$files" "after.txt"
topology=$(wait_topology "$STANDBY_PORT" "name=master-a role=standby") || fail "topology lost returned standby: $topology"
expect_contains "standby topology" "$topology" "name=master-a role=standby"
echo "  returned standby pulls promoted state and stays registered as a standby"

echo "PASS  replication resync drill: fenced old master rejoins as standby, survives restart, catches up and reports in three-node topology"
