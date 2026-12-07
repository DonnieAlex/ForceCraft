#!/usr/bin/env bash
#
# ForceCraft large-metadata acceptance harness.
#
# Builds a throwaway server root, seeds a real submitted file through fcc, then
# replaces the metadata store with N synthetic file/revision rows cloned from
# that real template. It measures the restart and read paths that the metadata
# scale plan cares about, copies the root for a restore check, and removes the
# sandbox unless --keep is given.
#
# This harness never builds anything, never calls the parity suites, the GUI or
# CI, and never touches a service outside the temporary sandbox.
#
# Usage:
#   scripts/acceptance-1m.sh [--files N] [--port PORT] [--timeout SECS]
#                            [--root DIR] [--keep]
#   scripts/acceptance-1m.sh --help
#
# Environment:
#   SERVER_BIN  server binary (default: <repo>/target/release/forcecraft)
#   FCC         clean-room client (default: <repo>/target/release/fcc)
#
# Exit status is non-zero if any measured step fails.

set -uo pipefail

SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT=$(cd "$SCRIPT_DIR/.." && pwd)

SERVER_BIN=${SERVER_BIN:-$REPO_ROOT/target/release/forcecraft}
FCC=${FCC:-$REPO_ROOT/target/release/fcc}

FILES=1000000
BODY_BYTES=0
PORT=""
TIMEOUT=600
KEEP=0
FIRST_WRITE=0
EXPLICIT_ROOT=""

usage() {
    cat <<'EOF'
ForceCraft large-metadata acceptance harness.

Options:
  --files N        synthetic file/revision rows to seed (default: 1000000)
  --body-bytes N   give every synthetic row its own N-byte blob body
                   (default: 0, clone the single seed body)
  --port PORT      TCP port for the server (default: a free loopback port)
  --timeout SECS   per-command timeout in seconds (default: 600)
  --root DIR       use DIR as the server root; it must be absent or empty
                   (default: a fresh directory under a mktemp sandbox)
  --first-write    add and submit one file after the seeded reads and record
                   the server RSS/HWM before and after the first mutation
  --keep           keep the sandbox, logs and summary after the run
  -h, --help       show this help and exit

Environment:
  SERVER_BIN       server binary (default: <repo>/target/release/forcecraft)
  FCC              clean-room client (default: <repo>/target/release/fcc)

The default run writes only inside a mktemp sandbox. It does not build, does
not run the parity suites or the GUI, and does not contact the network.
EOF
}

log() { printf '%s\n' "$*" >&2; }
die() { log "acceptance-1m: error: $*"; exit 2; }

while [[ $# -gt 0 ]]; do
    case "$1" in
        --files) [[ $# -ge 2 ]] || die "--files needs a value"; FILES=$2; shift 2 ;;
        --body-bytes) [[ $# -ge 2 ]] || die "--body-bytes needs a value"; BODY_BYTES=$2; shift 2 ;;
        --port) [[ $# -ge 2 ]] || die "--port needs a value"; PORT=$2; shift 2 ;;
        --timeout) [[ $# -ge 2 ]] || die "--timeout needs a value"; TIMEOUT=$2; shift 2 ;;
        --root) [[ $# -ge 2 ]] || die "--root needs a value"; EXPLICIT_ROOT=$2; shift 2 ;;
        --first-write) FIRST_WRITE=1; shift ;;
        --keep) KEEP=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) die "unknown option: $1 (try --help)" ;;
    esac
done

[[ $FILES =~ ^[0-9]+$ ]] && (( FILES > 0 )) || die "--files must be a positive integer"
[[ $BODY_BYTES =~ ^[0-9]+$ ]] || die "--body-bytes must be a non-negative integer"
(( BODY_BYTES == 0 || BODY_BYTES <= 65536 )) || \
    die "--body-bytes must be 0 or at most 65536 (the small-body threshold)"
[[ $TIMEOUT =~ ^[0-9]+$ ]] && (( TIMEOUT > 0 )) || die "--timeout must be a positive integer"
if [[ -n $PORT ]]; then
    [[ $PORT =~ ^[0-9]+$ ]] && (( PORT > 0 && PORT < 65536 )) || die "--port must be 1-65535"
fi

[[ -x $SERVER_BIN ]] || die "server binary not found or not executable: $SERVER_BIN
  build it with: cargo build --release -p forcecraft --bins
  (this harness never builds; set SERVER_BIN to an existing binary)"
[[ -x $FCC ]] || die "client binary not found or not executable: $FCC
  build it with: cargo build --release -p forcecraft-client
  (this harness never builds; set FCC to an existing binary)"
command -v timeout >/dev/null 2>&1 || die "the 'timeout' command is required"
command -v python3 >/dev/null 2>&1 || die "python3 is required"
command -v sqlite3 >/dev/null 2>&1 || true

if [[ -z $PORT ]]; then
    PORT=$(python3 - <<'PY'
import socket
s = socket.socket()
s.bind(("127.0.0.1", 0))
print(s.getsockname()[1])
s.close()
PY
) || die "could not choose a free port"
fi

free_port() {
    python3 - <<'PY'
import socket
s = socket.socket()
s.bind(("127.0.0.1", 0))
print(s.getsockname()[1])
s.close()
PY
}

# Default to the approved /tmp/opencode area when it exists.
TMP_PARENT=${TMPDIR:-/tmp/opencode}
[[ -d $TMP_PARENT && -w $TMP_PARENT ]] || TMP_PARENT=${TMPDIR:-/tmp}
SANDBOX=$(mktemp -d "$TMP_PARENT/forcecraft-acceptance-XXXXXX") || die "could not create sandbox"
early_cleanup() {
    if [[ ${KEEP:-0} -eq 0 ]]; then
        rm -rf "$SANDBOX"
        if [[ -n ${EXPLICIT_ROOT:-} && ${ROOT_CREATED:-0} -eq 1 ]]; then
            rm -rf "$EXPLICIT_ROOT"
        fi
    fi
}
trap early_cleanup EXIT
WS=$SANDBOX/ws
HOME_DIR=$SANDBOX/home
LOG_DIR=$SANDBOX/logs
mkdir -p "$WS" "$HOME_DIR" "$LOG_DIR"
chmod 700 "$SANDBOX" "$WS" "$HOME_DIR" "$LOG_DIR"

SUMMARY_LOG=$SANDBOX/acceptance-summary.log
METRICS_FILE=$SANDBOX/metrics.tsv
: > "$METRICS_FILE"
: > "$SUMMARY_LOG"

ROOT_CREATED=0
if [[ -n $EXPLICIT_ROOT ]]; then
    if [[ -e $EXPLICIT_ROOT ]]; then
        [[ -d $EXPLICIT_ROOT ]] || die "explicit root is not a directory: $EXPLICIT_ROOT"
        [[ -z $(ls -A "$EXPLICIT_ROOT" 2>/dev/null) ]] || \
            die "refusing to use a non-empty explicit root: $EXPLICIT_ROOT"
    else
        mkdir -p "$EXPLICIT_ROOT" || die "could not create explicit root: $EXPLICIT_ROOT"
        ROOT_CREATED=1
    fi
    ROOT=$EXPLICIT_ROOT
else
    ROOT=$SANDBOX/root
    mkdir -p "$ROOT"
    ROOT_CREATED=1
fi
chmod 700 "$ROOT"

SERVER_PID=""
FAILED=0
SUMMARY_EMITTED=0
P4CLIENT_NAME=acceptance

export HOME="$HOME_DIR"
export P4USER=admin
export P4CLIENT="$P4CLIENT_NAME"
export P4CONFIG="$HOME_DIR/p4config-none"
export P4ENVIRO="$HOME_DIR/enviro"
export P4TICKETS="$HOME_DIR/tickets"
export P4PORT="127.0.0.1:$PORT"

# ---------------------------------------------------------------------------
# helpers
# ---------------------------------------------------------------------------

now_ns() { date +%s%N; }

elapsed_ms() { echo $(( ($2 - $1) / 1000000 )); }

proc_kb() {
    local pid=$1 key=$2
    [[ -r /proc/$pid/status ]] || { echo 0; return; }
    awk -v k="$key:" '$1 == k { print $2; exit }' "/proc/$pid/status" 2>/dev/null || echo 0
}

mib() {
    awk -v k="${1:-0}" 'BEGIN { printf "%.1f", k / 1024 }'
}

add_metric() {
    printf '%s\t%s\t%s\n' "$1" "$2" "$3" >> "$METRICS_FILE"
}

fail() {
    FAILED=$((FAILED + 1))
    log "acceptance-1m: FAIL: $*"
    add_metric "failure.$FAILED" "$*" "text"
}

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

# wait_ready PORT: run fcc info until the server answers or TIMEOUT expires.
# The listener binds before metadata load, so a successful command is the real
# readiness signal. Sets READY_MS.
wait_ready() {
    local port=$1
    local t0 t1
    t0=$(now_ns)
    while :; do
        if timeout "$TIMEOUT" env P4PORT="127.0.0.1:$port" "$FCC" info >/dev/null 2>&1; then
            t1=$(now_ns)
            READY_MS=$(elapsed_ms "$t0" "$t1")
            return 0
        fi
        t1=$(now_ns)
        if (( (t1 - t0) / 1000000 >= TIMEOUT * 1000 )); then
            READY_MS=$(elapsed_ms "$t0" "$t1")
            return 1
        fi
        sleep 0.1
    done
}

# run_measure OUTFILE COMMAND... : timed command with a hard timeout.
# Sets CMD_MS and CMD_RC.
run_measure() {
    local outfile=$1
    shift
    local t0 t1
    t0=$(now_ns)
    timeout "$TIMEOUT" "$@" >"$outfile" 2>"$outfile.err"
    CMD_RC=$?
    t1=$(now_ns)
    CMD_MS=$(elapsed_ms "$t0" "$t1")
}

line_count() {
    wc -l < "$1" 2>/dev/null | tr -d ' '
}

write_seed_script() {
    local script=$1
    cat > "$script" <<'PY'
import json
import sqlite3
import sys
import time

db_path, count_s, template, root, body_bytes_s = (
    sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5]
)
count = int(count_s)
body_bytes = int(body_bytes_s)

if body_bytes:
    import hashlib
    import pathlib

    blob_root = pathlib.Path(root) / "blobs"

    def small_body(index):
        seed = f"forcecraft small body {index}\n".encode()
        return (seed * (body_bytes // len(seed) + 1))[:body_bytes]

    def publish(index):
        body = small_body(index)
        content_id = hashlib.sha256(body).hexdigest()
        path = blob_root / content_id[:2] / content_id[2:4] / content_id
        if not path.exists():
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(body)
        return content_id, len(body), hashlib.md5(body).hexdigest().upper()

conn = sqlite3.connect(db_path, timeout=60)
conn.execute("PRAGMA journal_mode=WAL")
conn.execute("PRAGMA synchronous=OFF")

row = conn.execute("SELECT body FROM files WHERE depot = ?", (template,)).fetchone()
if row is None:
    sys.exit(f"template file row missing: {template}")
file_body = json.loads(row[0])
row = conn.execute(
    "SELECT body FROM revisions WHERE depot = ? ORDER BY rev LIMIT 1", (template,)
).fetchone()
if row is None:
    sys.exit(f"template revision row missing: {template}")
revision_body = json.loads(row[0])

file_columns = (
    "depot", "body", "head_rev", "head_type", "content_id", "content_size",
    "content_digest",
)
revision_columns = (
    "depot", "rev", "body", "change", "action", "content_id", "content_size",
    "content_digest",
)

def clone(index):
    depot = f"//depot/dir{index % 100}/file{index}.bin"
    fb = dict(file_body)
    fb["client_file"] = ""
    fb["head_rev"] = 1
    fb["head_action"] = "add"
    fb["head_change"] = 1
    rb = dict(revision_body)
    rb["rev"] = 1
    rb["action"] = "add"
    rb["change"] = 1
    if body_bytes:
        content_id, size, digest = publish(index)
        fb["content_id"] = content_id
        fb["content_size"] = size
        fb["content_digest"] = digest
        rb["content_id"] = content_id
        rb["content_size"] = size
        rb["content_digest"] = digest
    file_values = (
        depot,
        json.dumps(fb, separators=(",", ":")),
        1,
        fb.get("head_type", ""),
        fb.get("content_id", ""),
        int(fb.get("content_size", 0)),
        fb.get("content_digest", ""),
    )
    revision_values = (
        depot,
        1,
        json.dumps(rb, separators=(",", ":")),
        1,
        "add",
        rb.get("content_id", ""),
        int(rb.get("content_size", 0)),
        rb.get("content_digest", ""),
    )
    return file_values, revision_values

started = time.perf_counter()
files_batch = []
revisions_batch = []
for index in range(count):
    fv, rv = clone(index)
    files_batch.append(fv)
    revisions_batch.append(rv)
    if len(files_batch) >= 5000:
        conn.executemany(
            f"INSERT INTO files({','.join(file_columns)}) VALUES(?,?,?,?,?,?,?)",
            files_batch,
        )
        conn.executemany(
            f"INSERT INTO revisions({','.join(revision_columns)}) VALUES(?,?,?,?,?,?,?,?)",
            revisions_batch,
        )
        files_batch.clear()
        revisions_batch.clear()
if files_batch:
    conn.executemany(
        f"INSERT INTO files({','.join(file_columns)}) VALUES(?,?,?,?,?,?,?)",
        files_batch,
    )
    conn.executemany(
        f"INSERT INTO revisions({','.join(revision_columns)}) VALUES(?,?,?,?,?,?,?,?)",
        revisions_batch,
    )
conn.commit()
conn.execute("PRAGMA wal_checkpoint(TRUNCATE)")
files = conn.execute("SELECT COUNT(*) FROM files").fetchone()[0]
revisions = conn.execute("SELECT COUNT(*) FROM revisions").fetchone()[0]
elapsed = time.perf_counter() - started
conn.close()

expected = count + 1  # the synthetic rows plus the real seed template
if files != expected or revisions != expected:
    sys.exit(f"seeded row count mismatch: files={files} revisions={revisions} expected={expected}")
print(f"seeded files={files} revisions={revisions} ms={elapsed * 1000:.0f}")
PY
}

emit_summary() {
    [[ $SUMMARY_EMITTED -eq 1 ]] && return
    SUMMARY_EMITTED=1
    local out=$SANDBOX/summary.txt
    {
        echo "# ForceCraft M8 large-metadata acceptance summary"
        printf '# date: %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
        printf '# server: %s\n' "$SERVER_BIN"
        printf '# client: %s\n' "$FCC"
        printf '# files: %s\n' "$FILES"
        printf '# body_bytes: %s\n' "$BODY_BYTES"
        printf '# first_write: %s\n' "$FIRST_WRITE"
        printf '# timeout_s: %s\n' "$TIMEOUT"
        echo
        echo "# TSV"
        printf 'metric\tvalue\tunit\n'
        cat "$METRICS_FILE"
        echo
        echo "# JSON"
        python3 - "$METRICS_FILE" <<'PY'
import json
import sys

metrics = {}
with open(sys.argv[1], "r", encoding="utf-8") as fh:
    for line in fh:
        line = line.rstrip("\n")
        if not line:
            continue
        parts = line.split("\t")
        if len(parts) != 3:
            continue
        name, value, unit = parts
        try:
            number = float(value)
            value = int(number) if number.is_integer() else number
        except ValueError:
            pass
        metrics[name] = {"value": value, "unit": unit}
print(json.dumps(metrics, indent=2, sort_keys=True))
PY
    } > "$out" 2>&1
    cat "$out"
    echo
    echo "acceptance-1m: summary log: $SUMMARY_LOG"
    cat "$out" >> "$SUMMARY_LOG"
}

cleanup() {
    local rc=$?
    trap - EXIT INT TERM
    stop_server
    if [[ $KEEP -eq 0 ]]; then
        rm -rf "$SANDBOX"
        if [[ -n $EXPLICIT_ROOT && $ROOT_CREATED -eq 1 ]]; then
            rm -rf "$EXPLICIT_ROOT"
        fi
    fi
    exit "$rc"
}
trap cleanup EXIT INT TERM

# ---------------------------------------------------------------------------
# 1. seed a real client and file through fcc
# ---------------------------------------------------------------------------

log "acceptance-1m: sandbox $SANDBOX"
log "acceptance-1m: root $ROOT port $PORT files $FILES body_bytes $BODY_BYTES"
start_server "$ROOT" "$PORT" "$LOG_DIR/seed-server.log"
if wait_ready "$PORT"; then
    add_metric "seed_startup_ms" "$READY_MS" "ms"
else
    fail "seed server did not become ready within ${TIMEOUT}s"
fi

cd "$WS" || fail "could not enter workspace $WS"
timeout "$TIMEOUT" "$FCC" client -o > "$WS/client.spec" 2>"$WS/client.err" \
    || fail "fcc client -o failed"
if [[ -s $WS/client.spec ]]; then
    timeout "$TIMEOUT" "$FCC" client -i < "$WS/client.spec" >/dev/null 2>"$WS/client-i.err" \
        || fail "fcc client -i failed"
fi

printf 'forcecraft acceptance seed\n' > "$WS/seed.txt"
run_measure "$WS/add.out" "$FCC" add seed.txt
[[ $CMD_RC -eq 0 ]] || fail "fcc add failed (rc=$CMD_RC)"
run_measure "$WS/submit.out" "$FCC" submit -d "acceptance seed"
[[ $CMD_RC -eq 0 ]] || fail "fcc submit failed (rc=$CMD_RC)"
sleep 0.5

run_measure "$WS/seed-files.out" "$FCC" files //depot/seed.txt
[[ $CMD_RC -eq 0 ]] || fail "seed files check failed (rc=$CMD_RC)"
seed_lines=$(line_count "$WS/seed-files.out")
[[ $seed_lines -eq 1 ]] || fail "seed files check returned $seed_lines line(s), expected 1"

stop_server

# ---------------------------------------------------------------------------
# 2. replace the metadata store with N synthetic rows
# ---------------------------------------------------------------------------

SEED_PY=$LOG_DIR/seed_metadata.py
write_seed_script "$SEED_PY"
t0=$(now_ns)
timeout "$TIMEOUT" python3 "$SEED_PY" "$ROOT/metadata.db" "$FILES" "//depot/seed.txt" \
    "$ROOT" "$BODY_BYTES" >"$LOG_DIR/seed.log" 2>&1
seed_rc=$?
t1=$(now_ns)
SEED_MS=$(elapsed_ms "$t0" "$t1")
if [[ $seed_rc -eq 0 ]]; then
    add_metric "seed_metadata_ms" "$SEED_MS" "ms"
    add_metric "seed_body_bytes" "$BODY_BYTES" "bytes"
    log "acceptance-1m: $(tail -n 1 "$LOG_DIR/seed.log")"
else
    fail "metadata seeding failed (rc=$seed_rc); see $LOG_DIR/seed.log"
fi

# ---------------------------------------------------------------------------
# 3. restart and measure the read paths
# ---------------------------------------------------------------------------

start_server "$ROOT" "$PORT" "$LOG_DIR/run-server.log"
if wait_ready "$PORT"; then
    add_metric "startup_ms" "$READY_MS" "ms"
    rss=$(proc_kb "$SERVER_PID" VmRSS)
    hwm=$(proc_kb "$SERVER_PID" VmHWM)
    add_metric "startup_rss_mib" "$(mib "$rss")" "MiB"
    add_metric "startup_hwm_mib" "$(mib "$hwm")" "MiB"
    log "acceptance-1m: startup ${READY_MS}ms rss $(mib "$rss") MiB hwm $(mib "$hwm") MiB"
else
    fail "seeded server did not become ready within ${TIMEOUT}s"
fi

# When every synthetic row has its own body, prove a real read returns the
# exact bytes rather than only checking listing metadata.
if (( BODY_BYTES > 0 )); then
    python3 - "$LOG_DIR/expected-body.bin" "$BODY_BYTES" <<'PY'
import sys

path, size = sys.argv[1], int(sys.argv[2])
seed = b"forcecraft small body 0\n"
body = (seed * (size // len(seed) + 1))[:size]
with open(path, "wb") as handle:
    handle.write(body)
PY
    run_measure "$LOG_DIR/body-print.out" "$FCC" print -q //depot/dir0/file0.bin
    if [[ $CMD_RC -eq 0 ]] && cmp -s "$LOG_DIR/body-print.out" "$LOG_DIR/expected-body.bin"; then
        add_metric "small_body_print_ok" "1" "bool"
        add_metric "small_body_print_ms" "$CMD_MS" "ms"
        add_metric "small_body_print_bytes" "$(wc -c < "$LOG_DIR/body-print.out" | tr -d ' ')" "bytes"
        log "acceptance-1m: small-body print exact (${CMD_MS}ms, ${BODY_BYTES} bytes)"
    else
        add_metric "small_body_print_ok" "0" "bool"
        fail "small-body print did not return the seeded bytes (rc=$CMD_RC)"
    fi
fi

run_measure "$LOG_DIR/files-all.out" "$FCC" files //depot/...
listing_rc=$CMD_RC
listing_ms=$CMD_MS
listing_lines=$(line_count "$LOG_DIR/files-all.out")
listing_hwm=$(mib "$(proc_kb "$SERVER_PID" VmHWM)")
if [[ $listing_rc -eq 0 ]]; then
    add_metric "full_listing_ms" "$listing_ms" "ms"
    add_metric "full_listing_lines" "$listing_lines" "lines"
    add_metric "full_listing_hwm_mib" "$listing_hwm" "MiB"
    log "acceptance-1m: full listing ${listing_ms}ms lines=$listing_lines hwm=${listing_hwm} MiB"
else
    fail "full files listing failed (rc=$listing_rc, timeout=${TIMEOUT}s)"
fi
expected_lines=$(( FILES + 1 ))
[[ $listing_lines -eq $expected_lines ]] || \
    fail "full listing returned $listing_lines line(s), expected $expected_lines"

run_measure "$LOG_DIR/files-m1000.out" "$FCC" files -m 1000 //depot/...
if [[ $CMD_RC -eq 0 ]]; then
    m1000_lines=$(line_count "$LOG_DIR/files-m1000.out")
    add_metric "files_m_1000_ms" "$CMD_MS" "ms"
    add_metric "files_m_1000_lines" "$m1000_lines" "lines"
    log "acceptance-1m: files -m 1000 ${CMD_MS}ms lines=$m1000_lines"
    expected_bounded=$(( FILES + 1 ))
    (( expected_bounded > 1000 )) && expected_bounded=1000
    [[ $m1000_lines -eq $expected_bounded ]] || \
        fail "files -m 1000 returned $m1000_lines line(s), expected $expected_bounded"
else
    fail "files -m 1000 failed (rc=$CMD_RC)"
fi

# fstat 20 evenly spread synthetic rows.
FSTAT_TOTAL=0
FSTAT_OK=0
FSTAT_COUNT=20
if (( FILES < FSTAT_COUNT )); then FSTAT_COUNT=$FILES; fi
for (( k=0; k<FSTAT_COUNT; k++ )); do
    if (( FSTAT_COUNT == 1 )); then
        idx=0
    else
        idx=$(( k * (FILES - 1) / (FSTAT_COUNT - 1) ))
    fi
    path="//depot/dir$(( idx % 100 ))/file${idx}.bin"
    run_measure "$LOG_DIR/fstat-$k.out" "$FCC" fstat "$path"
    if [[ $CMD_RC -eq 0 ]]; then
        FSTAT_TOTAL=$(( FSTAT_TOTAL + CMD_MS ))
        FSTAT_OK=$(( FSTAT_OK + 1 ))
    else
        fail "fstat failed for $path (rc=$CMD_RC)"
    fi
done
add_metric "fstat_samples" "$FSTAT_COUNT" "count"
add_metric "fstat_ok" "$FSTAT_OK" "count"
add_metric "fstat_total_ms" "$FSTAT_TOTAL" "ms"
if (( FSTAT_OK > 0 )); then
    add_metric "fstat_avg_ms" "$(awk -v t="$FSTAT_TOTAL" -v n="$FSTAT_OK" 'BEGIN { printf "%.1f", t / n }')" "ms"
fi
log "acceptance-1m: fstat $FSTAT_OK/$FSTAT_COUNT total ${FSTAT_TOTAL}ms"

# First mutating command at this row count: add + submit must stay on the
# store/dirty-row path. The before/after branch comparison is meaningful only
# with FORCECRAFT_METADATA_STORE=1; the flag-off path already holds the map.
if (( FIRST_WRITE )); then
    printf 'forcecraft first write\n' > "$WS/first-write.txt"
    pre_rss=$(proc_kb "$SERVER_PID" VmRSS)
    pre_hwm=$(proc_kb "$SERVER_PID" VmHWM)
    add_metric "first_write_pre_rss_mib" "$(mib "$pre_rss")" "MiB"
    add_metric "first_write_pre_hwm_mib" "$(mib "$pre_hwm")" "MiB"

    run_measure "$LOG_DIR/first-write-add.out" "$FCC" add first-write.txt
    if [[ $CMD_RC -eq 0 ]]; then
        add_metric "first_write_add_ms" "$CMD_MS" "ms"
        add_hwm=$(mib "$(proc_kb "$SERVER_PID" VmHWM)")
        add_rss=$(mib "$(proc_kb "$SERVER_PID" VmRSS)")
        add_metric "first_write_add_rss_mib" "$add_rss" "MiB"
        add_metric "first_write_add_hwm_mib" "$add_hwm" "MiB"
        log "acceptance-1m: first add ${CMD_MS}ms rss=${add_rss} MiB hwm=${add_hwm} MiB"
    else
        fail "first-write add failed (rc=$CMD_RC)"
    fi

    run_measure "$LOG_DIR/first-write-submit.out" "$FCC" submit -d "first write"
    if [[ $CMD_RC -eq 0 ]]; then
        add_metric "first_write_submit_ms" "$CMD_MS" "ms"
        submit_hwm=$(mib "$(proc_kb "$SERVER_PID" VmHWM)")
        submit_rss=$(mib "$(proc_kb "$SERVER_PID" VmRSS)")
        add_metric "first_write_submit_rss_mib" "$submit_rss" "MiB"
        add_metric "first_write_submit_hwm_mib" "$submit_hwm" "MiB"
        log "acceptance-1m: first submit ${CMD_MS}ms rss=${submit_rss} MiB hwm=${submit_hwm} MiB"
    else
        fail "first-write submit failed (rc=$CMD_RC)"
    fi

    run_measure "$LOG_DIR/first-write-files.out" "$FCC" files //depot/first-write.txt
    first_write_lines=$(line_count "$LOG_DIR/first-write-files.out")
    if [[ $CMD_RC -eq 0 && $first_write_lines -eq 1 ]]; then
        add_metric "first_write_files_ok" "1" "bool"
    else
        add_metric "first_write_files_ok" "0" "bool"
        fail "first-write files check returned $first_write_lines line(s) (rc=$CMD_RC)"
    fi
fi

# Restart again and record the memory cost of the same store.
stop_server
start_server "$ROOT" "$PORT" "$LOG_DIR/restart-server.log"
if wait_ready "$PORT"; then
    add_metric "restart_ms" "$READY_MS" "ms"
    rss=$(proc_kb "$SERVER_PID" VmRSS)
    hwm=$(proc_kb "$SERVER_PID" VmHWM)
    add_metric "restart_rss_mib" "$(mib "$rss")" "MiB"
    add_metric "restart_hwm_mib" "$(mib "$hwm")" "MiB"
    log "acceptance-1m: restart ${READY_MS}ms rss $(mib "$rss") MiB hwm $(mib "$hwm") MiB"
    if (( FIRST_WRITE )); then
        run_measure "$LOG_DIR/first-write-restart-files.out" "$FCC" files //depot/first-write.txt
        restart_lines=$(line_count "$LOG_DIR/first-write-restart-files.out")
        run_measure "$LOG_DIR/first-write-restart-print.out" "$FCC" print -q //depot/first-write.txt
        if [[ $CMD_RC -eq 0 ]] && \
            cmp -s "$LOG_DIR/first-write-restart-print.out" "$WS/first-write.txt"; then
            add_metric "first_write_restart_print_ok" "1" "bool"
            add_metric "first_write_restart_print_ms" "$CMD_MS" "ms"
            log "acceptance-1m: first-write restart durable (${restart_lines} row, print exact)"
        else
            add_metric "first_write_restart_print_ok" "0" "bool"
            fail "first-write restart did not return the submitted bytes"
        fi
        # The print command above is the second measured command; the files
        # check ran first and must have reported exactly one row.
        [[ $restart_lines -eq 1 ]] || \
            fail "first-write restart listed $restart_lines row(s), expected 1"
    fi
else
    fail "restarted server did not become ready within ${TIMEOUT}s"
fi

# ---------------------------------------------------------------------------
# 4. backup/restore: copy the whole root and read from the copy
# ---------------------------------------------------------------------------

stop_server
BACKUP=$SANDBOX/backup-root
mkdir -p "$BACKUP"
chmod 700 "$BACKUP"
t0=$(now_ns)
if cp -a "$ROOT/." "$BACKUP/" 2>"$LOG_DIR/backup.err"; then
    t1=$(now_ns)
    add_metric "backup_copy_ms" "$(elapsed_ms "$t0" "$t1")" "ms"
    add_metric "backup_ok" "1" "bool"
else
    add_metric "backup_ok" "0" "bool"
    fail "root copy failed; see $LOG_DIR/backup.err"
fi

RESTORE_PORT=$(free_port)
start_server "$BACKUP" "$RESTORE_PORT" "$LOG_DIR/restore-server.log"
if wait_ready "$RESTORE_PORT"; then
    run_measure "$LOG_DIR/restore-files-m1.out" env P4PORT="127.0.0.1:$RESTORE_PORT" "$FCC" files -m 1 //depot/...
    restore_lines=$(line_count "$LOG_DIR/restore-files-m1.out")
    if [[ $CMD_RC -eq 0 && $restore_lines -eq 1 ]]; then
        add_metric "restore_files_m1_ok" "1" "bool"
        add_metric "restore_files_m1_ms" "$CMD_MS" "ms"
        log "acceptance-1m: restore files -m 1 ok (${CMD_MS}ms)"
    else
        add_metric "restore_files_m1_ok" "0" "bool"
        fail "restore check failed (rc=$CMD_RC, lines=$restore_lines)"
    fi
else
    add_metric "restore_files_m1_ok" "0" "bool"
    fail "restored server did not become ready within ${TIMEOUT}s"
fi
stop_server

# ---------------------------------------------------------------------------
# 5. summary
# ---------------------------------------------------------------------------

add_metric "failures" "$FAILED" "count"
emit_summary

if (( FAILED > 0 )); then
    log "acceptance-1m: $FAILED step(s) failed"
    exit 1
fi
log "acceptance-1m: all steps passed"
exit 0
