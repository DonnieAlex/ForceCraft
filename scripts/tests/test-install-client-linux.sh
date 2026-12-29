#!/usr/bin/env bash
#
# Targeted checks for scripts/install-client-linux.sh.
#
# Every case uses a throwaway HOME, source directory, bin directory, desktop
# directory and icon directory. No system directory, user menu or shell startup
# file of the current account is touched, and no display or built binary is
# needed.

set -euo pipefail

SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT=$(cd "$SCRIPT_DIR/../.." && pwd)
INSTALLER=$REPO_ROOT/scripts/install-client-linux.sh
HELPER=$REPO_ROOT/scripts/install-gui-desktop-linux.sh
ORIGINAL_SVG=$REPO_ROOT/assets/logo/forcecraft-mark.svg

TMP_PARENT=${TMPDIR:-/tmp}
[[ $TMP_PARENT == /tmp/opencode* ]] && TMP_PARENT=/tmp
[[ -d $TMP_PARENT && -w $TMP_PARENT ]] || TMP_PARENT=/tmp
SANDBOX=$(mktemp -d "$TMP_PARENT/fc-client-install-test.XXXXXX")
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

# Derive the advertised MIME set from the existing desktop helper so the two
# scripts cannot silently drift apart.
mapfile -t EXPECTED_TYPES < <(awk '
    /^SUPPORTED_MIME=\(/ { inside = 1; next }
    inside && /^\)/ { exit }
    inside { gsub(/^[ \t]+|[ \t]+$/, ""); gsub(/[ \t]*#.*/, ""); if ($0 != "") print }
' "$HELPER")
EXPECTED_MIME=$(IFS=';'; printf '%s;' "${EXPECTED_TYPES[*]}")
MARKER_START='# >>> ForceCraft user installer >>>'
MARKER_END='# <<< ForceCraft user installer <<<'
DESKTOP_MARKER='# Installed by install-client-linux.sh'

PROFILE_FIXTURE='# existing profile line
export EDITOR=vi
'
BASHRC_FIXTURE='# existing bashrc line
alias ll="ls -l"
'

setup_case() {
    local name=$1
    CASE_ROOT=$SANDBOX/$name
    CASE_HOME=$CASE_ROOT/home
    SRC=$CASE_ROOT/src
    TMP=$CASE_ROOT/tmp
    BIN=$CASE_HOME/.local/bin
    APPS=$CASE_HOME/.local/share/applications
    ICONS=$CASE_HOME/.local/share/icons/hicolor/scalable/apps
    mkdir -p "$CASE_HOME" "$SRC" "$TMP"
    printf '#!/usr/bin/env bash\necho cli\n' >"$SRC/fcc"
    printf '#!/usr/bin/env bash\necho gui\n' >"$SRC/forcecraft-gui"
    chmod +x "$SRC/fcc" "$SRC/forcecraft-gui"
    printf '%s' "$PROFILE_FIXTURE" >"$CASE_HOME/.profile"
    printf '%s' "$BASHRC_FIXTURE" >"$CASE_HOME/.bashrc"
}

case_args() {
    printf '%s\n' \
        --source-dir "$SRC" \
        --bin-dir "$BIN" \
        --desktop-dir "$APPS" \
        --icon-dir "$ICONS"
}

run_installer() {
    env HOME="$CASE_HOME" TMPDIR="$TMP" bash "$INSTALLER" "$@"
}

tree_snapshot() {
    (cd "$CASE_HOME" && find . -print | sort)
    if [[ -f $CASE_HOME/.profile ]]; then
        sha256sum "$CASE_HOME/.profile"
    fi
    if [[ -f $CASE_HOME/.bashrc ]]; then
        sha256sum "$CASE_HOME/.bashrc"
    fi
}

# --- Dry-run install prints every action and changes nothing ----------------
setup_case dry-install
SNAP_BEFORE=$(tree_snapshot)
run_installer --dry-run $(case_args) >"$CASE_ROOT/dry-install.txt"
SNAP_AFTER=$(tree_snapshot)
[[ $SNAP_BEFORE == "$SNAP_AFTER" ]] \
    && ok "install dry run leaves HOME unchanged" \
    || not_ok "install dry run changed HOME"
expect_contains "install dry run plans directories" "$CASE_ROOT/dry-install.txt" "$BIN"
expect_contains "install dry run plans CLI copy" "$CASE_ROOT/dry-install.txt" "$SRC/fcc"
expect_contains "install dry run plans GUI copy" "$CASE_ROOT/dry-install.txt" "$SRC/forcecraft-gui"
expect_contains "install dry run shows PATH block" "$CASE_ROOT/dry-install.txt" "$MARKER_START"
expect_contains "install dry run shows desktop Exec" "$CASE_ROOT/dry-install.txt" \
    "Exec=\"$BIN/forcecraft-gui\" %f"
expect_contains "install dry run shows the supported MIME set" \
    "$CASE_ROOT/dry-install.txt" "MimeType=$EXPECTED_MIME"
expect_contains "install dry run shows the SVG icon" "$CASE_ROOT/dry-install.txt" "<svg "

# --- Default install installs both, PATH, desktop entry and icon ------------
setup_case default
run_installer $(case_args) >"$CASE_ROOT/install.txt"
[[ -x $BIN/fcc ]] && ok "default install copies fcc" || not_ok "default install missed fcc"
[[ -x $BIN/forcecraft-gui ]] && ok "default install copies forcecraft-gui" \
    || not_ok "default install missed forcecraft-gui"
cmp -s "$SRC/fcc" "$BIN/fcc" && ok "fcc content matches source" \
    || not_ok "fcc content differs"
ENTRY=$APPS/forcecraft.desktop
ICON=$ICONS/forcecraft.svg
[[ -f $ENTRY ]] && ok "default install writes the desktop entry" \
    || not_ok "default install missed the desktop entry"
expect_contains "desktop entry carries installer marker" "$ENTRY" "$DESKTOP_MARKER"
expect_contains "desktop entry Name" "$ENTRY" "Name=ForceCraft"
expect_contains "desktop entry Exec with one file" "$ENTRY" \
    "Exec=\"$BIN/forcecraft-gui\" %f"
expect_contains "desktop entry Terminal" "$ENTRY" "Terminal=false"
expect_contains "desktop entry Categories" "$ENTRY" "Categories=Utility;Development;"
expect_contains "desktop entry Icon" "$ENTRY" "Icon=forcecraft"
expect_contains "desktop entry MimeType matches desktop helper" "$ENTRY" \
    "MimeType=$EXPECTED_MIME"
for type in "${EXPECTED_TYPES[@]}"; do
    expect_contains "desktop entry advertises $type" "$ENTRY" "$type;"
done
cmp -s "$ICON" "$ORIGINAL_SVG" && ok "installed SVG matches the original mark" \
    || not_ok "installed SVG differs from the original mark"
for shell_file in "$CASE_HOME/.profile" "$CASE_HOME/.bashrc"; do
    expect_contains "PATH marker start in $shell_file" "$shell_file" "$MARKER_START"
    expect_contains "PATH marker end in $shell_file" "$shell_file" "$MARKER_END"
    expect_contains "PATH export in $shell_file" "$shell_file" \
        "PATH=\"$BIN\":\$PATH"
    expect_contains "unrelated content kept in $shell_file" "$shell_file" \
        "$(head -n 2 "$shell_file")"
    bash -n "$shell_file" && ok "generated shell syntax valid: $shell_file" \
        || not_ok "generated shell syntax invalid: $shell_file"
done
# Source the generated .profile in a clean shell twice: the PATH line is
# active and appears once.
PATH_VALUE=$(env HOME="$CASE_HOME" PATH=/usr/bin:/bin bash -c '
    source "$HOME/.profile"
    source "$HOME/.profile"
    printf "%s" "$PATH"
')
[[ $PATH_VALUE == "$BIN:"* || $PATH_VALUE == *":$BIN:"* ]] \
    && ok "sourced PATH includes the user bin dir" \
    || not_ok "sourced PATH misses the user bin dir"
[[ $(printf '%s' "$PATH_VALUE" | tr ':' '\n' | grep -Fc "$BIN") -eq 1 ]] \
    && ok "sourced PATH does not duplicate the bin dir" \
    || not_ok "sourced PATH duplicated the bin dir"

# --- Idempotent re-install does not duplicate PATH lines --------------------
PROFILE_BEFORE=$(sha256sum "$CASE_HOME/.profile")
BASHRC_BEFORE=$(sha256sum "$CASE_HOME/.bashrc")
run_installer $(case_args) >"$CASE_ROOT/reinstall.txt"
[[ $(sha256sum "$CASE_HOME/.profile") == "$PROFILE_BEFORE" ]] \
    && ok "re-install leaves .profile byte-identical" \
    || not_ok "re-install changed .profile"
[[ $(sha256sum "$CASE_HOME/.bashrc") == "$BASHRC_BEFORE" ]] \
    && ok "re-install leaves .bashrc byte-identical" \
    || not_ok "re-install changed .bashrc"
[[ $(grep -Fc "$MARKER_START" "$CASE_HOME/.profile") -eq 1 ]] \
    && ok ".profile has one ForceCraft marker block" \
    || not_ok ".profile has duplicate marker blocks"
[[ $(grep -Fc 'PATH=' "$CASE_HOME/.profile") -eq 1 ]] \
    && ok ".profile has one PATH assignment" \
    || not_ok ".profile gained extra PATH assignments"

# --- Uninstall dry run reports full cleanup without changing files ----------
SNAP_BEFORE=$(tree_snapshot)
run_installer --dry-run --uninstall $(case_args) >"$CASE_ROOT/dry-uninstall.txt"
SNAP_AFTER=$(tree_snapshot)
[[ $SNAP_BEFORE == "$SNAP_AFTER" ]] \
    && ok "uninstall dry run leaves HOME unchanged" \
    || not_ok "uninstall dry run changed HOME"
expect_contains "uninstall dry run plans binary removal" "$CASE_ROOT/dry-uninstall.txt" \
    "$BIN/fcc"
expect_contains "uninstall dry run plans PATH block removal" \
    "$CASE_ROOT/dry-uninstall.txt" "$CASE_HOME/.profile"
expect_contains "uninstall dry run plans desktop removal" "$CASE_ROOT/dry-uninstall.txt" \
    "$ENTRY"
expect_contains "uninstall dry run plans icon removal" "$CASE_ROOT/dry-uninstall.txt" \
    "$ICON"
expect_contains "uninstall dry run plans empty dir pruning" "$CASE_ROOT/dry-uninstall.txt" \
    "+ rmdir"

# --- Full uninstall restores prior state -----------------------------------
run_installer --uninstall $(case_args) >"$CASE_ROOT/uninstall.txt"
cmp -s "$CASE_HOME/.profile" <(printf '%s' "$PROFILE_FIXTURE") \
    && ok "uninstall restores .profile byte-for-byte" \
    || not_ok "uninstall altered .profile"
cmp -s "$CASE_HOME/.bashrc" <(printf '%s' "$BASHRC_FIXTURE") \
    && ok "uninstall restores .bashrc byte-for-byte" \
    || not_ok "uninstall altered .bashrc"
expect_absent "uninstall removes fcc" "$BIN/fcc"
expect_absent "uninstall removes forcecraft-gui" "$BIN/forcecraft-gui"
expect_absent "uninstall removes desktop entry" "$ENTRY"
expect_absent "uninstall removes icon" "$ICON"
expect_absent "uninstall prunes bin dir" "$BIN"
expect_absent "uninstall prunes applications dir" "$APPS"
expect_absent "uninstall prunes icon dir" "$ICONS"
expect_absent "uninstall prunes empty .local/share" "$CASE_HOME/.local/share"
[[ -d $CASE_HOME/.local ]] && ok "uninstall keeps .local boundary directory" \
    || not_ok "uninstall removed .local boundary directory"

# --- --no-gui installs CLI and PATH only -----------------------------------
setup_case no-gui
run_installer --no-gui $(case_args) >"$CASE_ROOT/install.txt"
[[ -x $BIN/fcc ]] && ok "--no-gui installs fcc" || not_ok "--no-gui missed fcc"
expect_absent "--no-gui does not install forcecraft-gui" "$BIN/forcecraft-gui"
expect_absent "--no-gui writes no desktop entry" "$APPS/forcecraft.desktop"
expect_absent "--no-gui writes no icon" "$ICONS/forcecraft.svg"
expect_absent "--no-gui creates no desktop dir" "$APPS"
expect_absent "--no-gui creates no icon dir" "$ICONS"
expect_contains "--no-gui edits .profile" "$CASE_HOME/.profile" "$MARKER_START"
expect_contains "--no-gui edits .bashrc" "$CASE_HOME/.bashrc" "$MARKER_START"

# --- --no-cli installs GUI and desktop/icon without touching PATH -----------
setup_case no-cli
run_installer --no-cli $(case_args) >"$CASE_ROOT/install.txt"
[[ -x $BIN/forcecraft-gui ]] && ok "--no-cli installs forcecraft-gui" \
    || not_ok "--no-cli missed forcecraft-gui"
expect_absent "--no-cli does not install fcc" "$BIN/fcc"
[[ -f $APPS/forcecraft.desktop ]] && ok "--no-cli writes desktop entry" \
    || not_ok "--no-cli missed desktop entry"
cmp -s "$ICONS/forcecraft.svg" "$ORIGINAL_SVG" \
    && ok "--no-cli writes icon" || not_ok "--no-cli missed icon"
cmp -s "$CASE_HOME/.profile" <(printf '%s' "$PROFILE_FIXTURE") \
    && ok "--no-cli leaves .profile untouched" || not_ok "--no-cli edited .profile"
cmp -s "$CASE_HOME/.bashrc" <(printf '%s' "$BASHRC_FIXTURE") \
    && ok "--no-cli leaves .bashrc untouched" || not_ok "--no-cli edited .bashrc"

run_installer --uninstall --no-cli $(case_args) >"$CASE_ROOT/uninstall-gui.txt"
expect_absent "scoped GUI uninstall removes desktop entry" \
    "$APPS/forcecraft.desktop"
expect_absent "scoped GUI uninstall removes icon" "$ICONS/forcecraft.svg"
expect_absent "scoped GUI uninstall prunes empty dirs" "$ICONS"

# --- Scoped uninstall keeps the other half of the installation --------------
setup_case scoped
run_installer $(case_args) >"$CASE_ROOT/install.txt"
run_installer --uninstall --no-gui $(case_args) >"$CASE_ROOT/uninstall-cli.txt"
expect_absent "CLI-only uninstall removes fcc" "$BIN/fcc"
if grep -Fq "$MARKER_START" "$CASE_HOME/.profile"; then
    not_ok "CLI-only uninstall left a PATH block in .profile"
else
    ok "CLI-only uninstall removes PATH block from .profile"
fi
if grep -Fq "$MARKER_START" "$CASE_HOME/.bashrc"; then
    not_ok "CLI-only uninstall left a PATH block in .bashrc"
else
    ok "CLI-only uninstall removes PATH block from .bashrc"
fi
[[ -x $BIN/forcecraft-gui ]] && ok "CLI-only uninstall keeps GUI binary" \
    || not_ok "CLI-only uninstall removed GUI binary"
[[ -f $APPS/forcecraft.desktop ]] && ok "CLI-only uninstall keeps desktop entry" \
    || not_ok "CLI-only uninstall removed desktop entry"
[[ -f $ICONS/forcecraft.svg ]] && ok "CLI-only uninstall keeps icon" \
    || not_ok "CLI-only uninstall removed icon"
cmp -s "$CASE_HOME/.profile" <(printf '%s' "$PROFILE_FIXTURE") \
    && ok "CLI-only uninstall restored .profile" \
    || not_ok "CLI-only uninstall altered .profile"
run_installer --uninstall --no-cli $(case_args) >"$CASE_ROOT/uninstall-rest.txt"
expect_absent "follow-up GUI uninstall removes desktop entry" \
    "$APPS/forcecraft.desktop"
expect_absent "follow-up GUI uninstall prunes bin dir" "$BIN"

# --- Unknown options and unsafe paths fail closed ---------------------------
setup_case refusals
for bad_args in \
    "--bogus" \
    "--bin-dir" \
    "--source-dir=" \
    "--no-cli --no-gui" \
    "--bin-dir /tmp/outside-home" \
    "--bin-dir $CASE_HOME" \
    "--desktop-dir /etc/applications" \
    "--icon-dir ../icons" \
    "--bin-dir $BIN:extra" \
    "--bin-dir $CASE_HOME/b*n" \
    "--uninstall --bin-dir /var/tmp/other" \
    "--uninstall --desktop-dir /"
do
    # shellcheck disable=SC2086
    if run_installer $bad_args >"$CASE_ROOT/refuse.out" 2>"$CASE_ROOT/refuse.err"; then
        not_ok "refused: $bad_args"
    else
        ok "refused: $bad_args"
    fi
done
expect_absent "refused installs create no bin dir" "$BIN"
cmp -s "$CASE_HOME/.profile" <(printf '%s' "$PROFILE_FIXTURE") \
    && ok "refused installs leave .profile untouched" \
    || not_ok "refused installs edited .profile"

# --- Uninstall protects unexpected desktop/icon content --------------------
setup_case ownership
run_installer $(case_args) >"$CASE_ROOT/install.txt"
printf 'user-edited icon\n' >"$ICONS/forcecraft.svg"
if run_installer --uninstall $(case_args) >"$CASE_ROOT/modified.out" 2>"$CASE_ROOT/modified.err"; then
    not_ok "modified icon was removed"
else
    ok "modified icon is refused"
fi
expect_contains "modified icon refusal names the icon" "$CASE_ROOT/modified.err" \
    "refusing to remove modified icon"
cmp -s "$ICONS/forcecraft.svg" <(printf 'user-edited icon\n') \
    && ok "modified icon content is preserved" || not_ok "modified icon was changed"
cp "$ORIGINAL_SVG" "$ICONS/forcecraft.svg"
printf 'User desktop launcher\n[Desktop Entry]\nType=Application\n' \
    >"$APPS/forcecraft.desktop"
if run_installer --uninstall $(case_args) >"$CASE_ROOT/unmarked.out" 2>"$CASE_ROOT/unmarked.err"; then
    not_ok "unmarked desktop entry was removed"
else
    ok "unmarked desktop entry is refused"
fi
expect_contains "unmarked desktop refusal names the entry" "$CASE_ROOT/unmarked.err" \
    "without installer marker"
if grep -Fq 'User desktop launcher' "$APPS/forcecraft.desktop"; then
    ok "unmarked desktop entry preserved"
else
    not_ok "unmarked desktop entry was deleted"
fi
# Reinstall the marked entry, then confirm scoped GUI cleanup succeeds.
run_installer --no-cli $(case_args) >"$CASE_ROOT/restore.txt"
run_installer --uninstall --no-cli $(case_args) >"$CASE_ROOT/uninstall-gui.txt"
expect_absent "restored GUI uninstall removes desktop entry" "$APPS/forcecraft.desktop"

# --- Source lookup beside the script and paths containing spaces -----------
setup_case beside-script
cp "$INSTALLER" "$SRC/install-client-linux.sh"
SPACED_BIN="$CASE_HOME/my bin"
env HOME="$CASE_HOME" TMPDIR="$TMP" \
    bash "$SRC/install-client-linux.sh" \
    --bin-dir "$SPACED_BIN" \
    --desktop-dir "$APPS" \
    --icon-dir "$ICONS" >"$CASE_ROOT/beside.txt"
[[ -x $SPACED_BIN/fcc && -x $SPACED_BIN/forcecraft-gui ]] \
    && ok "beside-script lookup finds both binaries" \
    || not_ok "beside-script lookup missed a binary"
expect_contains "spaced Exec is quoted" "$APPS/forcecraft.desktop" \
    "Exec=\"$SPACED_BIN/forcecraft-gui\" %f"
expect_contains "spaced PATH is quoted" "$CASE_HOME/.profile" \
    "PATH=\"$SPACED_BIN\":\$PATH"
bash -n "$CASE_HOME/.profile" && ok "spaced PATH block parses" \
    || not_ok "spaced PATH block is invalid"
env HOME="$CASE_HOME" TMPDIR="$TMP" \
    bash "$SRC/install-client-linux.sh" --uninstall \
    --bin-dir "$SPACED_BIN" \
    --desktop-dir "$APPS" \
    --icon-dir "$ICONS" >"$CASE_ROOT/beside-uninstall.txt"
expect_absent "spaced uninstall removes the bin dir" "$SPACED_BIN"

# --- Missing .bashrc is not created, .profile is ----------------------------
setup_case no-bashrc
rm -f -- "$CASE_HOME/.bashrc"
run_installer --no-gui $(case_args) >"$CASE_ROOT/no-bashrc.txt"
expect_contains "install edits existing .profile" "$CASE_HOME/.profile" "$MARKER_START"
expect_absent "install does not create .bashrc when absent" "$CASE_HOME/.bashrc"
run_installer --uninstall --no-gui $(case_args) >"$CASE_ROOT/no-bashrc-uninstall.txt"
cmp -s "$CASE_HOME/.profile" <(printf '%s' "$PROFILE_FIXTURE") \
    && ok "uninstall restores existing .profile when .bashrc is absent" \
    || not_ok "uninstall altered .profile"

# A .profile created solely by this installer is removed on uninstall.
setup_case created-profile
rm -f -- "$CASE_HOME/.profile" "$CASE_HOME/.bashrc"
run_installer --no-gui $(case_args) >"$CASE_ROOT/created-profile.txt"
[[ -f $CASE_HOME/.profile ]] && ok "install creates .profile when absent" \
    || not_ok "install did not create .profile"
expect_absent "install does not create .bashrc when absent" "$CASE_HOME/.bashrc"
run_installer --uninstall --no-gui $(case_args) >"$CASE_ROOT/created-profile-uninstall.txt"
expect_absent "uninstall removes the created .profile" "$CASE_HOME/.profile"

printf '\n%d passed, %d failed\n' "$PASS" "$FAIL"
((FAIL == 0))
