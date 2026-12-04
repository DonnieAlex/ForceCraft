#!/usr/bin/env bash
#
# Opt-in round-gate wrapper for the ForceCraft restore drill.
#
# The restore drill proves that a verified backup bundle can be restored and
# served. It needs release binaries, loopback ports and a writable sandbox, so
# it is deliberately not part of every PR or the twice-weekly scheduled build.
# Run it when a round touches backup, restore, metadata storage or the release
# layout, or periodically as the retention proof in docs/backup-retention.md.
#
# Usage:
#   scripts/restore-drill-gate.sh [--timeout SECS] [--command-timeout SECS]
#                                 [--keep] [--require] [--dry-run]
#   scripts/restore-drill-gate.sh --help
#
# Environment:
#   SERVER_BIN     server binary (default: <repo>/target/release/forcecraft)
#   FCC            clean-room client (default: <repo>/target/release/fcc)
#   RESTORE_DRILL  drill path (default: <repo>/scripts/restore-drill.sh)
#
# Exit status:
#   0  the drill passed, the dry run succeeded, or prerequisites were skipped
#   1  the drill failed or timed out, or --require made a skip fatal
#   2  invalid usage or arguments

set -euo pipefail

SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT=$(cd "$SCRIPT_DIR/.." && pwd)

DRILL=${RESTORE_DRILL:-$SCRIPT_DIR/restore-drill.sh}
SERVER_BIN=${SERVER_BIN:-$REPO_ROOT/target/release/forcecraft}
FCC=${FCC:-$REPO_ROOT/target/release/fcc}

TIMEOUT=240
COMMAND_TIMEOUT=60
KEEP=0
REQUIRE=0
DRY_RUN=0

log() { printf '%s\n' "$*" >&2; }
die() { log "restore-drill-gate: error: $*"; exit 2; }

usage() {
    cat <<'EOF'
Run the ForceCraft restore drill as an opt-in round-gate step.

Options:
  --timeout SECS          total wall-clock bound for the drill (default: 240)
  --command-timeout SECS  per-command bound passed to the drill (default: 60)
  --keep                  keep the drill sandbox, bundles and logs
  --require               fail when prerequisites are unavailable instead of
                          printing a skip and exiting 0
  --dry-run               validate prerequisites and print the resolved
                          command without running the drill
  -h, --help              show this help and exit

Environment:
  SERVER_BIN     server binary (default: <repo>/target/release/forcecraft)
  FCC            clean-room client (default: <repo>/target/release/fcc)
  RESTORE_DRILL  drill path (default: <repo>/scripts/restore-drill.sh)

The wrapper never builds anything. If the binaries, required commands or a
writable sandbox are missing, it prints every reason and exits 0 with a SKIP
line unless --require is given. A passing run is the opt-in round-gate evidence
for bundle restore; use --dry-run to check readiness without starting servers.

See docs/plans/metadata-m8-acceptance.md section 8 and
docs/restore-runbook.md for the drill itself.
EOF
}

is_positive_int() {
    [[ $1 =~ ^[0-9]+$ ]] && (( $1 > 0 ))
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --timeout)
            [[ $# -ge 2 ]] || die "--timeout needs a value"
            TIMEOUT=$2
            shift 2
            ;;
        --command-timeout)
            [[ $# -ge 2 ]] || die "--command-timeout needs a value"
            COMMAND_TIMEOUT=$2
            shift 2
            ;;
        --keep) KEEP=1; shift ;;
        --require) REQUIRE=1; shift ;;
        --dry-run) DRY_RUN=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) die "unknown option: $1 (try --help)" ;;
    esac
done

is_positive_int "$TIMEOUT" || die "--timeout must be a positive integer"
is_positive_int "$COMMAND_TIMEOUT" || die "--command-timeout must be a positive integer"

reasons=()
if [[ ! -x $DRILL ]]; then
    reasons+=("restore drill not executable: $DRILL (run from a full checkout)")
fi
if [[ ! -x $SERVER_BIN ]]; then
    reasons+=("server binary not executable: $SERVER_BIN (set SERVER_BIN; this gate never builds)")
fi
if [[ ! -x $FCC ]]; then
    reasons+=("client binary not executable: $FCC (set FCC; this gate never builds)")
fi
for tool in timeout python3 cmp mktemp; do
    command -v "$tool" >/dev/null 2>&1 || reasons+=("required command not found: $tool")
done

TMP_PARENT=${TMPDIR:-/tmp/opencode}
[[ -d $TMP_PARENT && -w $TMP_PARENT ]] || TMP_PARENT=${TMPDIR:-/tmp}
if [[ ! -d $TMP_PARENT || ! -w $TMP_PARENT ]]; then
    reasons+=("sandbox parent is not a writable directory: $TMP_PARENT (set TMPDIR)")
else
    probe=""
    probe=$(mktemp -d "$TMP_PARENT/forcecraft-gate-probe.XXXXXX" 2>/dev/null) || probe=""
    if [[ -z $probe ]]; then
        reasons+=("could not create a sandbox under $TMP_PARENT (set TMPDIR)")
    else
        rm -rf "$probe"
    fi
fi

if (( ${#reasons[@]} > 0 )); then
    log "restore-drill-gate: SKIP: restore drill prerequisites are unavailable"
    for reason in "${reasons[@]}"; do
        log "  - $reason"
    done
    if (( REQUIRE )); then
        log "restore-drill-gate: --require turns this skip into a failure"
        exit 1
    fi
    log "restore-drill-gate: build the release binaries or point SERVER_BIN/FCC at existing ones; use --require to fail instead of skip."
    exit 0
fi

export SERVER_BIN FCC

DRILL_ARGS=(--timeout "$COMMAND_TIMEOUT")
if (( KEEP )); then
    DRILL_ARGS+=(--keep)
fi

if (( DRY_RUN )); then
    log "restore-drill-gate: ready: server=$SERVER_BIN client=$FCC sandbox-parent=$TMP_PARENT"
    printf 'restore-drill-gate: dry-run: timeout --signal=TERM --kill-after=10 %q %q' \
        "$TIMEOUT" "$DRILL"
    printf ' %q' "${DRILL_ARGS[@]}"
    printf '\n'
    exit 0
fi

log "restore-drill-gate: run: ${TIMEOUT}s total bound, ${COMMAND_TIMEOUT}s per command"
rc=0
timeout --signal=TERM --kill-after=10 "$TIMEOUT" "$DRILL" "${DRILL_ARGS[@]}" || rc=$?

if (( rc == 124 || rc == 137 )); then
    log "restore-drill-gate: FAIL: restore drill exceeded the ${TIMEOUT}s gate timeout (exit $rc)"
    exit 1
fi
if (( rc != 0 )); then
    log "restore-drill-gate: FAIL: restore drill exited $rc"
    exit "$rc"
fi

log "restore-drill-gate: PASS: restore drill completed within ${TIMEOUT}s"
exit 0
