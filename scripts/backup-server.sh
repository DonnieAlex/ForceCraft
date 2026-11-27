#!/usr/bin/env bash
#
# ForceCraft server backup bundle.
#
# Copies one state snapshot (current state.json or a checkpoint) plus exactly
# the content-addressed blobs it references into a root-shaped destination
# directory. Every copied blob is verified by size and SHA-256.
#
# Usage:
#   scripts/backup-server.sh --root DIR --dest DIR [--checkpoint checkpoint.N]
#                            [--no-verify] [--force]
#
# Restore:
#   1. Stop the server.
#   2. Keep the existing root as a safety copy.
#   3. Replace the root's state.json/state.json.prev and blobs/ with the bundle
#      contents (the bundle already uses the root layout).
#   4. Start the server and run: fcc admin verifyblobs
#
# The server should be quiescent or checkpointed before backing up; blobs are
# immutable, so concurrent uploads not referenced by the chosen snapshot are
# simply not copied.

set -euo pipefail

ROOT=""
DEST=""
CHECKPOINT=""
VERIFY=1
FORCE=0

usage() {
    sed -n '2,23p' "$0" | sed 's/^# \{0,1\}//'
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --root) ROOT=${2:-}; shift 2 ;;
        --dest) DEST=${2:-}; shift 2 ;;
        --checkpoint) CHECKPOINT=${2:-}; shift 2 ;;
        --no-verify) VERIFY=0; shift ;;
        --force) FORCE=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) echo "backup-server: unknown option $1" >&2; exit 2 ;;
    esac
done

[[ -n $ROOT && -n $DEST ]] || { usage; exit 2; }
[[ -d $ROOT ]] || { echo "backup-server: root not found: $ROOT" >&2; exit 2; }

if [[ -n $CHECKPOINT ]]; then
    STATE_SRC="$ROOT/$CHECKPOINT"
    MANIFEST_SRC="$ROOT/$CHECKPOINT.blobs"
    STATE_LABEL=$CHECKPOINT
    PREV_SRC=""
else
    STATE_SRC="$ROOT/state.json"
    MANIFEST_SRC="$ROOT/blobs.manifest"
    STATE_LABEL="state.json"
    PREV_SRC="$ROOT/state.json.prev"
fi

[[ -f $STATE_SRC ]] || { echo "backup-server: snapshot not found: $STATE_SRC" >&2; exit 2; }
[[ -f $MANIFEST_SRC ]] || {
    echo "backup-server: manifest not found: $MANIFEST_SRC" >&2
    echo "backup-server: run 'fcc admin checkpoint' first" >&2
    exit 2
}

if [[ -e $DEST && -n $(ls -A "$DEST" 2>/dev/null) && $FORCE -eq 0 ]]; then
    echo "backup-server: destination is not empty: $DEST (use --force)" >&2
    exit 2
fi

mkdir -p "$DEST/blobs"
cp -p "$STATE_SRC" "$DEST/state.json"
cp -p "$MANIFEST_SRC" "$DEST/blobs.manifest"
if [[ -n $PREV_SRC && -f $PREV_SRC ]]; then
    cp -p "$PREV_SRC" "$DEST/state.json.prev"
    [[ -f $PREV_SRC.md5 ]] && cp -p "$PREV_SRC.md5" "$DEST/state.json.prev.md5"
fi
[[ -f $STATE_SRC.md5 ]] && cp -p "$STATE_SRC.md5" "$DEST/state.json.md5"

copied=0
bytes=0
while read -r id size; do
    [[ -n ${id:-} ]] || continue
    if [[ ! $id =~ ^[0-9a-f]{64}$ ]]; then
        echo "backup-server: malformed manifest id: $id" >&2
        exit 1
    fi
    src="$ROOT/blobs/${id:0:2}/${id:2:2}/$id"
    dst="$DEST/blobs/${id:0:2}/${id:2:2}/$id"
    [[ -f $src ]] || { echo "backup-server: missing blob: $id" >&2; exit 1; }
    actual=$(stat -c %s "$src")
    if [[ -n ${size:-} && $actual -ne $size ]]; then
        echo "backup-server: size mismatch for $id ($actual != $size)" >&2
        exit 1
    fi
    mkdir -p "$(dirname "$dst")"
    if cp --reflink=auto -p "$src" "$dst" 2>/dev/null; then :; else
        cp -p "$src" "$dst"
    fi
    if [[ $VERIFY -eq 1 ]]; then
        hash=$(sha256sum "$dst" | awk '{print $1}')
        [[ $hash == "$id" ]] || {
            echo "backup-server: checksum mismatch after copy: $id" >&2
            exit 1
        }
    fi
    copied=$((copied + 1))
    bytes=$((bytes + actual))
done < "$MANIFEST_SRC"

{
    echo "source=$ROOT"
    echo "snapshot=$STATE_LABEL"
    echo "created=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    echo "blobs=$copied"
    echo "bytes=$bytes"
    echo "verified=$VERIFY"
} > "$DEST/bundle.info"

echo "backup-server: wrote $copied blob(s), $bytes bytes to $DEST"
[[ $VERIFY -eq 1 ]] && echo "backup-server: all copied blobs verified"
