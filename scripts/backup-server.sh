#!/usr/bin/env bash
#
# ForceCraft server backup bundle.
#
# Copies one state snapshot (the SQLite metadata store, or a legacy JSON
# state/checkpoint) plus exactly the content-addressed blobs it references into
# a root-shaped destination directory. Every copied blob is verified by size and
# SHA-256.
#
# Usage:
#   scripts/backup-server.sh --root DIR --dest DIR [--checkpoint checkpoint.N]
#                            [--no-verify] [--force]
#
# Restore:
#   1. Stop the server.
#   2. Keep the existing root as a safety copy.
#   3. Replace the root's metadata.db (and the blob manifest) with the bundle
#      contents. For pre-cutover bundles, replace state.json/state.json.prev
#      instead; the server migrates that JSON into metadata.db on startup.
#   4. Start the server and run: fcc admin verifyblobs
#
# The server should be quiescent or checkpointed before backing up; blobs are
# immutable, so concurrent uploads not referenced by the chosen snapshot are
# simply not copied. When sqlite3 is available the database is copied with
# `.backup`, which produces a consistent copy including WAL contents.

set -euo pipefail

ROOT=""
DEST=""
CHECKPOINT=""
VERIFY=1
FORCE=0

usage() {
    sed -n '2,25p' "$0" | sed 's/^# \{0,1\}//'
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

DB_SRC=""
STATE_SRC=""
PREV_SRC=""
if [[ -n $CHECKPOINT ]]; then
    if [[ -f "$ROOT/$CHECKPOINT.db" ]]; then
        DB_SRC="$ROOT/$CHECKPOINT.db"
        STATE_LABEL="$CHECKPOINT.db"
        MANIFEST_SRC="$ROOT/$CHECKPOINT.blobs"
    else
        STATE_SRC="$ROOT/$CHECKPOINT"
        STATE_LABEL=$CHECKPOINT
        MANIFEST_SRC="$ROOT/$CHECKPOINT.blobs"
    fi
elif [[ -f "$ROOT/metadata.db" ]]; then
    DB_SRC="$ROOT/metadata.db"
    STATE_LABEL="metadata.db"
    MANIFEST_SRC="$ROOT/blobs.manifest"
    # Keep the JSON generation for compatibility with pre-cutover restore
    # tooling; metadata.db remains authoritative on load.
    [[ -f "$ROOT/state.json" ]] && STATE_SRC="$ROOT/state.json"
    PREV_SRC="$ROOT/state.json.prev"
else
    STATE_SRC="$ROOT/state.json"
    STATE_LABEL="state.json"
    MANIFEST_SRC="$ROOT/blobs.manifest"
    PREV_SRC="$ROOT/state.json.prev"
fi

[[ -n $DB_SRC || -n $STATE_SRC ]] || {
    echo "backup-server: snapshot not found in $ROOT" >&2
    exit 2
}
[[ -z $DB_SRC || -f $DB_SRC ]] || {
    echo "backup-server: metadata database not found: $DB_SRC" >&2
    exit 2
}
[[ -z $STATE_SRC || -f $STATE_SRC ]] || {
    echo "backup-server: snapshot not found: $STATE_SRC" >&2
    exit 2
}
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
chmod 700 "$DEST" "$DEST/blobs"

if [[ -n $DB_SRC ]]; then
    if command -v sqlite3 >/dev/null 2>&1; then
        # Consistent online-style copy including WAL contents.
        sqlite3 "$DB_SRC" ".backup '$DEST/metadata.db'"
    else
        cp -p "$DB_SRC" "$DEST/metadata.db"
        [[ -f "$DB_SRC-wal" ]] && cp -p "$DB_SRC-wal" "$DEST/metadata.db-wal"
        [[ -f "$DB_SRC-shm" ]] && cp -p "$DB_SRC-shm" "$DEST/metadata.db-shm"
    fi
    chmod 600 "$DEST/metadata.db"
    [[ -f "$DEST/metadata.db-wal" ]] && chmod 600 "$DEST/metadata.db-wal"
    [[ -f "$DEST/metadata.db-shm" ]] && chmod 600 "$DEST/metadata.db-shm"
fi

if [[ -n $STATE_SRC ]]; then
    cp -p "$STATE_SRC" "$DEST/state.json"
    [[ -f $STATE_SRC.md5 ]] && cp -p "$STATE_SRC.md5" "$DEST/state.json.md5"
    chmod 600 "$DEST/state.json"
    [[ -f "$DEST/state.json.md5" ]] && chmod 600 "$DEST/state.json.md5"
fi
if [[ -n $PREV_SRC && -f $PREV_SRC ]]; then
    cp -p "$PREV_SRC" "$DEST/state.json.prev"
    [[ -f $PREV_SRC.md5 ]] && cp -p "$PREV_SRC.md5" "$DEST/state.json.prev.md5"
fi
cp -p "$MANIFEST_SRC" "$DEST/blobs.manifest"
chmod 600 "$DEST/blobs.manifest"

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

# The manifest is generated by the server and can be stale after a failed
# manifest write. Independently verify every blob id referenced by the database
# (files, revisions, shelves and undo blobs) is present in the bundle.
if [[ -n $DB_SRC && $VERIFY -eq 1 ]]; then
    REFS="$DEST/.dbrefs"
    CHECK_DB="$DB_SRC"
    [[ -f "$DEST/metadata.db" ]] && CHECK_DB="$DEST/metadata.db"
    if command -v sqlite3 >/dev/null 2>&1; then
        sqlite3 "$CHECK_DB" \
            "SELECT content_id FROM files UNION SELECT content_id FROM revisions" \
            >"$REFS" 2>/dev/null || true
        sqlite3 "$CHECK_DB" \
            "SELECT json_extract(value,'\$.content_id') FROM changes, json_each(changes.body,'\$.shelved')" \
            >>"$REFS" 2>/dev/null || true
        sqlite3 "$CHECK_DB" \
            "SELECT json_extract(body,'\$.content_id') FROM specs WHERE kind = 'undo_blobs'" \
            >>"$REFS" 2>/dev/null || true
    elif command -v python3 >/dev/null 2>&1; then
        python3 - "$CHECK_DB" >"$REFS" 2>/dev/null <<'PY' || true
import json, sqlite3, sys
conn = sqlite3.connect(f"file:{sys.argv[1]}?mode=ro", uri=True)
ids = set()
for table in ("files", "revisions"):
    try:
        for (value,) in conn.execute(f"SELECT content_id FROM {table}"):
            if value:
                ids.add(value)
    except sqlite3.Error:
        pass
for body, in conn.execute("SELECT body FROM changes"):
    try:
        for item in json.loads(body).get("shelved", []):
            if item.get("content_id"):
                ids.add(item["content_id"])
    except (ValueError, TypeError, AttributeError):
        pass
for body, in conn.execute("SELECT body FROM specs WHERE kind = 'undo_blobs'"):
    try:
        value = json.loads(body).get("content_id")
        if value:
            ids.add(value)
    except (ValueError, TypeError, AttributeError):
        pass
print("\n".join(sorted(ids)))
PY
    else
        echo "backup-server: warning: sqlite3/python3 unavailable; skipped DB blob-reference verification" >&2
    fi
    if [[ -s $REFS ]]; then
        while read -r id; do
            [[ -n ${id:-} ]] || continue
            [[ $id =~ ^[0-9a-f]{64}$ ]] || {
                echo "backup-server: malformed database blob id: $id" >&2
                exit 1
            }
            [[ -f "$DEST/blobs/${id:0:2}/${id:2:2}/$id" ]] || {
                echo "backup-server: database references a blob missing from the bundle: $id" >&2
                exit 1
            }
        done <"$REFS"
    fi
    rm -f "$REFS"
fi

{
    echo "source=$ROOT"
    echo "snapshot=$STATE_LABEL"
    if [[ -n $DB_SRC ]]; then echo "storage=sqlite"; else echo "storage=json"; fi
    echo "created=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    echo "blobs=$copied"
    echo "bytes=$bytes"
    echo "verified=$VERIFY"
} > "$DEST/bundle.info"
chmod 600 "$DEST/bundle.info"

echo "backup-server: wrote $copied blob(s), $bytes bytes to $DEST"
[[ $VERIFY -eq 1 ]] && echo "backup-server: all copied blobs verified"
