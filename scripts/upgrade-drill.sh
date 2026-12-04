#!/usr/bin/env bash
#
# ForceCraft installer upgrade and rollback drill.
#
# Proves the documented upgrade/rollback procedure on a disposable install
# layout: seed a server, checkpoint and build a verified backup bundle, save the
# pre-upgrade binary/config/root, stage and install a replacement binary and
# configuration, start the upgraded server and verify the data, then restore the
# saved binary/config/root and verify that the pre-upgrade state is served
# again. A file submitted while upgraded must disappear after the rollback.
#
# This drill never builds anything, never calls systemd or any service manager,
# never writes outside its sandbox, and never touches /etc, /var or /usr. It
# mirrors the layout used by scripts/install-server-linux.sh and runs that
# installer with --dry-run first to check the derived paths.
#
# When no second build is supplied, the staged "new" binary is a copy of the
# same binary. In that case the drill proves the replacement, start, verify and
# rollback procedure, not a version or metadata-schema upgrade. Pass
# --new-binary to exercise a real second build; the saved pre-upgrade root is
# still restored with the old binary, as the runbook requires.
#
# Usage:
#   scripts/upgrade-drill.sh [--timeout SECS] [--new-binary PATH] [--keep]
#   scripts/upgrade-drill.sh --help
#
# Environment:
#   SERVER_BIN  server binary for the pre-upgrade install
#               (default: <repo>/target/release/forcecraft)
#   FCC         clean-room client (default: <repo>/target/release/fcc)
#
# Exit status is non-zero if the upgraded server cannot serve the seed, the
# rollback does not restore the pre-upgrade state, or the backup bundle fails
# verification.

set -euo pipefail

SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT=$(cd "$SCRIPT_DIR/.." && pwd)

SERVER_BIN=${SERVER_BIN:-$REPO_ROOT/target/release/forcecraft}
FCC=${FCC:-$REPO_ROOT/target/release/fcc}
BACKUP_SCRIPT=$SCRIPT_DIR/backup-server.sh
VERIFY_SCRIPT=$SCRIPT_DIR/verify-backup.sh
INSTALLER=$SCRIPT_DIR/install-server-linux.sh

TIMEOUT=120
PORT=""
KEEP=0
NEW_BIN=""

usage() {
    cat <<'EOF'
ForceCraft installer upgrade and rollback drill.

Options:
  --timeout SECS     per-command timeout in seconds (default: 120)
  --new-binary PATH  binary to stage as the upgraded release
                     (default: the same binary as the pre-upgrade install)
  --keep             keep the sandbox, bundle and logs after a successful run
  -h, --help         show this help and exit

Environment:
  SERVER_BIN         server binary for the pre-upgrade install
                     (default: <repo>/target/release/forcecraft)
  FCC                clean-room client (default: <repo>/target/release/fcc)

The drill creates a sandbox with the same bin/config/root layout the Linux
installer uses. It seeds one submitted file, takes an `admin checkpoint`, builds
a bundle with scripts/backup-server.sh and verifies it with
scripts/verify-backup.sh. It then copies the pre-upgrade binary, environment
file and state root aside, stages and installs a replacement binary and
configuration, starts the server and verifies files/fstat/print plus
`admin verifyblobs`, and submits one more file. Finally it restores the saved
binary, configuration and root, starts the server and verifies that the seed is
back and the upgraded-only file is gone.

No systemd unit, service account, system directory or live root is touched.
Everything runs on loopback inside a fresh mktemp sandbox. Without
--new-binary the replacement is byte-identical to the original, so the run
proves the procedure and rollback pairing, not a schema upgrade.

The sandbox is removed after a successful run unless --keep is given. A failed
run leaves it in place and prints the path for inspection.
EOF
}

log() { printf '%s\n' "$*" >&2; }
die() { log "upgrade-drill: error: $*"; exit 2; }
fail() { log "upgrade-drill: FAIL: $*"; exit 1; }

while [[ $# -gt 0 ]]; do
    case "$1" in
        --timeout) [[ $# -ge 2 ]] || die "--timeout needs a value"; TIMEOUT=$2; shift 2 ;;
        --new-binary) [[ $# -ge 2 ]] || die "--new-binary needs a value"; NEW_BIN=$2; shift 2 ;;
        --keep) KEEP=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) die "unknown option: $1 (try --help)" ;;
    esac
done

[[ $TIMEOUT =~ ^[0-9]+$ ]] && (( TIMEOUT > 0 )) || die "--timeout must be a positive integer"

[[ -x $SERVER_BIN ]] || die "server binary not found or not executable: $SERVER_BIN
  build it with: cargo build --release -p forcecraft --bins
  (this drill never builds; set SERVER_BIN to an existing binary)"
[[ -x $FCC ]] || die "client binary not found or not executable: $FCC
  build it with: cargo build --release -p forcecraft-client
  (this drill never builds; set FCC to an existing binary)"
[[ -n $NEW_BIN ]] || NEW_BIN=$SERVER_BIN
[[ -x $NEW_BIN ]] || die "new binary not found or not executable: $NEW_BIN"
[[ -x $BACKUP_SCRIPT ]] || die "backup script not executable: $BACKUP_SCRIPT"
[[ -x $VERIFY_SCRIPT ]] || die "verify script not executable: $VERIFY_SCRIPT"
[[ -x $INSTALLER ]] || die "installer not executable: $INSTALLER"
for tool in timeout python3 cmp sha256sum install find; do
    command -v "$tool" >/dev/null 2>&1 || die "the '$tool' command is required"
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

if [[ -z $PORT ]]; then
    PORT=$(free_port) || die "could not choose a free port"
fi

# Default to the approved /tmp/opencode area when it exists.
TMP_PARENT=${TMPDIR:-/tmp/opencode}
[[ -d $TMP_PARENT && -w $TMP_PARENT ]] || TMP_PARENT=${TMPDIR:-/tmp}
SANDBOX=$(mktemp -d "$TMP_PARENT/forcecraft-upgrade-XXXXXX") || die "could not create sandbox"

PREFIX=$SANDBOX/prefix
CONFIG_DIR=$SANDBOX/etc/forcecraft
DATA_ROOT=$SANDBOX/var/lib/forcecraft
CONFIG=$CONFIG_DIR/forcecraft.env
INSTALL_BIN=$PREFIX/bin/forcecraft
STAGE=$SANDBOX/stage
SAVED=$SANDBOX/before-upgrade
SAVED_BIN=$SAVED/forcecraft
SAVED_CONFIG=$SAVED/forcecraft.env
SAVED_ROOT=$SAVED/root
FAILED_ROOT=$SANDBOX/failed-upgrade/root
BUNDLE=$SANDBOX/bundle
WS=$SANDBOX/ws
HOME_DIR=$SANDBOX/home
LOG_DIR=$SANDBOX/logs

mkdir -p "$PREFIX/bin" "$CONFIG_DIR" "$DATA_ROOT" "$STAGE" "$SAVED_ROOT" \
    "$(dirname "$FAILED_ROOT")" "$WS" "$HOME_DIR" "$LOG_DIR"
chmod 700 "$SANDBOX" "$CONFIG_DIR" "$DATA_ROOT" "$STAGE" "$SAVED" "$SAVED_ROOT" \
    "$WS" "$HOME_DIR" "$LOG_DIR"

SERVER_PID=""

export HOME="$HOME_DIR"
export P4USER=admin
export P4CLIENT=upgrade-drill
export P4CONFIG="$HOME_DIR/p4config-none"
export P4ENVIRO="$HOME_DIR/enviro"
export P4TICKETS="$HOME_DIR/tickets"
export P4PORT="127.0.0.1:$PORT"

# write_config MARKER: mirror the installer's environment file with an
# observable server-address marker so a replacement is provable from fcc info.
write_config() {
    local marker=$1
    cat >"$CONFIG" <<EOF
# ForceCraft server environment written by the upgrade drill.
# The layout mirrors install-server-linux.sh; this sandbox is disposable.
FORCECRAFT_PORT=$PORT
FORCECRAFT_BIND=127.0.0.1
FORCECRAFT_ROOT=$DATA_ROOT
FORCECRAFT_SUPERUSER=admin
FORCECRAFT_ADVERTISE_ADDR=$marker
EOF
    chmod 600 "$CONFIG"
}

start_server() {
    local logfile=$1
    (
        set -a
        # shellcheck disable=SC1090
        . "$CONFIG"
        set +a
        exec "$INSTALL_BIN"
    ) >"$logfile" 2>&1 &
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

# wait_ready: a successful fcc info is the readiness signal.
wait_ready() {
    local t0 t1
    t0=$(date +%s%N)
    while :; do
        if timeout "$TIMEOUT" "$FCC" info >/dev/null 2>&1; then
            return 0
        fi
        t1=$(date +%s%N)
        if (( (t1 - t0) / 1000000 >= TIMEOUT * 1000 )); then
            return 1
        fi
        sleep 0.1
    done
}

# run_cmd OUTFILE COMMAND...: run one external command under a hard timeout.
run_cmd() {
    local outfile=$1
    shift
    local rc=0
    timeout "$TIMEOUT" "$@" >"$outfile" 2>"$outfile.err" || rc=$?
    return "$rc"
}

install_binary() {
    local src=$1
    install -m 0755 "$src" "$INSTALL_BIN.new" \
        || fail "could not stage $src at $INSTALL_BIN.new"
    mv -f "$INSTALL_BIN.new" "$INSTALL_BIN" \
        || fail "could not replace $INSTALL_BIN"
}

check_info_address() {
    local marker=$1
    local label=$2
    local out=$LOG_DIR/info-$label.out
    run_cmd "$out" "$FCC" info || fail "$label: fcc info failed (see $out.err)"
    grep -Fq "Server address: $marker" "$out" \
        || fail "$label: server did not report the configuration marker '$marker' (see $out)"
}

check_server_exe() {
    local label=$1 want exe
    want=$(readlink -f "$INSTALL_BIN" 2>/dev/null || true)
    exe=$(readlink -f "/proc/$SERVER_PID/exe" 2>/dev/null || true)
    if [[ -n $exe && -n $want && $exe != "$want" ]]; then
        fail "$label: running process is $exe, expected $want"
    fi
    if [[ -n $exe ]]; then
        log "upgrade-drill: $label: process image $exe"
    else
        log "upgrade-drill: $label: /proc/$SERVER_PID/exe unavailable; skipped image check"
    fi
}

check_seed_reads() {
    local label=$1
    local out=$LOG_DIR/fstat-$label.out
    local print=$LOG_DIR/print-$label.out
    run_cmd "$out" "$FCC" fstat '//depot/seed.txt' \
        || fail "$label: fstat failed (see $out.err)"
    grep -q 'depotFile //depot/seed.txt' "$out" \
        || fail "$label: fstat did not report //depot/seed.txt"
    grep -q 'headRev 1' "$out" \
        || fail "$label: fstat did not report headRev 1"
    run_cmd "$print" "$FCC" print -q '//depot/seed.txt' \
        || fail "$label: print failed (see $print.err)"
    cmp -s "$print" "$WS/seed.txt" \
        || fail "$label: printed seed content does not match the submitted file"
}

check_verifyblobs() {
    local label=$1
    local out=$LOG_DIR/verifyblobs-$label.out
    run_cmd "$out" "$FCC" admin verifyblobs \
        || fail "$label: admin verifyblobs failed (see $out.err)"
    grep -q '0 missing, 0 corrupt' "$out" \
        || fail "$label: admin verifyblobs did not report 0 missing, 0 corrupt"
}

cleanup() {
    local rc=$?
    trap - EXIT INT TERM
    stop_server
    if [[ $rc -eq 0 && $KEEP -eq 0 ]]; then
        rm -rf "$SANDBOX"
    else
        log "upgrade-drill: kept sandbox: $SANDBOX"
    fi
    exit "$rc"
}
trap cleanup EXIT INT TERM

# ---------------------------------------------------------------------------
# 1. check the installer would target the sandbox, then seed the install
# ---------------------------------------------------------------------------

log "upgrade-drill: sandbox $SANDBOX"
log "upgrade-drill: install layout bin=$INSTALL_BIN config=$CONFIG root=$DATA_ROOT"

run_cmd "$LOG_DIR/installer-plan.out" "$INSTALLER" --dry-run \
    --source "$SERVER_BIN" --prefix "$PREFIX" --data-dir "$DATA_ROOT" \
    --config-dir "$CONFIG_DIR" --port "$PORT" --bind 127.0.0.1 \
    --superuser admin --no-enable \
    || fail "install-server-linux.sh --dry-run failed (see $LOG_DIR/installer-plan.out.err)"
grep -Fq "$INSTALL_BIN" "$LOG_DIR/installer-plan.out" \
    || fail "installer plan did not name the sandbox binary path"
grep -Fq "$CONFIG" "$LOG_DIR/installer-plan.out" \
    || fail "installer plan did not name the sandbox environment file"
log "upgrade-drill: installer dry run targets the sandbox paths"

install_binary "$SERVER_BIN"
BEFORE_BIN_SHA=$(sha256sum "$INSTALL_BIN" | awk '{print $1}')
write_config "forcecraft-before-upgrade"
BEFORE_CONFIG_SHA=$(sha256sum "$CONFIG" | awk '{print $1}')

log "upgrade-drill: seed server on port $PORT (before sha256 $BEFORE_BIN_SHA)"
start_server "$LOG_DIR/seed-server.log"
wait_ready || fail "seed server did not become ready within ${TIMEOUT}s"
check_info_address "forcecraft-before-upgrade" "seed"

cd "$WS" || fail "could not enter workspace $WS"
run_cmd "$LOG_DIR/client.spec" "$FCC" client -o \
    || fail "fcc client -o failed (see $LOG_DIR/client.spec.err)"
timeout "$TIMEOUT" "$FCC" client -i <"$LOG_DIR/client.spec" \
    >"$LOG_DIR/client-i.out" 2>"$LOG_DIR/client-i.err" \
    || fail "fcc client -i failed (see $LOG_DIR/client-i.err)"

printf 'forcecraft upgrade drill seed\n' >"$WS/seed.txt"
run_cmd "$LOG_DIR/add-seed.out" "$FCC" add seed.txt \
    || fail "fcc add seed.txt failed (see $LOG_DIR/add-seed.out.err)"
run_cmd "$LOG_DIR/submit-seed.out" "$FCC" submit -d "upgrade drill seed" \
    || fail "fcc submit seed failed (see $LOG_DIR/submit-seed.out.err)"
sleep 0.3

run_cmd "$LOG_DIR/seed-files.out" "$FCC" files '//depot/...' \
    || fail "seed files check failed (see $LOG_DIR/seed-files.out.err)"
seed_lines=$(wc -l <"$LOG_DIR/seed-files.out" | tr -d ' ')
[[ $seed_lines -eq 1 ]] || fail "seed files check returned $seed_lines line(s), expected 1"
grep -q '//depot/seed.txt' "$LOG_DIR/seed-files.out" \
    || fail "seed files check did not list //depot/seed.txt"

timeout "$TIMEOUT" "$FCC" admin checkpoint >"$LOG_DIR/checkpoint.out" 2>"$LOG_DIR/checkpoint.err" \
    || fail "fcc admin checkpoint failed (see $LOG_DIR/checkpoint.err)"

CKPT_DB=$(find "$DATA_ROOT" -maxdepth 1 -type f -name 'checkpoint.*.db' -printf '%p\n' 2>/dev/null \
    | sort -V | tail -n1 || true)
[[ -n $CKPT_DB ]] || fail "admin checkpoint did not create checkpoint.N.db in $DATA_ROOT"
CKPT_NAME=$(basename "$CKPT_DB" .db)
[[ -f "$DATA_ROOT/$CKPT_NAME.blobs" ]] || fail "admin checkpoint did not create $CKPT_NAME.blobs"
log "upgrade-drill: checkpoint $CKPT_NAME"

stop_server

# ---------------------------------------------------------------------------
# 2. backup + verify, then save the pre-upgrade rollback set
# ---------------------------------------------------------------------------

log "upgrade-drill: backup $BUNDLE"
timeout "$TIMEOUT" "$BACKUP_SCRIPT" --root "$DATA_ROOT" --dest "$BUNDLE" --checkpoint "$CKPT_NAME" \
    >"$LOG_DIR/backup.out" 2>"$LOG_DIR/backup.err" \
    || fail "backup-server.sh failed (see $LOG_DIR/backup.err)"
cat "$LOG_DIR/backup.out" >&2

log "upgrade-drill: verify $BUNDLE"
timeout "$TIMEOUT" "$VERIFY_SCRIPT" "$BUNDLE" >"$LOG_DIR/verify-good.out" 2>&1 \
    || { cat "$LOG_DIR/verify-good.out" >&2; fail "verify-backup.sh rejected the good bundle"; }
cat "$LOG_DIR/verify-good.out" >&2

cp -a "$INSTALL_BIN" "$SAVED_BIN" || fail "could not save the pre-upgrade binary"
cp -a "$CONFIG" "$SAVED_CONFIG" || fail "could not save the pre-upgrade environment"
cp -a "$DATA_ROOT/." "$SAVED_ROOT/" || fail "could not save the pre-upgrade root"
chmod 700 "$SAVED" "$SAVED_ROOT"
[[ $(sha256sum "$SAVED_BIN" | awk '{print $1}') == "$BEFORE_BIN_SHA" ]] \
    || fail "saved binary checksum does not match the installed binary"
[[ $(sha256sum "$SAVED_CONFIG" | awk '{print $1}') == "$BEFORE_CONFIG_SHA" ]] \
    || fail "saved environment checksum does not match the installed environment"
log "upgrade-drill: saved pre-upgrade binary, environment and root in $SAVED"

# ---------------------------------------------------------------------------
# 3. stage and install the replacement, start and verify
# ---------------------------------------------------------------------------

STAGED_BIN=$STAGE/forcecraft-after-upgrade
cp -a "$NEW_BIN" "$STAGED_BIN" || fail "could not stage the new binary"
NEW_SHA=$(sha256sum "$STAGED_BIN" | awk '{print $1}')
log "upgrade-drill: staged new binary $STAGED_BIN (sha256 $NEW_SHA)"
if [[ $NEW_SHA == "$BEFORE_BIN_SHA" ]]; then
    log "upgrade-drill: note: new binary is byte-identical to the old one; this proves the procedure, not a schema upgrade"
else
    log "upgrade-drill: note: new binary differs from the old one; exercising a real version replacement"
fi

install_binary "$STAGED_BIN"
INSTALLED_SHA=$(sha256sum "$INSTALL_BIN" | awk '{print $1}')
[[ $INSTALLED_SHA == "$NEW_SHA" ]] \
    || fail "installed binary checksum $INSTALLED_SHA does not match the staged binary"
write_config "forcecraft-after-upgrade"
UPGRADED_CONFIG_SHA=$(sha256sum "$CONFIG" | awk '{print $1}')
[[ $UPGRADED_CONFIG_SHA != "$BEFORE_CONFIG_SHA" ]] \
    || fail "upgraded environment did not change"

log "upgrade-drill: start upgraded server"
start_server "$LOG_DIR/upgraded-server.log"
wait_ready || fail "upgraded server did not become ready within ${TIMEOUT}s"
check_server_exe "upgraded"
check_info_address "forcecraft-after-upgrade" "upgraded"

run_cmd "$LOG_DIR/upgraded-files.out" "$FCC" files '//depot/...' \
    || fail "upgraded files check failed (see $LOG_DIR/upgraded-files.out.err)"
upgraded_lines=$(wc -l <"$LOG_DIR/upgraded-files.out" | tr -d ' ')
[[ $upgraded_lines -eq 1 ]] || fail "upgraded files check returned $upgraded_lines line(s), expected the seed only"
grep -q '//depot/seed.txt' "$LOG_DIR/upgraded-files.out" \
    || fail "upgraded server did not list the pre-upgrade seed"
check_seed_reads "upgraded"

# A write through the upgraded server proves the upgraded root is live.
printf 'forcecraft upgrade drill post-upgrade\n' >"$WS/upgrade.txt"
run_cmd "$LOG_DIR/add-upgrade.out" "$FCC" add upgrade.txt \
    || fail "upgraded fcc add upgrade.txt failed (see $LOG_DIR/add-upgrade.out.err)"
run_cmd "$LOG_DIR/submit-upgrade.out" "$FCC" submit -d "upgrade drill post-upgrade" \
    || fail "upgraded fcc submit failed (see $LOG_DIR/submit-upgrade.out.err)"
sleep 0.3

run_cmd "$LOG_DIR/upgraded-files2.out" "$FCC" files '//depot/...' \
    || fail "upgraded files check after submit failed (see $LOG_DIR/upgraded-files2.out.err)"
upgraded_lines=$(wc -l <"$LOG_DIR/upgraded-files2.out" | tr -d ' ')
[[ $upgraded_lines -eq 2 ]] || fail "upgraded files check after submit returned $upgraded_lines line(s), expected 2"
grep -q '//depot/seed.txt' "$LOG_DIR/upgraded-files2.out" \
    || fail "upgraded server lost //depot/seed.txt after the new submit"
grep -q '//depot/upgrade.txt' "$LOG_DIR/upgraded-files2.out" \
    || fail "upgraded server did not list //depot/upgrade.txt"
check_verifyblobs "upgraded"
log "upgrade-drill: upgraded server serves the old seed and a new submit"
stop_server

# ---------------------------------------------------------------------------
# 4. roll back to the saved binary/config/root and verify
# ---------------------------------------------------------------------------

log "upgrade-drill: roll back binary, environment and root"
install_binary "$SAVED_BIN"
ROLLED_BIN_SHA=$(sha256sum "$INSTALL_BIN" | awk '{print $1}')
[[ $ROLLED_BIN_SHA == "$BEFORE_BIN_SHA" ]] \
    || fail "rolled-back binary checksum $ROLLED_BIN_SHA does not match the pre-upgrade binary"

rm -f "$CONFIG"
cp -a "$SAVED_CONFIG" "$CONFIG" || fail "could not restore the pre-upgrade environment"
ROLLED_CONFIG_SHA=$(sha256sum "$CONFIG" | awk '{print $1}')
[[ $ROLLED_CONFIG_SHA == "$BEFORE_CONFIG_SHA" ]] \
    || fail "rolled-back environment checksum does not match the pre-upgrade environment"

rm -rf "$FAILED_ROOT"
mkdir -p "$(dirname "$FAILED_ROOT")"
mv "$DATA_ROOT" "$FAILED_ROOT" || fail "could not move the upgraded root aside"
mkdir -p "$DATA_ROOT"
chmod 700 "$DATA_ROOT"
cp -a "$SAVED_ROOT/." "$DATA_ROOT/" || fail "could not restore the pre-upgrade root"
chmod 700 "$DATA_ROOT"

log "upgrade-drill: start rolled-back server"
start_server "$LOG_DIR/rolled-back-server.log"
wait_ready || fail "rolled-back server did not become ready within ${TIMEOUT}s"
check_server_exe "rolled-back"
check_info_address "forcecraft-before-upgrade" "rolled-back"

run_cmd "$LOG_DIR/rolled-back-files.out" "$FCC" files '//depot/...' \
    || fail "rolled-back files check failed (see $LOG_DIR/rolled-back-files.out.err)"
rolled_lines=$(wc -l <"$LOG_DIR/rolled-back-files.out" | tr -d ' ')
[[ $rolled_lines -eq 1 ]] || fail "rolled-back files check returned $rolled_lines line(s), expected the seed only"
grep -q '//depot/seed.txt' "$LOG_DIR/rolled-back-files.out" \
    || fail "rolled-back server did not list //depot/seed.txt"
if grep -q '//depot/upgrade.txt' "$LOG_DIR/rolled-back-files.out"; then
    fail "rolled-back server still lists //depot/upgrade.txt from the upgraded root"
fi
check_seed_reads "rolled-back"
check_verifyblobs "rolled-back"
log "upgrade-drill: rollback discarded the post-upgrade submit and kept the seed"
stop_server

# The bundle is independent of the upgrade and must still verify.
timeout "$TIMEOUT" "$VERIFY_SCRIPT" -q "$BUNDLE" \
    || fail "verify-backup.sh rejected the bundle after the rollback"

# ---------------------------------------------------------------------------
# 5. done
# ---------------------------------------------------------------------------

log "upgrade-drill: PASS: upgrade served the seed and a new submit; rollback restored the pre-upgrade state"
if [[ $KEEP -eq 1 ]]; then
    log "upgrade-drill: artifacts under $SANDBOX"
fi
exit 0
