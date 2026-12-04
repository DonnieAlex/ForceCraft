#!/usr/bin/env bash
#
# Targeted smoke tests for scripts/restore-drill-gate.sh.
#
# The tests use fake binaries and a fake drill, so they never start a server,
# open a port, build anything or touch a real sandbox. The real restore drill is
# exercised separately as opt-in round evidence.

set -euo pipefail

SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT=$(cd "$SCRIPT_DIR/../.." && pwd)
GATE=$REPO_ROOT/scripts/restore-drill-gate.sh

TMP_PARENT=${TMPDIR:-/tmp/opencode}
[[ -d $TMP_PARENT && -w $TMP_PARENT ]] || TMP_PARENT=${TMPDIR:-/tmp}
SANDBOX=$(mktemp -d "$TMP_PARENT/restore-drill-gate-test.XXXXXX")
cleanup() {
    rm -rf -- "$SANDBOX"
}
trap cleanup EXIT HUP INT TERM

PASS=0
FAIL=0

ok() {
    PASS=$((PASS + 1))
    printf 'ok - %s\n' "$*"
}

not_ok() {
    FAIL=$((FAIL + 1))
    printf 'not ok - %s\n' "$*" >&2
}

expect_exit() {
    local label=$1 expected=$2 out=$3
    shift 3
    local rc=0
    "$@" >"$out" 2>&1 || rc=$?
    if [[ $rc -eq $expected ]]; then
        ok "$label"
    else
        not_ok "$label (exit $rc, expected $expected)"
        sed 's/^/    /' "$out" >&2 || true
    fi
}

expect_contains() {
    local label=$1 needle=$2 file=$3
    if grep -Fq -- "$needle" "$file"; then
        ok "$label"
    else
        not_ok "$label (missing: $needle)"
        sed 's/^/    /' "$file" >&2 || true
    fi
}

mkdir -p "$SANDBOX/bin"
for name in forcecraft fcc; do
    printf '#!/bin/sh\nexit 0\n' >"$SANDBOX/bin/$name"
    chmod +x "$SANDBOX/bin/$name"
done

FAKE_DRILL=$SANDBOX/fake-drill.sh
printf '#!/bin/sh\nexec sleep 5\n' >"$FAKE_DRILL"
chmod +x "$FAKE_DRILL"

OUT=$SANDBOX/out

bash -n "$GATE" 2>"$OUT" && ok "helper passes bash -n" || not_ok "helper passes bash -n"

expect_exit "help exits 0" 0 "$OUT" "$GATE" --help
expect_contains "help documents opt-in use" "opt-in round-gate step" "$OUT"

expect_exit "unknown option is a usage error" 2 "$OUT" "$GATE" --bogus
expect_contains "unknown option is named" "unknown option: --bogus" "$OUT"

expect_exit "zero timeout is a usage error" 2 "$OUT" "$GATE" --timeout 0
expect_contains "timeout error is clear" "--timeout must be a positive integer" "$OUT"

expect_exit "missing binaries skip" 0 "$OUT" \
    env SERVER_BIN="$SANDBOX/no-server" FCC="$SANDBOX/no-client" "$GATE"
expect_contains "skip is explicit" "SKIP: restore drill prerequisites are unavailable" "$OUT"
expect_contains "skip names the server binary" "server binary not executable" "$OUT"
expect_contains "skip names the client binary" "client binary not executable" "$OUT"

expect_exit "require turns a skip into a failure" 1 "$OUT" \
    env SERVER_BIN="$SANDBOX/no-server" FCC="$SANDBOX/no-client" \
    "$GATE" --require
expect_contains "required skip explains the override" \
    "--require turns this skip into a failure" "$OUT"

expect_exit "dry run succeeds with executable binaries" 0 "$OUT" \
    env SERVER_BIN="$SANDBOX/bin/forcecraft" FCC="$SANDBOX/bin/fcc" \
    "$GATE" --dry-run --timeout 30 --command-timeout 10
expect_contains "dry run reports readiness" "ready: server=$SANDBOX/bin/forcecraft" "$OUT"
expect_contains "dry run prints the resolved command" "dry-run: timeout" "$OUT"
expect_contains "dry run names the drill" "restore-drill.sh" "$OUT"
expect_contains "dry run keeps the command bound" "--timeout 10" "$OUT"

expect_exit "total timeout is enforced" 1 "$OUT" \
    env RESTORE_DRILL="$FAKE_DRILL" \
    SERVER_BIN="$SANDBOX/bin/forcecraft" FCC="$SANDBOX/bin/fcc" \
    "$GATE" --timeout 1 --command-timeout 1
expect_contains "timeout failure is explicit" \
    "exceeded the 1s gate timeout" "$OUT"

printf '\n%s passed, %s failed\n' "$PASS" "$FAIL"
(( FAIL == 0 ))
