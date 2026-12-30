#!/usr/bin/env bash
#
# Install the ForceCraft end-user client (fcc and forcecraft-gui) for the
# current Linux user. No root privileges are needed and no system directory is
# modified. This is a test-stage installer: it is shipped with the unpacked
# Linux release directory and does not create packages or system-wide icons.
#
# By default both the CLI and the GUI are installed into $HOME/.local/bin, with
# a bounded PATH block in $HOME/.profile (and $HOME/.bashrc when present), a
# per-user XDG desktop entry with a bounded MimeType list and an original
# ForceCraft scalable SVG icon. The SVG is embedded here as a fallback for
# source checkouts; release tarballs also ship the same original
# `forcecraft.svg` beside the scripts.
#
# Installing the desktop entry advertises Open With; it never changes a default
# handler unless --default is given, and then only for types with no other
# default. Only types the GUI can actually preview, diff or decode are
# advertised; unsupported types are refused with a reason.
#
# Binary lookup checks beside this script first (the unpacked release layout),
# then --source-dir when given, then target/release in the source checkout.
# All managed directories must stay inside $HOME; uninstall refuses to delete
# anything outside them and verifies desktop/icon content before removal.
# --dry-run prints every action without changing the host.
#
# Usage: scripts/install-client-linux.sh [options]

set -euo pipefail

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" >/dev/null 2>&1 && pwd)
REPO_ROOT=$(cd -- "$SCRIPT_DIR/.." >/dev/null 2>&1 && pwd)

CLI_BIN=fcc
GUI_BIN=forcecraft-gui
DISPLAY_NAME=ForceCraft
DESKTOP_FILE=forcecraft.desktop
ICON_FILE=forcecraft.svg
MARKER_START='# >>> ForceCraft user installer >>>'
MARKER_END='# <<< ForceCraft user installer <<<'
DESKTOP_MARKER='# Installed by install-client-linux.sh'

# Only types the GUI can actually preview, diff or decode are advertised.
SUPPORTED_MIME=(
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
MIME_LIST=$(IFS=';'; printf '%s;' "${SUPPORTED_MIME[*]}")

SOURCE_DIR=
BIN_DIR=
DESKTOP_DIR=
ICON_DIR=
INSTALL_CLI=1
INSTALL_GUI=1
MAKE_DEFAULT=0
MIME_GIVEN=0
UNINSTALL=0
DRY_RUN=0
TMP_FILES=()

usage() {
    cat <<'EOF'
Usage: scripts/install-client-linux.sh [options]

Install fcc and forcecraft-gui for the current user (no root required), or
remove a previous installation with --uninstall. --dry-run prints every action
without writing or deleting anything.

Options:
  --source-dir DIR   look for fcc and forcecraft-gui in DIR before the checked
                     default locations (beside this script, then target/release)
  --bin-dir DIR      user binary directory (default: $HOME/.local/bin)
  --desktop-dir DIR  XDG application directory
                     (default: $HOME/.local/share/applications)
  --icon-dir DIR     scalable icon directory
                     (default: $HOME/.local/share/icons/hicolor/scalable/apps)
  --mime LIST        semicolon-separated supported MIME types (default: the
                     full supported set: plain text, Markdown, Rust, Python,
                     shell, C source/header, JSON, YAML and PNG); a type
                     outside that set is refused with a reason
  --default          also set the entry as default where no other handler owns
                     the type; existing defaults are never replaced
  --no-gui           install/remove only the CLI (fcc and the PATH block)
  --no-cli           install/remove only the GUI (binary, desktop entry, icon)
  --uninstall        remove what this script installed (both by default;
                     --no-gui and --no-cli scope the cleanup)
  --dry-run          print every action without changing the host
  -h, --help         show this help

Managed directories must be absolute paths inside $HOME. --bin-dir must also
avoid ':' and shell glob characters (*, ?, [) so the PATH block stays bounded
and unambiguous. Uninstall removes only the marked PATH block, desktop entry,
matching SVG icon, installed binaries and empty directories created here, and
never changes default handlers. See docs/os-integration.md for the supported
MIME set and refusal reasons.
EOF
}

die() {
    echo "install-client-linux: $*" >&2
    exit 1
}

cleanup_tmp() {
    local f
    for f in "${TMP_FILES[@]:-}"; do
        if [[ -n $f ]]; then
            rm -f -- "$f"
        fi
    done
    return 0
}
trap cleanup_tmp EXIT HUP INT TERM

new_tmp() {
    local path
    path=$(mktemp "${TMP_PARENT:-${TMPDIR:-/tmp}}/forcecraft-client.XXXXXX") \
        || die "cannot create a temporary file"
    TMP_FILES+=("$path")
    printf '%s' "$path"
}

run() {
    if ((DRY_RUN)); then
        printf '+'
        printf ' %q' "$@"
        printf '\n'
    else
        "$@"
    fi
}

need_value() {
    [[ $# -ge 2 && -n $2 ]] || die "$1 needs a value"
}

# Why a well-formed type is not advertised. Keep these reasons concrete: a
# silent skip would leave the user believing the type was registered.
mime_refusal_reason() {
    case $1 in
        image/jpeg|image/gif|image/bmp|image/webp|image/tiff|image/svg+xml)
            echo "this build's image paths decode PNG only; other image pixels are measured but not rendered" ;;
        application/pdf|application/postscript)
            echo "the GUI has no document renderer for this type" ;;
        audio/*|video/*)
            echo "the GUI has no audio or video preview" ;;
        application/octet-stream|application/x-executable|application/x-sharedlib)
            echo "binary content is not previewed; use an external Open With program" ;;
        inode/directory)
            echo "folders are selected by workspace path, not by a desktop MIME association" ;;
        *)
            echo "not a text/config type or PNG that the GUI previews or diffs (see docs/os-integration.md)" ;;
    esac
}

is_supported_mime() {
    local wanted=$1 candidate
    for candidate in "${SUPPORTED_MIME[@]}"; do
        [[ $candidate == "$wanted" ]] && return 0
    done
    return 1
}

normalize_mime() {
    local raw=$1
    local item
    local out=
    local IFS=';'
    for item in $raw; do
        item=$(printf '%s' "$item" | tr -d '[:space:]')
        [[ -n $item ]] || continue
        [[ $item =~ ^[A-Za-z0-9][A-Za-z0-9.+_-]*/[A-Za-z0-9][A-Za-z0-9.+_-]*$ ]] \
            || die "invalid MIME type: $item"
        if ! is_supported_mime "$item"; then
            die "unsupported MIME type: $item ($(mime_refusal_reason "$item"))"
        fi
        out+="${item};"
    done
    [[ -n $out ]] || die "--mime needs at least one type"
    printf '%s' "$out"
}

OPT_VALUE=
while (($#)); do
    case $1 in
        --source-dir|--bin-dir|--desktop-dir|--icon-dir|--mime)
            need_value "$@"
            OPT_VALUE=$2
            case $1 in
                --source-dir) SOURCE_DIR=$OPT_VALUE ;;
                --bin-dir) BIN_DIR=$OPT_VALUE ;;
                --desktop-dir) DESKTOP_DIR=$OPT_VALUE ;;
                --icon-dir) ICON_DIR=$OPT_VALUE ;;
                --mime) MIME_LIST=$OPT_VALUE; MIME_GIVEN=1 ;;
            esac
            shift 2 ;;
        --source-dir=*|--bin-dir=*|--desktop-dir=*|--icon-dir=*)
            OPT_VALUE=${1#*=}
            [[ -n $OPT_VALUE ]] || die "${1%%=*} needs a value"
            case ${1%%=*} in
                --source-dir) SOURCE_DIR=$OPT_VALUE ;;
                --bin-dir) BIN_DIR=$OPT_VALUE ;;
                --desktop-dir) DESKTOP_DIR=$OPT_VALUE ;;
                --icon-dir) ICON_DIR=$OPT_VALUE ;;
            esac
            shift ;;
        --mime=*)
            OPT_VALUE=${1#*=}
            [[ -n $OPT_VALUE ]] || die "--mime needs a value"
            MIME_LIST=$OPT_VALUE
            MIME_GIVEN=1
            shift ;;
        --default) MAKE_DEFAULT=1; shift ;;
        --no-gui) INSTALL_GUI=0; shift ;;
        --no-cli) INSTALL_CLI=0; shift ;;
        --uninstall) UNINSTALL=1; shift ;;
        --dry-run) DRY_RUN=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) die "unknown option: $1 (try --help)" ;;
    esac
done

((INSTALL_CLI || INSTALL_GUI)) || die "--no-cli and --no-gui cannot be combined"
((!MIME_GIVEN || INSTALL_GUI)) || die "--mime requires the GUI (cannot be combined with --no-gui)"
((!MAKE_DEFAULT || UNINSTALL || INSTALL_GUI)) \
    || die "--default requires the GUI (cannot be combined with --no-gui)"

MIME_LIST=$(normalize_mime "$MIME_LIST")

[[ -n ${HOME:-} && $HOME != / ]] || die "HOME must be a real user home directory"
HOME_DIR=$(realpath -m -- "$HOME")
[[ $HOME_DIR != / ]] || die "HOME must not be /"

# Safe-directory check: all managed paths are canonicalised, must be absolute,
# must not traverse '..' and must resolve strictly below $HOME (including
# through symlinks). This bounds both mkdir and delete operations.
safe_user_dir() {
    local label=$1 raw=$2 canonical
    [[ $raw == /* ]] || die "$label must be an absolute path: $raw"
    [[ $raw != *$'\n'* && $raw != *$'\r'* ]] || die "$label contains a line break"
    [[ $raw != *'/..' && $raw != *'/../'* && $raw != '../'* && $raw != '..' ]] \
        || die "$label must not contain '..': $raw"
    canonical=$(realpath -m -- "$raw")
    [[ $canonical == "$HOME_DIR/"* ]] || die "$label must stay inside $HOME: $raw"
    printf '%s' "$canonical"
}

BIN_DIR=$(safe_user_dir '--bin-dir' "${BIN_DIR:-$HOME_DIR/.local/bin}")
DESKTOP_DIR=$(safe_user_dir '--desktop-dir' "${DESKTOP_DIR:-$HOME_DIR/.local/share/applications}")
ICON_DIR=$(safe_user_dir '--icon-dir' "${ICON_DIR:-$HOME_DIR/.local/share/icons/hicolor/scalable/apps}")
[[ $BIN_DIR != *:* ]] || die "--bin-dir must not contain ':' (PATH separator)"
[[ $BIN_DIR != *'*'* && $BIN_DIR != *'?'* && $BIN_DIR != *'['* ]] \
    || die "--bin-dir must not contain shell glob characters (*, ?, [)"

PROFILE_FILE=$HOME_DIR/.profile
BASHRC_FILE=$HOME_DIR/.bashrc

# Double-quote a value for generated shell code (PATH block).
dquote() {
    local value=$1
    value=${value//\\/\\\\}
    value=${value//\"/\\\"}
    value=${value//\$/\\\$}
    value=${value//\`/\\\`}
    printf '"%s"' "$value"
}

path_block() {
    local qdir
    qdir=$(dquote "$BIN_DIR")
    printf '%s\n' "$MARKER_START"
    printf 'case ":$PATH:" in\n'
    printf '    *:%s:*) ;;\n' "$qdir"
    printf '    *) PATH=%s:$PATH ;;\n' "$qdir"
    printf 'esac\n'
    printf 'export PATH\n'
    printf '%s\n' "$MARKER_END"
}

strip_marker_blocks() {
    awk -v start="$MARKER_START" -v end="$MARKER_END" '
        $0 == start { inside = 1; next }
        inside && $0 == end { inside = 0; next }
        !inside { print }
    '
}

# Quote one Exec token for a desktop entry. The %f field code follows outside
# the quotes.
quote_exec() {
    local value=$1
    value=${value//\\/\\\\}
    value=${value//\"/\\\"}
    value=${value//\`/\\\`}
    value=${value//\$/\\\$}
    printf '"%s"' "$value"
}

desktop_content() {
    local exec_quoted
    exec_quoted=$(quote_exec "$BIN_DIR/$GUI_BIN")
    cat <<EOF
$DESKTOP_MARKER
[Desktop Entry]
Type=Application
Version=1.0
Name=$DISPLAY_NAME
GenericName=Version control client
Comment=Open a local file in the ForceCraft desktop client
Exec=$exec_quoted %f
Terminal=false
Categories=Utility;Development;
Icon=forcecraft
MimeType=$MIME_LIST
StartupNotify=true
EOF
}

# Original ForceCraft mark embedded as a heredoc so no icon file is shipped in
# the release tarball itself.
svg_content() {
    cat <<'FORCECRAFT_SVG'
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" width="256" height="256" role="img" aria-labelledby="title">
  <title id="title">ForceCraft logo: a stylised lightning bolt and hammer over a steel anvil inside a dark hexagon</title>
  <defs>
    <linearGradient id="forge" x1="0.15" y1="0" x2="0.85" y2="1">
      <stop offset="0" stop-color="#FFCF63"/>
      <stop offset="0.5" stop-color="#F59E1B"/>
      <stop offset="1" stop-color="#DE4B25"/>
    </linearGradient>
    <linearGradient id="steel" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="#EDF2FA"/>
      <stop offset="0.5" stop-color="#BFCBDE"/>
      <stop offset="1" stop-color="#8496B0"/>
    </linearGradient>
    <linearGradient id="grip" x1="0" y1="0" x2="1" y2="0">
      <stop offset="0" stop-color="#4A556B"/>
      <stop offset="1" stop-color="#2C3441"/>
    </linearGradient>
    <linearGradient id="rim" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="#FFC24B"/>
      <stop offset="1" stop-color="#DE4B25"/>
    </linearGradient>
  </defs>

  <!-- Forged hexagon plate -->
  <polygon points="240,128 184,31 72,31 16,128 72,225 184,225"
           fill="#151922" stroke="url(#rim)" stroke-width="7" stroke-linejoin="round"/>
  <polygon points="228,128 178,41 78,41 28,128 78,215 178,215"
           fill="none" stroke="#2B3342" stroke-width="1.5" stroke-linejoin="round"/>

  <!-- Hammer (craft), resting behind the anvil -->
  <g transform="translate(84 142) rotate(26)">
    <rect x="2" y="-6" width="94" height="12" rx="6" fill="url(#grip)"/>
    <rect x="10" y="-6" width="9" height="12" fill="url(#forge)"/>
    <rect x="22" y="-3.5" width="48" height="2.5" rx="1.2" fill="#7C8AA0" opacity="0.6"/>
    <path d="M-22 -18 L2 -18 L8 -10 L8 10 L2 18 L-22 18 L-28 10 L-28 -10 Z"
          fill="url(#steel)"/>
    <path d="M-22 -18 L2 -18 L4 -14 L-23 -14 Z" fill="#F7FAFF" opacity="0.85"/>
  </g>

  <!-- Anvil (craft) -->
  <path d="M62 164 L190 164 L204 174 L198 182 L156 186 L150 198 L164 198 L168 210 L88 210 L92 198 L106 198 L100 186 L58 182 L52 174 Z"
        fill="url(#steel)"/>
  <path d="M62 164 L190 164 L196 169 L58 169 Z" fill="#F7FAFF" opacity="0.9"/>
  <path d="M100 186 L156 186 L151 197 L105 197 Z" fill="#6E7F98" opacity="0.55"/>

  <!-- Stylised lightning bolt (force) -->
  <path d="M172 44 L130 116 L154 116 L136 166 L186 94 L160 94 Z" fill="url(#forge)"/>
  <path d="M166 56 L140 107 L147 107 Z" fill="#FFE4A8" opacity="0.85"/>

  <!-- Impact sparks -->
  <path d="M118 158 L104 152" stroke="#FFC24B" stroke-width="2.6" stroke-linecap="round"/>
  <path d="M180 150 L193 143" stroke="#F59E1B" stroke-width="2.4" stroke-linecap="round"/>
</svg>
FORCECRAFT_SVG
}

write_content_file() {
    local path=$1 mode=$2 name=$3 content_file=$4
    if [[ -f $path ]] && cmp -s -- "$path" "$content_file"; then
        echo "install-client-linux: kept $name $path (already current)"
        return 0
    fi
    if ((DRY_RUN)); then
        printf '+ write %q (mode %s)\n' "$path" "$mode"
        sed 's/^/    /' "$content_file"
        return 0
    fi
    cat -- "$content_file" >"$path"
    chmod "$mode" "$path"
    echo "install-client-linux: installed $name $path"
}

remove_owned_file() {
    local path=$1 name=$2 content_file=${3:-} marker=${4:-}
    if [[ ! -e $path && ! -L $path ]]; then
        echo "install-client-linux: no $name at $path"
        return 0
    fi
    [[ ! -L $path && -f $path ]] || die "refusing to remove unexpected non-regular $name: $path"
    if [[ -n $content_file ]]; then
        cmp -s -- "$path" "$content_file" \
            || die "refusing to remove modified $name: $path"
    elif [[ -n $marker ]]; then
        grep -Fq -- "$marker" "$path" \
            || die "refusing to remove $name without installer marker: $path"
    fi
    if ((DRY_RUN)); then
        printf '+ rm -f %q\n' "$path"
    else
        rm -f -- "$path"
    fi
    echo "install-client-linux: removed $name $path"
}

# Only these managed directories (and empty ancestors beneath ~/.local, plus
# ~/.local/share) may be pruned. ~/.local itself and nothing outside $HOME_DIR
# is touched. In a dry run the known managed filenames are treated as already
# removed so the plan shows every directory that will become empty.
prune_empty_dirs() {
    local candidates=() dir parent
    for dir in "$ICON_DIR" "$DESKTOP_DIR" "$BIN_DIR"; do
        candidates+=("$dir")
        parent=$(dirname -- "$dir")
        while [[ $parent == "$HOME_DIR/.local/"* || $parent == "$HOME_DIR/.local/share" ]]; do
            candidates+=("$parent")
            parent=$(dirname -- "$parent")
        done
    done
    # Deepest first so empty parents are not tried before their children.
    mapfile -t candidates < <(printf '%s\n' "${candidates[@]}" \
        | awk -F/ '{print NF, $0}' | sort -k1,1nr -k2,2 | cut -d' ' -f2-)
    local seen=() item dup
    for dir in "${candidates[@]}"; do
        dup=0
        for item in "${seen[@]:-}"; do
            [[ $item == "$dir" ]] && dup=1 && break
        done
        ((dup)) && continue
        seen+=("$dir")
        [[ $dir == "$HOME_DIR/"* ]] || continue
        [[ -d $dir ]] || continue
        if ((DRY_RUN)); then
            if [[ -n $(find "$dir" -mindepth 1 -maxdepth 1 -printf '%f\n' \
                | grep -Ev '^(fcc|forcecraft-gui|forcecraft\.desktop|forcecraft\.svg|mimeinfo\.cache)$' \
                | head -n 1) ]]; then
                continue
            fi
            printf '+ rmdir %q\n' "$dir"
        elif [[ -z $(find "$dir" -mindepth 1 -maxdepth 1 -print -quit) ]]; then
            if rmdir -- "$dir" 2>/dev/null; then
                echo "install-client-linux: removed empty directory $dir"
            fi
        fi
    done
}

update_desktop_db() {
    if ! command -v update-desktop-database >/dev/null 2>&1; then
        return 0
    fi
    if ((DRY_RUN)); then
        printf '+ update-desktop-database %q\n' "$DESKTOP_DIR"
    else
        update-desktop-database "$DESKTOP_DIR" >/dev/null 2>&1 \
            || echo "install-client-linux: warning: update-desktop-database failed" >&2
    fi
}

# The desktop database helper leaves an empty mimeinfo.cache behind when the
# last entry goes away. Remove that generated cache so uninstall restores the
# prior directory state; never delete a cache that still carries mappings.
cleanup_desktop_db() {
    local cache=$DESKTOP_DIR/mimeinfo.cache
    [[ -f $cache ]] || return 0
    update_desktop_db
    # New desktop database tools also generate an intent cache.
    local intent=$DESKTOP_DIR/intent.cache
    if [[ -f $intent && ! -L $intent ]] && cmp -s "$intent" <(printf '[Intent Cache]\n'); then
        if ((DRY_RUN)); then
            printf '+ rm -f %q\n' "$intent"
        else
            rm -f -- "$intent"
        fi
    fi
    if ((DRY_RUN)); then
        # The planned regeneration drops our entry; the cache is removable only
        # when no other launcher owns a mapping in it.
        if grep -E '^[^#[:space:]].*=' "$cache" \
            | sed 's/forcecraft\.desktop;//g' | grep -q '\.desktop'; then
            return 0
        fi
        printf '+ rm -f %q\n' "$cache"
        echo "install-client-linux: would remove generated desktop cache $cache"
        return 0
    fi
    [[ -f $cache ]] || return 0
    if grep -Eq '^[^#[:space:]].*=' "$cache"; then
        echo "install-client-linux: kept $cache (contains mappings for other entries)" >&2
        return 0
    fi
    rm -f -- "$cache"
    echo "install-client-linux: removed generated desktop cache $cache"
}

# --default only claims types with no current owner. An unreadable query result
# is treated as "owned by someone else" so an existing default is never replaced.
apply_defaults() {
    local types=() type current
    IFS=';' read -r -a types <<<"$MIME_LIST"
    if ((DRY_RUN)); then
        for type in "${types[@]}"; do
            [[ -n $type ]] || continue
            printf '+ xdg-mime query default %q\n' "$type"
            printf '+ xdg-mime default %s %s  (only when unset or already ours)\n' \
                "$DESKTOP_FILE" "$type"
        done
        return 0
    fi
    command -v xdg-mime >/dev/null 2>&1 \
        || die "xdg-mime not found; the entry is installed but was not made default"
    for type in "${types[@]}"; do
        [[ -n $type ]] || continue
        if ! current=$(xdg-mime query default "$type" 2>/dev/null); then
            echo "install-client-linux: left default for $type unchanged (query failed)" >&2
            continue
        fi
        if [[ -n $current && $current != "$DESKTOP_FILE" ]]; then
            echo "install-client-linux: kept existing default for $type: $current"
            continue
        fi
        xdg-mime default "$DESKTOP_FILE" "$type"
    done
}

if ((UNINSTALL)); then
    echo "install-client-linux: uninstall scope: cli=$INSTALL_CLI gui=$INSTALL_GUI dry-run=$DRY_RUN"
    if ((INSTALL_CLI)); then
        remove_owned_file "$BIN_DIR/$CLI_BIN" 'CLI binary'
        for shell_file in "$PROFILE_FILE" "$BASHRC_FILE"; do
            [[ -f $shell_file ]] || continue
            stripped=$(new_tmp)
            strip_marker_blocks <"$shell_file" >"$stripped"
            if cmp -s -- "$shell_file" "$stripped"; then
                echo "install-client-linux: no ForceCraft PATH block in $shell_file"
                continue
            fi
            if [[ ! -s $stripped ]]; then
                if ((DRY_RUN)); then
                    printf '+ rm -f %q\n' "$shell_file"
                else
                    rm -f -- "$shell_file"
                fi
                echo "install-client-linux: removed PATH block and empty shell file $shell_file"
            else
                if ((DRY_RUN)); then
                    printf '+ rewrite %q (removed ForceCraft PATH block)\n' "$shell_file"
                else
                    cat -- "$stripped" >"$shell_file"
                fi
                echo "install-client-linux: removed ForceCraft PATH block from $shell_file"
            fi
        done
    fi
    if ((INSTALL_GUI)); then
        remove_owned_file "$BIN_DIR/$GUI_BIN" 'GUI binary'
        remove_owned_file "$DESKTOP_DIR/$DESKTOP_FILE" 'desktop entry' '' "$DESKTOP_MARKER"
        expected_icon=$(new_tmp)
        svg_content >"$expected_icon"
        remove_owned_file "$ICON_DIR/$ICON_FILE" 'icon' "$expected_icon"
        if [[ -d $DESKTOP_DIR ]]; then
            cleanup_desktop_db
        fi
    fi
    prune_empty_dirs
    if ((MAKE_DEFAULT)); then
        echo "install-client-linux: --default is ignored with --uninstall" >&2
    fi
    echo "install-client-linux: defaults were not changed"
    echo "install-client-linux: uninstall complete (dry-run=$DRY_RUN)"
    exit 0
fi

# Install path: resolve requested binaries before changing anything.
source_candidates=()
if [[ -n $SOURCE_DIR ]]; then
    [[ -d $SOURCE_DIR ]] || die "source dir not found: $SOURCE_DIR"
    [[ $SOURCE_DIR != *$'\n'* && $SOURCE_DIR != *$'\r'* ]] || die "source dir contains a line break"
    source_candidates+=("$SOURCE_DIR")
fi
source_candidates+=("$SCRIPT_DIR" "$REPO_ROOT/target/release")

find_source() {
    local name=$1 dir candidate
    for dir in "${source_candidates[@]}"; do
        candidate=$dir/$name
        if [[ -x $candidate && ! -d $candidate ]]; then
            printf '%s' "$(cd -- "$(dirname -- "$candidate")" && pwd)/$(basename -- "$candidate")"
            return 0
        fi
    done
    return 1
}

CLI_SOURCE=
GUI_SOURCE=
if ((INSTALL_CLI)); then
    CLI_SOURCE=$(find_source "$CLI_BIN") \
        || die "$CLI_BIN not found (looked beside this script, in --source-dir and target/release)"
fi
if ((INSTALL_GUI)); then
    GUI_SOURCE=$(find_source "$GUI_BIN") \
        || die "$GUI_BIN not found (looked beside this script, in --source-dir and target/release)"
fi

echo "install-client-linux: cli=$INSTALL_CLI gui=$INSTALL_GUI dry-run=$DRY_RUN"
echo "install-client-linux: bin-dir=$BIN_DIR"
((INSTALL_CLI)) && echo "install-client-linux: cli-source=$CLI_SOURCE"
((INSTALL_GUI)) && echo "install-client-linux: gui-source=$GUI_SOURCE"
((INSTALL_GUI)) && echo "install-client-linux: mime=$MIME_LIST default=$MAKE_DEFAULT"

# GNU install's -o/-g are not used here; ownership stays with the current user.
install_binary() {
    local src=$1 dest=$2 label=$3
    if [[ $(readlink -f -- "$src") == "$(readlink -f -- "$dest" 2>/dev/null || true)" ]]; then
        echo "install-client-linux: $dest is already the source $label"
        return 0
    fi
    run install -m 0755 -- "$src" "$dest"
    echo "install-client-linux: installed $label $dest"
}

run mkdir -p -- "$BIN_DIR"
if ((INSTALL_CLI)); then
    install_binary "$CLI_SOURCE" "$BIN_DIR/$CLI_BIN" 'CLI binary'
    desired_shell=$(new_tmp)
    path_block >"$desired_shell"
    for shell_file in "$PROFILE_FILE" "$BASHRC_FILE"; do
        if [[ ! -f $shell_file ]]; then
            if [[ $shell_file == "$PROFILE_FILE" ]]; then
                if ((DRY_RUN)); then
                    printf '+ write %q (new file, ForceCraft PATH block)\n' "$shell_file"
                    sed 's/^/    /' "$desired_shell"
                else
                    cat -- "$desired_shell" >"$shell_file"
                    chmod 0644 "$shell_file"
                    echo "install-client-linux: created $shell_file with ForceCraft PATH block"
                fi
            else
                echo "install-client-linux: skipped $shell_file (not present)"
            fi
            continue
        fi
        merged=$(new_tmp)
        strip_marker_blocks <"$shell_file" >"$merged"
        if [[ -s $merged ]] && [[ $(tail -c 1 "$merged" | wc -l) -eq 0 ]]; then
            printf '\n' >>"$merged"
        fi
        cat -- "$desired_shell" >>"$merged"
        if cmp -s -- "$shell_file" "$merged"; then
            echo "install-client-linux: kept $shell_file (PATH block already current)"
            continue
        fi
        if ((DRY_RUN)); then
            printf '+ rewrite %q (bounded ForceCraft PATH block)\n' "$shell_file"
            sed 's/^/    /' "$desired_shell"
        else
            cat -- "$merged" >"$shell_file"
            echo "install-client-linux: updated ForceCraft PATH block in $shell_file"
        fi
    done
fi

if ((INSTALL_GUI)); then
    run mkdir -p -- "$DESKTOP_DIR" "$ICON_DIR"
    install_binary "$GUI_SOURCE" "$BIN_DIR/$GUI_BIN" 'GUI binary'
    desktop_tmp=$(new_tmp)
    desktop_content >"$desktop_tmp"
    write_content_file "$DESKTOP_DIR/$DESKTOP_FILE" 0644 'desktop entry' "$desktop_tmp"
    update_desktop_db
    icon_tmp=$(new_tmp)
    svg_content >"$icon_tmp"
    write_content_file "$ICON_DIR/$ICON_FILE" 0644 'icon' "$icon_tmp"
    if ((MAKE_DEFAULT)); then
        apply_defaults
    fi
fi

echo "install-client-linux: install complete (dry-run=$DRY_RUN)"
