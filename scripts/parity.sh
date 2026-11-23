#!/usr/bin/env bash
#
# ForceCraft parity harness.
#
# Runs the same commands through the official p4 client and fcc against one
# freshly started ForceCraft server, normalizes only environment-dependent
# text, and fails when the two results differ in wording, formatting, stream,
# or exit status.
#
# Usage: scripts/parity.sh [--fcc-only] [--keep] [--timeout SECONDS] [--help]
#
# See scripts/README.md for details, normalization rules, and policy.

set -uo pipefail

# ---------------------------------------------------------------------------
# Location and defaults
# ---------------------------------------------------------------------------

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" >/dev/null 2>&1 && pwd)
REPO_ROOT=$(cd -- "$SCRIPT_DIR/.." >/dev/null 2>&1 && pwd)

# Cargo is not always on PATH (for example in a fresh login shell here).
export PATH="${HOME:-}/.cargo/bin:$PATH"

SERVER_BIN=${SERVER_BIN:-"$REPO_ROOT/target/release/forcecraft"}
FCC_BIN=${FCC:-"$REPO_ROOT/target/release/fcc"}
DEFAULT_P4=p4
P4_BIN=${P4BIN:-"$DEFAULT_P4"}

FCC_ONLY=0
KEEP=0
CMD_TIMEOUT=${PARITY_TIMEOUT:-20}

SANDBOX_BASE=${PARITY_TMPDIR:-/tmp}

usage() {
    cat <<'EOF'
Usage: scripts/parity.sh [options]

Run the ForceCraft client/server parity suite. By default the same commands are
run through the official p4 client and through fcc, and any difference in
stdout, stderr, or exit status fails the run.

Options:
  --fcc-only         Smoke-test the server and fcc without the official p4
                     client (for CI images that do not ship p4).
  --keep             Keep the temporary sandbox and its logs after the run.
  --timeout SECONDS  Per-command timeout (default: 20, or $PARITY_TIMEOUT).
  -h, --help         Show this help and exit.

Environment:
  P4BIN       Path to the official p4 client (default: the bundled Helix
              Core p4 at p4).
  FCC         Path to the fcc binary.
  SERVER_BIN  Path to the ForceCraft server binary.
  PARITY_TMPDIR  Parent directory for the temporary sandbox (default: /tmp).
  PARITY_TIMEOUT Per-command timeout in seconds.
EOF
}

while (($#)); do
    case $1 in
        --fcc-only) FCC_ONLY=1 ;;
        --keep) KEEP=1 ;;
        --timeout)
            shift
            [[ $# -gt 0 ]] || { echo "parity: --timeout needs a value" >&2; exit 2; }
            CMD_TIMEOUT=$1
            ;;
        --timeout=*) CMD_TIMEOUT=${1#*=} ;;
        -h|--help) usage; exit 0 ;;
        *)
            echo "parity: unknown option: $1" >&2
            usage >&2
            exit 2
            ;;
    esac
    shift
done

if ! [[ $CMD_TIMEOUT =~ ^[1-9][0-9]*$ ]]; then
    echo "parity: --timeout must be a positive integer" >&2
    exit 2
fi

die() {
    echo "parity: $*" >&2
    exit 2
}

# ---------------------------------------------------------------------------
# Build if needed
# ---------------------------------------------------------------------------

if [[ ! -x $SERVER_BIN || ! -x $FCC_BIN ]]; then
    command -v cargo >/dev/null 2>&1 ||
        die "cargo not found; install Rust or build $SERVER_BIN and $FCC_BIN"
    echo "parity: release binaries missing; running cargo build --release"
    (cd "$REPO_ROOT" && cargo build --release) ||
        die "cargo build --release failed"
fi

if [[ $FCC_ONLY -eq 0 ]]; then
    if [[ ! -x $P4_BIN ]]; then
        echo "parity: official p4 client not found at $P4_BIN" >&2
        echo "parity: set P4BIN=/path/to/p4, or use --fcc-only" >&2
        exit 2
    fi
fi

# ---------------------------------------------------------------------------
# Sandbox, names, and cleanup
# ---------------------------------------------------------------------------

SANDBOX=$(mktemp -d "$SANDBOX_BASE/forcecraft-parity.XXXXXX") ||
    die "could not create a temporary sandbox under $SANDBOX_BASE"

SRV_ROOT=$SANDBOX/server-root
WS=$SANDBOX/workspace
HOME_DIR=$SANDBOX/home
TMP_DIR=$SANDBOX/tmp
TICKETS=$SANDBOX/tickets
ENVIRO=$SANDBOX/enviro
SERVER_LOG=$SANDBOX/server.log
CAP=$SANDBOX/capture

mkdir -p "$SRV_ROOT" "$WS" "$HOME_DIR" "$TMP_DIR" "$CAP"

# Unique names per run: no collision with other harnesses or test daemons.
RUN_TAG="$$-$RANDOM-$RANDOM"
PARITY_USER="parity-$RUN_TAG"
PARITY_CLIENT="parityws-$RUN_TAG"
LABEL_NAME="parity-label-$RUN_TAG"
BRANCH_NAME="parity-branch-$RUN_TAG"
JOB_NAME="parity-job-$RUN_TAG"
GROUP_NAME="parity-group-$RUN_TAG"
MISSING_CHANGE=987654
MISSING_STREAM="no-such-stream-$RUN_TAG"
MISSING_FILE="no-such-file-$RUN_TAG.txt"

SERVER_PID=""

# True only while our server process (not a recycled PID) is alive.
server_running() {
    [[ -n ${SERVER_PID:-} ]] || return 1
    kill -0 "$SERVER_PID" 2>/dev/null || return 1
    if [[ -r /proc/$SERVER_PID/cmdline ]]; then
        local cmd
        cmd=$(tr '\0' ' ' <"/proc/$SERVER_PID/cmdline" 2>/dev/null) || return 1
        [[ $cmd == *"$SERVER_BIN"* ]] || return 1
    fi
    return 0
}

cleanup() {
    local code=$?
    trap - EXIT INT TERM
    if [[ -n ${SERVER_PID:-} ]] && kill -0 "$SERVER_PID" 2>/dev/null; then
        if server_running; then
            kill "$SERVER_PID" 2>/dev/null || true
            local i
            for i in $(seq 1 40); do
                server_running || break
                sleep 0.05
            done
            if server_running; then
                kill -9 "$SERVER_PID" 2>/dev/null || true
            fi
        fi
        wait "$SERVER_PID" 2>/dev/null || true
    fi
    if [[ $KEEP -eq 1 ]]; then
        echo "parity: kept sandbox at $SANDBOX"
    else
        rm -rf "$SANDBOX"
    fi
    exit "$code"
}
trap cleanup EXIT INT TERM

# ---------------------------------------------------------------------------
# Server startup
# ---------------------------------------------------------------------------

# Print a free loopback port, trying to avoid the conventional p4 ports.
pick_port() {
    if command -v python3 >/dev/null 2>&1; then
        python3 - <<'PY'
import random, socket, sys

excluded = {1666, 1667, 1910, 1950, 1961}
for _ in range(500):
    p = random.randint(20000, 60000)
    if p in excluded:
        continue
    s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    try:
        s.bind(("127.0.0.1", p))
    except OSError:
        continue
    finally:
        s.close()
    print(p)
    sys.exit(0)
sys.exit(1)
PY
    else
        local p i
        for i in $(seq 1 300); do
            p=$(( (RANDOM << 15 | RANDOM) % 40000 + 20000 ))
            case $p in
                1666|1667|1910|1950|1961) continue ;;
            esac
            # If nothing accepts a connection there, it is likely free.
            if ! (exec 3<>"/dev/tcp/127.0.0.1/$p") 2>/dev/null; then
                echo "$p"
                return 0
            fi
        done
        return 1
    fi
}

PORT=""

start_server() {
    local attempt port i
    for attempt in $(seq 1 10); do
        port=$(pick_port) || return 1
        : >"$SERVER_LOG"
        env -i \
        PATH=/usr/local/bin:/usr/bin:/bin \
        HOME="$HOME_DIR" \
        TMPDIR="$TMP_DIR" \
        FORCECRAFT_PORT="$port" \
        FORCECRAFT_ROOT="$SRV_ROOT" \
        FORCECRAFT_BIND=127.0.0.1 \
        FORCECRAFT_SUPERUSER="$PARITY_USER" \
            "$SERVER_BIN" >>"$SERVER_LOG" 2>&1 &
        SERVER_PID=$!

        for i in $(seq 1 200); do
            if grep -q "listening on 127.0.0.1:$port" "$SERVER_LOG" 2>/dev/null; then
                PORT=$port
                return 0
            fi
            if ! kill -0 "$SERVER_PID" 2>/dev/null; then
                break
            fi
            sleep 0.05
        done

        if kill -0 "$SERVER_PID" 2>/dev/null; then
            kill "$SERVER_PID" 2>/dev/null || true
        fi
        wait "$SERVER_PID" 2>/dev/null || true
        SERVER_PID=""
        echo "parity: port $port unusable, retrying" >&2
    done
    return 1
}

if ! start_server; then
    echo "parity: could not start ForceCraft server" >&2
    if [[ -s $SERVER_LOG ]]; then
        sed 's/^/  server: /' "$SERVER_LOG" >&2
    fi
    exit 2
fi

# A deterministic, empty environment for both clients.
client_env=(
    env -i
    PATH=/usr/local/bin:/usr/bin:/bin
    HOME="$HOME_DIR"
    TMPDIR="$TMP_DIR"
    LC_ALL=C
    LANG=C
    P4PORT="127.0.0.1:$PORT"
    P4USER="$PARITY_USER"
    P4CLIENT="$PARITY_CLIENT"
    P4TICKETS="$TICKETS"
    P4ENVIRO="$ENVIRO"
    P4CONFIG=".forcecraft-parity-no-config"
)

# ---------------------------------------------------------------------------
# Capture and normalization
# ---------------------------------------------------------------------------

# capture BIN PREFIX [ARGS...]
# Runs BIN in the workspace with the deterministic environment, recording
# stdout, stderr, and the exit status as PREFIX.stdout/.stderr/.rc.
capture() {
    local bin=$1 prefix=$2
    shift 2
    if command -v timeout >/dev/null 2>&1; then
        (cd "$WS" && "${client_env[@]}" timeout --kill-after=2 "$CMD_TIMEOUT" "$bin" "$@") \
            >"$prefix.stdout" 2>"$prefix.stderr"
    else
        (cd "$WS" && "${client_env[@]}" "$bin" "$@") \
            >"$prefix.stdout" 2>"$prefix.stderr"
    fi
    printf '%s\n' "$?" >"$prefix.rc"
}

# Escape a literal string for use as a sed basic/ERE pattern with '|' delimiter.
sed_path() {
    local s=$1
    s=${s//\\/\\\\}
    s=${s//./\\.}
    s=${s//|/\\|}
    printf '%s' "$s"
}

# Hostnames that can appear in output (short, FQDN, uname).
HOST_PATTERNS=()
while IFS= read -r h; do
    [[ -n $h ]] || continue
    already=0
    for seen in "${HOST_PATTERNS[@]:-}"; do
        [[ $h == "$seen" ]] && already=1 && break
    done
    [[ $already -eq 1 ]] || HOST_PATTERNS+=("$h")
done < <(
    {
        hostname 2>/dev/null || true
        hostname -f 2>/dev/null || true
        uname -n 2>/dev/null || true
    } | sort -u | awk '{ print length($0) "\t" $0 }' | sort -rn | cut -f2-
)

WS_PAT=$(sed_path "$WS")
ROOT_PAT=$(sed_path "$SRV_ROOT")
SANDBOX_PAT=$(sed_path "$SANDBOX")
HOME_PAT=$(sed_path "$HOME_DIR")
TMP_PAT=$(sed_path "$TMP_DIR")
TICKETS_PAT=$(sed_path "$TICKETS")
ENVIRO_PAT=$(sed_path "$ENVIRO")
PORT_PAT=$(sed_path "$PORT")

# normalize_stream IN OUT
#
# Only environment-dependent text is rewritten. Wording, counts, spacing,
# ordering, stream selection, and exit status are deliberately left intact.
normalize_stream() {
    local in=$1 out=$2
    local -a host_args=()
    local h pat
    for h in "${HOST_PATTERNS[@]:-}"; do
        [[ -n $h ]] || continue
        pat=$(sed_path "$h")
        host_args+=(-e "s|\\b$pat\\b|<HOST>|g")
    done

    sed -E \
        -e "s|$WS_PAT|<WORKSPACE>|g" \
        -e "s|$ROOT_PAT|<SERVERROOT>|g" \
        -e "s|$HOME_PAT|<HOME>|g" \
        -e "s|$TMP_PAT|<TMPDIR>|g" \
        -e "s|$TICKETS_PAT|<TICKETS>|g" \
        -e "s|$ENVIRO_PAT|<ENVIRO>|g" \
        -e "s|$SANDBOX_PAT|<SANDBOX>|g" \
        -e 's|/tmp/forcecraft-parity\.[A-Za-z0-9._-]+|<TMPPATH>|g' \
        "${host_args[@]}" \
        -e 's/\bp4\b/CLIENT/g' \
        -e 's/\bfcc\b/CLIENT/g' \
        -e 's|^(Peer address: )[^ ]+|\1<ADDRESS>|' \
        -e 's|^(Client address: )[^ ]+|\1<ADDRESS>|' \
        -e 's|^(Server address: )[^ ]+|\1<ADDRESS>|' \
        -e "s|127\\.0\\.0\\.1:$PORT_PAT|<ADDRESS>|g" \
        -e "s|:$PORT_PAT\\b|:<PORT>|g" \
        -e 's|\bP4PORT=[0-9]+|P4PORT=<PORT>|g' \
        -e 's|[0-9]{4}/[0-9]{2}/[0-9]{2}|<DATE>|g' \
        -e 's|[0-9]{4}-[0-9]{2}-[0-9]{2}|<DATE>|g' \
        -e 's|[0-9]{2}:[0-9]{2}:[0-9]{2}(\.[0-9]+)?|<TIME>|g' \
        -e 's#[+-][0-9]{4} (GMT|UTC)$#<TZ>#' \
        "$in" >"$out" || {
            echo "parity: normalization failed for $in" >&2
            exit 2
        }
}

canonicalize() {
    local prefix=$1
    normalize_stream "$prefix.stdout" "$prefix.norm.stdout"
    normalize_stream "$prefix.stderr" "$prefix.norm.stderr"
    {
        printf 'exit: %s\n' "$(cat "$prefix.rc")"
        printf '%s\n' '[stdout]'
        cat "$prefix.norm.stdout"
        printf '%s\n' '[stderr]'
        cat "$prefix.norm.stderr"
    } >"$prefix.canon"
}

# ---------------------------------------------------------------------------
# Case machinery
# ---------------------------------------------------------------------------

TOTAL=0
PASSED=0
FAILED=0
FAILED_NAMES=()

# Extra smoke assertions for --fcc-only (case name -> substring).
declare -A FCC_CHECKS=(
    ["info"]="User name: $PARITY_USER"
    ["clients"]="Client $PARITY_CLIENT"
    ["users"]="$PARITY_USER <$PARITY_USER@example.invalid>"
    ["dirs"]="//depot/src"
    ["files"]="//depot/file.txt#1"
    ["fstat"]="... depotFile //depot/file.txt"
    ["changes"]="first parity change"
    ["have"]="//depot/file.txt#1"
    ["where"]="//depot/file.txt //$PARITY_CLIENT/file.txt"
    ["sizes"]="//depot/file.txt#1"
    ["counters"]="change = 1"
    ["protects"]="super user $PARITY_USER"
    ["typemap -o"]="TypeMap:"
    ["configure show"]="P4ROOT="
    ["spec client"]="Client:"
    ["spec label"]="Label:"
    ["spec branch"]="Branch:"
    ["spec stream"]="Stream:"
    ["spec job"]="Job:"
    ["spec depot"]="Depot:"
    ["spec user"]="User:"
    ["spec group"]="Group:"
    ["negative change"]="no such changelist"
    ["negative stream"]="no such stream"
    ["negative file"]="no such file"
    ["print"]="alpha"
    ["filelog"]="first parity change"
    ["describe"]="first parity change"
    ["annotate"]="1: alpha"
    ["sync"]="up-to-date"
    ["opened (edit)"]="edit default change"
    ["diff"]="BETA"
    ["diff -u"]="--- //depot/file.txt"
    ["revert"]="reverted"
)

pass_case() {
    local label=$1
    TOTAL=$((TOTAL + 1))
    PASSED=$((PASSED + 1))
    printf 'PASS  %s\n' "$label"
}

fail_case() {
    local label=$1
    TOTAL=$((TOTAL + 1))
    FAILED=$((FAILED + 1))
    FAILED_NAMES+=("$label")
    printf 'FAIL  %s\n' "$label"
}

show_file_excerpt() {
    local file=$1 limit=${2:-40}
    if [[ ! -s $file ]]; then
        echo "      (empty)"
        return
    fi
    local lines
    lines=$(wc -l <"$file")
    sed -n "1,${limit}p" "$file" | sed 's/^/      /'
    if ((lines > limit)); then
        echo "      ... ($((lines - limit)) more lines)"
    fi
}

# Compare the current P4 and FCC captures.
emit_compare() {
    local label=$1
    local p4rc fccrc
    p4rc=$(cat "$CAP/p4.rc")
    fccrc=$(cat "$CAP/fcc.rc")

    if [[ $p4rc -eq 124 || $fccrc -eq 124 || $p4rc -eq 137 || $fccrc -eq 137 ]]; then
        fail_case "$label"
        echo "      timed out after ${CMD_TIMEOUT}s (p4 rc=$p4rc, fcc rc=$fccrc)"
        return
    fi

    canonicalize "$CAP/p4"
    canonicalize "$CAP/fcc"

    if diff -q "$CAP/p4.canon" "$CAP/fcc.canon" >/dev/null 2>&1; then
        pass_case "$label"
        return
    fi

    fail_case "$label"
    local diff_out
    diff_out=$(diff -u --label p4 --label fcc "$CAP/p4.canon" "$CAP/fcc.canon" || true)
    echo "      exit: p4=$p4rc fcc=$fccrc"
    echo "      --- p4 vs fcc ---"
    printf '%s\n' "$diff_out" | sed -n '1,80p' | sed 's/^/      /'
    local diff_lines
    diff_lines=$(printf '%s\n' "$diff_out" | wc -l)
    if ((diff_lines > 80)); then
        echo "      ... ($((diff_lines - 80)) more diff lines)"
    fi
}

# Validate a capture in --fcc-only mode.
emit_smoke() {
    local label=$1 expected=$2
    local rc
    rc=$(cat "$CAP/fcc.rc")

    if [[ $rc -eq 124 || $rc -eq 137 ]]; then
        fail_case "$label"
        echo "      timed out after ${CMD_TIMEOUT}s"
        return
    fi
    if [[ $rc -ne "$expected" ]]; then
        fail_case "$label"
        echo "      expected exit $expected, got $rc"
        echo "      --- stderr ---"
        show_file_excerpt "$CAP/fcc.stderr" 20
        return
    fi

    local needle="${FCC_CHECKS[$label]:-}"
    if [[ -n $needle ]]; then
        if ! grep -Fq -- "$needle" "$CAP/fcc.stdout" "$CAP/fcc.stderr"; then
            fail_case "$label"
            echo "      output does not contain: $needle"
            echo "      --- stdout ---"
            show_file_excerpt "$CAP/fcc.stdout" 20
            echo "      --- stderr ---"
            show_file_excerpt "$CAP/fcc.stderr" 20
            return
        fi
    fi

    pass_case "$label"
}

# run_case LABEL EXPECTED_RC [ARGS...]
run_case() {
    local label=$1 expected=$2
    shift 2
    if [[ $FCC_ONLY -eq 1 ]]; then
        capture "$FCC_BIN" "$CAP/fcc" "$@"
        emit_smoke "$label" "$expected"
    else
        capture "$P4_BIN" "$CAP/p4" "$@"
        capture "$FCC_BIN" "$CAP/fcc" "$@"
        emit_compare "$label"
    fi
}

# require_ok LABEL [ARGS...] -- setup command that must succeed.
require_ok() {
    local label=$1
    shift
    capture "$FCC_BIN" "$CAP/setup" "$@"
    local rc
    rc=$(cat "$CAP/setup.rc")
    if [[ $rc -ne 0 ]]; then
        echo "parity: setup failed: $label (exit $rc)" >&2
        show_file_excerpt "$CAP/setup.stderr" 20 >&2
        exit 2
    fi
}

# ---------------------------------------------------------------------------
# Server setup: one user, one client, one cwd
# ---------------------------------------------------------------------------

echo "parity: server   $SERVER_BIN"
echo "parity: fcc      $FCC_BIN"
if [[ $FCC_ONLY -eq 0 ]]; then
    echo "parity: p4       $P4_BIN"
else
    echo "parity: p4       (skipped: --fcc-only)"
fi
echo "parity: root     $SRV_ROOT"
echo "parity: workspace $WS"
echo

# Register a user spec and a client spec rooted at $WS. Both clients then share
# exactly the same identity and workspace mapping.
user_spec=$SANDBOX/user.spec
client_spec=$SANDBOX/client.spec

{
    printf 'User:\t%s\n' "$PARITY_USER"
    printf 'Email:\t%s@example.invalid\n' "$PARITY_USER"
    printf 'FullName:\tParity User\n'
} >"$user_spec"

{
    printf 'Client:\t%s\n' "$PARITY_CLIENT"
    printf 'Owner:\t%s\n' "$PARITY_USER"
    printf 'Root:\t%s\n' "$WS"
    printf 'Options:\tnoallwrite noclobber nocompress unlocked nomodtime normdir\n'
    printf 'SubmitOptions:\tsubmitunchanged\n'
    printf 'LineEnd:\tlocal\n'
    printf 'View:\n'
    printf '\t//depot/... //%s/...\n' "$PARITY_CLIENT"
} >"$client_spec"

if ! (cd "$WS" && "${client_env[@]}" "$FCC_BIN" user -i <"$user_spec") \
        >"$CAP/setup.stdout" 2>"$CAP/setup.stderr"; then
    echo "parity: could not register user spec" >&2
    show_file_excerpt "$CAP/setup.stderr" 20 >&2
    exit 2
fi
if ! (cd "$WS" && "${client_env[@]}" "$FCC_BIN" client -i <"$client_spec") \
        >"$CAP/setup.stdout" 2>"$CAP/setup.stderr"; then
    echo "parity: could not register client spec" >&2
    show_file_excerpt "$CAP/setup.stderr" 20 >&2
    exit 2
fi

# ---------------------------------------------------------------------------
# Write flow part 1: create files and submit through fcc
# ---------------------------------------------------------------------------

mkdir -p "$WS/src"
printf 'alpha\nbeta\ngamma\n' >"$WS/file.txt"
printf 'nested\n' >"$WS/src/nested.txt"

require_ok "fcc add" add file.txt src/nested.txt
require_ok "fcc submit" submit -d "first parity change"

# ---------------------------------------------------------------------------
# Post-submit comparisons: inventory, history, specs, negatives
# ---------------------------------------------------------------------------

run_case "info" 0 info
run_case "depots" 0 depots
run_case "clients" 0 clients
run_case "users" 0 users
run_case "groups" 0 groups
run_case "dirs" 0 dirs '//depot/*'
run_case "files" 0 files '//depot/...'
run_case "fstat" 0 fstat '//depot/file.txt'
run_case "changes" 0 changes
run_case "opened" 0 opened
run_case "have" 0 have
run_case "where" 0 where file.txt
run_case "sizes" 0 sizes '//depot/...'
run_case "counters" 0 counters
run_case "labels" 0 labels
run_case "branches" 0 branches
run_case "streams" 0 streams
run_case "servers" 0 servers
run_case "repos" 0 repos
run_case "protects" 0 protects
run_case "typemap -o" 0 typemap -o
run_case "configure show" 0 configure show

run_case "spec client" 0 client -o
run_case "spec label" 0 label -o "$LABEL_NAME"
run_case "spec branch" 0 branch -o "$BRANCH_NAME"
run_case "spec stream" 0 stream -o //depot/main
run_case "spec job" 0 job -o "$JOB_NAME"
run_case "spec depot" 0 depot -o depot
run_case "spec user" 0 user -o "$PARITY_USER"
run_case "spec group" 0 group -o "$GROUP_NAME"

run_case "negative change" 0 change -o "$MISSING_CHANGE"
run_case "negative stream" 0 streams "//depot/$MISSING_STREAM"
run_case "negative file" 1 print "//depot/$MISSING_FILE"

run_case "print" 0 print //depot/file.txt
run_case "filelog" 0 filelog //depot/file.txt
run_case "describe" 0 describe 1
run_case "annotate" 0 annotate //depot/file.txt
run_case "sync" 0 sync

# ---------------------------------------------------------------------------
# Write flow part 2: open, modify, diff, and revert
# ---------------------------------------------------------------------------

require_ok "fcc edit" edit file.txt
run_case "opened (edit)" 0 opened

# The file is now open for edit and differs from the depot revision.
printf 'alpha\nBETA\ngamma\ndelta\n' >"$WS/file.txt"
run_case "diff" 0 diff
run_case "diff -u" 0 diff -u

# Revert is stateful: give each client the same starting condition.
if [[ $FCC_ONLY -eq 1 ]]; then
    capture "$FCC_BIN" "$CAP/fcc" revert //...
    emit_smoke "revert" 0
else
    capture "$P4_BIN" "$CAP/p4" revert //...
    # Re-open so fcc reverts the same open edit p4 just reverted.
    if ! (cd "$WS" && "${client_env[@]}" "$FCC_BIN" edit file.txt) \
            >"$CAP/setup.stdout" 2>"$CAP/setup.stderr"; then
        fail_case "revert"
        echo "      could not re-open file for the fcc revert comparison"
        show_file_excerpt "$CAP/setup.stderr" 20
    else
        capture "$FCC_BIN" "$CAP/fcc" revert //...
        emit_compare "revert"
    fi
fi

# ---------------------------------------------------------------------------
# Summary
# ---------------------------------------------------------------------------

echo
printf 'parity: %d passed, %d failed, %d total\n' "$PASSED" "$FAILED" "$TOTAL"
if ((FAILED > 0)); then
    printf 'parity: failing cases:'
    printf ' %s' "${FAILED_NAMES[@]}"
    echo
    exit 1
fi
exit 0
