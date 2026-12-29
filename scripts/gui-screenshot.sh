#!/usr/bin/env bash
#
# Capture deterministic GUI frames for one view or a set of primary views.
#
# The helper starts a disposable ForceCraft server on a free loopback port,
# seeds a small real workspace, launches the GUI on an X11/Xwayland display or a
# private Xvfb display, waits until the initial load and any selection hook have
# settled, and writes the rendered frame as a PPM (or PNG when ImageMagick is
# available). It never contacts a hosted service and never builds anything.
#
# The GUI already exposes the capture hooks; this script is the repeatable
# driver around them:
#   FORCECRAFT_GUI_SCREENSHOT       output PPM path
#   FORCECRAFT_GUI_SCREENSHOT_EXIT  close after the frame is written
#   FORCECRAFT_GUI_SCREENSHOT_READY wait for the settled state
#   FORCECRAFT_GUI_READY_FILE       marker written once the view settles
#   FORCECRAFT_GUI_TAB              initial tab
#   FORCECRAFT_GUI_SELECT/_OPEN     selection-driven views
#   FORCECRAFT_GUI_FIND             Find File query
#
# Usage:
#   scripts/gui-screenshot.sh --out PATH --view NAME [options]
#   scripts/gui-screenshot.sh --out-dir DIR --view NAME --view NAME ... [options]
#   scripts/gui-screenshot.sh --check [options]
#   scripts/gui-screenshot.sh --smoke [options]
#
# Exit status: 0 capture written, 1 capture/seed failure, 2 usage or missing
# prerequisite (binary, display, tool).

set -uo pipefail

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" >/dev/null 2>&1 && pwd)
REPO_ROOT=$(cd -- "$SCRIPT_DIR/.." >/dev/null 2>&1 && pwd)

GUI_BIN=${GUI_BIN:-}
SERVER_BIN=${SERVER_BIN:-"$REPO_ROOT/target/release/forcecraft"}
FCC=${FCC:-"$REPO_ROOT/target/release/fcc"}
XVFB_BIN=${XVFB:-Xvfb}

VIEWS=()
OUT=""
OUT_DIR=""
START_NUMBER=1
FORMAT=""
SELECT_PATH=""
LAUNCH_PATH=""
FIND_PATTERN=""
FIND_SCOPE=""
EXTRA_GUI_ENV=()
SETTINGS_EXTRA=""
SEED_SCRIPT=""
AFTER_SCRIPT=""
DELAY=240
READY_MODE=1
RUN_TIMEOUT=60
WINDOW_W=1600
WINDOW_H=1000
KEEP=0
CHECK=0
SMOKE=0
PORT_OVERRIDE=""

DEFAULT_SELECT="//depot/src/hello.txt"
ALL_VIEWS=(
    files pending submitted history workspaces streams branches labels jobs
    groups streamgraph dashboard
)

SERVER_PID=""
GUI_PID=""
XVFB_PID=""
PORT=""
USE_XVFB=0
SANDBOX=""
SRV_ROOT=""
WS=""
HOME_DIR=""
TMP_DIR=""
SERVER_LOG=""
TICKETS=""
ENVIRO=""
USER_NAME="accept"
CLIENT_NAME="accept-ws"
FCC_TIMEOUT=20

usage() {
    cat <<'EOF'
Usage: scripts/gui-screenshot.sh [options]

Capture a GUI frame against a disposable loopback server and display.

Required (unless --check or --smoke):
  --view NAME       view to capture; repeat for a set. Primary views:
                    files, pending, submitted, history, workspaces, streams,
                    branches, labels, jobs, groups, streamgraph, dashboard.
                    Selection-driven views: history, revgraph, tlv, diff,
                    preview (default path //depot/src/hello.txt) and
                    find (requires --find). Use "all" for the primary set.
  --out PATH        single-view output path (.ppm or .png)
  --out-dir DIR     output directory for one or more views; files are named
                    NNN-<view>.<format>

Options:
  --start-number N  first number for --out-dir (default: 1)
  --format FMT      ppm or png (default: from --out suffix, else ppm)
  --select PATH     depot or workspace path for selection-driven views
  --launch PATH     pass a real argv launch path to the GUI (desktop-entry path)
  --find PATTERN    pattern for the find view
  --find-scope S    optional Find File scope
  --env NAME=VALUE  extra FORCECRAFT_GUI_* hook for the GUI (repeatable)
  --settings-extra F
                    append key=value lines from F to the isolated settings;
                    @SERVER@, @PORT@, @USER@, @CLIENT@ and @WS@ are expanded
  --seed-script F   run F with the seeded client environment after the base
                    seed; F can call "$FCC" and write extra server data
  --after-script F  run F with the seeded client environment after the
                    captures; F can call "$FCC" to verify server state
  --size WxH        GUI window size (default: 1600x1000)
  --delay N         frame delay for binaries without the readiness hook
                    (default: 240)
  --no-ready        capture on --delay instead of the readiness hook; use it
                    when a view needs a timed refresh after the initial load
  --timeout SECS    per-GUI launch timeout (default: 60)
  --port PORT       loopback server port (default: a free port)
  --gui PATH        forcecraft-gui binary (default: target/debug, then release)
  --server PATH     forcecraft server binary (default: target/release)
  --fcc PATH        fcc client binary (default: target/release/fcc)
  --keep            keep the sandbox, server log and PPM frames
  --check           validate prerequisites and print the capture plan; do not
                    start a server or GUI
  --smoke           capture the Files view into the sandbox and validate the
                    PPM; removes the frame unless --keep is also given
  -h, --help        show this help and exit

Environment:
  GUI_BIN, SERVER_BIN, FCC   binary overrides
  XVFB                       Xvfb binary or an absent path to force the
                             no-display error
  FORCECRAFT_GUI_SHOT_TMPDIR parent for the sandbox (default: TMPDIR or
                             /tmp/opencode when writable)

The GUI capture hooks are inert unless set: FORCECRAFT_GUI_SCREENSHOT,
FORCECRAFT_GUI_SCREENSHOT_EXIT, FORCECRAFT_GUI_SCREENSHOT_READY,
FORCECRAFT_GUI_READY_FILE, FORCECRAFT_GUI_TAB, FORCECRAFT_GUI_SELECT,
FORCECRAFT_GUI_OPEN and FORCECRAFT_GUI_FIND. This helper sets them for you;
the names are listed for troubleshooting.

The helper never builds, never runs parity/CI, never uses pkill/killall and
only stops processes it started. It needs an X11 or Xvfb display because the
PPM hook uses egui's screenshot event; a Wayland-only session without XWayland
is refused with a clear reason. PNG output additionally needs ImageMagick.
EOF
}

log() { printf 'gui-screenshot: %s\n' "$*" >&2; }
die() {
    printf 'gui-screenshot: error: %s\n' "$*" >&2
    exit 2
}
fail() {
    printf 'gui-screenshot: %s\n' "$*" >&2
    exit 1
}

need_value() {
    [[ $# -ge 2 && -n $2 ]] || die "$1 needs a value"
}

while (( $# > 0 )); do
    case "$1" in
        --view) need_value "$1" "${2:-}"; VIEWS+=("$2"); shift 2 ;;
        --view=*) VIEWS+=("${1#*=}"); shift ;;
        --out) need_value "$1" "${2:-}"; OUT=$2; shift 2 ;;
        --out=*) OUT=${1#*=}; shift ;;
        --out-dir) need_value "$1" "${2:-}"; OUT_DIR=$2; shift 2 ;;
        --out-dir=*) OUT_DIR=${1#*=}; shift ;;
        --start-number) need_value "$1" "${2:-}"; START_NUMBER=$2; shift 2 ;;
        --start-number=*) START_NUMBER=${1#*=}; shift ;;
        --format) need_value "$1" "${2:-}"; FORMAT=$2; shift 2 ;;
        --format=*) FORMAT=${1#*=}; shift ;;
        --select) need_value "$1" "${2:-}"; SELECT_PATH=$2; shift 2 ;;
        --select=*) SELECT_PATH=${1#*=}; shift ;;
        --launch) need_value "$1" "${2:-}"; LAUNCH_PATH=$2; shift 2 ;;
        --launch=*) LAUNCH_PATH=${1#*=}; shift ;;
        --find) need_value "$1" "${2:-}"; FIND_PATTERN=$2; shift 2 ;;
        --find=*) FIND_PATTERN=${1#*=}; shift ;;
        --find-scope) need_value "$1" "${2:-}"; FIND_SCOPE=$2; shift 2 ;;
        --find-scope=*) FIND_SCOPE=${1#*=}; shift ;;
        --env) need_value "$1" "${2:-}"; EXTRA_GUI_ENV+=("$2"); shift 2 ;;
        --env=*) EXTRA_GUI_ENV+=("${1#*=}"); shift ;;
        --settings-extra) need_value "$1" "${2:-}"; SETTINGS_EXTRA=$2; shift 2 ;;
        --settings-extra=*) SETTINGS_EXTRA=${1#*=}; shift ;;
        --seed-script) need_value "$1" "${2:-}"; SEED_SCRIPT=$2; shift 2 ;;
        --seed-script=*) SEED_SCRIPT=${1#*=}; shift ;;
        --after-script) need_value "$1" "${2:-}"; AFTER_SCRIPT=$2; shift 2 ;;
        --after-script=*) AFTER_SCRIPT=${1#*=}; shift ;;
        --size) need_value "$1" "${2:-}"; WINDOW_SIZE=$2; shift 2 ;;
        --size=*) WINDOW_SIZE=${1#*=}; shift ;;
        --delay) need_value "$1" "${2:-}"; DELAY=$2; shift 2 ;;
        --delay=*) DELAY=${1#*=}; shift ;;
        --no-ready) READY_MODE=0; shift ;;
        --timeout) need_value "$1" "${2:-}"; RUN_TIMEOUT=$2; shift 2 ;;
        --timeout=*) RUN_TIMEOUT=${1#*=}; shift ;;
        --port) need_value "$1" "${2:-}"; PORT_OVERRIDE=$2; shift 2 ;;
        --port=*) PORT_OVERRIDE=${1#*=}; shift ;;
        --gui) need_value "$1" "${2:-}"; GUI_BIN=$2; shift 2 ;;
        --gui=*) GUI_BIN=${1#*=}; shift ;;
        --server) need_value "$1" "${2:-}"; SERVER_BIN=$2; shift 2 ;;
        --server=*) SERVER_BIN=${1#*=}; shift ;;
        --fcc) need_value "$1" "${2:-}"; FCC=$2; shift 2 ;;
        --fcc=*) FCC=${1#*=}; shift ;;
        --keep) KEEP=1; shift ;;
        --check) CHECK=1; shift ;;
        --smoke) SMOKE=1; shift ;;
        -h|--help) usage; exit 0 ;;
        --) shift; (( $# == 0 )) || die "unexpected argument: $1" ;;
        -*) die "unknown option: $1 (try --help)" ;;
        *) die "unexpected argument: $1 (try --help)" ;;
    esac
done

if [[ -n ${WINDOW_SIZE:-} ]]; then
    [[ $WINDOW_SIZE =~ ^([0-9]+)x([0-9]+)$ ]] ||
        die "--size must look like 1600x1000"
    WINDOW_W=${BASH_REMATCH[1]}
    WINDOW_H=${BASH_REMATCH[2]}
fi
[[ $WINDOW_W =~ ^[0-9]+$ && $WINDOW_H =~ ^[0-9]+$ ]] ||
    die "window dimensions must be positive integers"
(( WINDOW_W >= 1000 && WINDOW_W <= 10000 && WINDOW_H >= 700 && WINDOW_H <= 10000 )) ||
    die "window size is outside the GUI bounds (1000..10000 by 700..10000)"
[[ $DELAY =~ ^[1-9][0-9]*$ ]] || die "--delay must be a positive integer"
[[ $RUN_TIMEOUT =~ ^[1-9][0-9]*$ ]] || die "--timeout must be a positive integer"
[[ $START_NUMBER =~ ^[1-9][0-9]*$ ]] || die "--start-number must be a positive integer"
if [[ -n $PORT_OVERRIDE ]]; then
    [[ $PORT_OVERRIDE =~ ^[0-9]+$ ]] && (( PORT_OVERRIDE > 0 && PORT_OVERRIDE < 65536 )) ||
        die "--port must be 1-65535"
fi
if [[ -n $FORMAT ]]; then
    FORMAT=${FORMAT,,}
    [[ $FORMAT == ppm || $FORMAT == png ]] || die "--format must be ppm or png"
fi
for assignment in "${EXTRA_GUI_ENV[@]}"; do
    [[ $assignment == *=* ]] || die "--env needs NAME=VALUE: $assignment"
    local_name=${assignment%%=*}
    [[ $local_name =~ ^FORCECRAFT_GUI_[A-Z0-9_]+$ ]] ||
        die "--env only accepts FORCECRAFT_GUI_* names: $local_name"
done
[[ -z $SETTINGS_EXTRA || -r $SETTINGS_EXTRA ]] ||
    die "--settings-extra is not readable: $SETTINGS_EXTRA"
[[ -z $SEED_SCRIPT || -r $SEED_SCRIPT ]] ||
    die "--seed-script is not readable: $SEED_SCRIPT"
[[ -z $AFTER_SCRIPT || -r $AFTER_SCRIPT ]] ||
    die "--after-script is not readable: $AFTER_SCRIPT"

# ---------------------------------------------------------------------------
# View mapping and output planning
# ---------------------------------------------------------------------------

expand_views() {
    local -a expanded=()
    local -A seen=()
    local view
    if (( ${#VIEWS[@]} == 0 )); then
        VIEWS=(files)
    fi
    for view in "${VIEWS[@]}"; do
        view=${view,,}
        if [[ $view == all ]]; then
            local primary
            for primary in "${ALL_VIEWS[@]}"; do
                [[ -n ${seen[$primary]:-} ]] && continue
                seen[$primary]=1
                expanded+=("$primary")
            done
            continue
        fi
        [[ -n ${seen[$view]:-} ]] && continue
        seen[$view]=1
        expanded+=("$view")
    done
    (( ${#expanded[@]} > 0 )) || die "no views selected"
    VIEWS=("${expanded[@]}")
}

VIEW_TAB=""
VIEW_OPEN=""
VIEW_SELECT=""
VIEW_FIND=""
VIEW_FIND_SCOPE=""

map_view() {
    local view=$1
    VIEW_TAB=""
    VIEW_OPEN=""
    VIEW_SELECT=""
    VIEW_FIND=""
    VIEW_FIND_SCOPE=""
    case "$view" in
        files|pending|submitted|workspaces|streams|branches|labels|jobs|groups|streamgraph|dashboard)
            VIEW_TAB=$view
            ;;
        history)
            VIEW_TAB=history
            VIEW_OPEN=history
            VIEW_SELECT=${SELECT_PATH:-$DEFAULT_SELECT}
            ;;
        revgraph)
            VIEW_TAB=history
            VIEW_OPEN=revgraph
            VIEW_SELECT=${SELECT_PATH:-$DEFAULT_SELECT}
            ;;
        tlv)
            VIEW_TAB=history
            VIEW_OPEN=tlv
            VIEW_SELECT=${SELECT_PATH:-$DEFAULT_SELECT}
            ;;
        diff)
            VIEW_TAB=files
            VIEW_OPEN=diff
            VIEW_SELECT=${SELECT_PATH:-$DEFAULT_SELECT}
            ;;
        preview)
            VIEW_TAB=files
            VIEW_OPEN=preview
            VIEW_SELECT=${SELECT_PATH:-$DEFAULT_SELECT}
            ;;
        find)
            VIEW_TAB=files
            [[ -n $FIND_PATTERN ]] || die "view 'find' needs --find PATTERN"
            VIEW_FIND=$FIND_PATTERN
            VIEW_FIND_SCOPE=$FIND_SCOPE
            ;;
        *)
            die "unknown view '$view' (try --help)"
            ;;
    esac
}

expand_views
for view in "${VIEWS[@]}"; do
    map_view "$view"
done

if (( SMOKE == 0 && CHECK == 0 )); then
    if [[ -n $OUT && -n $OUT_DIR ]]; then
        die "use --out or --out-dir, not both"
    fi
    if [[ -z $OUT && -z $OUT_DIR ]]; then
        die "specify --out PATH for one view or --out-dir DIR for a set"
    fi
    if [[ -n $OUT && ${#VIEWS[@]} -ne 1 ]]; then
        die "--out is for exactly one view; use --out-dir for a set"
    fi
fi

if [[ -z $FORMAT ]]; then
    if [[ -n $OUT && $OUT == *.png ]]; then
        FORMAT=png
    elif [[ -n $OUT && $OUT == *.ppm ]]; then
        FORMAT=ppm
    else
        FORMAT=ppm
    fi
fi

# ---------------------------------------------------------------------------
# Prerequisites
# ---------------------------------------------------------------------------

require_exec() {
    [[ -x $1 ]] || die "$2 not found or not executable: $1"
}
need_cmd() {
    command -v "$1" >/dev/null 2>&1 || die "required command not found: $1"
}

need_cmd mktemp
need_cmd timeout
need_cmd bash
need_cmd grep
need_cmd sed
need_cmd tr
need_cmd head
need_cmd tail

if [[ -z $GUI_BIN ]]; then
    if [[ -x $REPO_ROOT/target/debug/forcecraft-gui ]]; then
        GUI_BIN=$REPO_ROOT/target/debug/forcecraft-gui
    else
        GUI_BIN=$REPO_ROOT/target/release/forcecraft-gui
    fi
fi
require_exec "$GUI_BIN" "GUI binary (build it with: cargo build -p forcecraft-gui)"
require_exec "$SERVER_BIN" "server binary (build it with: cargo build --release -p forcecraft)"
require_exec "$FCC" "fcc client (build it with: cargo build --release -p forcecraft-client)"

# The seeder changes directory, so keep absolute paths for the binaries.
absolute_path() {
    local path=$1
    if [[ $path == */* ]]; then
        (cd -- "$(dirname -- "$path")" && printf '%s/%s\n' "$PWD" "$(basename -- "$path")")
    else
        command -v "$path"
    fi
}
GUI_BIN=$(absolute_path "$GUI_BIN")
SERVER_BIN=$(absolute_path "$SERVER_BIN")
FCC=$(absolute_path "$FCC")
[[ -z $SETTINGS_EXTRA ]] || SETTINGS_EXTRA=$(absolute_path "$SETTINGS_EXTRA")
[[ -z $SEED_SCRIPT ]] || SEED_SCRIPT=$(absolute_path "$SEED_SCRIPT")
[[ -z $AFTER_SCRIPT ]] || AFTER_SCRIPT=$(absolute_path "$AFTER_SCRIPT")

if [[ $FORMAT == png ]]; then
    if command -v magick >/dev/null 2>&1; then
        PNG_CONVERT=magick
    elif command -v convert >/dev/null 2>&1; then
        PNG_CONVERT=convert
    else
        die "PNG output needs ImageMagick (magick or convert); use --format ppm"
    fi
fi

TMP_PARENT=${FORCECRAFT_GUI_SHOT_TMPDIR:-${TMPDIR:-/tmp/opencode}}
[[ -d $TMP_PARENT && -w $TMP_PARENT ]] || TMP_PARENT=${TMPDIR:-/tmp}
[[ -d $TMP_PARENT && -w $TMP_PARENT ]] || die "no writable temporary directory"

display_usable() {
    local display=$1
    if command -v xdpyinfo >/dev/null 2>&1; then
        xdpyinfo -display "$display" >/dev/null 2>&1
    else
        [[ -S "/tmp/.X11-unix/X${display#:}" ]]
    fi
}

setup_display() {
    if [[ -n ${DISPLAY:-} ]] && display_usable "$DISPLAY"; then
        log "display: $DISPLAY"
        return 0
    fi
    if command -v "$XVFB_BIN" >/dev/null 2>&1; then
        local number=99
        while [[ -e /tmp/.X11-unix/X$number || -e /tmp/.X$number-lock ]]; do
            number=$((number + 1))
        done
        log "starting private Xvfb on :$number"
        "$XVFB_BIN" ":$number" -screen 0 "${WINDOW_W}x${WINDOW_H}x24" \
            -nolisten tcp >"$SANDBOX/xvfb.log" 2>&1 &
        XVFB_PID=$!
        export DISPLAY=":$number"
        USE_XVFB=1
        local i
        for i in $(seq 1 100); do
            display_usable "$DISPLAY" && return 0
            kill -0 "$XVFB_PID" 2>/dev/null || break
            sleep 0.05
        done
        [[ -s $SANDBOX/xvfb.log ]] && tail -n 20 "$SANDBOX/xvfb.log" >&2
        die "Xvfb did not become usable on $DISPLAY"
    fi
    die "no usable X11 display: DISPLAY is unset or unreachable and Xvfb ($XVFB_BIN) is not installed.
  Start Xwayland/Xorg and export DISPLAY, or install Xvfb and rerun."
}

# ---------------------------------------------------------------------------
# Sandbox, cleanup and server
# ---------------------------------------------------------------------------

SANDBOX=$(mktemp -d "$TMP_PARENT/gui-screenshot.XXXXXX") ||
    die "could not create a temporary sandbox"
SRV_ROOT=$SANDBOX/server-root
WS=$SANDBOX/workspace
if [[ -n $LAUNCH_PATH ]]; then
    # Let a caller name a file in the seeded workspace without knowing the
    # temporary sandbox path in advance.
    LAUNCH_PATH=${LAUNCH_PATH//@WS@/$WS}
fi
HOME_DIR=$SANDBOX/home
TMP_DIR=$SANDBOX/tmp
SERVER_LOG=$SANDBOX/server.log
TICKETS=$SANDBOX/tickets
ENVIRO=$SANDBOX/enviro
mkdir -p "$SRV_ROOT" "$WS" "$HOME_DIR" "$TMP_DIR"

cleanup() {
    local code=$?
    trap - EXIT INT TERM
    if [[ -n $GUI_PID ]] && kill -0 "$GUI_PID" 2>/dev/null; then
        kill "$GUI_PID" 2>/dev/null || true
        wait "$GUI_PID" 2>/dev/null || true
    fi
    if [[ -n $SERVER_PID ]] && kill -0 "$SERVER_PID" 2>/dev/null; then
        kill "$SERVER_PID" 2>/dev/null || true
        wait "$SERVER_PID" 2>/dev/null || true
    fi
    if [[ -n $XVFB_PID ]] && kill -0 "$XVFB_PID" 2>/dev/null; then
        kill "$XVFB_PID" 2>/dev/null || true
        wait "$XVFB_PID" 2>/dev/null || true
    fi
    if (( KEEP == 1 )); then
        log "kept sandbox: $SANDBOX"
    else
        rm -rf "$SANDBOX"
    fi
    exit "$code"
}
trap cleanup EXIT INT TERM

if (( CHECK == 1 )); then
    setup_display
    log "gui:    $GUI_BIN"
    log "server: $SERVER_BIN"
    log "fcc:    $FCC"
    log "format: $FORMAT"
    log "size:   ${WINDOW_W}x${WINDOW_H}"
    log "views:  ${VIEWS[*]}"
    if (( READY_MODE == 1 )); then
        log "capture: readiness-gated PPM with --delay $DELAY as fallback"
    else
        log "capture: PPM after --delay $DELAY frames (no readiness gate)"
    fi
    log "check: ready"
    exit 0
fi

setup_display

pick_port() {
    if [[ -n $PORT_OVERRIDE ]]; then
        printf '%s\n' "$PORT_OVERRIDE"
        return 0
    fi
    if command -v python3 >/dev/null 2>&1; then
        local chosen
        chosen=$(python3 - <<'PY'
import random, socket, sys
excluded = {1666, 1667, 1910, 1950, 1961}
for _ in range(500):
    port = random.randint(20000, 60000)
    if port in excluded:
        continue
    sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    try:
        sock.bind(("127.0.0.1", port))
    except OSError:
        continue
    finally:
        sock.close()
    print(port)
    sys.exit(0)
sys.exit(1)
PY
        ) || return 1
        [[ -n $chosen ]] || return 1
        printf '%s\n' "$chosen"
        return 0
    fi
    local i port
    for i in $(seq 1 300); do
        port=$(( (RANDOM << 15 | RANDOM) % 40000 + 20000 ))
        case $port in
            1666|1667|1910|1950|1961) continue ;;
        esac
        if ! (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then
            printf '%s\n' "$port"
            return 0
        fi
    done
    return 1
}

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
            FORCECRAFT_ALLOW_LOCAL_WORKSPACE_IO=1 \
            FORCECRAFT_SUPERUSER="$USER_NAME" \
            "$SERVER_BIN" >>"$SERVER_LOG" 2>&1 &
        SERVER_PID=$!
        for i in $(seq 1 200); do
            if grep -q "listening on 127.0.0.1:$port" "$SERVER_LOG" 2>/dev/null; then
                PORT=$port
                return 0
            fi
            kill -0 "$SERVER_PID" 2>/dev/null || break
            sleep 0.05
        done
        if kill -0 "$SERVER_PID" 2>/dev/null; then
            kill "$SERVER_PID" 2>/dev/null || true
        fi
        wait "$SERVER_PID" 2>/dev/null || true
        SERVER_PID=""
        log "port $port unusable, retrying"
    done
    return 1
}

if ! start_server; then
    [[ -s $SERVER_LOG ]] && sed 's/^/  server: /' "$SERVER_LOG" >&2
    fail "could not start the disposable ForceCraft server"
fi
log "server: 127.0.0.1:$PORT (root $SRV_ROOT)"

# ---------------------------------------------------------------------------
# Seed data through fcc
# ---------------------------------------------------------------------------

client_env=(
    env -i
    PATH=/usr/local/bin:/usr/bin:/bin
    HOME="$HOME_DIR"
    TMPDIR="$TMP_DIR"
    LC_ALL=C
    LANG=C
    P4PORT="127.0.0.1:$PORT"
    P4USER="$USER_NAME"
    P4CLIENT="$CLIENT_NAME"
    P4TICKETS="$TICKETS"
    P4ENVIRO="$ENVIRO"
    P4CONFIG="$SANDBOX/no-config"
)

run_fcc() {
    local label=$1
    shift
    local out=$SANDBOX/fcc.out
    local err=$SANDBOX/fcc.err
    if (cd "$WS" && "${client_env[@]}" timeout --kill-after=2 "$FCC_TIMEOUT" "$FCC" "$@" >"$out" 2>"$err"); then
        return 0
    fi
    printf 'gui-screenshot: fcc %s failed:\n' "$label" >&2
    sed 's/^/  stdout: /' "$out" >&2
    sed 's/^/  stderr: /' "$err" >&2
    fail "workspace seed failed"
}

run_fcc_stdin() {
    local label=$1 spec=$2
    shift 2
    local out=$SANDBOX/fcc.out
    local err=$SANDBOX/fcc.err
    if (cd "$WS" && "${client_env[@]}" timeout --kill-after=2 "$FCC_TIMEOUT" "$FCC" "$@" <"$spec" >"$out" 2>"$err"); then
        return 0
    fi
    printf 'gui-screenshot: fcc %s failed:\n' "$label" >&2
    sed 's/^/  stdout: /' "$out" >&2
    sed 's/^/  stderr: /' "$err" >&2
    fail "workspace seed failed"
}

run_fcc_optional() {
    local label=$1 spec=$2
    shift 2
    if (cd "$WS" && "${client_env[@]}" timeout --kill-after=2 "$FCC_TIMEOUT" "$FCC" "$@" <"$spec" >/dev/null 2>"$SANDBOX/$label.err"); then
        log "seeded $label"
    else
        log "warning: optional seed $label failed; its view may be empty"
        sed 's/^/  /' "$SANDBOX/$label.err" >&2
    fi
}

seed() {
    local spec=$SANDBOX/spec
    printf 'User:\t%s\nEmail:\t%s@example.invalid\nFullName:\t%s\n' \
        "$USER_NAME" "$USER_NAME" "$USER_NAME" >"$spec"
    run_fcc_stdin "user spec" "$spec" user -i
    printf 'Client:\t%s\nOwner:\t%s\nRoot:\t%s\nOptions:\tnoallwrite noclobber nocompress unlocked nomodtime normdir\nSubmitOptions:\tsubmitunchanged\nLineEnd:\tlocal\nView:\n\t//depot/... //%s/...\n' \
        "$CLIENT_NAME" "$USER_NAME" "$WS" "$CLIENT_NAME" >"$spec"
    run_fcc_stdin "client spec" "$spec" client -i

    mkdir -p "$WS/src" "$WS/docs"
    printf 'hello from the seed\n' >"$WS/src/hello.txt"
    printf 'fn main() {\n    println!("seed");\n}\n' >"$WS/src/main.rs"
    printf 'Seed notes for the capture workspace.\n' >"$WS/docs/readme.md"
    run_fcc "add" add src/hello.txt src/main.rs docs/readme.md
    run_fcc "submit base" submit -d "Seed base revision"

    printf 'hello from the second revision\n' >"$WS/src/hello.txt"
    run_fcc "edit hello" edit src/hello.txt
    run_fcc "submit second" submit -d "Seed second revision"

    run_fcc "edit pending" edit src/hello.txt
    printf 'pending local change\n' >>"$WS/src/hello.txt"

    printf 'Label:\tLAB-1\nOwner:\t%s\nView:\n\t//depot/...\n' "$USER_NAME" >"$spec"
    run_fcc_optional "label LAB-1" "$spec" label -i
    printf 'Branch:\tBR-1\nView:\n\t//depot/... //BR-1/...\n' >"$spec"
    run_fcc_optional "branch BR-1" "$spec" branch -i
    printf 'Job:\tJOB-001\nStatus:\topen\nUser:\t%s\nDescription:\tScreenshot seed job\n' "$USER_NAME" >"$spec"
    run_fcc_optional "job JOB-001" "$spec" job -i
    printf 'Group:\taccept-group\nUsers:\t%s\n' "$USER_NAME" >"$spec"
    run_fcc_optional "group accept-group" "$spec" group -i
}

seed

if [[ -n $SEED_SCRIPT ]]; then
    log "running extra seed: $SEED_SCRIPT"
    if ! (cd "$WS" && "${client_env[@]}" FCC="$FCC" WS="$WS" \
        SERVER_ROOT="$SRV_ROOT" PORT="$PORT" \
        timeout --kill-after=2 "$FCC_TIMEOUT" bash "$SEED_SCRIPT") \
        >"$SANDBOX/seed-extra.out" 2>&1; then
        sed 's/^/  seed: /' "$SANDBOX/seed-extra.out" >&2
        fail "extra seed script failed"
    fi
fi

# ---------------------------------------------------------------------------
# Capture
# ---------------------------------------------------------------------------

write_settings() {
    local path=$1
    cat >"$path" <<EOF
server=127.0.0.1:$PORT
user=$USER_NAME
client=$CLIENT_NAME
cwd=$WS
insecure=false
ui.version=1
ui.window_w=$WINDOW_W
ui.window_h=$WINDOW_H
EOF
    if [[ -n $SETTINGS_EXTRA ]]; then
        local line
        while IFS= read -r line || [[ -n $line ]]; do
            line=${line%$'\r'}
            [[ -z ${line//[[:space:]]/} || $line == \#* ]] && continue
            [[ $line == *=* ]] || die "--settings-extra line has no '=': $line"
            line=${line//@SERVER@/127.0.0.1:$PORT}
            line=${line//@PORT@/$PORT}
            line=${line//@USER@/$USER_NAME}
            line=${line//@CLIENT@/$CLIENT_NAME}
            line=${line//@WS@/$WS}
            printf '%s\n' "$line" >>"$path"
        done <"$SETTINGS_EXTRA"
    fi
    chmod 600 "$path"
}

validate_ppm() {
    local path=$1
    local magic width height max
    read -r magic width height max < <(head -n 3 "$path" | tr '\n' ' ')
    [[ $magic == P6 ]] || fail "capture $path is not a binary PPM: $magic"
    [[ $width =~ ^[1-9][0-9]*$ && $height =~ ^[1-9][0-9]*$ && $max == 255 ]] ||
        fail "capture $path has an invalid PPM header: '$magic $width $height $max'"
    local pixels=$((width * height * 3))
    local size
    size=$(wc -c <"$path")
    (( size > pixels && size <= pixels + 64 )) ||
        fail "capture $path is truncated or oversized ($size bytes for ${width}x${height})"
    PPM_WIDTH=$width
    PPM_HEIGHT=$height
    PPM_BYTES=$size
}

capture_view() {
    local view=$1
    local out=$2
    map_view "$view"
    local settings=$SANDBOX/settings-$view.conf
    local ready=$SANDBOX/ready-$view
    local log=$SANDBOX/gui-$view.log
    local socket=$SANDBOX/gui-$view.sock
    local -a env_cmd=(env -u WAYLAND_DISPLAY)
    local -a env_vars=(
        DISPLAY="$DISPLAY"
        WINIT_UNIX_BACKEND=x11
        FORCECRAFT_GUI_SETTINGS="$settings"
        FORCECRAFT_GUI_SOCKET="$socket"
        FORCECRAFT_GUI_SCREENSHOT="$out"
        FORCECRAFT_GUI_SCREENSHOT_EXIT=1
        FORCECRAFT_GUI_SCREENSHOT_DELAY="$DELAY"
    )
    if (( READY_MODE == 1 )); then
        env_vars+=(
            FORCECRAFT_GUI_SCREENSHOT_READY=1
            FORCECRAFT_GUI_READY_FILE="$ready"
        )
    fi
    if (( USE_XVFB == 1 )); then
        env_cmd+=(-u XAUTHORITY)
    fi
    [[ -n $VIEW_TAB ]] && env_vars+=(FORCECRAFT_GUI_TAB="$VIEW_TAB")
    [[ -n $VIEW_SELECT ]] && env_vars+=(FORCECRAFT_GUI_SELECT="$VIEW_SELECT")
    [[ -n $VIEW_OPEN ]] && env_vars+=(FORCECRAFT_GUI_OPEN="$VIEW_OPEN")
    [[ -n $VIEW_FIND ]] && env_vars+=(FORCECRAFT_GUI_FIND="$VIEW_FIND")
    [[ -n $VIEW_FIND_SCOPE ]] && env_vars+=(FORCECRAFT_GUI_FIND_SCOPE="$VIEW_FIND_SCOPE")
    if (( ${#EXTRA_GUI_ENV[@]} > 0 )); then
        env_vars+=("${EXTRA_GUI_ENV[@]}")
    fi

    write_settings "$settings"
    : >"$log"
    local -a gui_args=()
    [[ -n $LAUNCH_PATH ]] && gui_args+=("$LAUNCH_PATH")
    "${env_cmd[@]}" "${env_vars[@]}" timeout --kill-after=3 "$RUN_TIMEOUT" \
        "$GUI_BIN" "${gui_args[@]}" >"$log" 2>&1 &
    GUI_PID=$!

    local waited=0
    while :; do
        [[ -s $out ]] && break
        kill -0 "$GUI_PID" 2>/dev/null || break
        (( waited < RUN_TIMEOUT * 20 )) || break
        sleep 0.05
        waited=$((waited + 1))
    done

    if kill -0 "$GUI_PID" 2>/dev/null; then
        local i
        for i in $(seq 1 200); do
            kill -0 "$GUI_PID" 2>/dev/null || break
            sleep 0.05
        done
    fi
    if kill -0 "$GUI_PID" 2>/dev/null; then
        kill "$GUI_PID" 2>/dev/null || true
    fi
    wait "$GUI_PID" 2>/dev/null
    local rc=$?
    GUI_PID=""

    if [[ ! -s $out ]]; then
        log "GUI exited $rc without writing $out; log:"
        tail -n 30 "$log" | sed 's/^/  gui: /' >&2
        fail "no frame captured for view '$view'"
    fi
    validate_ppm "$out"
    log "captured $view (${PPM_WIDTH}x${PPM_HEIGHT}, $PPM_BYTES bytes)"
}

finish_output() {
    local view=$1
    local ppm=$2
    local final=$3
    if [[ $FORMAT == png ]]; then
        "$PNG_CONVERT" "$ppm" "$final" 2>"$SANDBOX/convert.err" || {
            sed 's/^/  convert: /' "$SANDBOX/convert.err" >&2
            fail "could not convert $ppm to $final"
        }
    else
        cp -- "$ppm" "$final" || fail "could not write $final"
    fi
    chmod 0644 "$final" 2>/dev/null || true
    printf '%s\n' "$final"
}

if (( SMOKE == 1 )); then
    view=${VIEWS[0]}
    ppm=$SANDBOX/smoke-$view.ppm
    capture_view "$view" "$ppm"
    validate_ppm "$ppm"
    log "smoke: view '$view' wrote a valid ${FORMAT^^} source (${PPM_WIDTH}x${PPM_HEIGHT})"
    exit 0
fi

sandbox_dir=$SANDBOX
index=$START_NUMBER
for view in "${VIEWS[@]}"; do
    ppm=$sandbox_dir/capture-$view.ppm
    capture_view "$view" "$ppm"
    if [[ -n $OUT ]]; then
        final=$OUT
    else
        printf -v number '%03d' "$index"
        final=$OUT_DIR/$number-$view.$FORMAT
    fi
    mkdir -p "$(dirname -- "$final")" || fail "could not create output directory for $final"
    finish_output "$view" "$ppm" "$final"
    index=$((index + 1))
done

if [[ -n $AFTER_SCRIPT ]]; then
    log "running after script: $AFTER_SCRIPT"
    if ! (cd "$WS" && "${client_env[@]}" FCC="$FCC" WS="$WS" \
        SERVER_ROOT="$SRV_ROOT" PORT="$PORT" \
        timeout --kill-after=2 "$FCC_TIMEOUT" bash "$AFTER_SCRIPT") \
        >"$SANDBOX/after.out" 2>&1; then
        sed 's/^/  after: /' "$SANDBOX/after.out" >&2
        fail "after script failed"
    fi
fi

log "done: ${#VIEWS[@]} frame(s)"
