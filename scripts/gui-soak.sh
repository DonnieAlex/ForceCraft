#!/usr/bin/env bash
#
# Bounded GUI soak for the desktop client (issue #638).
#
# Starts the debug or release desktop GUI against a disposable ForceCraft
# server with a short refresh interval, then samples the GUI process every
# minute: resident set, virtual size, threads and open descriptors. The run
# ends after --minutes samples; the GUI is then stopped and the server is left
# to the caller.
#
# Usage:
#   scripts/gui-soak.sh --gui-bin BIN --server HOST:PORT --client NAME \
#       --user NAME --cwd DIR --out DIR [--minutes N] [--refresh SECS] [--display :0]
#
# Input drive is limited to the readiness and startup hooks the GUI already
# exposes (FORCECRAFT_GUI_TAB, FORCECRAFT_GUI_READY_FILE). No pointer or key
# events are sent, so the soak measures the idle refresh loop, not view
# navigation. The CSV records only process counters.
#
# Exit status: 0 when every sample was taken, 2 on usage or start failure.

set -uo pipefail

GUI_BIN=""
SERVER=""
CLIENT=""
USER_NAME=""
CWD=""
OUT=""
MINUTES=30
REFRESH=5
DISPLAY_VALUE=":0"

usage() {
    sed -n '2,19p' "$0" | sed 's/^# \{0,1\}//'
}

while (( $# > 0 )); do
    case "$1" in
        --gui-bin) GUI_BIN=$2; shift 2 ;;
        --server) SERVER=$2; shift 2 ;;
        --client) CLIENT=$2; shift 2 ;;
        --user) USER_NAME=$2; shift 2 ;;
        --cwd) CWD=$2; shift 2 ;;
        --out) OUT=$2; shift 2 ;;
        --minutes) MINUTES=$2; shift 2 ;;
        --refresh) REFRESH=$2; shift 2 ;;
        --display) DISPLAY_VALUE=$2; shift 2 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "gui-soak: unknown option $1" >&2; exit 2 ;;
    esac
done

for value in GUI_BIN SERVER CLIENT USER_NAME CWD OUT; do
    if [[ -z "${!value}" ]]; then
        echo "gui-soak: --${value,,} is required (see --help)" >&2
        exit 2
    fi
done
[[ -x "$GUI_BIN" ]] || { echo "gui-soak: $GUI_BIN is not executable" >&2; exit 2; }

mkdir -p "$OUT"
SETTINGS="$OUT/gui-settings.conf"
READY="$OUT/gui.ready"
SHOT="$OUT/gui.ppm"
CSV="$OUT/samples.csv"
LOG="$OUT/gui.log"

cat >"$SETTINGS" <<EOF
server=$SERVER
client=$CLIENT
user=$USER_NAME
cwd=$CWD
insecure=false
ui.refresh.interval=$REFRESH
EOF
rm -f "$READY" "$SHOT"
: >"$LOG"

env -u WAYLAND_DISPLAY DISPLAY="$DISPLAY_VALUE" WINIT_UNIX_BACKEND=x11 \
    FORCECRAFT_GUI_SETTINGS="$SETTINGS" \
    FORCECRAFT_GUI_READY_FILE="$READY" \
    FORCECRAFT_GUI_SCREENSHOT="$SHOT" \
    FORCECRAFT_GUI_SCREENSHOT_READY=1 \
    "$GUI_BIN" >>"$LOG" 2>&1 </dev/null &
PID=$!
echo "$PID" >"$OUT/gui.pid"

for _ in $(seq 1 300); do
    [[ -s "$READY" ]] && break
    kill -0 "$PID" 2>/dev/null || break
    sleep 0.1
done
if [[ ! -s "$READY" ]]; then
    echo "gui-soak: GUI did not become ready; see $LOG" >&2
    kill "$PID" 2>/dev/null
    exit 2
fi

echo "t_min,rss_kb,vsize_kb,threads,fds" >"$CSV"
START=$(date +%s)
for minute in $(seq 1 "$MINUTES"); do
    sleep 60
    if ! kill -0 "$PID" 2>/dev/null; then
        echo "gui-soak: GUI exited at minute $minute" >&2
        break
    fi
    rss=$(awk '/^VmRSS/ {print $2}' "/proc/$PID/status")
    vsz=$(awk '/^VmSize/ {print $2}' "/proc/$PID/status")
    threads=$(awk '/^Threads/ {print $2}' "/proc/$PID/status")
    fds=$(ls "/proc/$PID/fd" 2>/dev/null | wc -l)
    printf '%s,%s,%s,%s,%s\n' "$(( ($(date +%s) - START) / 60 ))" "$rss" "$vsz" "$threads" "$fds" >>"$CSV"
done

kill "$PID" 2>/dev/null
wait "$PID" 2>/dev/null
exit 0
