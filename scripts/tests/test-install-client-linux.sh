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

# The supported set documented in docs/os-integration.md. The installer's
# SUPPORTED_MIME array and the generated desktop entry are checked against it.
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
expect_contains "install dry run names the icon" "$CASE_ROOT/dry-install.txt" "Icon=forcecraft"
expect_contains "install dry run plans the icon install" "$CASE_ROOT/dry-install.txt" \
    "forcecraft.svg"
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
expect_contains "desktop entry advertises the supported MIME set" "$ENTRY" \
    "MimeType=$EXPECTED_MIME"
[[ $(grep -c '^MimeType=' "$ENTRY") -eq 1 ]] \
    && ok "desktop entry has one MimeType line" \
    || not_ok "desktop entry has more than one MimeType line"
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

# Simulate a desktop database helper on systems without one.
setup_case intent-cache
mkdir -p "$APPS"
printf '#!/bin/sh\nexit 0\n' >"$SRC/update-desktop-database"
chmod +x "$SRC/update-desktop-database"
printf '[MIME Cache]\n' >"$APPS/mimeinfo.cache"
printf '[Intent Cache]\nother=other.desktop;\n' >"$APPS/intent.cache"
PATH="$SRC:$PATH" run_installer --uninstall $(case_args) >"$CASE_ROOT/keep.txt"
expect_contains "preserve populated intent cache" "$APPS/intent.cache" "other=other.desktop;"
printf '[MIME Cache]\n' >"$APPS/mimeinfo.cache"
printf '[Intent Cache]\n' >"$APPS/intent.cache"
PATH="$SRC:$PATH" run_installer --uninstall $(case_args) >"$CASE_ROOT/empty.txt"
expect_absent "remove empty generated intent cache" "$APPS/intent.cache"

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

# --- The installer's bounded MIME list matches the documented set -----------
mapfile -t INSTALLER_TYPES < <(awk '
    /^SUPPORTED_MIME=\(/ { inside = 1; next }
    inside && /^\)/ { exit }
    inside { gsub(/^[ \t]+|[ \t]+$/, ""); gsub(/[ \t]*#.*/, ""); if ($0 != "") print }
' "$INSTALLER")
[[ $(IFS=';'; printf '%s;' "${INSTALLER_TYPES[*]}") == "$EXPECTED_MIME" ]] \
    && ok "installer supported MIME array matches the documented set" \
    || not_ok "installer supported MIME array drifted"

# --- --mime narrows the advertised set; invalid and unsupported types refuse -
setup_case mime
run_installer --mime "text/plain;text/x-rust;" $(case_args) \
    >"$CASE_ROOT/mime-install.txt"
expect_contains "narrow --mime list is honoured" "$APPS/forcecraft.desktop" \
    "MimeType=text/plain;text/x-rust;"
run_installer --uninstall $(case_args) >/dev/null
run_installer --dry-run --mime "text/plain;text/x-rust;" $(case_args) \
    >"$CASE_ROOT/mime-subset.txt"
expect_contains "narrow --mime dry run reflects the list" "$CASE_ROOT/mime-subset.txt" \
    "MimeType=text/plain;text/x-rust;"

run_installer "--mime=text/plain;image/png;" $(case_args) \
    >"$CASE_ROOT/mime-equals.txt"
expect_contains "--mime= form is honoured" "$APPS/forcecraft.desktop" \
    "MimeType=text/plain;image/png;"
run_installer --uninstall $(case_args) >/dev/null

if run_installer --mime "plain" $(case_args) \
    >"$CASE_ROOT/bad-mime.out" 2>"$CASE_ROOT/bad-mime.err"; then
    not_ok "invalid MIME was accepted"
else
    ok "invalid MIME is refused"
fi
expect_contains "invalid MIME names the value" "$CASE_ROOT/bad-mime.err" \
    "invalid MIME type: plain"
expect_absent "refused MIME creates no desktop dir" "$APPS"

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
    if run_installer --mime "$type" $(case_args) \
        >"$CASE_ROOT/refuse.out" 2>"$CASE_ROOT/refuse.err"; then
        not_ok "$type was advertised"
    else
        ok "$type is refused"
    fi
    expect_contains "$type refusal names the type" "$CASE_ROOT/refuse.err" \
        "unsupported MIME type: $type"
    expect_contains "$type refusal gives a reason" "$CASE_ROOT/refuse.err" \
        "$reason"
done

MIXED_HOME=$CASE_ROOT/mixed-home
mkdir -p "$MIXED_HOME"
if env HOME="$MIXED_HOME" TMPDIR="$TMP" bash "$INSTALLER" \
    --mime "text/plain;image/jpeg;" \
    --source-dir "$SRC" \
    --bin-dir "$MIXED_HOME/.local/bin" \
    --desktop-dir "$MIXED_HOME/.local/share/applications" \
    --icon-dir "$MIXED_HOME/.local/share/icons/hicolor/scalable/apps" \
    >"$CASE_ROOT/mixed.out" 2>"$CASE_ROOT/mixed.err"; then
    not_ok "a mixed list with an unsupported type was accepted"
else
    ok "a mixed list with an unsupported type is refused"
fi
expect_absent "a refused MIME list writes no binaries" "$MIXED_HOME/.local/bin"
expect_absent "a refused MIME list writes no desktop entry" \
    "$MIXED_HOME/.local/share/applications/forcecraft.desktop"

for bad_pair in "--no-gui --mime text/plain" "--no-gui --default"; do
    # shellcheck disable=SC2086
    if run_installer $bad_pair $(case_args) \
        >"$CASE_ROOT/bad-pair.out" 2>"$CASE_ROOT/bad-pair.err"; then
        not_ok "accepted GUI option with --no-gui: $bad_pair"
    else
        ok "refused GUI option with --no-gui: $bad_pair"
    fi
done

# --- --default dry run plans defaults without querying or changing them -----
SNAP_BEFORE=$(tree_snapshot)
run_installer --dry-run --default $(case_args) >"$CASE_ROOT/dry-default.txt"
SNAP_AFTER=$(tree_snapshot)
[[ $SNAP_BEFORE == "$SNAP_AFTER" ]] \
    && ok "--default dry run leaves HOME unchanged" \
    || not_ok "--default dry run changed HOME"
expect_contains "--default dry run names the desktop entry" \
    "$CASE_ROOT/dry-default.txt" "xdg-mime default forcecraft.desktop"
for type in "${EXPECTED_TYPES[@]}"; do
    expect_contains "--default dry run plans $type" "$CASE_ROOT/dry-default.txt" \
        "xdg-mime default forcecraft.desktop $type"
done

# --- --default sets only unclaimed types, including in a headless session ----
mkdir -p "$CASE_ROOT/bin"
cat >"$CASE_ROOT/bin/xdg-mime" <<'EOF'
#!/usr/bin/env bash
case ${1:-} in
    query)
        case ${3:-} in
            text/plain) printf '%s\n' other-editor.desktop ;;
            image/png) printf '%s\n' forcecraft.desktop ;;
            application/json) exit 7 ;;
            *) printf '\n' ;;
        esac
        ;;
    default) printf '%s\n' "$*" >> "$XDG_DEFAULT_LOG" ;;
esac
EOF
chmod +x "$CASE_ROOT/bin/xdg-mime"
export XDG_DEFAULT_LOG=$CASE_ROOT/xdg-default-calls

env -u DISPLAY -u WAYLAND_DISPLAY -u XDG_CURRENT_DESKTOP \
    HOME="$CASE_HOME" TMPDIR="$TMP" PATH="$CASE_ROOT/bin:$PATH" \
    bash "$INSTALLER" --default $(case_args) \
    >"$CASE_ROOT/default.txt" 2>&1
expect_contains "headless --default install writes the entry" \
    "$CASE_ROOT/default.txt" "installed desktop entry $APPS/forcecraft.desktop"
expect_contains "an existing default is kept" "$CASE_ROOT/default.txt" \
    "kept existing default for text/plain: other-editor.desktop"
expect_contains "an unreadable default is kept" "$CASE_ROOT/default.txt" \
    "left default for application/json unchanged (query failed)"
[[ -f $XDG_DEFAULT_LOG ]] && ok "unset types were made default" \
    || not_ok "no unset type was made default"
for type in "${EXPECTED_TYPES[@]}"; do
    case $type in
        text/plain|application/json) continue ;;
    esac
    expect_contains "default was set for $type" "$XDG_DEFAULT_LOG" \
        "forcecraft.desktop $type"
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

run_installer --uninstall --default $(case_args) \
    >"$CASE_ROOT/uninstall-default.txt" 2>&1
expect_contains "uninstall ignores --default" "$CASE_ROOT/uninstall-default.txt" \
    "--default is ignored with --uninstall"
expect_contains "uninstall leaves defaults alone" \
    "$CASE_ROOT/uninstall-default.txt" "defaults were not changed"

rm -f -- "$XDG_DEFAULT_LOG"
HEADLESS_APPS=$CASE_HOME/.local/share/headless-applications
HEADLESS_ICONS=$CASE_HOME/.local/share/headless-icons
env -u DISPLAY -u WAYLAND_DISPLAY -u XDG_CURRENT_DESKTOP \
    HOME="$CASE_HOME" TMPDIR="$TMP" PATH="$CASE_ROOT/bin:$PATH" \
    bash "$INSTALLER" $(case_args) --desktop-dir "$HEADLESS_APPS" \
    --icon-dir "$HEADLESS_ICONS" \
    >"$CASE_ROOT/headless.txt"
expect_contains "plain install needs no display" "$CASE_ROOT/headless.txt" \
    "installed desktop entry $HEADLESS_APPS/forcecraft.desktop"
expect_contains "headless entry advertises the supported set" \
    "$HEADLESS_APPS/forcecraft.desktop" "MimeType=$EXPECTED_MIME"
[[ ! -e $XDG_DEFAULT_LOG ]] && ok "plain install does not call xdg-mime default" \
    || not_ok "plain install called xdg-mime default"
run_installer --uninstall $(case_args) --desktop-dir "$HEADLESS_APPS" \
    --icon-dir "$HEADLESS_ICONS" >/dev/null

printf '\n%d passed, %d failed\n' "$PASS" "$FAIL"
((FAIL == 0))
