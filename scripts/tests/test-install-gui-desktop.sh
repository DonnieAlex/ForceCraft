#!/usr/bin/env bash
#
# Targeted checks for scripts/install-gui-desktop-linux.sh.
#
# The test uses a fake executable and a private desktop directory. It never
# changes the current user's menu, never calls xdg-mime, and never needs a
# display or a built GUI. A stub xdg-mime is used only to record calls.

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

# The set the helper advertises by default. Keep this list in step with the
# supported types documented in docs/os-integration.md.
EXPECTED_TYPES=(
    text/plain
    text/markdown
    text/x-rust
    text/x-python
    text/x-shellscript
    text/x-csrc
    text/x-chdr
    application/json
    application/yaml
    image/png
)
EXPECTED_MIME=$(IFS=';'; printf '%s;' "${EXPECTED_TYPES[*]}")

BIN=$SANDBOX/bin/forcecraft-gui
DESKTOP_DIR=$SANDBOX/applications
ICON_DIR=$SANDBOX/icons
mkdir -p "$SANDBOX/bin"
cat >"$BIN" <<'EOF'
#!/usr/bin/env bash
exit 0
EOF
chmod +x "$BIN"

# Dry run writes the plan and changes nothing. A --default dry run names every
# registered type without querying a default.
"$HELPER" --dry-run --bin "$BIN" --desktop-dir "$DESKTOP_DIR" \
    --default >"$SANDBOX/dry.txt"
[[ ! -e $DESKTOP_DIR/forcecraft-gui.desktop ]] \
    && ok "dry run writes no desktop entry" \
    || not_ok "dry run wrote a desktop entry"
expect_contains "dry run quotes the binary" "$SANDBOX/dry.txt" "Exec=\"$BIN\" %f"
expect_contains "dry run lists the supported set" "$SANDBOX/dry.txt" \
    "MimeType=$EXPECTED_MIME"
expect_contains "dry run names the icon" "$SANDBOX/dry.txt" "Icon=forcecraft"
expect_contains "dry run plans the icon install" "$SANDBOX/dry.txt" "forcecraft.svg"
for type in "${EXPECTED_TYPES[@]}"; do
    expect_contains "dry run plans the default for $type" "$SANDBOX/dry.txt" \
        "xdg-mime default forcecraft-gui.desktop $type"
done

# A narrower supported set is still accepted.
"$HELPER" --dry-run --bin "$BIN" --desktop-dir "$DESKTOP_DIR" \
    --mime "text/plain;text/x-rust;" >"$SANDBOX/dry-subset.txt"
expect_contains "dry run honours a narrow MIME list" "$SANDBOX/dry-subset.txt" \
    "MimeType=text/plain;text/x-rust;"

# Real install writes the advertisement without a default change.
"$HELPER" --bin "$BIN" --desktop-dir "$DESKTOP_DIR" >"$SANDBOX/install.txt"
ENTRY=$DESKTOP_DIR/forcecraft-gui.desktop
[[ -f $ENTRY ]] && ok "install writes the desktop entry" \
    || not_ok "install did not write the desktop entry"
expect_contains "entry passes one file" "$ENTRY" 'Exec="'"$BIN"'" %f'
expect_contains "entry advertises the supported set" "$ENTRY" \
    "MimeType=$EXPECTED_MIME"
for type in "${EXPECTED_TYPES[@]}"; do
    expect_contains "entry advertises $type" "$ENTRY" "$type;"
done
[[ $(grep -c '^MimeType=' "$ENTRY") -eq 1 ]] \
    && ok "entry has one MimeType line" \
    || not_ok "entry has more than one MimeType line"
expect_contains "entry is an application" "$ENTRY" "Type=Application"
expect_contains "entry has no terminal" "$ENTRY" "Terminal=false"

# Invalid syntax is refused, and so is every well-formed type the GUI cannot
# handle. Each refusal states the concrete reason instead of silently skipping.
if "$HELPER" --bin "$BIN" --desktop-dir "$DESKTOP_DIR" --mime "plain" \
    >"$SANDBOX/bad-mime.out" 2>"$SANDBOX/bad-mime.err"; then
    not_ok "invalid MIME was accepted"
else
    ok "invalid MIME is refused"
fi
expect_contains "invalid MIME names the value" "$SANDBOX/bad-mime.err" \
    "invalid MIME type: plain"

REFUSALS=(
    "image/jpeg|this build's image paths decode PNG only"
    "image/svg+xml|this build's image paths decode PNG only"
    "application/pdf|no document renderer"
    "video/mp4|no audio or video preview"
    "application/octet-stream|binary content is not previewed"
    "inode/directory|folders are selected by workspace path"
    "application/x-unknown-format|not a text/config type or PNG"
)
for refusal in "${REFUSALS[@]}"; do
    IFS='|' read -r type reason <<<"$refusal"
    if "$HELPER" --bin "$BIN" --desktop-dir "$DESKTOP_DIR" --mime "$type" \
        >"$SANDBOX/refuse.out" 2>"$SANDBOX/refuse.err"; then
        not_ok "$type was advertised"
    else
        ok "$type is refused"
    fi
    expect_contains "$type refusal names the type" "$SANDBOX/refuse.err" \
        "unsupported MIME type: $type"
    expect_contains "$type refusal gives a reason" "$SANDBOX/refuse.err" \
        "$reason"
done

REFUSE_DIR=$SANDBOX/refuse-applications
if "$HELPER" --bin "$BIN" --desktop-dir "$REFUSE_DIR" \
    --mime "text/plain;image/jpeg;" >"$SANDBOX/mixed.out" 2>"$SANDBOX/mixed.err"; then
    not_ok "a mixed list with an unsupported type was accepted"
else
    ok "a mixed list with an unsupported type is refused"
fi
[[ ! -e $REFUSE_DIR/forcecraft-gui.desktop ]] \
    && ok "a refused list writes no entry" \
    || not_ok "a refused list wrote an entry"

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
expect_contains "uninstall leaves defaults alone" "$SANDBOX/uninstall.txt" \
    "defaults were not changed"
"$HELPER" --uninstall --default --desktop-dir "$DESKTOP_DIR" \
    >"$SANDBOX/uninstall-default.txt" 2>&1
expect_contains "uninstall ignores --default" "$SANDBOX/uninstall-default.txt" \
    "--default is ignored with --uninstall"

# A stub xdg-mime reports several states: another owner, our own entry and a
# failed query. --default must keep the other owner, retry our own entry and
# leave the unreadable type alone. Neither a headless install nor uninstall may
# call it to set a default.
cat >"$SANDBOX/bin/xdg-mime" <<'EOF'
#!/usr/bin/env bash
case ${1:-} in
    query)
        case ${3:-} in
            text/plain) printf '%s\n' other-editor.desktop ;;
            image/png) printf '%s\n' forcecraft-gui.desktop ;;
            application/json) exit 7 ;;
            *) printf '\n' ;;
        esac
        ;;
    default) printf '%s\n' "$*" >> "$XDG_DEFAULT_LOG" ;;
esac
EOF
chmod +x "$SANDBOX/bin/xdg-mime"
export XDG_DEFAULT_LOG=$SANDBOX/xdg-default-calls

DEFAULT_DIR=$SANDBOX/default-applications
env -u DISPLAY -u WAYLAND_DISPLAY -u XDG_CURRENT_DESKTOP \
    PATH="$SANDBOX/bin:$PATH" \
    "$HELPER" --bin "$BIN" --desktop-dir "$DEFAULT_DIR" --default \
    >"$SANDBOX/default.txt" 2>&1
expect_contains "headless install writes the entry" "$SANDBOX/default.txt" \
    "installed $DEFAULT_DIR/forcecraft-gui.desktop"
expect_contains "an existing default is kept" "$SANDBOX/default.txt" \
    "kept existing default for text/plain: other-editor.desktop"
expect_contains "an unreadable default is kept" "$SANDBOX/default.txt" \
    "left default for application/json unchanged (query failed)"
expect_contains "default output covers every type" "$DEFAULT_DIR/forcecraft-gui.desktop" \
    "MimeType=$EXPECTED_MIME"
[[ -f $XDG_DEFAULT_LOG ]] && ok "unset types were made default" \
    || not_ok "no unset type was made default"
for type in "${EXPECTED_TYPES[@]}"; do
    case $type in
        text/plain|application/json) continue ;;
    esac
    expect_contains "default was set for $type" "$XDG_DEFAULT_LOG" \
        "forcecraft-gui.desktop $type"
done
[[ $(wc -l <"$XDG_DEFAULT_LOG") -eq 8 ]] \
    && ok "exactly the eight unclaimed types were set" \
    || not_ok "the default call count was not eight"
if grep -Fq 'text/plain' "$XDG_DEFAULT_LOG" \
    || grep -Fq 'application/json' "$XDG_DEFAULT_LOG"; then
    not_ok "a claimed or unreadable type was made default"
else
    ok "claimed and unreadable types were not made default"
fi

rm -f -- "$XDG_DEFAULT_LOG"
HEADLESS_DIR=$SANDBOX/headless-applications
env -u DISPLAY -u WAYLAND_DISPLAY -u XDG_CURRENT_DESKTOP \
    PATH="$SANDBOX/bin:$PATH" \
    "$HELPER" --bin "$BIN" --desktop-dir "$HEADLESS_DIR" \
    >"$SANDBOX/headless.txt"
expect_contains "plain install needs no display" "$SANDBOX/headless.txt" \
    "installed $HEADLESS_DIR/forcecraft-gui.desktop"
[[ ! -e $XDG_DEFAULT_LOG ]] && ok "plain install does not call xdg-mime default" \
    || not_ok "plain install called xdg-mime default"

"$HELPER" --uninstall --desktop-dir "$DEFAULT_DIR" >"$SANDBOX/uninstall-default-dir.txt"
expect_contains "uninstall after --default leaves defaults alone" \
    "$SANDBOX/uninstall-default-dir.txt" "defaults were not changed"

printf '\n%d passed, %d failed\n' "$PASS" "$FAIL"
((FAIL == 0))

# The helper installs the original ForceCraft icon and removes it on uninstall.
ICON_CHECK_DIR=$SANDBOX/icon-applications
ICON_CHECK_ICONS=$SANDBOX/icon-store
"$HELPER" --bin "$BIN" --desktop-dir "$ICON_CHECK_DIR" \
    --icon-dir "$ICON_CHECK_ICONS" >"$SANDBOX/icon-install.txt"
expect_contains "installed desktop entry names the icon" \
    "$ICON_CHECK_DIR/forcecraft-gui.desktop" "Icon=forcecraft"
[[ -f $ICON_CHECK_ICONS/forcecraft.svg ]] \
    && ok "helper installed forcecraft.svg" \
    || not_ok "helper missed forcecraft.svg"
cmp -s "$REPO_ROOT/assets/logo/forcecraft-mark.svg" "$ICON_CHECK_ICONS/forcecraft.svg" \
    && ok "installed icon matches the original mark" \
    || not_ok "installed icon differs from the original mark"
"$HELPER" --uninstall --desktop-dir "$ICON_CHECK_DIR" \
    --icon-dir "$ICON_CHECK_ICONS" >"$SANDBOX/icon-uninstall.txt"
[[ ! -e $ICON_CHECK_ICONS/forcecraft.svg ]] \
    && ok "uninstall removed forcecraft.svg" \
    || not_ok "uninstall left forcecraft.svg"
