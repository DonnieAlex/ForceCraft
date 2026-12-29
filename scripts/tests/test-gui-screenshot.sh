#!/usr/bin/env bash
#
# Targeted smoke tests for scripts/gui-screenshot.sh.
#
# The tests use a fake server, a fake fcc client and a fake GUI that writes a
# tiny valid PPM, so they never start a real server, open a port, build
# anything, need a real display or write numbered evidence. The real capture
# path is exercised separately as opt-in evidence.

set -euo pipefail

SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT=$(cd "$SCRIPT_DIR/../.." && pwd)
HELPER=$REPO_ROOT/scripts/gui-screenshot.sh

TMP_PARENT=${TMPDIR:-/tmp/opencode}
[[ -d $TMP_PARENT && -w $TMP_PARENT ]] || TMP_PARENT=${TMPDIR:-/tmp}
SANDBOX=$(mktemp -d "$TMP_PARENT/gui-screenshot-test.XXXXXX")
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

cat >"$SANDBOX/bin/forcecraft" <<'EOF'
#!/bin/sh
echo "forcecraft: listening on 127.0.0.1:${FORCECRAFT_PORT}"
trap 'exit 0' TERM INT
while :; do sleep 0.2; done
EOF

cat >"$SANDBOX/bin/fcc" <<'EOF'
#!/bin/sh
exit 0
EOF

cat >"$SANDBOX/bin/forcecraft-gui" <<'EOF'
#!/bin/sh
out=${FORCECRAFT_GUI_SCREENSHOT:?}
printf 'P6\n4 3\n255\n' >"$out"
head -c 36 /dev/zero >>"$out"
if [ -n "${FORCECRAFT_GUI_READY_FILE:-}" ]; then
    printf 'ready\n' >"$FORCECRAFT_GUI_READY_FILE"
fi
if [ -n "${FORCECRAFT_GUI_ENV_LOG:-}" ]; then
    printf 'FIND_TEXT=%s\nDIALOG=%s\nDISMISS=%s\nREADY=%s\n' \
        "${FORCECRAFT_GUI_FIND_TEXT:-}" "${FORCECRAFT_GUI_DIALOG:-}" \
        "${FORCECRAFT_GUI_MOTD_DISMISS:-}" \
        "${FORCECRAFT_GUI_SCREENSHOT_READY:-}" >"$FORCECRAFT_GUI_ENV_LOG"
fi
if [ -n "${FORCECRAFT_GUI_SETTINGS_OUT:-}" ]; then
    cp "$FORCECRAFT_GUI_SETTINGS" "$FORCECRAFT_GUI_SETTINGS_OUT"
fi
exit 0
EOF

cat >"$SANDBOX/bin/xdpyinfo" <<'EOF'
#!/bin/sh
exit 0
EOF

chmod +x "$SANDBOX/bin/"*
FAKE_PATH=$SANDBOX/bin:/usr/local/bin:/usr/bin:/bin

# run_helper OUT [ARGS...]
run_helper() {
    local out=$1
    shift
    env -u WAYLAND_DISPLAY \
        PATH="$FAKE_PATH" \
        DISPLAY=:test \
        SERVER_BIN="$SANDBOX/bin/forcecraft" \
        FCC="$SANDBOX/bin/fcc" \
        GUI_BIN="$SANDBOX/bin/forcecraft-gui" \
        "$HELPER" "$@" >"$out" 2>&1
}

OUT=$SANDBOX/out

bash -n "$HELPER" 2>"$OUT" && ok "helper passes bash -n" || not_ok "helper passes bash -n"
expect_exit "help exits 0" 0 "$OUT" "$HELPER" --help
expect_contains "help documents the disposable server" "disposable loopback server" "$OUT"
expect_contains "help names the readiness hook" "FORCECRAFT_GUI_SCREENSHOT_READY" "$OUT"
expect_contains "help documents --env" "--env NAME=VALUE" "$OUT"
expect_contains "help documents --settings-extra" "--settings-extra F" "$OUT"
expect_contains "help documents --seed-script" "--seed-script F" "$OUT"
expect_contains "help documents --after-script" "--after-script F" "$OUT"
expect_contains "help documents --no-ready" "--no-ready" "$OUT"

expect_exit "unknown view is a usage error" 2 "$OUT" run_helper "$OUT" --view nope --out "$SANDBOX/x.ppm"
expect_contains "unknown view is named" "unknown view 'nope'" "$OUT"

expect_exit "missing output is a usage error" 2 "$OUT" run_helper "$OUT" --view files
expect_contains "missing output names the option" "specify --out PATH" "$OUT"

expect_exit "one --out cannot cover two views" 2 "$OUT" \
    run_helper "$OUT" --view files --view history --out "$SANDBOX/x.ppm"
expect_contains "one --out explains the set case" "--out is for exactly one view" "$OUT"

expect_exit "invalid size is a usage error" 2 "$OUT" \
    run_helper "$OUT" --size 10x10 --view files --out "$SANDBOX/x.ppm"
expect_contains "invalid size names the bounds" "outside the GUI bounds" "$OUT"

expect_exit "check reports readiness" 0 "$OUT" run_helper "$OUT" --check --view files
expect_contains "check names the readiness capture" "readiness-gated PPM" "$OUT"

expect_exit "single PPM capture succeeds" 0 "$OUT" \
    run_helper "$OUT" --view files --out "$SANDBOX/single.ppm"
[[ -s $SANDBOX/single.ppm ]] && ok "single PPM exists" || not_ok "single PPM exists"
if [[ $(head -n 1 "$SANDBOX/single.ppm") == P6 ]]; then
    ok "single capture has a P6 header"
else
    not_ok "single capture has a P6 header"
fi

expect_exit "numbered PNG set succeeds" 0 "$OUT" \
    run_helper "$OUT" --view files --view history --out-dir "$SANDBOX/evidence" \
    --start-number 42 --format png
[[ -s $SANDBOX/evidence/042-files.png ]] && ok "first numbered frame is 042-files.png" ||
    not_ok "first numbered frame is 042-files.png"
[[ -s $SANDBOX/evidence/043-history.png ]] && ok "second numbered frame is 043-history.png" ||
    not_ok "second numbered frame is 043-history.png"

expect_exit "smoke capture succeeds" 0 "$OUT" run_helper "$OUT" --smoke
expect_contains "smoke reports a valid PPM" "wrote a valid PPM source" "$OUT"

expect_exit "no display is refused" 2 "$OUT" \
    env -u WAYLAND_DISPLAY DISPLAY= XVFB=/nonexistent PATH="$FAKE_PATH" \
    SERVER_BIN="$SANDBOX/bin/forcecraft" FCC="$SANDBOX/bin/fcc" \
    GUI_BIN="$SANDBOX/bin/forcecraft-gui" "$HELPER" --check --view files
expect_contains "no display explains the fix" "install Xvfb" "$OUT"

expect_exit "non-GUI env name is refused" 2 "$OUT" \
    run_helper "$OUT" --env HOME=/tmp --check --view files
expect_contains "env name restriction is named" "FORCECRAFT_GUI_" "$OUT"

expect_exit "env reaches the GUI" 0 "$OUT" \
    run_helper "$OUT" --view files --out "$SANDBOX/env.ppm" \
    --env FORCECRAFT_GUI_ENV_LOG="$SANDBOX/gui-env.log" \
    --env FORCECRAFT_GUI_FIND_TEXT=seed \
    --env FORCECRAFT_GUI_DIALOG=notifications \
    --env FORCECRAFT_GUI_MOTD_DISMISS=1
expect_contains "extra GUI env is passed through" "FIND_TEXT=seed" "$SANDBOX/gui-env.log"
expect_contains "dialog hook is passed through" "DIALOG=notifications" "$SANDBOX/gui-env.log"
expect_contains "dismiss hook is passed through" "DISMISS=1" "$SANDBOX/gui-env.log"
expect_contains "ready mode is on by default" "READY=1" "$SANDBOX/gui-env.log"

expect_exit "no-ready capture succeeds" 0 "$OUT" \
    run_helper "$OUT" --view files --out "$SANDBOX/no-ready.ppm" --no-ready \
    --delay 3 --env FORCECRAFT_GUI_ENV_LOG="$SANDBOX/no-ready-env.log"
if grep -Fq "READY=1" "$SANDBOX/no-ready-env.log"; then
    not_ok "no-ready omits the readiness hook"
else
    ok "no-ready omits the readiness hook"
fi

cat >"$SANDBOX/extra.conf" <<'EOF'
# optional capture settings
ui.view.streams.columns=stream:200:1;owner:120:1;date:110:1;options:180:1
ui.jobviews.v1.@SERVER@|@USER@|@CLIENT@.last=Column View
EOF
expect_exit "settings-extra capture succeeds" 0 "$OUT" \
    run_helper "$OUT" --view streams --out "$SANDBOX/settings.ppm" --port 18417 \
    --settings-extra "$SANDBOX/extra.conf" \
    --env FORCECRAFT_GUI_SETTINGS_OUT="$SANDBOX/settings-copy"
expect_contains "extra settings are appended" \
    "ui.view.streams.columns=stream:200:1;owner:120:1;date:110:1;options:180:1" \
    "$SANDBOX/settings-copy"
expect_contains "settings placeholders are expanded" \
    "ui.jobviews.v1.127.0.0.1:18417|accept|accept-ws.last=Column View" \
    "$SANDBOX/settings-copy"

cat >"$SANDBOX/seed-extra.sh" <<EOF
#!/bin/sh
printf '%s\n' "\$FCC" >"$SANDBOX/seed-script-log"
printf '%s\n' "\$WS" >>"$SANDBOX/seed-script-log"
EOF
chmod +x "$SANDBOX/seed-extra.sh"
expect_exit "seed-script capture succeeds" 0 "$OUT" \
    run_helper "$OUT" --view files --out "$SANDBOX/seed.ppm" \
    --seed-script "$SANDBOX/seed-extra.sh"
[[ -s $SANDBOX/seed-script-log ]] && ok "extra seed script ran" ||
    not_ok "extra seed script ran"
expect_contains "seed script receives the client binary" "$SANDBOX/bin/fcc" \
    "$SANDBOX/seed-script-log"

expect_exit "unreadable seed script is refused" 2 "$OUT" \
    run_helper "$OUT" --seed-script "$SANDBOX/absent.sh" --check --view files

cat >"$SANDBOX/after-extra.sh" <<EOF
#!/bin/sh
printf '%s\n' "\$FCC" >"$SANDBOX/after-script-log"
printf '%s\n' "\$WS" >>"$SANDBOX/after-script-log"
printf '%s\n' "\$PORT" >>"$SANDBOX/after-script-log"
EOF
chmod +x "$SANDBOX/after-extra.sh"
expect_exit "after-script capture succeeds" 0 "$OUT" \
    run_helper "$OUT" --view files --out "$SANDBOX/after.ppm" \
    --after-script "$SANDBOX/after-extra.sh"
[[ -s $SANDBOX/after-script-log ]] && ok "after script ran" ||
    not_ok "after script ran"
expect_contains "after script receives the client binary" "$SANDBOX/bin/fcc" \
    "$SANDBOX/after-script-log"

cat >"$SANDBOX/after-fail.sh" <<'EOF'
#!/bin/sh
exit 3
EOF
chmod +x "$SANDBOX/after-fail.sh"
expect_exit "failing after script fails the capture" 1 "$OUT" \
    run_helper "$OUT" --view files --out "$SANDBOX/after-fail.ppm" \
    --after-script "$SANDBOX/after-fail.sh"
expect_contains "failing after script is named" "after script failed" "$OUT"

expect_exit "unreadable after script is refused" 2 "$OUT" \
    run_helper "$OUT" --after-script "$SANDBOX/absent-after.sh" --check --view files

printf '\n%d passed, %d failed\n' "$PASS" "$FAIL"
(( FAIL == 0 ))
