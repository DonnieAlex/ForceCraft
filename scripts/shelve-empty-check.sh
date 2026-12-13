#!/usr/bin/env bash
#
# Measures the reply time of `shelve -c N` on an empty pending changelist (#652).
#
# Starts a disposable server on a loopback port with a scratch root, creates one
# client and one pending changelist with no opened files, then times the shelve
# command and prints the reply. Nothing outside --work is written.
#
# Usage:
#   scripts/shelve-empty-check.sh --server-bin BIN --fcc-bin BIN --work DIR [--port N]
#
# Exit status: 0 when the command returned, 2 on usage or start failure.

set -uo pipefail

SERVER_BIN=""
FCC_BIN=""
WORK=""
PORT=19861

while (( $# > 0 )); do
    case "$1" in
        --server-bin) SERVER_BIN=$2; shift 2 ;;
        --fcc-bin) FCC_BIN=$2; shift 2 ;;
        --work) WORK=$2; shift 2 ;;
        --port) PORT=$2; shift 2 ;;
        -h|--help) sed -n '2,12p' "$0"; exit 0 ;;
        *) echo "shelve-empty-check: unknown option $1" >&2; exit 2 ;;
    esac
done
for value in SERVER_BIN FCC_BIN WORK; do
    [[ -n "${!value}" ]] || { echo "shelve-empty-check: --${value,,} is required" >&2; exit 2; }
done

rm -rf "$WORK"
mkdir -p "$WORK/root" "$WORK/home" "$WORK/ws" "$WORK/tmp"
ENV=(env -i PATH=/usr/local/bin:/usr/bin:/bin HOME="$WORK/home" TMPDIR="$WORK/tmp"
     LC_ALL=C LANG=C P4PORT="127.0.0.1:$PORT" P4USER=admin P4CLIENT=ws1
     P4TICKETS="$WORK/home/tickets" P4ENVIRO="$WORK/home/enviro" P4CONFIG="$WORK/home/none")

"${ENV[@]}" FORCECRAFT_ROOT="$WORK/root" FORCECRAFT_PORT="$PORT" FORCECRAFT_BIND=127.0.0.1 \
    FORCECRAFT_SUPERUSER=admin "$SERVER_BIN" >"$WORK/server.log" 2>&1 </dev/null &
SERVER=$!
for _ in $(seq 1 100); do
    grep -q "listening on" "$WORK/server.log" 2>/dev/null && break
    sleep 0.05
done
if ! grep -q "listening on" "$WORK/server.log" 2>/dev/null; then
    echo "shelve-empty-check: server did not start; see $WORK/server.log" >&2
    kill "$SERVER" 2>/dev/null
    exit 2
fi

stop() { kill "$SERVER" 2>/dev/null; wait "$SERVER" 2>/dev/null; }
trap stop EXIT

printf 'User:\tadmin\n\nEmail:\tadmin@example.invalid\n\nFullName:\tAdmin\n' |
    "${ENV[@]}" "$FCC_BIN" user -i >/dev/null
printf 'Client:\tws1\n\nOwner:\tadmin\n\nRoot:\t%s/ws\n\nOptions:\tnoallwrite noclobber nocompress unlocked nomodtime normdir\n\nLineEnd:\tlocal\n\nView:\n\t//depot/... //ws1/...\n' "$WORK" |
    (cd "$WORK/ws" && "${ENV[@]}" "$FCC_BIN" client -i >/dev/null)

(cd "$WORK/ws" && "${ENV[@]}" "$FCC_BIN" change -o) |
    sed 's/^Change:.*/Change:\tnew/; s/<enter description here>/empty shelve check/' |
    (cd "$WORK/ws" && "${ENV[@]}" "$FCC_BIN" change -i) >"$WORK/change.txt" 2>&1
NUMBER=$(grep -o '[0-9][0-9]*' "$WORK/change.txt" | head -1)
if [[ -z "$NUMBER" ]]; then
    echo "shelve-empty-check: could not create a changelist; see $WORK/change.txt" >&2
    exit 2
fi

START=$(date +%s.%N)
(cd "$WORK/ws" && "${ENV[@]}" timeout 150 "$FCC_BIN" shelve -c "$NUMBER" </dev/null) >"$WORK/shelve.txt" 2>&1
RC=$?
END=$(date +%s.%N)
echo "change=$NUMBER rc=$RC elapsed_s=$(echo "$END - $START" | bc)"
cat "$WORK/shelve.txt"
