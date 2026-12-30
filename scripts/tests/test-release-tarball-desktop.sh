#!/usr/bin/env bash
#
# Targeted checks for the consolidated Linux release package.
#
# The test builds a throwaway 17-entry archive with placeholder binaries and
# the real scripts, icon and notice files. It never downloads a release, never
# changes the current user's menu or shell profile, and needs no built GUI or
# display.

set -euo pipefail

SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT=$(cd "$SCRIPT_DIR/../.." && pwd)
CHECKER=$REPO_ROOT/scripts/check-release-tarball.sh
CLIENT_INSTALLER=$REPO_ROOT/scripts/install-client-linux.sh

TMP_PARENT=${TMPDIR:-/tmp}
[[ $TMP_PARENT == /tmp/opencode* ]] && TMP_PARENT=/tmp
[[ -d $TMP_PARENT && -w $TMP_PARENT ]] || TMP_PARENT=/tmp
SANDBOX=$(mktemp -d "$TMP_PARENT/release-linux-package-test.XXXXXX")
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

expect_absent() {
    local label=$1 path=$2
    if [[ -e $path || -L $path ]]; then
        not_ok "$label (exists: $path)"
    else
        ok "$label"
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
DESKTOP_MARKER='# Installed by install-client-linux.sh'

DIST=$SANDBOX/dist
mkdir -p "$DIST"
for name in forcecraft forcecraft-proxy forcecraft-broker fcc forcecraft-gui; do
    printf '#!/usr/bin/env bash\nexit 0\n' >"$DIST/$name"
    chmod +x "$DIST/$name"
done
cp "$REPO_ROOT/scripts/install-server-linux.sh" "$DIST/"
cp "$REPO_ROOT/scripts/install-client-linux.sh" "$DIST/"
cp "$REPO_ROOT/Server/INSTALLATION_INSTRUCTIONS.md" "$REPO_ROOT/USER-GUIDE.md" "$DIST/"
cp "$REPO_ROOT/assets/logo/forcecraft-mark.svg" "$DIST/forcecraft.svg"
printf '{}\n' >"$DIST/forcecraft-sbom.cdx.json"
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
    install-server-linux.sh install-client-linux.sh forcecraft.svg
    INSTALLATION_INSTRUCTIONS.md USER-GUIDE.md forcecraft-sbom.cdx.json
    NOTICE LICENSE ASSETS.md THIRD-PARTY.md THIRD-PARTY-NOTICES.md
    THIRD-PARTY-LICENSES.txt
)
[[ ${#MEMBERS[@]} -eq 17 ]] || {
    echo "test harness expects 17 members, got ${#MEMBERS[@]}" >&2
    exit 2
}
TARBALL=$SANDBOX/forcecraft-test.tar.gz
tar -czf "$TARBALL" -C "$DIST" "${MEMBERS[@]}"

"$CHECKER" "$TARBALL" >"$SANDBOX/check.txt"
expect_contains "tarball gate passes with the 17 entries" "$SANDBOX/check.txt" \
    "check-release-tarball: ok"
expect_contains "tarball gate counts the entries" "$SANDBOX/check.txt" \
    "17 entries"

tar -xOzf "$TARBALL" install-client-linux.sh >"$SANDBOX/packaged-client.sh"
for type in "${EXPECTED_TYPES[@]}"; do
    expect_contains "packaged client supports $type" \
        "$SANDBOX/packaged-client.sh" "$type"
done
expect_contains "packaged client declares the MIME list" \
    "$SANDBOX/packaged-client.sh" 'MIME_LIST=$(IFS'
expect_contains "packaged client refuses unsupported types" \
    "$SANDBOX/packaged-client.sh" "unsupported MIME type"
expect_contains "packaged client gives refusal reasons" \
    "$SANDBOX/packaged-client.sh" "mime_refusal_reason"
expect_contains "packaged client supports --mime" \
    "$SANDBOX/packaged-client.sh" "--mime"
expect_contains "packaged client supports --default" \
    "$SANDBOX/packaged-client.sh" "--default"
expect_contains "packaged client supports --uninstall" \
    "$SANDBOX/packaged-client.sh" "--uninstall"
expect_contains "packaged client writes Icon=forcecraft" \
    "$SANDBOX/packaged-client.sh" "Icon=forcecraft"

# The checker must fail when either installer is left out.
for missing in install-client-linux.sh install-server-linux.sh; do
    NO_SCRIPT=$SANDBOX/no-${missing}
    WITHOUT=()
    for member in "${MEMBERS[@]}"; do
        [[ $member == "$missing" ]] || WITHOUT+=("$member")
    done
    tar -czf "$NO_SCRIPT" -C "$DIST" "${WITHOUT[@]}"
    if "$CHECKER" "$NO_SCRIPT" >"$SANDBOX/no-script.out" 2>"$SANDBOX/no-script.err"; then
        not_ok "a tarball without $missing was accepted"
    else
        ok "a tarball without $missing is refused"
    fi
    expect_contains "checker names the missing $missing" "$SANDBOX/no-script.err" \
        "missing required entry: $missing"
done

# The original forcecraft.svg is required; other image/icon assets and nested
# paths are refused, and a substituted icon fails the byte-for-byte check.
ICON_DIST=$SANDBOX/icon-dist
mkdir -p "$ICON_DIST"
cp -a "$DIST/." "$ICON_DIST/"
printf 'placeholder\n' >"$ICON_DIST/forcecraft.png"
ICON_TARBALL=$SANDBOX/icon.tar.gz
tar -czf "$ICON_TARBALL" -C "$ICON_DIST" "${MEMBERS[@]}" forcecraft.png
if "$CHECKER" "$ICON_TARBALL" >"$SANDBOX/icon.out" 2>"$SANDBOX/icon.err"; then
    not_ok "a tarball with an extra icon was accepted"
else
    ok "a tarball with an extra icon is refused"
fi
expect_contains "checker names the extra icon entry" "$SANDBOX/icon.err" \
    "association or icon entry must not ship: forcecraft.png"

mkdir -p "$ICON_DIST/target"
printf 'symbol placeholder\n' >"$ICON_DIST/target/forcecraft.pdb"
NESTED_TARBALL=$SANDBOX/nested.tar.gz
tar -czf "$NESTED_TARBALL" -C "$ICON_DIST" "${MEMBERS[@]}" target/forcecraft.pdb
if "$CHECKER" "$NESTED_TARBALL" >"$SANDBOX/nested.out" 2>"$SANDBOX/nested.err"; then
    not_ok "a tarball with a nested entry was accepted"
else
    ok "a tarball with a nested entry is refused"
fi
expect_contains "checker names the nested entry" "$SANDBOX/nested.err" \
    "unsafe or non-flat path: target/forcecraft.pdb"

echo 'not the original mark' >"$ICON_DIST/forcecraft.svg"
SUBSTITUTED_TARBALL=$SANDBOX/substituted.tar.gz
tar -czf "$SUBSTITUTED_TARBALL" -C "$ICON_DIST" "${MEMBERS[@]}"
if "$CHECKER" "$SUBSTITUTED_TARBALL" >"$SANDBOX/substituted.out" 2>"$SANDBOX/substituted.err"; then
    not_ok "a tarball with a substituted icon was accepted"
else
    ok "a tarball with a substituted icon is refused"
fi
expect_contains "checker names the substituted icon" "$SANDBOX/substituted.err" \
    "forcecraft.svg is not the original ForceCraft mark"

# Run the unpacked client installer in a throwaway HOME: it must find the
# packaged binaries beside itself, advertise the full supported set, install
# the packaged icon and write the installer marker.
UNPACK=$SANDBOX/unpacked
mkdir -p "$UNPACK" "$SANDBOX/home" "$SANDBOX/tmp"
tar -xzf "$TARBALL" -C "$UNPACK"
CASE_HOME=$SANDBOX/home
BIN=$CASE_HOME/.local/bin
APPS=$CASE_HOME/.local/share/applications
ICONS=$CASE_HOME/.local/share/icons/hicolor/scalable/apps
run_packaged() {
    env -u DISPLAY -u WAYLAND_DISPLAY -u XDG_CURRENT_DESKTOP \
        HOME="$CASE_HOME" TMPDIR="$SANDBOX/tmp" \
        bash "$UNPACK/install-client-linux.sh" \
        --bin-dir "$BIN" --desktop-dir "$APPS" --icon-dir "$ICONS" "$@"
}
ENTRY=$APPS/forcecraft.desktop
ICON=$ICONS/forcecraft.svg

run_packaged --dry-run >"$SANDBOX/unpacked-dry.txt"
expect_contains "unpacked dry run needs no --source-dir" \
    "$SANDBOX/unpacked-dry.txt" "$UNPACK/fcc"
expect_contains "unpacked dry run finds the GUI beside the script" \
    "$SANDBOX/unpacked-dry.txt" "$UNPACK/forcecraft-gui"
expect_absent "unpacked dry run writes no desktop entry" "$ENTRY"

run_packaged >"$SANDBOX/unpacked-install.txt"
expect_contains "unpacked install reports the CLI source" \
    "$SANDBOX/unpacked-install.txt" "cli-source=$UNPACK/fcc"
expect_contains "unpacked install reports the GUI source" \
    "$SANDBOX/unpacked-install.txt" "gui-source=$UNPACK/forcecraft-gui"
expect_contains "unpacked entry carries the installer marker" "$ENTRY" \
    "$DESKTOP_MARKER"
expect_contains "unpacked entry runs the shipped binary with one file" "$ENTRY" \
    "Exec=\"$BIN/forcecraft-gui\" %f"
expect_contains "unpacked entry names the installed icon" "$ENTRY" \
    "Icon=forcecraft"
expect_contains "unpacked entry advertises the supported set" "$ENTRY" \
    "MimeType=$EXPECTED_MIME"
for type in "${EXPECTED_TYPES[@]}"; do
    expect_contains "unpacked entry advertises $type" "$ENTRY" "$type;"
done
cmp -s "$UNPACK/forcecraft.svg" "$ICON" \
    && ok "unpacked client installs the packaged original icon" \
    || not_ok "unpacked client icon differs from the packaged original"
expect_contains "unpacked install writes the bounded PATH marker" \
    "$CASE_HOME/.profile" '# >>> ForceCraft user installer >>>'

# The packaged client refuses a type the GUI does not handle and writes no entry.
REFUSE_HOME=$SANDBOX/refuse-home
mkdir -p "$REFUSE_HOME"
if env HOME="$REFUSE_HOME" TMPDIR="$SANDBOX/tmp" \
    bash "$UNPACK/install-client-linux.sh" \
    --bin-dir "$REFUSE_HOME/.local/bin" \
    --desktop-dir "$REFUSE_HOME/.local/share/applications" \
    --icon-dir "$REFUSE_HOME/.local/share/icons/hicolor/scalable/apps" \
    --mime "image/jpeg" >"$SANDBOX/unpacked-refuse.out" \
    2>"$SANDBOX/unpacked-refuse.err"; then
    not_ok "the packaged client advertised image/jpeg"
else
    ok "the packaged client refuses image/jpeg"
fi
expect_contains "packaged refusal names the reason" "$SANDBOX/unpacked-refuse.err" \
    "unsupported MIME type: image/jpeg (this build's image paths decode PNG only"
[[ ! -e $REFUSE_HOME/.local/share/applications/forcecraft.desktop ]] \
    && ok "a refused packaged install writes no entry" \
    || not_ok "a refused packaged install wrote an entry"

# --mime narrows the packaged entry, and --default keeps an existing default
# while claiming only unclaimed types (recorded with a stub xdg-mime).
run_packaged --uninstall >/dev/null
run_packaged --mime "text/plain;text/x-rust;" >"$SANDBOX/unpacked-narrow.txt"
expect_contains "packaged --mime narrows the entry" "$ENTRY" \
    "MimeType=text/plain;text/x-rust;"
run_packaged --uninstall >/dev/null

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
env -u DISPLAY -u WAYLAND_DISPLAY -u XDG_CURRENT_DESKTOP \
    PATH="$SANDBOX/bin:$PATH" HOME="$CASE_HOME" TMPDIR="$SANDBOX/tmp" \
    bash "$UNPACK/install-client-linux.sh" \
    --bin-dir "$BIN" --desktop-dir "$APPS" --icon-dir "$ICONS" \
    --default >"$SANDBOX/unpacked-default.txt" 2>&1
expect_contains "packaged --default keeps an existing default" \
    "$SANDBOX/unpacked-default.txt" \
    "kept existing default for text/plain: other-editor.desktop"
expect_contains "packaged --default sets an unclaimed type" "$XDG_DEFAULT_LOG" \
    "forcecraft.desktop image/png"
if grep -Fq 'text/plain' "$XDG_DEFAULT_LOG"; then
    not_ok "packaged --default replaced an existing default"
else
    ok "packaged --default did not replace an existing default"
fi

run_packaged --uninstall --default >"$SANDBOX/unpacked-uninstall.txt" 2>&1
[[ ! -e $ENTRY ]] && ok "unpacked uninstall removes the entry" \
    || not_ok "unpacked uninstall left the entry"
[[ ! -e $ICON ]] && ok "unpacked uninstall removes the packaged icon" \
    || not_ok "unpacked uninstall left the packaged icon"
expect_contains "unpacked uninstall leaves defaults alone" \
    "$SANDBOX/unpacked-uninstall.txt" "defaults were not changed"

printf '\n%d passed, %d failed\n' "$PASS" "$FAIL"
((FAIL == 0))
