#!/usr/bin/env bash
#
# ForceCraft restore drill.
#
# Proves that a verified backup bundle can actually be restored and served. The
# script creates a disposable server root, submits one real file through fcc,
# takes a checkpoint, builds a bundle with scripts/backup-server.sh, verifies it
# with scripts/verify-backup.sh, restores it into a fresh root, starts a second
# server there and checks files/fstat/print against the seed. It then corrupts
# copies of the bundle and requires verification (or startup) to fail.
#
# This drill never builds anything, never calls the parity suites, the GUI or
# CI, and never touches a service outside the temporary sandbox.
#
# Usage:
#   scripts/restore-drill.sh [--timeout SECS] [--port PORT] [--keep]
#   scripts/restore-drill.sh --help
#
# Environment:
#   SERVER_BIN  server binary (default: <repo>/target/release/forcecraft)
#   FCC         clean-room client (default: <repo>/target/release/fcc)
#
# Exit status is non-zero if the good bundle cannot serve the seed or a corrupt
# bundle is accepted.
#
# Restore procedure used here:
#   1. Stop the server.
#   2. Run `admin checkpoint` so blobs.manifest is current.
#   3. Run backup-server.sh with the checkpoint.
#   4. Run verify-backup.sh and require exit 0.
#   5. Copy the bundle into a fresh root, start the server and read the seed.
#   6. Repeat with damaged copies; verification/startup must fail.

set -euo pipefail

SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT=$(cd "$SCRIPT_DIR/.." && pwd)

SERVER_BIN=${SERVER_BIN:-$REPO_ROOT/target/release/forcecraft}
FCC=${FCC:-$REPO_ROOT/target/release/fcc}
BACKUP_SCRIPT=$SCRIPT_DIR/backup-server.sh
VERIFY_SCRIPT=$SCRIPT_DIR/verify-backup.sh

TIMEOUT=120
PORT=""
KEEP=0

usage() {
    cat <<'EOF'
ForceCraft restore drill from a verified backup bundle.

Options:
  --timeout SECS   per-command timeout in seconds (default: 120)
  --port PORT      TCP port for the seed server (default: a free loopback port);
                   the restored server always uses a fresh free port
  --keep           keep the sandbox, bundles and logs after the run
  -h, --help       show this help and exit

Environment:
  SERVER_BIN       server binary (default: <repo>/target/release/forcecraft)
  FCC              clean-room client (default: <repo>/target/release/fcc)

The drill seeds one submitted text file, takes an `admin checkpoint`, builds a
bundle with scripts/backup-server.sh, verifies it with scripts/verify-backup.sh,
restores it to a fresh root and checks files/fstat/print from the restored
server. Damaged copies must then fail verification or startup.

Everything runs inside a fresh mktemp sandbox on loopback. Nothing is built and
no system service is touched. The sandbox is removed unless --keep is given.
EOF
}

log() { printf '%s\n' "$*" >&2; }
die() { log "restore-drill: error: $*"; exit 2; }
fail() { log "restore-drill: FAIL: $*"; exit 1; }

while [[ $# -gt 0 ]]; do
    case "$1" in
        --timeout) [[ $# -ge 2 ]] || die "--timeout needs a value"; TIMEOUT=$2; shift 2 ;;
        --port) [[ $# -ge 2 ]] || die "--port needs a value"; PORT=$2; shift 2 ;;
        --keep) KEEP=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) die "unknown option: $1 (try --help)" ;;
    esac
done

[[ $TIMEOUT =~ ^[0-9]+$ ]] && (( TIMEOUT > 0 )) || die "--timeout must be a positive integer"
if [[ -n $PORT ]]; then
    [[ $PORT =~ ^[0-9]+$ ]] && (( PORT > 0 && PORT < 65536 )) || die "--port must be 1-65535"
fi

[[ -x $SERVER_BIN ]] || die "server binary not found or not executable: $SERVER_BIN
  build it with: cargo build --release -p forcecraft --bins
  (this drill never builds; set SERVER_BIN to an existing binary)"
[[ -x $FCC ]] || die "client binary not found or not executable: $FCC
  build it with: cargo build --release -p forcecraft-client
  (this drill never builds; set FCC to an existing binary)"
[[ -x $BACKUP_SCRIPT ]] || die "backup script not executable: $BACKUP_SCRIPT"
[[ -x $VERIFY_SCRIPT ]] || die "verify script not executable: $VERIFY_SCRIPT"
command -v timeout >/dev/null 2>&1 || die "the 'timeout' command is required"
command -v python3 >/dev/null 2>&1 || die "python3 is required"
command -v cmp >/dev/null 2>&1 || die "the 'cmp' command is required"

free_port() {
    python3 - <<'PY'
import socket
s = socket.socket()
s.bind(("127.0.0.1", 0))
print(s.getsockname()[1])
s.close()
PY
}

if [[ -z $PORT ]]; then
    PORT=$(free_port) || die "could not choose a free port"
fi

# Default to the approved /tmp/opencode area when it exists.
TMP_PARENT=${TMPDIR:-/tmp/opencode}
[[ -d $TMP_PARENT && -w $TMP_PARENT ]] || TMP_PARENT=${TMPDIR:-/tmp}
SANDBOX=$(mktemp -d "$TMP_PARENT/forcecraft-restore-XXXXXX") || die "could not create sandbox"
WS=$SANDBOX/ws
HOME_DIR=$SANDBOX/home
LOG_DIR=$SANDBOX/logs
ROOT=$SANDBOX/root
RESTORE_ROOT=$SANDBOX/restore-root
BUNDLE=$SANDBOX/bundle
mkdir -p "$WS" "$HOME_DIR" "$LOG_DIR" "$ROOT"
chmod 700 "$SANDBOX" "$WS" "$HOME_DIR" "$LOG_DIR" "$ROOT"

SERVER_PID=""

export HOME="$HOME_DIR"
export P4USER=admin
export P4CLIENT=restore-drill
export P4CONFIG="$HOME_DIR/p4config-none"
export P4ENVIRO="$HOME_DIR/enviro"
export P4TICKETS="$HOME_DIR/tickets"
export P4PORT="127.0.0.1:$PORT"

start_server() {
    local root=$1 port=$2 logfile=$3
    FORCECRAFT_ROOT="$root" FORCECRAFT_PORT="$port" FORCECRAFT_SUPERUSER=admin \
        "$SERVER_BIN" >"$logfile" 2>&1 &
    SERVER_PID=$!
}

stop_server() {
    local pid=${SERVER_PID:-}
    [[ -n $pid ]] || return 0
    kill -0 "$pid" 2>/dev/null || { SERVER_PID=""; return 0; }
    kill -TERM "$pid" 2>/dev/null || true
    local i
    for i in $(seq 1 200); do
        kill -0 "$pid" 2>/dev/null || break
        sleep 0.05
    done
    if kill -0 "$pid" 2>/dev/null; then
        kill -KILL "$pid" 2>/dev/null || true
    fi
    wait "$pid" 2>/dev/null || true
    SERVER_PID=""
}

# wait_ready PORT: a successful fcc info is the readiness signal. The whole loop
# is bounded by TIMEOUT and every client probe has its own timeout.
wait_ready() {
    local port=$1
    local t0 t1
    t0=$(date +%s%N)
    while :; do
        if timeout "$TIMEOUT" env P4PORT="127.0.0.1:$port" "$FCC" info >/dev/null 2>&1; then
            return 0
        fi
        t1=$(date +%s%N)
        if (( (t1 - t0) / 1000000 >= TIMEOUT * 1000 )); then
            return 1
        fi
        sleep 0.1
    done
}

# expect_start_failure ROOT PORT LABEL: the server must either exit non-zero or
# never answer a client within TIMEOUT. A listening process that answers fails
# the drill.
expect_start_failure() {
    local root=$1 port=$2 label=$3
    start_server "$root" "$port" "$LOG_DIR/$label-server.log"
    local deadline=$(( SECONDS + TIMEOUT ))
    local ready=0 alive=1 rc=0
    while (( SECONDS < deadline )); do
        if ! kill -0 "$SERVER_PID" 2>/dev/null; then
            wait "$SERVER_PID" 2>/dev/null || rc=$?
            SERVER_PID=""
            alive=0
            break
        fi
        if timeout "$TIMEOUT" env P4PORT="127.0.0.1:$port" "$FCC" info >/dev/null 2>&1; then
            ready=1
            break
        fi
        sleep 0.1
    done
    if [[ $ready -eq 1 ]]; then
        stop_server
        fail "$label: server answered requests from a corrupt root"
    fi
    if [[ $alive -eq 1 ]]; then
        stop_server
        fail "$label: server did not exit within ${TIMEOUT}s"
    fi
    [[ $rc -ne 0 ]] || fail "$label: server exited successfully from a corrupt root"
    log "restore-drill: $label: server refused to start (exit $rc, expected)"
}

# run_cmd OUTFILE COMMAND...: run one external command under a hard timeout.
# The caller inspects the return status; output goes to OUTFILE and .err.
run_cmd() {
    local outfile=$1
    shift
    local rc=0
    timeout "$TIMEOUT" "$@" >"$outfile" 2>"$outfile.err" || rc=$?
    return "$rc"
}

# expect_verify_failure LABEL BUNDLE: verification must exit non-zero and say
# FAILED. A usage/environment exit is still non-zero but is not a verified
# corrupt-bundle failure, so require the FAILED marker too.
expect_verify_failure() {
    local label=$1 bundle=$2
    local out=$LOG_DIR/verify-$label.out rc=0
    timeout "$TIMEOUT" "$VERIFY_SCRIPT" -q "$bundle" >"$out" 2>&1 || rc=$?
    [[ $rc -ne 0 ]] || fail "$label: verify-backup accepted a corrupt bundle"
    [[ $rc -ne 124 ]] || fail "$label: verify-backup timed out"
    grep -q 'FAILED' "$out" || {
        cat "$out" >&2
        fail "$label: verify-backup exited $rc without a FAILED report"
    }
    log "restore-drill: $label: verify-backup rejected the bundle (exit $rc, expected)"
}

cleanup() {
    local rc=$?
    trap - EXIT INT TERM
    stop_server
    if [[ $KEEP -eq 0 ]]; then
        rm -rf "$SANDBOX"
    else
        log "restore-drill: kept sandbox: $SANDBOX"
    fi
    exit "$rc"
}
trap cleanup EXIT INT TERM

# ---------------------------------------------------------------------------
# 1. seed a real submitted file and checkpoint it
# ---------------------------------------------------------------------------

log "restore-drill: sandbox $SANDBOX"
log "restore-drill: seed root $ROOT port $PORT"

start_server "$ROOT" "$PORT" "$LOG_DIR/seed-server.log"
wait_ready "$PORT" || fail "seed server did not become ready within ${TIMEOUT}s"

cd "$WS" || fail "could not enter workspace $WS"
run_cmd "$LOG_DIR/client.spec" "$FCC" client -o \
    || fail "fcc client -o failed (see $LOG_DIR/client.spec.err)"
timeout "$TIMEOUT" "$FCC" client -i <"$LOG_DIR/client.spec" \
    >"$LOG_DIR/client-i.out" 2>"$LOG_DIR/client-i.err" \
    || fail "fcc client -i failed (see $LOG_DIR/client-i.err)"

printf 'forcecraft restore drill seed\n' > "$WS/seed.txt"
run_cmd "$LOG_DIR/add.out" "$FCC" add seed.txt \
    || fail "fcc add failed (rc=$?, see $LOG_DIR/add.out.err)"
run_cmd "$LOG_DIR/submit.out" "$FCC" submit -d "restore drill seed" \
    || fail "fcc submit failed (rc=$?, see $LOG_DIR/submit.out.err)"
sleep 0.3

run_cmd "$LOG_DIR/seed-files.out" "$FCC" files '//depot/seed.txt' \
    || fail "seed files check failed (see $LOG_DIR/seed-files.out.err)"
seed_lines=$(wc -l <"$LOG_DIR/seed-files.out" | tr -d ' ')
[[ $seed_lines -eq 1 ]] || fail "seed files check returned $seed_lines line(s), expected 1"

timeout "$TIMEOUT" "$FCC" admin checkpoint >"$LOG_DIR/checkpoint.out" 2>"$LOG_DIR/checkpoint.err" \
    || fail "fcc admin checkpoint failed (see $LOG_DIR/checkpoint.err)"

CKPT_DB=$(find "$ROOT" -maxdepth 1 -type f -name 'checkpoint.*.db' -printf '%p\n' 2>/dev/null \
    | sort -V | tail -n1 || true)
[[ -n $CKPT_DB ]] || fail "admin checkpoint did not create checkpoint.N.db in $ROOT"
CKPT_NAME=$(basename "$CKPT_DB" .db)
[[ -f "$ROOT/$CKPT_NAME.blobs" ]] || fail "admin checkpoint did not create $CKPT_NAME.blobs"
log "restore-drill: checkpoint $CKPT_NAME"

stop_server

# ---------------------------------------------------------------------------
# 2. build and verify the bundle through the repository backup path
# ---------------------------------------------------------------------------

log "restore-drill: backup $BUNDLE"
timeout "$TIMEOUT" "$BACKUP_SCRIPT" --root "$ROOT" --dest "$BUNDLE" --checkpoint "$CKPT_NAME" \
    >"$LOG_DIR/backup.out" 2>"$LOG_DIR/backup.err" \
    || fail "backup-server.sh failed (see $LOG_DIR/backup.err)"
cat "$LOG_DIR/backup.out" >&2
[[ -s $BUNDLE/metadata.db ]] || fail "bundle has no metadata.db: $BUNDLE"
[[ -s $BUNDLE/blobs.manifest ]] || fail "bundle has no blobs.manifest: $BUNDLE"
[[ -d $BUNDLE/blobs ]] || fail "bundle has no blobs directory: $BUNDLE"

log "restore-drill: verify $BUNDLE"
timeout "$TIMEOUT" "$VERIFY_SCRIPT" "$BUNDLE" >"$LOG_DIR/verify-good.out" 2>&1 \
    || { cat "$LOG_DIR/verify-good.out" >&2; fail "verify-backup.sh rejected the good bundle"; }
cat "$LOG_DIR/verify-good.out" >&2

# ---------------------------------------------------------------------------
# 3. restore to a fresh root and serve the seed
# ---------------------------------------------------------------------------

mkdir -p "$RESTORE_ROOT"
chmod 700 "$RESTORE_ROOT"
timeout "$TIMEOUT" cp -a "$BUNDLE/." "$RESTORE_ROOT/" \
    || fail "could not copy the bundle into the restore root"
[[ -s $RESTORE_ROOT/metadata.db ]] || fail "restore root has no metadata.db"

RESTORE_PORT=$(free_port) || fail "could not choose a free restore port"
log "restore-drill: restored root $RESTORE_ROOT port $RESTORE_PORT"
start_server "$RESTORE_ROOT" "$RESTORE_PORT" "$LOG_DIR/restore-server.log"
wait_ready "$RESTORE_PORT" || fail "restored server did not become ready within ${TIMEOUT}s"
export P4PORT="127.0.0.1:$RESTORE_PORT"

run_cmd "$LOG_DIR/restore-files.out" "$FCC" files -m 1 '//depot/...' \
    || fail "restored files -m 1 failed (see $LOG_DIR/restore-files.out.err)"
restore_lines=$(wc -l <"$LOG_DIR/restore-files.out" | tr -d ' ')
[[ $restore_lines -eq 1 ]] || fail "restored files -m 1 returned $restore_lines line(s), expected 1"
grep -q '//depot/seed.txt' "$LOG_DIR/restore-files.out" \
    || fail "restored files -m 1 did not list //depot/seed.txt"

run_cmd "$LOG_DIR/restore-fstat.out" "$FCC" fstat '//depot/seed.txt' \
    || fail "restored fstat failed (see $LOG_DIR/restore-fstat.out.err)"
grep -q 'depotFile //depot/seed.txt' "$LOG_DIR/restore-fstat.out" \
    || fail "restored fstat did not report //depot/seed.txt"
grep -q 'headRev 1' "$LOG_DIR/restore-fstat.out" \
    || fail "restored fstat did not report headRev 1"

run_cmd "$LOG_DIR/restore-print.out" "$FCC" print -q '//depot/seed.txt' \
    || fail "restored print failed (see $LOG_DIR/restore-print.out.err)"
cmp -s "$LOG_DIR/restore-print.out" "$WS/seed.txt" \
    || fail "restored print content does not match the submitted seed"

timeout "$TIMEOUT" "$FCC" admin verifyblobs >"$LOG_DIR/restore-verifyblobs.out" 2>&1 \
    || fail "restored admin verifyblobs failed (see $LOG_DIR/restore-verifyblobs.out)"
grep -q '0 missing, 0 corrupt' "$LOG_DIR/restore-verifyblobs.out" \
    || fail "restored admin verifyblobs did not report 0 missing, 0 corrupt"
cat "$LOG_DIR/restore-verifyblobs.out" >&2

log "restore-drill: restored files/fstat/print match the seed"
stop_server

# ---------------------------------------------------------------------------
# 4. damaged copies must fail verification or startup
# ---------------------------------------------------------------------------

BLOB=$(find "$BUNDLE/blobs" -type f -print -quit)
[[ -n $BLOB ]] || fail "bundle has no blob to corrupt"
BLOB_REL=${BLOB#"$BUNDLE/"}

BAD_MISSING=$SANDBOX/corrupt-missing-blob
cp -a "$BUNDLE" "$BAD_MISSING"
rm -f "$BAD_MISSING/$BLOB_REL"
expect_verify_failure "missing-blob" "$BAD_MISSING"

BAD_TRUNCATED=$SANDBOX/corrupt-truncated-blob
cp -a "$BUNDLE" "$BAD_TRUNCATED"
: >"$BAD_TRUNCATED/$BLOB_REL"
expect_verify_failure "truncated-blob" "$BAD_TRUNCATED"

BAD_MANIFEST=$SANDBOX/corrupt-missing-manifest
cp -a "$BUNDLE" "$BAD_MANIFEST"
rm -f "$BAD_MANIFEST/blobs.manifest"
expect_verify_failure "missing-manifest" "$BAD_MANIFEST"

BAD_DB=$SANDBOX/corrupt-metadata
cp -a "$BUNDLE" "$BAD_DB"
printf 'not a sqlite database\n' >"$BAD_DB/metadata.db"
expect_verify_failure "corrupt-metadata" "$BAD_DB"

BAD_DB_ROOT=$SANDBOX/corrupt-metadata-root
mkdir -p "$BAD_DB_ROOT"
chmod 700 "$BAD_DB_ROOT"
cp -a "$BAD_DB/." "$BAD_DB_ROOT/"
BAD_DB_PORT=$(free_port) || fail "could not choose a corrupt-root port"
expect_start_failure "$BAD_DB_ROOT" "$BAD_DB_PORT" "corrupt-metadata"

# ---------------------------------------------------------------------------
# 5. done
# ---------------------------------------------------------------------------

log "restore-drill: PASS: good bundle restored and served; corrupt bundles rejected"
if [[ $KEEP -eq 1 ]]; then
    log "restore-drill: artifacts under $SANDBOX"
fi
exit 0
