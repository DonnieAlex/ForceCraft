#!/usr/bin/env bash
#
# Read-only verification for a ForceCraft backup bundle.
#
# A bundle is a root-shaped directory produced by backup-server.sh: a readable
# metadata.db, blobs.manifest and the content-addressed blobs it references.
# This script never writes inside the bundle. It checks the database reference
# set, blob presence/size/digest, manifest agreement and private file modes, and
# exits nonzero with a list of every missing or corrupt entry.
#
# Retention and the full proof required before deleting a bundle are in
# docs/backup-retention.md. This script is read-only and never prunes.
#
# Usage:
#   scripts/verify-backup.sh [--quiet] BUNDLE
#
# Exit status:
#   0  bundle verified
#   1  bundle has missing, corrupt or unsafe entries
#   2  usage or environment error

set -euo pipefail

QUIET=0
BUNDLE=""

usage() {
    cat <<'USAGE'
Usage: scripts/verify-backup.sh [--quiet] BUNDLE

Read-only check of a ForceCraft backup bundle before a restore.

Checks:
  - metadata.db exists, is readable and yields its blob references;
  - every database-referenced blob exists under blobs/xx/yy/<id>;
  - each blob matches its recorded size and MD5/SHA digest, and its SHA-256
    content id;
  - blobs.manifest exists, parses, covers every database reference and agrees
    with the blob sizes/digests;
  - private files are owner-only (0600) and the bundle root and blobs/ are
    owner-only (0700).

The bundle is never modified. Temporary query output goes to a private
temporary directory and is removed on exit.

Options:
  -q, --quiet   print only failures (no OK summary or warnings)
  -h, --help    print this help and exit

Exit status: 0 verified, 1 verification failure, 2 usage/environment error.
USAGE
}

die_usage() {
    echo "verify-backup: $*" >&2
    echo "verify-backup: try 'scripts/verify-backup.sh --help' for usage" >&2
    exit 2
}

POSITIONAL=()
while (( $# > 0 )); do
    case "$1" in
        -q|--quiet) QUIET=1; shift ;;
        -h|--help) usage; exit 0 ;;
        --)
            shift
            while (( $# > 0 )); do
                POSITIONAL+=("$1")
                shift
            done
            ;;
        -*)
            die_usage "unknown option: $1"
            ;;
        *)
            POSITIONAL+=("$1")
            shift
            ;;
    esac
done

(( ${#POSITIONAL[@]} == 1 )) || die_usage "expected exactly one bundle path"
BUNDLE=${POSITIONAL[0]}
[[ -n $BUNDLE ]] || die_usage "empty bundle path"
[[ -d $BUNDLE ]] || die_usage "bundle not found or not a directory: $BUNDLE"
BUNDLE=$(cd "$BUNDLE" && pwd -P) || die_usage "cannot resolve bundle path: $BUNDLE"

if ! command -v sqlite3 >/dev/null 2>&1 && ! command -v python3 >/dev/null 2>&1; then
    echo "verify-backup: sqlite3 or python3 is required to read metadata.db" >&2
    exit 2
fi

TMP_PARENT=${TMPDIR:-/tmp}
[[ -d $TMP_PARENT ]] || {
    echo "verify-backup: temp directory not found: $TMP_PARENT" >&2
    exit 2
}
TMP_PARENT=$(cd "$TMP_PARENT" && pwd -P) || {
    echo "verify-backup: cannot resolve temp directory: $TMP_PARENT" >&2
    exit 2
}
case "$TMP_PARENT/" in
    "$BUNDLE/"*)
        echo "verify-backup: temp directory must be outside the bundle: $TMP_PARENT" >&2
        exit 2
        ;;
esac
TMP_ROOT=$(mktemp -d "$TMP_PARENT/verify-backup.XXXXXX")
cleanup() {
    rm -rf -- "$TMP_ROOT"
}
trap cleanup EXIT HUP INT TERM

declare -a ERRORS=()
declare -a WARNINGS=()
declare -A REF_SEEN=()
declare -A REF_SIZE=()
declare -A REF_DIGEST=()
declare -a REF_IDS=()
declare -A MAN_SEEN=()
declare -A MAN_SIZE=()
declare -A MAN_DIGEST=()
declare -a MAN_IDS=()
EXTRACT_ERROR=""

fail() {
    ERRORS+=("$1")
}

warn() {
    WARNINGS+=("$1")
}

is_blob_id() {
    [[ ${1:-} =~ ^[0-9a-f]{64}$ ]]
}

is_object_id() {
    is_blob_id "${1:-}" || [[ ${1:-} =~ ^c1\.[0-9a-f]{64}$ ]]
}

object_hex() {
    local id=${1:-}
    printf '%s' "${id#c1.}"
}

object_rel() {
    local id=${1:-} hex
    hex=$(object_hex "$id")
    printf 'blobs/%s/%s/%s' "${hex:0:2}" "${hex:2:2}" "$id"
}

manifest_field() {
    local path=$1 key=$2
    awk -v key="$key" '$1 == key { print $2; exit }' "$path"
}

is_size() {
    [[ ${1:-} =~ ^[0-9]+$ ]]
}

is_digest() {
    local value=${1:-}
    [[ -z $value || $value =~ ^[0-9A-Fa-f]{32}$ || $value =~ ^[0-9A-Fa-f]{64}$ ]]
}

hash_file() {
    local algo=$1 path=$2
    case "$algo" in
        sha256)
            if command -v sha256sum >/dev/null 2>&1; then
                sha256sum -- "$path" | awk '{print $1}'
            elif command -v shasum >/dev/null 2>&1; then
                shasum -a 256 -- "$path" | awk '{print $1}'
            elif command -v openssl >/dev/null 2>&1; then
                openssl dgst -sha256 "$path" | awk '{print $NF}'
            elif command -v python3 >/dev/null 2>&1; then
                python3 - sha256 "$path" <<'PY'
import hashlib, sys
algo, path = sys.argv[1], sys.argv[2]
h = hashlib.sha256() if algo == "sha256" else hashlib.md5()
with open(path, "rb") as fh:
    for chunk in iter(lambda: fh.read(1 << 20), b""):
        h.update(chunk)
print(h.hexdigest())
PY
            else
                return 127
            fi
            ;;
        md5)
            if command -v md5sum >/dev/null 2>&1; then
                md5sum -- "$path" | awk '{print $1}'
            elif command -v md5 >/dev/null 2>&1; then
                md5 -q "$path"
            elif command -v openssl >/dev/null 2>&1; then
                openssl dgst -md5 "$path" | awk '{print $NF}'
            elif command -v python3 >/dev/null 2>&1; then
                python3 - md5 "$path" <<'PY'
import hashlib, sys
algo, path = sys.argv[1], sys.argv[2]
h = hashlib.sha256() if algo == "sha256" else hashlib.md5()
with open(path, "rb") as fh:
    for chunk in iter(lambda: fh.read(1 << 20), b""):
        h.update(chunk)
print(h.hexdigest())
PY
            else
                return 127
            fi
            ;;
        *)
            return 2
            ;;
    esac
}

# Validate one recorded digest against hashes computed from the blob. The
# metadata store records uppercase MD5; a future bundle may record SHA-256.
check_digest() {
    local label=$1 id=$2 recorded=$3 sha=$4 md5=$5
    local lower actual algo
    [[ -n $recorded ]] || return 0
    lower=${recorded,,}
    case ${#lower} in
        32) algo=md5; actual=${md5,,} ;;
        64) algo=sha256; actual=${sha,,} ;;
        *)
            fail "$label digest for $id has an unsupported length (expected MD5 or SHA-256)"
            return
            ;;
    esac
    if [[ $actual != "$lower" ]]; then
        fail "$label digest mismatch for blob $id: recorded $recorded, computed $algo $actual"
    fi
}

check_private_mode() {
    local path=$1 kind=$2 expected=$3 mode
    if ! mode=$(stat -c %a -- "$path" 2>/dev/null); then
        fail "cannot read permissions of $path"
        return
    fi
    if (( (8#$mode & 8#077) != 0 )); then
        fail "$kind is not private: $path has mode 0$mode (expected 0$expected)"
    fi
}

extract_with_sqlite() {
    local out=$1 err=$2
    command -v sqlite3 >/dev/null 2>&1 || return 127
    sqlite3 -readonly "$DB" >"$out" 2>"$err" <<'SQL'
.mode tabs
.headers off
WITH refs(kind, id, size, digest) AS (
    SELECT 'files', content_id, content_size, content_digest
      FROM files WHERE content_id <> ''
    UNION ALL
    SELECT 'revisions', content_id, content_size, content_digest
      FROM revisions WHERE content_id <> ''
    UNION ALL
    SELECT 'shelved',
           json_extract(value, '$.content_id'),
           COALESCE(json_extract(value, '$.content_size'), 0),
           COALESCE(json_extract(value, '$.content_digest'), '')
      FROM changes, json_each(changes.body, '$.shelved')
     WHERE json_extract(value, '$.content_id') IS NOT NULL
       AND json_extract(value, '$.content_id') <> ''
    UNION ALL
    SELECT 'undo_blobs',
           json_extract(body, '$.content_id'),
           COALESCE(json_extract(body, '$.content_size'), 0),
           COALESCE(json_extract(body, '$.content_digest'), '')
      FROM specs
     WHERE kind = 'undo_blobs'
       AND json_extract(body, '$.content_id') IS NOT NULL
       AND json_extract(body, '$.content_id') <> ''
    UNION ALL
    SELECT 'archives',
           json_extract(value, '$.content_id'),
           COALESCE(json_extract(value, '$.content_size'), 0),
           COALESCE(json_extract(value, '$.content_digest'), '')
      FROM (SELECT body FROM meta WHERE key = 'state') AS state,
           json_each(state.body, '$.archives')
     WHERE json_extract(value, '$.content_id') IS NOT NULL
       AND json_extract(value, '$.content_id') <> ''
)
SELECT kind, id, size, digest FROM refs ORDER BY id, kind;
SQL
}

extract_with_python() {
    local out=$1 err=$2
    command -v python3 >/dev/null 2>&1 || return 127
    python3 - "$DB" >"$out" 2>"$err" <<'PY'
import json
import sqlite3
import sys
from pathlib import Path


def emit(kind, item):
    if not isinstance(item, dict):
        return
    content_id = item.get("content_id")
    if not content_id:
        return
    size = item.get("content_size") or 0
    digest = item.get("content_digest") or ""
    print(f"{kind}\t{content_id}\t{size}\t{digest}")


db = Path(sys.argv[1]).resolve()
conn = sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)
conn.execute("PRAGMA query_only = 1")

tables = {
    name
    for (name,) in conn.execute(
        "SELECT name FROM sqlite_master WHERE type = 'table'"
    )
}
required = {"files", "revisions", "changes", "specs", "meta"}
missing = sorted(required - tables)
if missing:
    sys.stderr.write(
        "not a ForceCraft metadata database (missing table(s): "
        + ", ".join(missing)
        + ")\n"
    )
    sys.exit(1)

for table in ("files", "revisions"):
    for content_id, size, digest in conn.execute(
        f"SELECT content_id, content_size, content_digest FROM {table}"
    ):
        if content_id:
            print(f"{table}\t{content_id}\t{size or 0}\t{digest or ''}")

for (body,) in conn.execute("SELECT body FROM changes"):
    try:
        value = json.loads(body)
    except (TypeError, ValueError) as error:
        sys.stderr.write(f"invalid change body JSON: {error}\n")
        sys.exit(1)
    if isinstance(value, dict):
        for item in value.get("shelved") or []:
            emit("shelved", item)

for (body,) in conn.execute(
    "SELECT body FROM specs WHERE kind = 'undo_blobs'"
):
    try:
        value = json.loads(body)
    except (TypeError, ValueError) as error:
        sys.stderr.write(f"invalid undo blob JSON: {error}\n")
        sys.exit(1)
    emit("undo_blobs", value)

for (body,) in conn.execute("SELECT body FROM meta WHERE key = 'state'"):
    try:
        value = json.loads(body)
    except (TypeError, ValueError) as error:
        sys.stderr.write(f"invalid state JSON: {error}\n")
        sys.exit(1)
    if isinstance(value, dict):
        for item in value.get("archives") or []:
            emit("archives", item)
PY
}

extract_refs() {
    local out=$1 sqlite_err="" python_err=""
    if command -v sqlite3 >/dev/null 2>&1; then
        if extract_with_sqlite "$out" "$TMP_ROOT/sqlite.err"; then
            return 0
        fi
        sqlite_err=$(tr '\n' ' ' <"$TMP_ROOT/sqlite.err" | tr -s ' ')
    fi
    if command -v python3 >/dev/null 2>&1; then
        if extract_with_python "$out" "$TMP_ROOT/python.err"; then
            return 0
        fi
        python_err=$(tr '\n' ' ' <"$TMP_ROOT/python.err" | tr -s ' ')
    fi
    EXTRACT_ERROR="metadata.db cannot be read as a ForceCraft metadata store"
    [[ -n $sqlite_err ]] && EXTRACT_ERROR+="; sqlite3: $sqlite_err"
    [[ -n $python_err ]] && EXTRACT_ERROR+="; python3: $python_err"
    return 1
}

DB="$BUNDLE/metadata.db"
DB_OK=0
if [[ -L $DB ]]; then
    fail "metadata.db is a symbolic link: $DB"
elif [[ ! -e $DB ]]; then
    fail "missing metadata.db in bundle: $DB"
elif [[ ! -f $DB ]]; then
    fail "metadata.db is not a regular file: $DB"
elif [[ ! -r $DB ]]; then
    fail "metadata.db is not readable: $DB"
else
    if extract_refs "$TMP_ROOT/refs.tsv"; then
        DB_OK=1
    else
        fail "$EXTRACT_ERROR"
    fi
fi

if (( DB_OK == 1 )); then
    while IFS=$'\t' read -r kind id size digest || [[ -n ${id:-} ]]; do
        [[ -n ${id:-} ]] || continue
        digest=${digest:-}
        if ! is_object_id "$id"; then
            fail "database contains a malformed blob id: '$id' ($kind)"
            continue
        fi
        if ! is_size "$size"; then
            fail "database records a non-numeric size for blob $id: '$size'"
            continue
        fi
        if ! is_digest "$digest"; then
            fail "database records an unsupported digest for blob $id: '$digest'"
            digest=""
        fi
        if [[ -z ${REF_SEEN[$id]+x} ]]; then
            REF_SEEN[$id]=1
            REF_SIZE[$id]=$size
            REF_DIGEST[$id]=$digest
            REF_IDS+=("$id")
        else
            if [[ ${REF_SIZE[$id]} != "$size" ]]; then
                fail "database records conflicting sizes for blob $id: ${REF_SIZE[$id]} and $size"
            fi
            if [[ -z ${REF_DIGEST[$id]} ]]; then
                REF_DIGEST[$id]=$digest
            elif [[ -n $digest && ${REF_DIGEST[$id],,} != "${digest,,}" ]]; then
                fail "database records conflicting digests for blob $id: ${REF_DIGEST[$id]} and $digest"
            fi
        fi
    done <"$TMP_ROOT/refs.tsv"
fi

MANIFEST="$BUNDLE/blobs.manifest"
MANIFEST_OK=0
if [[ -L $MANIFEST ]]; then
    fail "blobs.manifest is a symbolic link: $MANIFEST"
elif [[ ! -e $MANIFEST ]]; then
    fail "missing blobs.manifest in bundle (create it with 'admin checkpoint' and backup-server.sh)"
elif [[ ! -f $MANIFEST ]]; then
    fail "blobs.manifest is not a regular file: $MANIFEST"
elif [[ ! -r $MANIFEST ]]; then
    fail "blobs.manifest is not readable: $MANIFEST"
else
    MANIFEST_OK=1
    line_no=0
    while IFS= read -r line || [[ -n $line ]]; do
        line_no=$((line_no + 1))
        [[ -n ${line//[[:space:]]/} ]] || continue
        read -r id size digest extra <<<"$line"
        if [[ -z ${size:-} ]]; then
            fail "blobs.manifest line $line_no: expected '<blob-id> <size>'"
            continue
        fi
        if [[ -n ${extra:-} ]]; then
            fail "blobs.manifest line $line_no: too many fields"
            continue
        fi
        digest=${digest:-}
        if ! is_object_id "$id"; then
            fail "blobs.manifest line $line_no: malformed blob id '$id'"
            continue
        fi
        if ! is_size "$size"; then
            fail "blobs.manifest line $line_no: size is not a number: '$size'"
            continue
        fi
        if ! is_digest "$digest"; then
            fail "blobs.manifest line $line_no: unsupported digest '$digest'"
            digest=""
        fi
        if [[ -z ${MAN_SEEN[$id]+x} ]]; then
            MAN_SEEN[$id]=1
            MAN_SIZE[$id]=$size
            MAN_DIGEST[$id]=$digest
            MAN_IDS+=("$id")
        else
            if [[ ${MAN_SIZE[$id]} != "$size" ]]; then
                fail "blobs.manifest records conflicting sizes for blob $id"
            fi
            if [[ -z ${MAN_DIGEST[$id]} ]]; then
                MAN_DIGEST[$id]=$digest
            elif [[ -n $digest && ${MAN_DIGEST[$id],,} != "${digest,,}" ]]; then
                fail "blobs.manifest records conflicting digests for blob $id"
            fi
        fi
    done <"$MANIFEST"
fi

if (( DB_OK == 1 && MANIFEST_OK == 1 )); then
    for id in "${REF_IDS[@]}"; do
        if [[ -z ${MAN_SEEN[$id]+x} ]]; then
            fail "database-referenced blob $id is missing from blobs.manifest"
        elif [[ $id =~ ^c1\. ]]; then
            # A manifest's own file size and digest are not the body's; the
            # body size and MD5 are checked while verifying the manifest below.
            :
        else
            if [[ ${REF_SIZE[$id]} != "${MAN_SIZE[$id]}" ]]; then
                fail "size disagreement for blob $id: database ${REF_SIZE[$id]}, manifest ${MAN_SIZE[$id]}"
            fi
            if [[ -n ${REF_DIGEST[$id]} && -n ${MAN_DIGEST[$id]} && ${REF_DIGEST[$id],,} != "${MAN_DIGEST[$id],,}" ]]; then
                fail "digest disagreement for blob $id: database ${REF_DIGEST[$id]}, manifest ${MAN_DIGEST[$id]}"
            fi
        fi
    done
fi

if [[ ! -d $BUNDLE/blobs ]]; then
    fail "missing blobs/ directory in bundle: $BUNDLE/blobs"
else
    check_private_mode "$BUNDLE/blobs" "blobs directory" 700
fi
check_private_mode "$BUNDLE" "bundle root" 700

# Every regular file in a bundle is private. Symbolic links are rejected
# because they can redirect a check or a restore outside the bundle.
while IFS= read -r -d '' path; do
    rel=${path#"$BUNDLE"/}
    if [[ -L $path ]]; then
        fail "symbolic link in bundle: $rel"
        continue
    fi
    check_private_mode "$path" "bundle file" 600
done < <(find "$BUNDLE" -mindepth 1 \( -type f -o -type l \) -print0)

declare -A ALL_SEEN=()
declare -a ALL_IDS=()
for id in "${REF_IDS[@]}" "${MAN_IDS[@]}"; do
    if [[ -z ${ALL_SEEN[$id]+x} ]]; then
        ALL_SEEN[$id]=1
        ALL_IDS+=("$id")
    fi
done

declare -a SORTED_IDS=()
if (( ${#ALL_IDS[@]} > 0 )); then
    mapfile -t SORTED_IDS < <(printf '%s\n' "${ALL_IDS[@]}" | LC_ALL=C sort)
fi

for id in "${SORTED_IDS[@]}"; do
    rel=$(object_rel "$id")
    path="$BUNDLE/$rel"
    if [[ -L $path ]]; then
        fail "blob is a symbolic link: $rel"
        continue
    fi
    if [[ ! -e $path ]]; then
        fail "missing blob: $rel"
        continue
    fi
    if [[ ! -f $path ]]; then
        fail "blob is not a regular file: $rel"
        continue
    fi
    if [[ ! -r $path ]]; then
        fail "blob is not readable: $rel"
        continue
    fi
    if ! actual_size=$(stat -c %s -- "$path" 2>/dev/null); then
        fail "cannot read blob size: $rel"
        continue
    fi
    if ! sha=$(hash_file sha256 "$path"); then
        fail "cannot hash blob (sha256): $rel"
        continue
    fi
    if ! md5=$(hash_file md5 "$path"); then
        fail "cannot hash blob (md5): $rel"
        continue
    fi
    hex=$(object_hex "$id")

    if [[ $id =~ ^c1\. ]]; then
        # A chunked-body manifest: its own bytes hash to the id's hex part,
        # while the database records the whole-body size and MD5 that the
        # manifest must still describe. Every named chunk must also be present
        # in the bundle with the recorded length.
        body_size=$(manifest_field "$path" size)
        body_md5=$(manifest_field "$path" md5)
        if [[ -z $body_size || -z $body_md5 ]]; then
            fail "chunked body manifest is malformed: $rel"
        fi
        if [[ -n ${REF_SEEN[$id]+x} ]]; then
            if [[ $body_size != "${REF_SIZE[$id]}" ]]; then
                fail "size mismatch for chunked body $id: database records ${REF_SIZE[$id]}, manifest describes $body_size"
            fi
            if [[ -n ${REF_DIGEST[$id]} && ${body_md5,,} != "${REF_DIGEST[$id],,}" ]]; then
                fail "digest mismatch for chunked body $id: database records ${REF_DIGEST[$id]}, manifest describes $body_md5"
            fi
        fi
        sum=0
        while read -r field chunk chunk_size; do
            [[ $field == "chunk" ]] || continue
            chunk_rel=$(object_rel "$chunk")
            chunk_path="$BUNDLE/$chunk_rel"
            if [[ ! -f $chunk_path ]]; then
                fail "chunked body $id is missing chunk $chunk ($chunk_rel)"
                continue
            fi
            if ! chunk_actual=$(stat -c %s -- "$chunk_path" 2>/dev/null); then
                fail "cannot read chunk size: $chunk_rel"
                continue
            fi
            if [[ $chunk_actual != "$chunk_size" ]]; then
                fail "chunk $chunk has $chunk_actual bytes, manifest records $chunk_size"
            fi
            sum=$((sum + chunk_actual))
        done <"$path"
        if [[ -n $body_size && $sum != "$body_size" ]]; then
            fail "chunked body $id chunks add up to $sum bytes, manifest records $body_size"
        fi
    else
        if [[ -n ${REF_SEEN[$id]+x} ]]; then
            if [[ $actual_size != "${REF_SIZE[$id]}" ]]; then
                fail "size mismatch for blob $id: database records ${REF_SIZE[$id]}, found $actual_size ($rel)"
            fi
            check_digest "database" "$id" "${REF_DIGEST[$id]}" "$sha" "$md5"
        fi
    fi
    if [[ -n ${MAN_SEEN[$id]+x} ]]; then
        if [[ $actual_size != "${MAN_SIZE[$id]}" ]]; then
            fail "size mismatch for blob $id: manifest records ${MAN_SIZE[$id]}, found $actual_size ($rel)"
        fi
        check_digest "manifest" "$id" "${MAN_DIGEST[$id]}" "$sha" "$md5"
    fi
    if [[ ${sha,,} != "$hex" ]]; then
        fail "corrupt blob $id: content SHA-256 is $sha ($rel)"
    fi
done

extra=0
if [[ -d $BUNDLE/blobs ]]; then
    while IFS= read -r -d '' path; do
        rel=${path#"$BUNDLE"/}
        name=${path##*/}
        if is_object_id "$name"; then
            if [[ -z ${REF_SEEN[$name]+x} && -z ${MAN_SEEN[$name]+x} ]]; then
                warn "unreferenced blob file: $rel"
                extra=$((extra + 1))
            fi
        else
            warn "unexpected file under blobs/: $rel"
            extra=$((extra + 1))
        fi
    done < <(find "$BUNDLE/blobs" -type f -print0)
fi

if (( ${#ERRORS[@]} > 0 )); then
    echo "verify-backup: FAILED: ${#ERRORS[@]} problem(s) in $BUNDLE" >&2
    for problem in "${ERRORS[@]}"; do
        echo "  - $problem" >&2
    done
    exit 1
fi

if (( QUIET == 0 )); then
    printf 'verify-backup: OK: %d blob(s) verified (%d database reference(s), %d manifest entr%s, %d extra warning(s))\n' \
        "${#SORTED_IDS[@]}" "${#REF_IDS[@]}" "${#MAN_IDS[@]}" \
        "$([[ ${#MAN_IDS[@]} -eq 1 ]] && printf 'y' || printf 'ies')" "$extra"
    for warning in "${WARNINGS[@]}"; do
        echo "verify-backup: warning: $warning"
    done
fi
exit 0
