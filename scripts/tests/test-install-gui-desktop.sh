#!/usr/bin/env bash
#
# Targeted checks for scripts/install-gui-desktop-linux.sh.
#
# The test uses a fake executable and a private desktop directory. It never
# changes the current user's menu, never calls xdg-mime, and never needs a
# display or a built GUI.

set -euo pipefail

SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT=$(cd "$SCRIPT_DIR/../.." && pwd)
HELPER=$REPO_ROOT/scripts/install-gui-desktop-linux.sh

TMP_PARENT=${TMPDIR:-/tmp/opencode}
[[ -d $TMP_PARENT && -w $TMP_PARENT ]] || TMP_PARENT=${TMPDIR:-/tmp}
SANDBOX=$(mktemp -d "$TMP_PARENT/gui-desktop-test.XXXXXX")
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

expect_contains() {
    local label=$1 file=$2 pattern=$3
    if grep -Fq -- "$pattern" "$file"; then
        ok "$label"
    else
        not_ok "$label (missing: $pattern)"
    fi
}

BIN=$SANDBOX/bin/forcecraft-gui
DESKTOP_DIR=$SANDBOX/applications
mkdir -p "$SANDBOX/bin"
cat >"$BIN" <<'EOF'
#!/usr/bin/env bash
exit 0
EOF
chmod +x "$BIN"

# Dry-run writes the plan and changes nothing.
"$HELPER" --dry-run --bin "$BIN" --desktop-dir "$DESKTOP_DIR" \
    --mime "text/plain;text/x-rust;" --default >"$SANDBOX/dry.txt"
[[ ! -e $DESKTOP_DIR/forcecraft-gui.desktop ]] \
    && ok "dry run writes no desktop entry" \
    || not_ok "dry run wrote a desktop entry"
expect_contains "dry run quotes the binary" "$SANDBOX/dry.txt" "Exec=\"$BIN\" %f"
expect_contains "dry run lists both MIME types" "$SANDBOX/dry.txt" \
    "MimeType=text/plain;text/x-rust;"
expect_contains "dry run shows the default action" "$SANDBOX/dry.txt" \
    "xdg-mime default forcecraft-gui.desktop text/x-rust"

# Real install writes the advertisement without a default change.
"$HELPER" --bin "$BIN" --desktop-dir "$DESKTOP_DIR" >"$SANDBOX/install.txt"
ENTRY=$DESKTOP_DIR/forcecraft-gui.desktop
[[ -f $ENTRY ]] && ok "install writes the desktop entry" \
    || not_ok "install did not write the desktop entry"
expect_contains "entry passes one file" "$ENTRY" 'Exec="'"$BIN"'" %f'
expect_contains "entry advertises text/plain" "$ENTRY" "MimeType=text/plain;"
expect_contains "entry is an application" "$ENTRY" "Type=Application"
expect_contains "entry has no terminal" "$ENTRY" "Terminal=false"

# Invalid MIME and a missing binary fail closed.
if "$HELPER" --bin "$BIN" --desktop-dir "$DESKTOP_DIR" --mime "plain" \
    >"$SANDBOX/bad-mime.out" 2>"$SANDBOX/bad-mime.err"; then
    not_ok "invalid MIME was accepted"
else
    ok "invalid MIME is refused"
fi
expect_contains "invalid MIME names the value" "$SANDBOX/bad-mime.err" \
    "invalid MIME type: plain"

if "$HELPER" --bin "$SANDBOX/bin/missing" --desktop-dir "$DESKTOP_DIR" \
    >"$SANDBOX/missing.out" 2>"$SANDBOX/missing.err"; then
    not_ok "a missing binary was accepted"
else
    ok "a missing binary is refused"
fi

# Uninstall removes only the entry this script owns.
"$HELPER" --uninstall --desktop-dir "$DESKTOP_DIR" >"$SANDBOX/uninstall.txt"
[[ ! -e $ENTRY ]] && ok "uninstall removes the desktop entry" \
    || not_ok "uninstall left the desktop entry"
expect_contains "uninstall names the removed path" "$SANDBOX/uninstall.txt" \
    "removed $ENTRY"

printf '\n%d passed, %d failed\n' "$PASS" "$FAIL"
((FAIL == 0))
