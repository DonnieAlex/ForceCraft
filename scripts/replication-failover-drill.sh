#!/usr/bin/env bash
#
# Repeatable operator-driven failover drill for two ForceCraft servers.
#
# The drill starts a commit server and a read-only standby, seeds a submitted
# file plus an open and lock, fences the old master, checks that reads still
# work while writes, forwarded locks and property changes are refused, pulls and
# verifies the final signed snapshot on the standby, promotes it, refuses a
# second promotion without an epoch change, checks lock contention, and restarts
# both servers at each step. No automatic election, quorum or lease is used.
#
# Usage: scripts/replication-failover-drill.sh [--keep]
#
# Environment (optional): SERVER_BIN, FCC, PARITY_TMPDIR (or REPL_B_WORK).
# Every server is stopped on exit; --keep leaves the sandbox and logs.

set -uo pipefail

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" >/dev/null 2>&1 && pwd)
REPO_ROOT=$(cd -- "$SCRIPT_DIR/.." >/dev/null 2>&1 && pwd)
export PATH="${HOME:-}/.cargo/bin:$PATH"

SERVER_BIN=${SERVER_BIN:-"$REPO_ROOT/target/release/forcecraft"}
FCC_BIN=${FCC:-"$REPO_ROOT/target/release/fcc"}
SANDBOX_BASE=${PARITY_TMPDIR:-${REPL_B_WORK:-/tmp}}
KEEP=0

for arg in "$@"; do
    case $arg in
        --keep) KEEP=1 ;;
        --help|-h)
            sed -n '2,17p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            echo "replication-failover-drill: unknown option $arg" >&2
            exit 2
            ;;
    esac
done

for bin in "$SERVER_BIN" "$FCC_BIN"; do
    [[ -x $bin ]] || {
        echo "replication-failover-drill: missing binary $bin (build with cargo build --release)" >&2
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

SANDBOX=$(mktemp -d "$SANDBOX_BASE/forcecraft-failover-drill.XXXXXX") || exit 1
MASTER_PID=""
STANDBY_PID=""
cleanup() {
    trap - EXIT INT TERM
    for pid in "$STANDBY_PID" "$MASTER_PID"; do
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

SECRET="failover-drill-secret"
WORKER="-u alice -c drill-client"
WS="$SANDBOX/ws"
WS_BOB="$SANDBOX/ws-bob"
mkdir -p "$WS" "$WS_BOB" "$SANDBOX/master" "$SANDBOX/standby"
MASTER_PORT=""
STANDBY_PORT=""

client() {
    local port=$1
    shift
    (cd "$WS" && "$FCC_BIN" -p "127.0.0.1:$port" $WORKER "$@")
}

client_as() {
    local port=$1 user=$2 workspace=$3
    shift 3
    (cd "$WS_BOB" && "$FCC_BIN" -p "127.0.0.1:$port" -u "$user" -c "$workspace" "$@")
}

start_master() {
    local name=$1
    MASTER_PORT=$(free_port)
    env FORCECRAFT_PORT="$MASTER_PORT" FORCECRAFT_ROOT="$SANDBOX/master" \
        FORCECRAFT_BIND=127.0.0.1 FORCECRAFT_SERVER_NAME="$name" \
        FORCECRAFT_SUPERUSER=alice FORCECRAFT_REPL_SECRET="$SECRET" \
        FORCECRAFT_ALLOW_PLAIN_REPLICATION=1 FORCECRAFT_FORWARD_USERS=alice \
        FORCECRAFT_JOURNAL_ID=failover-drill-journal \
        FORCECRAFT_TOPOLOGY_STALE_SECONDS=60 \
        "$SERVER_BIN" >>"$SANDBOX/master.log" 2>&1 &
    MASTER_PID=$!
    wait_port "$MASTER_PORT" || fail "master did not start on $MASTER_PORT"
}

start_standby() {
    local name=$1 master_addr=$2
    STANDBY_PORT=$(free_port)
    env FORCECRAFT_PORT="$STANDBY_PORT" FORCECRAFT_ROOT="$SANDBOX/standby" \
        FORCECRAFT_BIND=127.0.0.1 FORCECRAFT_SERVER_NAME="$name" \
        FORCECRAFT_SUPERUSER=alice FORCECRAFT_REPL_SECRET="$SECRET" \
        FORCECRAFT_ALLOW_PLAIN_REPLICATION=1 FORCECRAFT_REPLICA=1 \
        FORCECRAFT_MASTER="$master_addr" FORCECRAFT_COMMIT_SERVER="$master_addr" \
        FORCECRAFT_REGISTRATION_INTERVAL_SECONDS=5 \
        FORCECRAFT_TOPOLOGY_STALE_SECONDS=60 \
        "$SERVER_BIN" >>"$SANDBOX/standby.log" 2>&1 &
    STANDBY_PID=$!
    wait_port "$STANDBY_PORT" || fail "standby did not start on $STANDBY_PORT"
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

echo "STEP 1: start master and standby"
start_master master-a
MASTER_ADDR="127.0.0.1:$MASTER_PORT"
MASTER_NAME="master-a"
start_standby standby-b "$MASTER_ADDR"
echo "  master=$MASTER_ADDR standby=127.0.0.1:$STANDBY_PORT"

echo "STEP 2: seed submitted content, open and lock on the master"
client "$MASTER_PORT" client -o >"$SANDBOX/client.spec" 2>/dev/null || fail "client spec read"
client "$MASTER_PORT" client -i <"$SANDBOX/client.spec" >/dev/null || fail "client spec save"
printf 'seed content\n' >"$WS/seed.txt"
client "$MASTER_PORT" add seed.txt >/dev/null || fail "add seed"
client "$MASTER_PORT" submit -d "failover drill seed" >/dev/null || fail "submit seed"
printf 'lock target\n' >"$WS/lockfile.txt"
client "$MASTER_PORT" add lockfile.txt >/dev/null || fail "add lockfile"
client "$MASTER_PORT" submit -d "failover drill lock target" >/dev/null || fail "submit lockfile"
client "$MASTER_PORT" edit lockfile.txt >/dev/null || fail "edit lockfile"
client "$MASTER_PORT" lock lockfile.txt >/dev/null || fail "lock lockfile"
opened=$(client "$MASTER_PORT" opened) || fail "opened on master"
expect_contains "master opened" "$opened" "*locked*"

echo "STEP 3: refuse catch-up before the fence"
out=$(expect_failure "pre-fence catchup" client "$STANDBY_PORT" failover catchup)
expect_contains "pre-fence catchup" "$out" "not fenced"
echo "  pre-fence catch-up refused: $(grep -F 'not fenced' <<<"$out" || true)"

echo "STEP 4: fence the master, verify reads work and writes/locks refuse"
fenced=$(client "$MASTER_PORT" failover fence) || fail "fence failed"
expect_contains "fence" "$fenced" "Fenced master-a at epoch 1"
files=$(client "$MASTER_PORT" files //depot/...) || fail "read after fence failed"
expect_contains "fenced read" "$files" "seed.txt"
out=$(expect_failure "fenced property write" client "$MASTER_PORT" property -a -n drill.fenced -v 1)
expect_contains "fenced write" "$out" "Server is fenced at epoch 1"
expect_contains "fenced write" "$out" "writes and lock decisions are refused"
expect_contains "fenced write" "$out" "Reconnect clients and brokers"
out=$(expect_failure "forwarded lock through standby" client "$STANDBY_PORT" lock lockfile.txt)
expect_contains "forwarded lock" "$out" "Server is fenced at epoch 1"
expect_contains "forwarded lock" "$out" "writes and lock decisions are refused"
echo "  reads work; writes and forwarded locks refused with stale-master guidance"

echo "STEP 5: restart the fenced master and confirm the fence persists"
stop_pid "$MASTER_PID"
MASTER_PID=""
start_master master-a
MASTER_ADDR="127.0.0.1:$MASTER_PORT"
status=$(client "$MASTER_PORT" failover status) || fail "status after master restart"
expect_contains "restarted fenced status" "$status" "role=fenced epoch=1 fenced=true"
out=$(expect_failure "restarted fenced write" client "$MASTER_PORT" property -a -n drill.fenced2 -v 1)
expect_contains "restarted fenced write" "$out" "Server is fenced at epoch 1"
files=$(client "$MASTER_PORT" files //depot/...) || fail "read after master restart"
expect_contains "restarted fenced read" "$files" "seed.txt"
echo "  restarted master stays fenced at epoch 1 and remains readable"

echo "STEP 6: restart the standby against the restarted master and pull the final signed snapshot"
stop_pid "$STANDBY_PID"
STANDBY_PID=""
start_standby standby-b "$MASTER_ADDR"
catchup=$(client "$STANDBY_PORT" failover catchup) || fail "catch-up failed"
expect_contains "catch-up" "$catchup" "Final catch-up verified from master-a at fenced epoch 1"
expect_contains "catch-up" "$catchup" "ready for transfer"
status=$(client "$STANDBY_PORT" failover status) || fail "standby status after catch-up"
expect_contains "catch-up status" "$status" "Catch-up: source=master-a"
opened=$(client "$STANDBY_PORT" opened) || fail "opened on standby"
expect_contains "standby opened" "$opened" "*locked*"
echo "  final signed snapshot verified; open and lock are present for transfer"

echo "STEP 7: restart the standby after catch-up, then promote"
stop_pid "$STANDBY_PID"
STANDBY_PID=""
start_standby standby-b "$MASTER_ADDR"
status=$(client "$STANDBY_PORT" failover status) || fail "status after standby restart"
expect_contains "standby restart" "$status" "role=standby epoch=0"
expect_contains "standby restart" "$status" "Catch-up: source=master-a"
promoted=$(client "$STANDBY_PORT" failover promote) || fail "promotion failed"
expect_contains "promotion" "$promoted" "Promoted standby-b to commit server at new epoch 2"
expect_contains "promotion" "$promoted" "Reconnect: clients and brokers must reconnect to"
expect_contains "promotion" "$promoted" "old master master-a is fenced at epoch 1"
expect_contains "promotion" "$promoted" "Transferred 1 open(s) and 1 lock(s) under epoch 2"
out=$(expect_failure "second promotion" client "$STANDBY_PORT" failover promote)
expect_contains "second promotion" "$out" "already promoted at epoch 2"
expect_contains "second promotion" "$out" "second promotion without an epoch change is refused"
echo "  promoted at epoch 2; second promotion without an epoch change refused"

echo "STEP 8: promoted commit serves writes and locks under epoch 2"
client "$STANDBY_PORT" unlock lockfile.txt >/dev/null || fail "unlock on promoted commit"
client "$STANDBY_PORT" lock lockfile.txt >/dev/null || fail "lock on promoted commit"
property=$(client "$STANDBY_PORT" property -a -n drill.promoted -v 2) || fail "write on promoted commit"
expect_contains "promoted property" "$property" "Property drill.promoted added."
out=$(expect_failure "promoted pull" client "$STANDBY_PORT" pull)
expect_contains "promoted pull" "$out" "does not pull from the old master"
echo "  transferred open and lock accept decisions under epoch 2; pull refused"

echo "STEP 9: old master received reconnect guidance and refused roles are visible"
status=$(client "$MASTER_PORT" failover status) || fail "old master status"
expect_contains "old master guidance" "$status" "role=fenced epoch=1"
expect_contains "old master guidance" "$status" "Reconnect clients and brokers to the promoted commit server at"
expect_contains "old master guidance" "$status" "(epoch 2)"
topology=$(client "$MASTER_PORT" topology) || fail "old master topology"
expect_contains "old master topology" "$topology" "name=master-a role=fenced"
expect_contains "old master topology" "$topology" "epoch=1"
expect_contains "old master topology" "$topology" "name=standby-b role=commit"
expect_contains "old master topology" "$topology" "epoch=2"
out=$(expect_failure "old master lock" client "$MASTER_PORT" lock lockfile.txt)
expect_contains "old master lock" "$out" "Server is fenced at epoch 1"
echo "  old master shows fenced epoch 1 and promoted commit epoch 2, and refuses locks"

echo "STEP 10: lock contention and restart of the promoted commit"
printf 'contention content\n' >"$WS/contention.txt"
client "$STANDBY_PORT" add contention.txt >/dev/null || fail "add contention"
client "$STANDBY_PORT" submit -d "failover drill contention" >/dev/null || fail "submit contention"
client "$STANDBY_PORT" edit contention.txt >/dev/null || fail "edit contention alice"
printf 'contention content\n' >"$WS_BOB/contention.txt"
client_as "$STANDBY_PORT" bob bob-ws edit contention.txt >/dev/null || fail "edit contention bob"
client "$STANDBY_PORT" lock contention.txt >/dev/null || fail "alice lock contention"
out=$(expect_failure "bob lock contention" client_as "$STANDBY_PORT" bob bob-ws lock contention.txt)
expect_contains "bob lock contention" "$out" "exclusive lock refused"
expect_contains "bob lock contention" "$out" "already held by alice@drill-client"
expect_contains "bob lock contention" "$out" "epoch 2"
out=$(expect_failure "old master lock contention" client "$MASTER_PORT" lock contention.txt)
expect_contains "old master lock contention" "$out" "Server is fenced at epoch 1"
stop_pid "$STANDBY_PID"
STANDBY_PID=""
start_standby standby-b "$MASTER_ADDR"
status=$(client "$STANDBY_PORT" failover status) || fail "promoted status after restart"
expect_contains "promoted restart" "$status" "role=commit epoch=2 fenced=false promoted=true"
expect_contains "promoted restart" "$status" "Transfer: epoch=2 source=master-a source_epoch=1 opens=1 locks=1 refused=0"
property=$(client "$STANDBY_PORT" property -a -n drill.afterrestart -v 3) || fail "write after promoted restart"
expect_contains "promoted restart property" "$property" "Property drill.afterrestart added."
out=$(expect_failure "promoted pull after restart" client "$STANDBY_PORT" pull)
expect_contains "promoted pull after restart" "$out" "does not pull from the old master"
echo "  contention refused; promoted commit survives restart at epoch 2"

echo "STEP 11: restart the fenced old master and confirm guidance persists"
stop_pid "$MASTER_PID"
MASTER_PID=""
start_master master-a
status=$(client "$MASTER_PORT" failover status) || fail "old master status after restart"
expect_contains "old master restart" "$status" "role=fenced epoch=1"
expect_contains "old master restart" "$status" "Reconnect clients and brokers to the promoted commit server at"
expect_contains "old master restart" "$status" "(epoch 2)"
out=$(expect_failure "old master write after restart" client "$MASTER_PORT" property -a -n drill.oldafter -v 4)
expect_contains "old master write after restart" "$out" "Server is fenced at epoch 1"
echo "  restarted old master remains fenced with reconnect guidance"

echo "PASS  replication failover drill: fenced master, verified final catch-up, promoted standby, second-master refusal, restarts and lock contention"
