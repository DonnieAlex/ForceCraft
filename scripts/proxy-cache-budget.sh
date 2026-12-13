#!/usr/bin/env bash
#
# Measures the proxy content cache size under a bounded workload (issue #653).
#
# Starts an upstream server, seeds N files of SIZE bytes, then syncs the same
# workspace through a proxy three times: with the default budget (no setting),
# with the budget disabled (`unlimited`), and with an explicit budget (--budget).
# Each run starts with an empty cache root and prints the cache size in bytes.
# Everything is written under --work; nothing is written elsewhere.
#
# Usage:
#   scripts/proxy-cache-budget.sh --server-bin BIN --proxy-bin BIN --fcc-bin BIN \
#       --work DIR [--files N] [--size BYTES] [--budget SIZE] [--ports UP,PP]
#
# Exit status: 0 when all three runs completed, 2 on usage or setup failure.

set -uo pipefail

SERVER_BIN=""; PROXY_BIN=""; FCC_BIN=""; WORK=""
FILES=48; SIZE=$((4 * 1024 * 1024)); BUDGET=64M; PORTS=19881,19882

while (( $# > 0 )); do
    case "$1" in
        --server-bin) SERVER_BIN=$2; shift 2 ;;
        --proxy-bin) PROXY_BIN=$2; shift 2 ;;
        --fcc-bin) FCC_BIN=$2; shift 2 ;;
        --work) WORK=$2; shift 2 ;;
        --files) FILES=$2; shift 2 ;;
        --size) SIZE=$2; shift 2 ;;
        --budget) BUDGET=$2; shift 2 ;;
        --ports) PORTS=$2; shift 2 ;;
        -h|--help) sed -n '2,14p' "$0"; exit 0 ;;
        *) echo "proxy-cache-budget: unknown option $1" >&2; exit 2 ;;
    esac
done
for value in SERVER_BIN PROXY_BIN FCC_BIN WORK; do
    [[ -n "${!value}" ]] || { echo "proxy-cache-budget: --${value,,} is required" >&2; exit 2; }
done
UP=${PORTS%,*}; PP=${PORTS#*,}

rm -rf "$WORK"; mkdir -p "$WORK/home" "$WORK/tmp" "$WORK/tickets"
export HOME="$WORK/home" TMPDIR="$WORK/tmp"
client_env() {
    env -i PATH=/usr/local/bin:/usr/bin:/bin HOME="$HOME" TMPDIR="$TMPDIR" LC_ALL=C LANG=C \
        P4PORT="127.0.0.1:$1" P4USER="$2" P4CLIENT="$3" P4TICKETS="$WORK/tickets" \
        P4ENVIRO="$WORK/home/enviro" P4CONFIG="$WORK/home/none" "${@:4}"
}

mkdir -p "$WORK/upstream"
env -i PATH=/usr/local/bin:/usr/bin:/bin HOME="$HOME" TMPDIR="$TMPDIR" FORCECRAFT_ROOT="$WORK/upstream" \
    FORCECRAFT_PORT="$UP" FORCECRAFT_BIND=127.0.0.1 FORCECRAFT_SUPERUSER=admin \
    "$SERVER_BIN" >"$WORK/upstream.log" 2>&1 </dev/null &
UPPID=$!
trap 'kill $UPPID 2>/dev/null; wait $UPPID 2>/dev/null' EXIT
for _ in $(seq 1 100); do grep -q "listening on" "$WORK/upstream.log" 2>/dev/null && break; sleep 0.05; done

printf 'User:\tadmin\n\nEmail:\tadmin@example.invalid\n\nFullName:\tAdmin\n' |
    client_env "$UP" admin seed "$FCC_BIN" user -i >/dev/null 2>&1
mkdir -p "$WORK/seed"
printf 'Client:\tseed\n\nOwner:\tadmin\n\nRoot:\t%s/seed\n\nOptions:\tnoallwrite noclobber nocompress unlocked nomodtime normdir\n\nLineEnd:\tlocal\n\nView:\n\t//depot/... //seed/...\n' "$WORK" |
    (cd "$WORK/seed" && client_env "$UP" admin seed "$FCC_BIN" client -i >/dev/null 2>&1)
for i in $(seq -w 1 "$FILES"); do
    head -c "$SIZE" /dev/urandom > "$WORK/seed/f$i.bin"
done
(cd "$WORK/seed" && client_env "$UP" admin seed "$FCC_BIN" add ./f*.bin >"$WORK/seed-add.log" 2>&1 \
    && client_env "$UP" admin seed "$FCC_BIN" submit -d "seed" >"$WORK/seed-submit.log" 2>&1)
if ! (cd "$WORK/seed" && client_env "$UP" admin seed "$FCC_BIN" changes -s submitted >"$WORK/seed-changes.log" 2>&1) || ! grep -q Change "$WORK/seed-changes.log"; then
    echo "proxy-cache-budget: seeding failed; see $WORK/upstream.log" >&2
    exit 2
fi

run() {
    local label=$1; shift
    local cache="$WORK/cache-$label" proxyroot="$WORK/proxyroot-$label" ws="$WORK/ws-$label"
    mkdir -p "$cache" "$proxyroot" "$ws"
    printf 'Client:\treader-%s\n\nOwner:\tadmin\n\nRoot:\t%s\n\nOptions:\tnoallwrite noclobber nocompress unlocked nomodtime normdir\n\nLineEnd:\tlocal\n\nView:\n\t//depot/... //reader-%s/...\n' "$label" "$ws" "$label" |
        client_env "$UP" admin "reader-$label" "$FCC_BIN" client -i >/dev/null 2>&1
    env -i PATH=/usr/local/bin:/usr/bin:/bin HOME="$HOME" TMPDIR="$TMPDIR" "$PROXY_BIN" \
        -p "$PP" -t "127.0.0.1:$UP" -r "$cache" -R "$proxyroot" -q "$@" >"$WORK/proxy-$label.log" 2>&1 </dev/null &
    local ppid=$!
    for _ in $(seq 1 100); do grep -q "" "$WORK/proxy-$label.log" 2>/dev/null && break; sleep 0.05; done
    sleep 1
    (cd "$ws" && client_env "$PP" admin "reader-$label" "$FCC_BIN" sync >"$WORK/sync-$label.log" 2>&1)
    local rc=$?
    kill $ppid 2>/dev/null; wait $ppid 2>/dev/null
    local bytes; bytes=$(du -sb "$cache" | cut -f1)
    local objects; objects=$(find "$cache" -type f | wc -l)
    echo "$label sync_rc=$rc cache_bytes=$bytes cache_files=$objects"
}

run default
run unlimited -v proxy.maxcachesize=unlimited
run budget -v proxy.maxcachesize="$BUDGET"
