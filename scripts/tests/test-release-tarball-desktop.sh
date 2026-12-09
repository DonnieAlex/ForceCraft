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
    NOTICE LICENSE ASSETS.md THIRD-PARTY.md THIRD-PARTY-NOTICES.md
    THIRD-PARTY-LICENSES.txt
)
TARBALL=$SANDBOX/forcecraft-test.tar.gz
tar -czf "$TARBALL" -C "$DIST" "${MEMBERS[@]}"

"$CHECKER" "$TARBALL" >"$SANDBOX/check.txt"
expect_contains "tarball gate passes with the script" "$SANDBOX/check.txt" \
    "check-release-tarball: ok"
expect_contains "tarball gate counts the new entry" "$SANDBOX/check.txt" \
    "15 entries"

tar -xOzf "$TARBALL" install-gui-desktop-linux.sh >"$SANDBOX/packaged-script.sh"
expect_contains "packaged script defaults to text/plain" \
    "$SANDBOX/packaged-script.sh" "MIME_LIST=text/plain"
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

# Run the unpacked helper with no --bin: it must register the shipped binary.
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

"$UNPACK/install-gui-desktop-linux.sh" --uninstall --desktop-dir "$DESKTOP_DIR" \
    >"$SANDBOX/unpacked-uninstall.txt"
[[ ! -e $ENTRY ]] && ok "unpacked uninstall removes the entry" \
    || not_ok "unpacked uninstall left the entry"

printf '\n%d passed, %d failed\n' "$PASS" "$FAIL"
((FAIL == 0))
