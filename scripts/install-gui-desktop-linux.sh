#!/usr/bin/env bash
#
# Register the ForceCraft desktop client with a Linux desktop session.
#
# The server installer is deliberately server-only: it writes a systemd unit
# and never touches a user's application menu. This script is the separate,
# per-user desktop path. It writes one .desktop entry with a `MimeType` line,
# an `Icon=forcecraft` line and a `%f` field code, and installs the original
# ForceCraft scalable SVG icon beside the user's application data.
#
# It does not copy the binary, never runs as root, and changes no default
# handler unless --default is given and no other handler owns the type. When the
# script sits beside forcecraft-gui in an unpacked release tarball, that shipped
# binary is the one it registers; this is the opt-in post-install step for the
# package. Linux x86_64 is the supported target; the Windows and macOS paths are
# not covered by this script.
#
# The list below is deliberately bounded to what the client can actually open:
# text/code/config files it previews and diffs, and PNG images it decodes.
# Other types are refused by --mime with a reason instead of being advertised.
#
# Usage: scripts/install-gui-desktop-linux.sh [options]
#
# Run it as the same user who will use the desktop session. No display or
# desktop session manager is required for the registration itself.

set -euo pipefail

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" >/dev/null 2>&1 && pwd)
REPO_ROOT=$(cd -- "$SCRIPT_DIR/.." >/dev/null 2>&1 && pwd)

APP_NAME=forcecraft-gui
DISPLAY_NAME=ForceCraft
ICON_NAME=forcecraft
ICON_FILE=forcecraft.svg
BIN=
DESKTOP_DIR=
ICON_DIR=

# Text files are previewed and diffed line by line; the installed image loader
# decodes PNG only. Every type here is one the GUI can open by local path.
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
MAKE_DEFAULT=0
DRY_RUN=0
UNINSTALL=0

usage() {
    cat <<'EOF'
Usage: scripts/install-gui-desktop-linux.sh [options]

Install a per-user .desktop entry that opens local files in forcecraft-gui.
The entry advertises a handler for text, code, configuration and PNG files.
It becomes the default only with --default, and then only for types that have
no other default. Unsupported types are refused with the reason; see
docs/os-integration.md.

Options:
  --bin PATH         forcecraft-gui binary
                     (default: beside this script, then PATH, then
                      target/release, target/debug)
  --desktop-dir DIR  application directory
                     (default: $XDG_DATA_HOME/applications or
                      $HOME/.local/share/applications)
  --icon-dir DIR     scalable icon directory
                     (default: $XDG_DATA_HOME/icons/hicolor/scalable/apps or
                      $HOME/.local/share/icons/hicolor/scalable/apps)
  --mime LIST        semicolon-separated supported MIME types (default: the
                     full supported set: plain text, Markdown, Rust, Python,
                     shell, C source/header, JSON, YAML and PNG)
  --default          also set the entry as default where no other handler owns
                     the type; existing defaults are never replaced
  --uninstall        remove the entry written by this script
  --dry-run          print every action without writing or changing defaults
  -h, --help         show this help

Examples:
  # After unpacking the release tarball, from its directory:
  ./install-gui-desktop-linux.sh
  ./install-gui-desktop-linux.sh --dry-run
  scripts/install-gui-desktop-linux.sh --bin /usr/local/bin/forcecraft-gui
  scripts/install-gui-desktop-linux.sh --bin ./target/debug/forcecraft-gui \
      --mime "text/plain;text/x-rust;"
  # A narrower set is fine; an unhandled type is refused, not advertised:
  scripts/install-gui-desktop-linux.sh --mime "text/plain;image/png;"
  # --mime "image/jpeg;" is refused: this build decodes PNG only.
  scripts/install-gui-desktop-linux.sh --uninstall
EOF
}

die() {
    echo "install-gui-desktop-linux: $*" >&2
    exit 1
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

# Quote one Exec token so a path with spaces, quotes or shell punctuation is
# still one desktop-entry argument. The `%f` field code is appended unquoted.
quote_exec() {
    local value=$1
    value=${value//\\/\\\\}
    value=${value//\"/\\\"}
    value=${value//\`/\\\`}
    value=${value//\$/\\\$}
    printf '"%s"' "$value"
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

while (($#)); do
    case $1 in
        --bin) [[ $# -ge 2 && -n $2 ]] || die "--bin needs a value"; BIN=$2; shift 2 ;;
        --desktop-dir) [[ $# -ge 2 && -n $2 ]] || die "--desktop-dir needs a value"; DESKTOP_DIR=$2; shift 2 ;;
        --icon-dir) [[ $# -ge 2 && -n $2 ]] || die "--icon-dir needs a value"; ICON_DIR=$2; shift 2 ;;
        --mime) [[ $# -ge 2 && -n $2 ]] || die "--mime needs a value"; MIME_LIST=$2; shift 2 ;;
        --default) MAKE_DEFAULT=1; shift ;;
        --uninstall) UNINSTALL=1; shift ;;
        --dry-run) DRY_RUN=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) die "unknown option: $1 (try --help)" ;;
    esac
done

if [[ -z $DESKTOP_DIR ]]; then
    DESKTOP_DIR=${XDG_DATA_HOME:-$HOME/.local/share}/applications
fi
DESKTOP_FILE=$DESKTOP_DIR/$APP_NAME.desktop
if [[ -z $ICON_DIR ]]; then
    ICON_DIR=${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/scalable/apps
fi
ICON_TARGET=$ICON_DIR/$ICON_FILE
if [[ -f $SCRIPT_DIR/$ICON_FILE ]]; then
    ICON_SOURCE=$SCRIPT_DIR/$ICON_FILE
elif [[ -f $REPO_ROOT/assets/logo/forcecraft-mark.svg ]]; then
    ICON_SOURCE=$REPO_ROOT/assets/logo/forcecraft-mark.svg
else
    die "icon source $ICON_FILE not found beside this script or in assets/logo/forcecraft-mark.svg"
fi
MIME_LIST=$(normalize_mime "$MIME_LIST")

if ((UNINSTALL)); then
    if [[ -e $DESKTOP_FILE ]]; then
        run rm -f -- "$DESKTOP_FILE"
        echo "install-gui-desktop-linux: removed $DESKTOP_FILE"
    else
        echo "install-gui-desktop-linux: no entry at $DESKTOP_FILE"
    fi
    if [[ -f $ICON_TARGET ]] && cmp -s -- "$ICON_SOURCE" "$ICON_TARGET"; then
        run rm -f -- "$ICON_TARGET"
        echo "install-gui-desktop-linux: removed $ICON_TARGET"
    elif [[ -f $ICON_TARGET ]]; then
        echo "install-gui-desktop-linux: kept modified icon $ICON_TARGET" >&2
    fi
    if ((!DRY_RUN)) && command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database "$DESKTOP_DIR" >/dev/null 2>&1 || true
    fi
    if ((MAKE_DEFAULT)); then
        echo "install-gui-desktop-linux: --default is ignored with --uninstall" >&2
    fi
    echo "install-gui-desktop-linux: defaults were not changed"
    exit 0
fi

if [[ -z $BIN ]]; then
    # The release tarball stages this script beside the binary it ships. Use
    # that copy first so the packaged path registers the unpacked executable,
    # not an unrelated build found on PATH.
    if [[ -x $SCRIPT_DIR/$APP_NAME ]]; then
        BIN=$SCRIPT_DIR/$APP_NAME
    elif command -v "$APP_NAME" >/dev/null 2>&1; then
        BIN=$(command -v "$APP_NAME")
    elif [[ -x $REPO_ROOT/target/release/$APP_NAME ]]; then
        BIN=$REPO_ROOT/target/release/$APP_NAME
    elif [[ -x $REPO_ROOT/target/debug/$APP_NAME ]]; then
        BIN=$REPO_ROOT/target/debug/$APP_NAME
    else
        die "forcecraft-gui not found beside this script, in PATH or target/; pass --bin"
    fi
fi
[[ -x $BIN ]] || die "not an executable: $BIN"
BIN=$(cd -- "$(dirname -- "$BIN")" && pwd)/$(basename -- "$BIN")
[[ $BIN != *$'\n'* && $BIN != *$'\r'* ]] || die "the binary path contains a line break"

EXEC_QUOTED=$(quote_exec "$BIN")
DESKTOP_CONTENT="[Desktop Entry]
Type=Application
Version=1.0
Name=$DISPLAY_NAME
GenericName=Version control client
Comment=Open a local file in the ForceCraft desktop client
Exec=$EXEC_QUOTED %f
Terminal=false
Categories=Development;
Icon=$ICON_NAME
MimeType=$MIME_LIST
StartupNotify=true"

echo "install-gui-desktop-linux: binary=$BIN"
echo "install-gui-desktop-linux: icon=$ICON_TARGET"
echo "install-gui-desktop-linux: desktop=$DESKTOP_FILE"
echo "install-gui-desktop-linux: mime=$MIME_LIST default=$MAKE_DEFAULT"

if ((DRY_RUN)); then
    echo "+ mkdir -p $(printf '%q' "$DESKTOP_DIR") $(printf '%q' "$ICON_DIR")"
    echo "+ copy $(printf '%q' "$ICON_SOURCE") $(printf '%q' "$ICON_TARGET")"
    echo "+ write $(printf '%q' "$DESKTOP_FILE") <<EOF"
    printf '%s\n' "$DESKTOP_CONTENT" | sed 's/^/    /'
    echo "EOF"
    if ((MAKE_DEFAULT)); then
        IFS=';' read -r -a types <<<"$MIME_LIST"
        for type in "${types[@]}"; do
            [[ -n $type ]] || continue
            echo "+ xdg-mime query default $type"
            echo "+ xdg-mime default $APP_NAME.desktop $type  (only when unset or already ours)"
        done
    fi
    command -v update-desktop-database >/dev/null 2>&1 \
        && echo "+ update-desktop-database $(printf '%q' "$DESKTOP_DIR")"
    exit 0
fi

mkdir -p -- "$DESKTOP_DIR" "$ICON_DIR"
cp -- "$ICON_SOURCE" "$ICON_TARGET"
chmod 0644 "$ICON_TARGET"
printf '%s\n' "$DESKTOP_CONTENT" >"$DESKTOP_FILE"
chmod 0644 "$DESKTOP_FILE"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$DESKTOP_DIR" >/dev/null 2>&1 \
        || echo "install-gui-desktop-linux: warning: update-desktop-database failed" >&2
fi

if ((MAKE_DEFAULT)); then
    command -v xdg-mime >/dev/null 2>&1 \
        || die "xdg-mime not found; the entry is installed but was not made default"
    IFS=';' read -r -a types <<<"$MIME_LIST"
    for type in "${types[@]}"; do
        [[ -n $type ]] || continue
        # Read the current default first. An unreadable value is treated as
        # "owned by someone else": fail closed instead of replacing it.
        if ! current=$(xdg-mime query default "$type" 2>/dev/null); then
            echo "install-gui-desktop-linux: left default for $type unchanged (query failed)" >&2
            continue
        fi
        if [[ -n $current && $current != "$APP_NAME.desktop" ]]; then
            echo "install-gui-desktop-linux: kept existing default for $type: $current"
            continue
        fi
        xdg-mime default "$APP_NAME.desktop" "$type"
    done
fi

echo "install-gui-desktop-linux: installed $DESKTOP_FILE"
