#!/usr/bin/env bash
#
# Targeted checks for the desktop registration entry in the release tarball.
#
# The test builds a throwaway archive with placeholder binaries and the real
# notice files. It never downloads a release, never changes the user's menu and
# needs no built GUI or display.

set -euo pipefail

SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT=$(cd "$SCRIPT_DIR/../.." && pwd)
CHECKER=$REPO_ROOT/scripts/check-release-tarball.sh
HELPER=$REPO_ROOT/scripts/install-gui-desktop-linux.sh

TMP_PARENT=${TMPDIR:-/tmp/opencode}
[[ -d $TMP_PARENT && -w $TMP_PARENT ]] || TMP_PARENT=${TMPDIR:-/tmp}
SANDBOX=$(mktemp -d "$TMP_PARENT/release-desktop-test.XXXXXX")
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

DIST=$SANDBOX/dist
mkdir -p "$DIST"
for name in forcecraft forcecraft-proxy forcecraft-broker fcc forcecraft-gui; do
    printf '#!/usr/bin/env bash\nexit 0\n' >"$DIST/$name"
    chmod +x "$DIST/$name"
done
cp "$REPO_ROOT/scripts/install-server-linux.sh" "$DIST/"
cp "$REPO_ROOT/Server/INSTALLATION_INSTRUCTIONS.md" "$DIST/"
printf '{}\n' >"$DIST/forcecraft-sbom.cdx.json"
cp "$REPO_ROOT/scripts/install-gui-desktop-linux.sh" "$DIST/"
cp "$REPO_ROOT/scripts/install-client-linux.sh" "$DIST/"
cp "$REPO_ROOT/assets/logo/forcecraft-mark.svg" "$DIST/forcecraft.svg"
cp "$REPO_ROOT/NOTICE" "$REPO_ROOT/LICENSE" "$REPO_ROOT/ASSETS.md" \
    "$REPO_ROOT/THIRD-PARTY-NOTICES.md" "$DIST/"
cp "$REPO_ROOT/docs/third-party.md" "$DIST/THIRD-PARTY.md"
cat >"$DIST/THIRD-PARTY-LICENSES.txt" <<'EOF'
Component and licence index
Apache License
Permission is hereby granted, free of charge
Mozilla Public License Version 2.0
SIL OPEN FONT LICENSE Version 1.1
UBUNTU FONT LICENCE Version 1.0
EOF

MEMBERS=(
    forcecraft forcecraft-proxy forcecraft-broker fcc forcecraft-gui
    install-server-linux.sh INSTALLATION_INSTRUCTIONS.md
    forcecraft-sbom.cdx.json install-gui-desktop-linux.sh
    install-client-linux.sh forcecraft.svg
    NOTICE LICENSE ASSETS.md THIRD-PARTY.md THIRD-PARTY-NOTICES.md
    THIRD-PARTY-LICENSES.txt
)
TARBALL=$SANDBOX/forcecraft-test.tar.gz
tar -czf "$TARBALL" -C "$DIST" "${MEMBERS[@]}"

"$CHECKER" "$TARBALL" >"$SANDBOX/check.txt"
expect_contains "tarball gate passes with the script" "$SANDBOX/check.txt" \
    "check-release-tarball: ok"
expect_contains "tarball gate counts the new entry" "$SANDBOX/check.txt" \
    "17 entries"

tar -xOzf "$TARBALL" install-gui-desktop-linux.sh >"$SANDBOX/packaged-script.sh"
for type in "${EXPECTED_TYPES[@]}"; do
    expect_contains "packaged script supports $type" \
        "$SANDBOX/packaged-script.sh" "$type"
done
expect_contains "packaged script refuses unsupported types" \
    "$SANDBOX/packaged-script.sh" "unsupported MIME type"
expect_contains "packaged script supports uninstall" \
    "$SANDBOX/packaged-script.sh" "--uninstall"

# The checker must fail when the post-install helper is left out.
NO_SCRIPT=$SANDBOX/no-script.tar.gz
WITHOUT=()
for member in "${MEMBERS[@]}"; do
    [[ $member == install-gui-desktop-linux.sh ]] || WITHOUT+=("$member")
done
tar -czf "$NO_SCRIPT" -C "$DIST" "${WITHOUT[@]}"
if "$CHECKER" "$NO_SCRIPT" >"$SANDBOX/no-script.out" 2>"$SANDBOX/no-script.err"; then
    not_ok "a tarball without the registration script was accepted"
else
    ok "a tarball without the registration script is refused"
fi
expect_contains "checker names the missing script" "$SANDBOX/no-script.err" \
    "missing required entry: install-gui-desktop-linux.sh"

# The original forcecraft.svg is required; other image/icon assets are refused.
ICON_DIST=$SANDBOX/icon-dist
mkdir -p "$ICON_DIST"
cp -a "$DIST/." "$ICON_DIST/"
printf 'placeholder\n' >"$ICON_DIST/forcecraft.png"
ICON_TARBALL=$SANDBOX/icon.tar.gz
tar -czf "$ICON_TARBALL" -C "$ICON_DIST" \
    "${MEMBERS[@]}" forcecraft.png
if "$CHECKER" "$ICON_TARBALL" >"$SANDBOX/icon.out" 2>"$SANDBOX/icon.err"; then
    not_ok "a tarball with an extra icon was accepted"
else
    ok "a tarball with an extra icon is refused"
fi
expect_contains "checker names the extra icon entry" "$SANDBOX/icon.err" \
    "association or icon entry must not ship: forcecraft.png"

# Run the unpacked helper with no --bin: it must register the shipped binary
# and advertise the whole supported set.
UNPACK=$SANDBOX/unpacked
mkdir -p "$UNPACK"
tar -xzf "$TARBALL" -C "$UNPACK"
DESKTOP_DIR=$SANDBOX/unpacked-applications
env -u DISPLAY -u WAYLAND_DISPLAY -u XDG_CURRENT_DESKTOP \
    "$UNPACK/install-gui-desktop-linux.sh" --desktop-dir "$DESKTOP_DIR" \
    >"$SANDBOX/unpacked-install.txt"
ENTRY=$DESKTOP_DIR/forcecraft-gui.desktop
expect_contains "unpacked install needs no --bin" "$SANDBOX/unpacked-install.txt" \
    "binary=$UNPACK/forcecraft-gui"
expect_contains "entry runs the shipped binary with one file" "$ENTRY" \
    "Exec=\"$UNPACK/forcecraft-gui\" %f"
expect_contains "unpacked entry advertises the supported set" "$ENTRY" \
    "MimeType=$EXPECTED_MIME"
expect_contains "unpacked entry names the installed icon" "$ENTRY" \
    "Icon=forcecraft"
ICON_DIR=$SANDBOX/unpacked-icons
env -u DISPLAY -u WAYLAND_DISPLAY -u XDG_CURRENT_DESKTOP \
    "$UNPACK/install-gui-desktop-linux.sh" --desktop-dir "$DESKTOP_DIR" \
    --icon-dir "$ICON_DIR" >/dev/null
[[ -f $ICON_DIR/forcecraft.svg ]] \
    && ok "unpacked helper installs the packaged icon" \
    || not_ok "unpacked helper missed the icon"
cmp -s "$UNPACK/forcecraft.svg" "$ICON_DIR/forcecraft.svg" \
    && ok "installed icon matches the packaged original" \
    || not_ok "installed icon differs from the packaged original"
for type in "${EXPECTED_TYPES[@]}"; do
    expect_contains "unpacked entry advertises $type" "$ENTRY" "$type;"
done

# The packaged helper refuses a type the GUI does not handle.
REFUSE_DIR=$SANDBOX/unpacked-refuse
if "$UNPACK/install-gui-desktop-linux.sh" --desktop-dir "$REFUSE_DIR" \
    --mime "image/jpeg" >"$SANDBOX/unpacked-refuse.out" \
    2>"$SANDBOX/unpacked-refuse.err"; then
    not_ok "the packaged helper advertised image/jpeg"
else
    ok "the packaged helper refuses image/jpeg"
fi
expect_contains "packaged refusal names the reason" "$SANDBOX/unpacked-refuse.err" \
    "unsupported MIME type: image/jpeg (this build's image paths decode PNG only"
[[ ! -e $REFUSE_DIR/forcecraft-gui.desktop ]] \
    && ok "a refused packaged install writes no entry" \
    || not_ok "a refused packaged install wrote an entry"

# --default on the packaged path keeps an existing default and sets only types
# with no owner. The stub records calls in a sandbox file.
mkdir -p "$SANDBOX/bin"
cat >"$SANDBOX/bin/xdg-mime" <<'EOF'
#!/usr/bin/env bash
case ${1:-} in
    query)
        if [[ ${3:-} == text/plain ]]; then
            printf '%s\n' other-editor.desktop
        else
            printf '\n'
        fi
        ;;
    default) printf '%s\n' "$*" >> "$XDG_DEFAULT_LOG" ;;
esac
EOF
chmod +x "$SANDBOX/bin/xdg-mime"
export XDG_DEFAULT_LOG=$SANDBOX/xdg-default-calls
DEFAULT_DIR=$SANDBOX/unpacked-default-applications
env -u DISPLAY -u WAYLAND_DISPLAY -u XDG_CURRENT_DESKTOP \
    PATH="$SANDBOX/bin:$PATH" \
    "$UNPACK/install-gui-desktop-linux.sh" --desktop-dir "$DEFAULT_DIR" \
    --default >"$SANDBOX/unpacked-default.txt" 2>&1
expect_contains "packaged --default keeps an existing default" \
    "$SANDBOX/unpacked-default.txt" \
    "kept existing default for text/plain: other-editor.desktop"
expect_contains "packaged --default sets an unclaimed type" "$XDG_DEFAULT_LOG" \
    "forcecraft-gui.desktop image/png"
if grep -Fq 'text/plain' "$XDG_DEFAULT_LOG"; then
    not_ok "packaged --default replaced an existing default"
else
    ok "packaged --default did not replace an existing default"
fi

"$UNPACK/install-gui-desktop-linux.sh" --uninstall --desktop-dir "$DESKTOP_DIR" \
    >"$SANDBOX/unpacked-uninstall.txt"
[[ ! -e $ENTRY ]] && ok "unpacked uninstall removes the entry" \
    || not_ok "unpacked uninstall left the entry"
expect_contains "unpacked uninstall leaves defaults alone" \
    "$SANDBOX/unpacked-uninstall.txt" "defaults were not changed"

printf '\n%d passed, %d failed\n' "$PASS" "$FAIL"
((FAIL == 0))
