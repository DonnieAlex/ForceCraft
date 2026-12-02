#!/usr/bin/env bash
#
# ForceCraft server parity harness.
#
# Starts one fresh official reference server (p4d) and one fresh ForceCraft
# server on free loopback ports with independent temporary roots, drives both
# with the official `p4` client through the same user/client/workspace setup and
# write flow, then compares a matrix of read commands byte-for-byte (after
# normalizing only environment-dependent text).
#
# Usage: scripts/parity-server.sh [--keep] [--timeout SECONDS] [--help]
#
# See Server/PARITY.md for scope, normalization policy, and current results.

set -uo pipefail

# ---------------------------------------------------------------------------
# Location and defaults
# ---------------------------------------------------------------------------

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" >/dev/null 2>&1 && pwd)
REPO_ROOT=$(cd -- "$SCRIPT_DIR/.." >/dev/null 2>&1 && pwd)

# Cargo is not always on PATH (for example in a fresh login shell here).
export PATH="${HOME:-}/.cargo/bin:$PATH"

# Official tools are not vendored. Resolve them from PATH unless overridden.
P4D_BIN=${P4D_BIN:-$(command -v p4d 2>/dev/null || true)}
P4_BIN=${P4BIN:-$(command -v p4 2>/dev/null || true)}
SERVER_BIN=${SERVER_BIN:-"$REPO_ROOT/target/release/forcecraft"}

KEEP=0
CMD_TIMEOUT=${PARITY_TIMEOUT:-20}
SANDBOX_BASE=${PARITY_TMPDIR:-/tmp}

usage() {
    cat <<'EOF'
Usage: scripts/parity-server.sh [options]

Start a fresh official p4d and a fresh ForceCraft server, run the same
user/client/workspace setup and write flow through the official p4 client
against each, and compare a matrix of read commands. Any difference in stdout,
stderr, or exit status after environment normalization fails the run.

Options:
  --keep             Keep the temporary sandbox and its captures/logs.
  --timeout SECONDS  Per-command timeout (default: 20, or $PARITY_TIMEOUT).
  -h, --help         Show this help and exit.

Environment:
  P4D_BIN       Path to the official p4d server (default: p4d on PATH).
  P4BIN         Path to the official p4 client.
  SERVER_BIN    Path to the ForceCraft server binary.
  PARITY_TMPDIR Parent directory for the temporary sandbox (default: /tmp).
  PARITY_TIMEOUT Per-command timeout in seconds.

Exit status:
  0  all compared cases match
  1  at least one compared case diverged
  2  usage, missing tool, startup, setup, or harness failure
EOF
}

while (($#)); do
    case $1 in
        --keep) KEEP=1 ;;
        --timeout)
            shift
            [[ $# -gt 0 ]] || { echo "parity-server: --timeout needs a value" >&2; exit 2; }
            CMD_TIMEOUT=$1
            ;;
        --timeout=*) CMD_TIMEOUT=${1#*=} ;;
        -h|--help) usage; exit 0 ;;
        *)
            echo "parity-server: unknown option: $1" >&2
            usage >&2
            exit 2
            ;;
    esac
    shift
done

if ! [[ $CMD_TIMEOUT =~ ^[1-9][0-9]*$ ]]; then
    echo "parity-server: --timeout must be a positive integer" >&2
    exit 2
fi

die() {
    echo "parity-server: $*" >&2
    exit 2
}

# ---------------------------------------------------------------------------
# Tool checks
# ---------------------------------------------------------------------------

# The official server and client are not vendored in this repository. Fail
# loudly (never silently skip) so a run cannot be mistaken for parity.
[[ -n $P4D_BIN && -x $P4D_BIN ]] ||
    die "official p4d not found on PATH; set P4D_BIN=/path/to/p4d"
[[ -n $P4_BIN && -x $P4_BIN ]] ||
    die "official p4 client not found on PATH; set P4BIN=/path/to/p4"
[[ -x $SERVER_BIN ]] ||
    die "ForceCraft server not found at $SERVER_BIN; build with 'cargo build --release -p forcecraft' or set SERVER_BIN=/path/to/forcecraft"

# ---------------------------------------------------------------------------
# Sandbox, names, and cleanup
# ---------------------------------------------------------------------------

SANDBOX=$(mktemp -d "$SANDBOX_BASE/forcecraft-parity-server.XXXXXX") ||
    die "could not create a temporary sandbox under $SANDBOX_BASE"

P4D_ROOT=$SANDBOX/p4d-root
P4D_WS=$SANDBOX/p4d-workspace
P4D_HOME=$SANDBOX/p4d-home
P4D_TMP=$SANDBOX/p4d-tmp
P4D_TICKETS=$SANDBOX/p4d-tickets
P4D_ENVIRO=$SANDBOX/p4d-enviro
P4D_LOG=$SANDBOX/p4d.log
P4D_JOURNAL=$SANDBOX/p4d-journal

FC_ROOT=$SANDBOX/fc-root
FC_WS=$SANDBOX/fc-workspace
FC_HOME=$SANDBOX/fc-home
FC_TMP=$SANDBOX/fc-tmp
FC_TICKETS=$SANDBOX/fc-tickets
FC_ENVIRO=$SANDBOX/fc-enviro
FC_LOG=$SANDBOX/fc.log

CAP=$SANDBOX/capture

# p4d requires its root directory to exist; ForceCraft does too.
mkdir -p "$P4D_ROOT" "$P4D_WS" "$P4D_HOME" "$P4D_TMP" "$FC_ROOT" "$FC_WS" \
    "$FC_HOME" "$FC_TMP" "$CAP"

# Unique names per run so this harness cannot collide with another run or with
# long-lived test daemons. Both sides receive exactly the same names.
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

P4D_PID=""
FC_PID=""

# True only while the PID still belongs to the binary we started (guards
# against PID reuse during cleanup).
pid_is_binary() {
    local pid=$1 bin=$2
    [[ -n $pid ]] || return 1
    kill -0 "$pid" 2>/dev/null || return 1
    if [[ -r /proc/$pid/cmdline ]]; then
        local cmd
        cmd=$(tr '\0' ' ' <"/proc/$pid/cmdline" 2>/dev/null) || return 1
        [[ $cmd == *"$bin"* ]] || return 1
    fi
    return 0
}

stop_pid() {
    local pid=$1 bin=$2 i
    [[ -n $pid ]] || return 0
    kill -0 "$pid" 2>/dev/null || return 0
    if ! pid_is_binary "$pid" "$bin"; then
        return 0
    fi
    kill "$pid" 2>/dev/null || true
    for i in $(seq 1 40); do
        pid_is_binary "$pid" "$bin" || break
        sleep 0.05
    done
    if pid_is_binary "$pid" "$bin"; then
        kill -9 "$pid" 2>/dev/null || true
    fi
    wait "$pid" 2>/dev/null || true
}

cleanup() {
    local code=$?
    trap - EXIT INT TERM
    stop_pid "${FC_PID:-}" "$SERVER_BIN"
    stop_pid "${P4D_PID:-}" "$P4D_BIN"
    if [[ $KEEP -eq 1 ]]; then
        echo "parity-server: kept sandbox at $SANDBOX"
    else
        rm -rf "$SANDBOX"
    fi
    exit "$code"
}
trap cleanup EXIT INT TERM

# ---------------------------------------------------------------------------
# Port selection and server startup
# ---------------------------------------------------------------------------

# Print a free loopback port, avoiding the conventional P4 ports and common
# local services. A bind test is racy; startup is retried if it loses a port.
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
            if ! (exec 3<>"/dev/tcp/127.0.0.1/$p") 2>/dev/null; then
                echo "$p"
                return 0
            fi
        done
        return 1
    fi
}

wait_for_port() {
    local port=$1 pid=$2 i
    for i in $(seq 1 200); do
        if (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then
            exec 3>&-
            return 0
        fi
        kill -0 "$pid" 2>/dev/null || return 1
        sleep 0.05
    done
    return 1
}

P4D_PORT=""
FC_PORT=""

start_p4d() {
    : >"$P4D_LOG"
    env -i \
    PATH=/usr/local/bin:/usr/bin:/bin \
    HOME="$P4D_HOME" \
    TMPDIR="$P4D_TMP" \
        "$P4D_BIN" -r "$P4D_ROOT" -p "127.0.0.1:$P4D_PORT" \
        -L "$P4D_LOG" -J "$P4D_JOURNAL" -q \
        >"$SANDBOX/p4d.stdout" 2>&1 &
    P4D_PID=$!
    wait_for_port "$P4D_PORT" "$P4D_PID"
}

start_fc() {
    : >"$FC_LOG"
    env -i \
    PATH=/usr/local/bin:/usr/bin:/bin \
    HOME="$FC_HOME" \
    TMPDIR="$FC_TMP" \
    FORCECRAFT_PORT="$FC_PORT" \
    FORCECRAFT_ROOT="$FC_ROOT" \
    FORCECRAFT_BIND=127.0.0.1 \
    FORCECRAFT_SUPERUSER="$PARITY_USER" \
        "$SERVER_BIN" >>"$FC_LOG" 2>&1 &
    FC_PID=$!
    wait_for_port "$FC_PORT" "$FC_PID"
}

start_servers() {
    local attempt
    for attempt in $(seq 1 8); do
        P4D_PORT=$(pick_port) || return 1
        FC_PORT=$(pick_port) || return 1
        [[ $P4D_PORT != "$FC_PORT" ]] || continue

        if start_p4d; then
            if start_fc; then
                return 0
            fi
            echo "parity-server: ForceCraft failed to start on port $FC_PORT, retrying" >&2
            stop_pid "$FC_PID" "$SERVER_BIN"
            FC_PID=""
        else
            echo "parity-server: p4d failed to start on port $P4D_PORT, retrying" >&2
        fi
        stop_pid "$P4D_PID" "$P4D_BIN"
        P4D_PID=""
    done
    return 1
}

if ! start_servers; then
    echo "parity-server: could not start both servers" >&2
    if [[ -s $P4D_LOG ]]; then
        sed 's/^/  p4d: /' "$P4D_LOG" >&2
    fi
    if [[ -s $FC_LOG ]]; then
        sed 's/^/  forcecraft: /' "$FC_LOG" >&2
    fi
    exit 2
fi

# ---------------------------------------------------------------------------
# Deterministic client environment
# ---------------------------------------------------------------------------

# Each side gets its own HOME/TMPDIR/tickets/enviro so the two official p4
# client invocations cannot share cached state. P4CONFIG points at a name that
# does not exist in either workspace, preventing accidental config pickup.
p4d_client_env=(
    env -i
    PATH=/usr/local/bin:/usr/bin:/bin
    HOME="$P4D_HOME"
    TMPDIR="$P4D_TMP"
    LC_ALL=C
    LANG=C
    P4PORT="127.0.0.1:$P4D_PORT"
    P4USER="$PARITY_USER"
    P4CLIENT="$PARITY_CLIENT"
    P4TICKETS="$P4D_TICKETS"
    P4ENVIRO="$P4D_ENVIRO"
    P4CONFIG=".forcecraft-parity-server-no-config"
)

fc_client_env=(
    env -i
    PATH=/usr/local/bin:/usr/bin:/bin
    HOME="$FC_HOME"
    TMPDIR="$FC_TMP"
    LC_ALL=C
    LANG=C
    P4PORT="127.0.0.1:$FC_PORT"
    P4USER="$PARITY_USER"
    P4CLIENT="$PARITY_CLIENT"
    P4TICKETS="$FC_TICKETS"
    P4ENVIRO="$FC_ENVIRO"
    P4CONFIG=".forcecraft-parity-server-no-config"
)

client_env_for() {
    if [[ $1 == p4d ]]; then
        printf '%s\0' "${p4d_client_env[@]}"
    else
        printf '%s\0' "${fc_client_env[@]}"
    fi
}

workspace_for() {
    if [[ $1 == p4d ]]; then
        printf '%s' "$P4D_WS"
    else
        printf '%s' "$FC_WS"
    fi
}

# capture SIDE PREFIX [ARGS...]
# Runs the official p4 client in that side's workspace and environment, saving
# stdout, stderr, and the exit status as PREFIX.stdout/.stderr/.rc.
capture_in() {
    local side=$1 ws=$2 prefix=$3
    shift 3
    local -a env_array=()
    while IFS= read -r -d '' item; do
        env_array+=("$item")
    done < <(client_env_for "$side")

    if command -v timeout >/dev/null 2>&1; then
        (cd "$ws" && "${env_array[@]}" timeout --kill-after=2 "$CMD_TIMEOUT" "$P4_BIN" "$@") \
            >"$prefix.stdout" 2>"$prefix.stderr"
    else
        (cd "$ws" && "${env_array[@]}" "$P4_BIN" "$@") \
            >"$prefix.stdout" 2>"$prefix.stderr"
    fi
    printf '%s\n' "$?" >"$prefix.rc"
}

capture() {
    local side=$1
    shift
    local ws
    ws=$(workspace_for "$side")
    capture_in "$side" "$ws" "$@"
}

# capture_stdin SIDE PREFIX SPEC_FILE [ARGS...]
capture_stdin() {
    local side=$1 prefix=$2 input=$3
    shift 3
    local ws
    local -a env_array=()
    ws=$(workspace_for "$side")
    while IFS= read -r -d '' item; do
        env_array+=("$item")
    done < <(client_env_for "$side")

    if command -v timeout >/dev/null 2>&1; then
        (cd "$ws" && "${env_array[@]}" timeout --kill-after=2 "$CMD_TIMEOUT" "$P4_BIN" "$@" <"$input") \
            >"$prefix.stdout" 2>"$prefix.stderr"
    else
        (cd "$ws" && "${env_array[@]}" "$P4_BIN" "$@" <"$input") \
            >"$prefix.stdout" 2>"$prefix.stderr"
    fi
    printf '%s\n' "$?" >"$prefix.rc"
}

# ---------------------------------------------------------------------------
# Normalization
# ---------------------------------------------------------------------------
#
# Policy: only text that genuinely depends on the environment, the server
# implementation identity, or the run can differ. Everything else -- wording,
# flags, counts, ordering, spacing, stream placement, and exit status -- is
# compared strictly.
#
# Normalization rules (also documented in Server/PARITY.md):
#
#   p4d workspace / ForceCraft workspace          -> <WORKSPACE>
#   p4d root / ForceCraft root                    -> <SERVERROOT>
#   p4d home / ForceCraft home                    -> <HOME>
#   p4d TMPDIR / ForceCraft TMPDIR                -> <TMPDIR>
#   ticket file / enviro file                     -> <TICKETS> / <ENVIRO>
#   p4d log / journal                             -> <LOGFILE> / <JOURNAL>
#   remaining sandbox path                        -> <SANDBOX>
#   `Peer address: ...`, `Client address: ...`,
#   `Server address: ...`                         -> <ADDRESS>
#   either server port number                     -> <PORT>
#   `Server version: ...` and P4D/... or
#   ForceCraft/... tokens                         -> <SERVERVERSION>
#   `Server license: ...`                         -> <LICENSE>
#   `ServerID: ...`                               -> <SERVERID>
#   YYYY/MM/DD or YYYY-MM-DD                      -> <DATE>
#   HH:MM:SS(.fraction), including uptime         -> <TIME>
#   fstat headTime/headModTime epoch seconds       -> <TIME>
#   trailing +HHMM GMT/UTC                        -> <TZ>
#
# Deliberately NOT normalized: spec help/comment text (`reference software` vs
# `ForceCraft` headers), default protection tables, internal p4d counters,
# configure keys/values, error wording, counts, and exit status.

# Escape a literal string for use in a sed ERE with '|' as the delimiter.
sed_regex() {
    local s=$1
    s=${s//\\/\\\\}
    s=${s//./\\.}
    s=${s//|/\\|}
    s=${s//\[/\\[}
    s=${s//\]/\\]}
    s=${s//\*/\\*}
    s=${s//^/\\^}
    s=${s//\$/\\$}
    s=${s//+/\\+}
    s=${s//\?/\\?}
    s=${s//(/\\\(}
    s=${s//)/\\\)}
    s=${s//\{/\\\{}
    s=${s//\}/\\\}}
    printf '%s' "$s"
}

# Path replacements are ordered longest-first so a workspace path is not
# partially rewritten by its enclosing sandbox path.
P4D_WS_PAT=$(sed_regex "$P4D_WS")
P4D_ROOT_PAT=$(sed_regex "$P4D_ROOT")
P4D_HOME_PAT=$(sed_regex "$P4D_HOME")
P4D_TMP_PAT=$(sed_regex "$P4D_TMP")
P4D_TICKETS_PAT=$(sed_regex "$P4D_TICKETS")
P4D_ENVIRO_PAT=$(sed_regex "$P4D_ENVIRO")
P4D_LOG_PAT=$(sed_regex "$P4D_LOG")
P4D_JOURNAL_PAT=$(sed_regex "$P4D_JOURNAL")

FC_WS_PAT=$(sed_regex "$FC_WS")
FC_ROOT_PAT=$(sed_regex "$FC_ROOT")
FC_HOME_PAT=$(sed_regex "$FC_HOME")
FC_TMP_PAT=$(sed_regex "$FC_TMP")
FC_TICKETS_PAT=$(sed_regex "$FC_TICKETS")
FC_ENVIRO_PAT=$(sed_regex "$FC_ENVIRO")
FC_LOG_PAT=$(sed_regex "$FC_LOG")
FC_JOURNAL_PAT=$(sed_regex "$FC_ROOT/journal")
FC_LOG_PATH_PAT=$(sed_regex "$FC_ROOT/log")

SANDBOX_PAT=$(sed_regex "$SANDBOX")
P4D_PORT_PAT=$(sed_regex "$P4D_PORT")
FC_PORT_PAT=$(sed_regex "$FC_PORT")

normalize_stream() {
    local in=$1 out=$2
    sed -E \
        -e "s|$P4D_WS_PAT|<WORKSPACE>|g" \
        -e "s|$FC_WS_PAT|<WORKSPACE>|g" \
        -e "s|$FC_JOURNAL_PAT|<JOURNAL>|g" \
        -e "s|$FC_LOG_PATH_PAT|<LOGFILE>|g" \
        -e "s|$P4D_ROOT_PAT|<SERVERROOT>|g" \
        -e "s|$FC_ROOT_PAT|<SERVERROOT>|g" \
        -e "s|$P4D_HOME_PAT|<HOME>|g" \
        -e "s|$FC_HOME_PAT|<HOME>|g" \
        -e "s|$P4D_TMP_PAT|<TMPDIR>|g" \
        -e "s|$FC_TMP_PAT|<TMPDIR>|g" \
        -e "s|$P4D_TICKETS_PAT|<TICKETS>|g" \
        -e "s|$FC_TICKETS_PAT|<TICKETS>|g" \
        -e "s|$P4D_ENVIRO_PAT|<ENVIRO>|g" \
        -e "s|$FC_ENVIRO_PAT|<ENVIRO>|g" \
        -e "s|$P4D_LOG_PAT|<LOGFILE>|g" \
        -e "s|$FC_LOG_PAT|<LOGFILE>|g" \
        -e "s|$P4D_JOURNAL_PAT|<JOURNAL>|g" \
        -e "s|$SANDBOX_PAT|<SANDBOX>|g" \
        -e 's|^(Peer address: ).*$|\1<ADDRESS>|' \
        -e 's|^(Client address: ).*$|\1<ADDRESS>|' \
        -e 's|^(Server address: ).*$|\1<ADDRESS>|' \
        -e "s|\\b$P4D_PORT_PAT\\b|<PORT>|g" \
        -e "s|\\b$FC_PORT_PAT\\b|<PORT>|g" \
        -e 's|^(Server version: ).*$|\1<SERVERVERSION>|' \
        -e 's|\bP4D/[^ ]+|<SERVERVERSION>|g' \
        -e 's|\bForceCraft/[^ ]+|<SERVERVERSION>|g' \
        -e 's|^(Server license: ).*$|\1<LICENSE>|' \
        -e 's|^(ServerID: ).*$|\1<SERVERID>|' \
        -e 's|[0-9]{4}/[0-9]{2}/[0-9]{2}|<DATE>|g' \
        -e 's|[0-9]{4}-[0-9]{2}-[0-9]{2}|<DATE>|g' \
        -e 's|[0-9]{2}:[0-9]{2}:[0-9]{2}(\.[0-9]+)?|<TIME>|g' \
        -e 's|^(\.\.\. headTime )[0-9]+$|\1<TIME>|' \
        -e 's|^(\.\.\. headModTime )[0-9]+$|\1<TIME>|' \
        -e 's#[+-][0-9]{4} (GMT|UTC)$#<TZ>#' \
        "$in" >"$out" || {
            echo "parity-server: normalization failed for $in" >&2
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
# Setup: same user, client, workspace, and write flow on both servers
#
# These writes must succeed on both sides, but their output is not part of the
# compared read matrix; the matrix below observes the resulting state.
# ---------------------------------------------------------------------------

echo "parity-server: p4d        $P4D_BIN"
echo "parity-server: p4         $P4_BIN"
echo "parity-server: forcecraft $SERVER_BIN"
echo "parity-server: p4d port   $P4D_PORT  root $P4D_ROOT"
echo "parity-server: fc port    $FC_PORT  root $FC_ROOT"
echo "parity-server: workspace  $P4D_WS"
echo "parity-server: workspace  $FC_WS"
echo

user_spec=$SANDBOX/user.spec
{
    printf 'User:\t%s\n' "$PARITY_USER"
    printf 'Email:\t%s@example.invalid\n' "$PARITY_USER"
    printf 'FullName:\tParity User\n'
} >"$user_spec"

make_client_spec() {
    local root=$1 out=$2
    {
        printf 'Client:\t%s\n' "$PARITY_CLIENT"
        printf 'Owner:\t%s\n' "$PARITY_USER"
        printf 'Root:\t%s\n' "$root"
        printf 'Options:\tnoallwrite noclobber nocompress unlocked nomodtime normdir\n'
        printf 'SubmitOptions:\tsubmitunchanged\n'
        printf 'LineEnd:\tlocal\n'
        printf 'View:\n'
        printf '\t//depot/... //%s/...\n' "$PARITY_CLIENT"
    } >"$out"
}

p4d_client_spec=$SANDBOX/p4d-client.spec
fc_client_spec=$SANDBOX/fc-client.spec
make_client_spec "$P4D_WS" "$p4d_client_spec"
make_client_spec "$FC_WS" "$fc_client_spec"

show_capture() {
    local prefix=$1 limit=${2:-30}
    echo "      --- stdout ($prefix.stdout) ---"
    sed -n "1,${limit}p" "$prefix.stdout" | sed 's/^/      /'
    echo "      --- stderr ($prefix.stderr) ---"
    sed -n "1,${limit}p" "$prefix.stderr" | sed 's/^/      /'
    echo "      exit: $(cat "$prefix.rc" 2>/dev/null || echo '?')"
}

# require_setup SIDE LABEL [ARGS...]
require_setup() {
    local side=$1 label=$2 prefix
    shift 2
    prefix=$CAP/setup-$side-$(printf '%s' "$label" | tr -c 'A-Za-z0-9' '-')
    capture "$side" "$prefix" "$@"
    local rc
    rc=$(cat "$prefix.rc")
    if [[ $rc -ne 0 ]]; then
        echo "parity-server: setup failed on $side: $label (exit $rc)" >&2
        show_capture "$prefix" >&2
        exit 2
    fi
}

# require_setup_in SIDE CWD LABEL [ARGS...]
require_setup_in() {
    local side=$1 ws=$2 label=$3 prefix
    shift 3
    prefix=$CAP/setup-$side-$(printf '%s' "$label" | tr -c 'A-Za-z0-9' '-')
    capture_in "$side" "$ws" "$prefix" "$@"
    local rc
    rc=$(cat "$prefix.rc")
    if [[ $rc -ne 0 ]]; then
        echo "parity-server: setup failed on $side: $label (exit $rc)" >&2
        show_capture "$prefix" >&2
        exit 2
    fi
}

# require_setup_stdin SIDE LABEL SPEC_FILE [ARGS...]
require_setup_stdin() {
    local side=$1 label=$2 spec=$3 prefix
    shift 3
    prefix=$CAP/setup-$side-$(printf '%s' "$label" | tr -c 'A-Za-z0-9' '-')
    capture_stdin "$side" "$prefix" "$spec" "$@"
    local rc
    rc=$(cat "$prefix.rc")
    if [[ $rc -ne 0 ]]; then
        echo "parity-server: setup failed on $side: $label (exit $rc)" >&2
        show_capture "$prefix" >&2
        exit 2
    fi
}

# Seed identical workspace content on both sides.
mkdir -p "$P4D_WS/src" "$FC_WS/src"
printf 'alpha\nbeta\ngamma\n' >"$P4D_WS/file.txt"
printf 'nested\n' >"$P4D_WS/src/nested.txt"
printf 'alpha\nbeta\ngamma\n' >"$FC_WS/file.txt"
printf 'nested\n' >"$FC_WS/src/nested.txt"

# Identical binary content on both sides: every byte value plus a tail.
make_binary() {
    local path=$1
    {
        for i in $(seq 0 255); do
            printf "\\$(printf '%03o' "$i")"
        done
        printf '\000\377\200tail'
    } >"$path"
}
make_binary "$P4D_WS/bin.dat"
make_binary "$FC_WS/bin.dat"
BIN_MD5=$(md5sum "$P4D_WS/bin.dat" | awk '{print $1}')

setup_side() {
    local side=$1 spec
    if [[ $side == p4d ]]; then
        spec=$p4d_client_spec
    else
        spec=$fc_client_spec
    fi
    require_setup_stdin "$side" "user spec" "$user_spec" user -i
    require_setup_stdin "$side" "client spec" "$spec" client -i
    require_setup "$side" "add" add file.txt src/nested.txt
    require_setup "$side" "add binary" add -t binary bin.dat
    require_setup "$side" "submit first" submit -d "first parity change"
}

setup_side p4d
setup_side fc

# Open the same file for edit on both sides, capture the non-empty `opened`
# result before submitting, then make the same modification and submit it.
require_setup p4d "edit" edit file.txt
require_setup fc "edit" edit file.txt

# ---------------------------------------------------------------------------
# Case machinery
# ---------------------------------------------------------------------------

TOTAL=0
PASSED=0
FAILED=0
FAILED_NAMES=()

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

emit_compare() {
    local label=$1
    local p4d_rc fc_rc
    p4d_rc=$(cat "$CAP/case.p4d.rc")
    fc_rc=$(cat "$CAP/case.fc.rc")

    if [[ $p4d_rc -eq 124 || $fc_rc -eq 124 || $p4d_rc -eq 137 || $fc_rc -eq 137 ]]; then
        fail_case "$label"
        echo "      timed out after ${CMD_TIMEOUT}s (p4d rc=$p4d_rc, forcecraft rc=$fc_rc)"
        return
    fi

    canonicalize "$CAP/case.p4d"
    canonicalize "$CAP/case.fc"

    if diff -q "$CAP/case.p4d.canon" "$CAP/case.fc.canon" >/dev/null 2>&1; then
        pass_case "$label"
        return
    fi

    fail_case "$label"
    local diff_out
    diff_out=$(diff -u --label p4d --label forcecraft \
        "$CAP/case.p4d.canon" "$CAP/case.fc.canon" || true)
    echo "      exit: p4d=$p4d_rc forcecraft=$fc_rc"
    echo "      --- p4d vs forcecraft ---"
    printf '%s\n' "$diff_out" | sed -n '1,80p' | sed 's/^/      /'
    local diff_lines
    diff_lines=$(printf '%s\n' "$diff_out" | wc -l)
    if ((diff_lines > 80)); then
        echo "      ... ($((diff_lines - 80)) more diff lines)"
    fi
}

# run_case LABEL [ARGS...]
run_case() {
    local label=$1
    shift
    local base=$CAP/case

    capture p4d "$base.p4d" "$@"
    capture fc "$base.fc" "$@"
    emit_compare "$label"
}

# Keep a per-case copy for --keep inspection.
save_case_capture() {
    local label=$1
    local slug p4d_rc fc_rc
    slug=$(printf '%s' "$label" | tr -c 'A-Za-z0-9' '-')
    p4d_rc=$(cat "$CAP/case.p4d.rc" 2>/dev/null || echo 0)
    fc_rc=$(cat "$CAP/case.fc.rc" 2>/dev/null || echo 0)
    for kind in p4d fc; do
        cp "$CAP/case.$kind.stdout" "$CAP/$slug.$kind.stdout" 2>/dev/null || true
        cp "$CAP/case.$kind.stderr" "$CAP/$slug.$kind.stderr" 2>/dev/null || true
        cp "$CAP/case.$kind.rc" "$CAP/$slug.$kind.rc" 2>/dev/null || true
    done
    # A timeout has no fresh canonical form; do not copy a stale one.
    if [[ $p4d_rc -eq 124 || $fc_rc -eq 124 || $p4d_rc -eq 137 || $fc_rc -eq 137 ]]; then
        return 0
    fi
    for kind in p4d fc; do
        cp "$CAP/case.$kind.canon" "$CAP/$slug.$kind.canon" 2>/dev/null || true
    done
}

run_case_keep() {
    local label=$1
    shift
    run_case "$label" "$@"
    save_case_capture "$label"
}

# Specification forms carry an original comment/help header on ForceCraft and
# the reference server's own header on p4d. Compare the fields, not the prose.
strip_spec_comments() {
    awk '
        /^#/ { next }
        {
            blank = (NF == 0 && index($0, "\t") == 0)
            if (!seen && blank) next
            if (blank && last_blank) next
            print
            last_blank = blank
            seen = 1
        }
    ' "$1"
}

run_spec_case() {
    local label=$1
    shift
    capture p4d "$CAP/case.p4d" "$@"
    capture fc "$CAP/case.fc" "$@"
    for kind in p4d fc; do
        strip_spec_comments "$CAP/case.$kind.stdout" >"$CAP/case.$kind.stdout.fields"
        mv "$CAP/case.$kind.stdout.fields" "$CAP/case.$kind.stdout"
    done
    emit_compare "$label"
    save_case_capture "$label"
}

# Binary output cannot be canonicalized or line-compared. Require identical
# stdout/stderr bytes and verify the printed payload against the source file.
run_binary_print() {
    local label=$1
    capture p4d "$CAP/case.p4d" print //depot/bin.dat
    capture fc "$CAP/case.fc" print //depot/bin.dat
    local p4d_rc fc_rc header payload
    p4d_rc=$(cat "$CAP/case.p4d.rc")
    fc_rc=$(cat "$CAP/case.fc.rc")
    header=$(head -n 1 "$CAP/case.p4d.stdout" | wc -c)
    payload=$(tail -c +$((header + 1)) "$CAP/case.p4d.stdout" | md5sum | awk '{print $1}')
    if [[ $p4d_rc -eq $fc_rc && $p4d_rc -eq 0 && $payload == "$BIN_MD5" ]] &&
        cmp -s "$CAP/case.p4d.stdout" "$CAP/case.fc.stdout" &&
        cmp -s "$CAP/case.p4d.stderr" "$CAP/case.fc.stderr"; then
        pass_case "$label"
    else
        fail_case "$label"
        echo "      exit: p4d=$p4d_rc forcecraft=$fc_rc"
        echo "      bytes: p4d=$(wc -c <"$CAP/case.p4d.stdout") forcecraft=$(wc -c <"$CAP/case.fc.stdout")"
        echo "      payload md5: p4d=$payload source=$BIN_MD5"
    fi
    for kind in p4d fc; do
        cp "$CAP/case.$kind.stdout" "$CAP/print-binary.$kind.stdout" 2>/dev/null || true
        cp "$CAP/case.$kind.stderr" "$CAP/print-binary.$kind.stderr" 2>/dev/null || true
        cp "$CAP/case.$kind.rc" "$CAP/print-binary.$kind.rc" 2>/dev/null || true
    done
}

# ---------------------------------------------------------------------------
# Capture `opened` while the edit is pending, then submit the second revision
# on both sides so the read matrix sees the full two-revision history.
# ---------------------------------------------------------------------------

# The `opened (edit)` case must run before either side submits.
run_case_keep "opened (edit)" opened

printf 'alpha\nBETA\ngamma\ndelta\n' >"$P4D_WS/file.txt"
printf 'alpha\nBETA\ngamma\ndelta\n' >"$FC_WS/file.txt"

require_setup p4d "submit second" submit -d "second parity change"
require_setup fc "submit second" submit -d "second parity change"

# ---------------------------------------------------------------------------
# Read matrix
# ---------------------------------------------------------------------------

# Basic inventory and history.
run_case_keep "info" info
run_case_keep "depots" depots
run_case_keep "clients" clients
run_case_keep "users" users
run_case_keep "groups" groups
run_case_keep "dirs //depot/*" dirs '//depot/*'
run_case_keep "files //depot/..." files '//depot/...'
run_case_keep "files -e //depot/file.txt" files -e '//depot/file.txt'
run_case_keep "fstat //depot/file.txt" fstat '//depot/file.txt'
run_case_keep "fstat -T //depot/file.txt" fstat -T depotFile,headRev,headType '//depot/file.txt'
run_case_keep "changes" changes
run_case_keep "changes -m 1" changes -m 1
run_case_keep "changes //depot/file.txt" changes '//depot/file.txt'
run_case_keep "changes -s submitted" changes -s submitted
run_case_keep "changes -c" changes -c "$PARITY_CLIENT"
run_case_keep "changes -u" changes -u "$PARITY_USER"
run_case_keep "changes -l" changes -l
run_case_keep "clients -u" clients -u "$PARITY_USER"

# describe: -s and -du for the first (add) and second (edit) changes.
run_case_keep "describe -s 1" describe -s 1
run_case_keep "describe -ds 1" describe -ds 1
run_case_keep "describe -du 1" describe -du 1
run_case_keep "describe -s 2" describe -s 2
run_case_keep "describe -ds 2" describe -ds 2
run_case_keep "describe -du 2" describe -du 2

# File content, history, and annotation.
run_case_keep "print //depot/file.txt" print //depot/file.txt
run_case_keep "print -a //depot/file.txt" print -a //depot/file.txt
run_case_keep "print -q //depot/file.txt" print -q //depot/file.txt
run_case_keep "print -q -a //depot/file.txt" print -q -a //depot/file.txt
run_binary_print "print binary"
run_case_keep "filelog //depot/file.txt" filelog //depot/file.txt
run_case_keep "filelog -m 1 //depot/file.txt" filelog -m 1 //depot/file.txt
run_case_keep "annotate //depot/file.txt" annotate //depot/file.txt

# Client state. `opened (edit)` was captured while file.txt was open above;
# this one runs after both submits, when nothing is open.
run_case_keep "opened" opened
run_case_keep "opened -a" opened -a
run_case_keep "have" have
run_case_keep "where file.txt" where file.txt
run_case_keep "where //depot/file.txt" where '//depot/file.txt'
run_case_keep "sizes //depot/..." sizes '//depot/...'
run_case_keep "sizes -s //depot/..." sizes -s '//depot/...'

# Server inventory and configuration.
run_case_keep "counters" counters
run_case_keep "labels" labels
run_case_keep "branches" branches
run_case_keep "streams" streams
run_case_keep "servers" servers
run_case_keep "repos" repos
run_case_keep "protects" protects
run_spec_case "typemap -o" typemap -o
run_case_keep "configure show" configure show

# Spec prints (templates for objects that do not exist yet).
run_spec_case "spec client" client -o
run_spec_case "spec label" label -o "$LABEL_NAME"
run_spec_case "spec branch" branch -o "$BRANCH_NAME"
run_spec_case "spec stream" stream -o //depot/main
run_spec_case "spec job" job -o "$JOB_NAME"
run_spec_case "spec depot" depot -o depot
run_spec_case "spec user" user -o "$PARITY_USER"
run_spec_case "spec group" group -o "$GROUP_NAME"

# Negative cases: missing change, missing stream, missing file.
run_case_keep "negative change" change -o "$MISSING_CHANGE"
run_case_keep "negative stream" streams "//depot/$MISSING_STREAM"
run_case_keep "negative file" print "//depot/$MISSING_FILE"

# ---------------------------------------------------------------------------
# Stateful write/read flow after the read matrix
# ---------------------------------------------------------------------------

printf 'new\n' >"$P4D_WS/new.txt"
printf 'new\n' >"$FC_WS/new.txt"
run_case_keep "add -n new.txt" add -n new.txt
run_case_keep "add new.txt" add new.txt
run_case_keep "opened (new)" opened
run_case_keep "submit third" submit -d "third parity change"
run_case_keep "changes -m 1 (third)" changes -m 1
run_case_keep "describe -s 3" describe -s 3
run_case_keep "describe -ds 3" describe -ds 3
run_case_keep "edit file.txt (again)" edit file.txt
run_case_keep "lock file.txt" lock file.txt
run_case_keep "opened (locked)" opened
run_case_keep "unlock file.txt" unlock file.txt
run_case_keep "revert file.txt" revert file.txt
run_case_keep "sync (after revert)" sync

# ---------------------------------------------------------------------------
# Sync must not overwrite an open file. A second client submits a new head,
# then the main client syncs while its copy is open.
# ---------------------------------------------------------------------------

P4D_WS2=$SANDBOX/p4d-workspace2
FC_WS2=$SANDBOX/fc-workspace2
mkdir -p "$P4D_WS2" "$FC_WS2"
CLIENT2=parity2

make_client2_spec() {
    local root=$1 client=$2 out=$3
    {
        printf 'Client:\t%s\n' "$client"
        printf 'Owner:\t%s\n' "$PARITY_USER"
        printf 'Root:\t%s\n' "$root"
        printf 'Options:\tnoallwrite noclobber nocompress unlocked nomodtime normdir\n'
        printf 'SubmitOptions:\tsubmitunchanged\n'
        printf 'LineEnd:\tlocal\n'
        printf 'View:\n'
        printf '\t//depot/... //%s/...\n' "$client"
    } >"$out"
}

p4d_client2_spec=$SANDBOX/p4d-client2.spec
fc_client2_spec=$SANDBOX/fc-client2.spec
make_client2_spec "$P4D_WS2" "$CLIENT2" "$p4d_client2_spec"
make_client2_spec "$FC_WS2" "$CLIENT2" "$fc_client2_spec"

require_setup_stdin p4d "client2 spec" "$p4d_client2_spec" -c "$CLIENT2" client -i
require_setup_stdin fc "client2 spec" "$fc_client2_spec" -c "$CLIENT2" client -i
require_setup_in p4d "$P4D_WS2" "client2 sync" -c "$CLIENT2" sync '//depot/file.txt'
require_setup_in fc "$FC_WS2" "client2 sync" -c "$CLIENT2" sync '//depot/file.txt'
require_setup_in p4d "$P4D_WS2" "client2 edit" -c "$CLIENT2" edit file.txt
require_setup_in fc "$FC_WS2" "client2 edit" -c "$CLIENT2" edit file.txt
printf 'alpha\nBETA\ngamma\ndelta\nfrom second client\n' >"$P4D_WS2/file.txt"
printf 'alpha\nBETA\ngamma\ndelta\nfrom second client\n' >"$FC_WS2/file.txt"
require_setup_in p4d "$P4D_WS2" "client2 submit" -c "$CLIENT2" submit -d "open-file sync head"
require_setup_in fc "$FC_WS2" "client2 submit" -c "$CLIENT2" submit -d "open-file sync head"

require_setup p4d "open edit before sync" edit file.txt
require_setup fc "open edit before sync" edit file.txt
printf 'mine\n' >"$P4D_WS/file.txt"
printf 'mine\n' >"$FC_WS/file.txt"
run_case_keep "sync (open file)" sync '//depot/file.txt'
run_case_keep "fstat (open after sync)" fstat -T depotFile,haveRev,headRev file.txt
run_case_keep "resolve -n (open after sync)" resolve -n
run_case_keep "sync -f (open file)" sync -f '//depot/file.txt'
run_case_keep "submit (unresolved)" submit -d "unresolved"
run_case_keep "changes -s pending (unresolved)" changes -s pending
run_case_keep "opened (after open sync)" opened
run_case_keep "revert (after open sync)" revert file.txt

# ---------------------------------------------------------------------------
# Summary
# ---------------------------------------------------------------------------

echo
printf 'parity-server: %d passed, %d failed, %d total\n' "$PASSED" "$FAILED" "$TOTAL"
if ((FAILED > 0)); then
    printf 'parity-server: failing cases:'
    printf ' %s' "${FAILED_NAMES[@]}"
    echo
    exit 1
fi
exit 0
