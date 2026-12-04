#!/usr/bin/env bash
#
# Targeted tests for scripts/prune-checkpoints.sh.
#
# Every fixture is a disposable mktemp directory. The bundles are built by hand
# from a minimal metadata database and one content-addressed blob, then checked
# with the repository verifier before a test uses them. No server root, service,
# network, build or client is involved.

set -euo pipefail

SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT=$(cd "$SCRIPT_DIR/../.." && pwd)
PRUNE=$REPO_ROOT/scripts/prune-checkpoints.sh
VERIFY=$REPO_ROOT/scripts/verify-backup.sh

TMP_PARENT=${TMPDIR:-/tmp/opencode}
[[ -d $TMP_PARENT && -w $TMP_PARENT ]] || TMP_PARENT=${TMPDIR:-/tmp}
SANDBOX=$(mktemp -d "$TMP_PARENT/prune-checkpoints-test.XXXXXX")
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

check() {
    local label=$1
    shift
    if "$@"; then
        ok "$label"
    else
        not_ok "$label"
    fi
}

check_contains() {
    local label=$1 needle=$2 file=$3
    if grep -Fq -- "$needle" "$file"; then
        ok "$label"
    else
        not_ok "$label (missing: $needle)"
        sed 's/^/    /' "$file" >&2 || true
    fi
}

make_db() {
    local db=$1 content_id=$2 size=$3
    python3 - "$db" "$content_id" "$size" <<'PY'
import sqlite3
import sys

db, content_id, size = sys.argv[1], sys.argv[2], int(sys.argv[3])
conn = sqlite3.connect(db)
conn.executescript(
    """
    CREATE TABLE files (content_id TEXT, content_size INTEGER, content_digest TEXT);
    CREATE TABLE revisions (content_id TEXT, content_size INTEGER, content_digest TEXT);
    CREATE TABLE changes (body TEXT);
    CREATE TABLE specs (kind TEXT, body TEXT);
    CREATE TABLE meta (key TEXT, body TEXT);
    """
)
conn.execute("INSERT INTO files VALUES (?, ?, '')", (content_id, size))
conn.execute("INSERT INTO revisions VALUES (?, ?, '')", (content_id, size))
conn.commit()
conn.close()
PY
    chmod 600 "$db"
}

# make_blob ROOT CONTENT: write one CAS blob and print "<sha256> <size>".
make_blob() {
    local root=$1 content=$2 tmp id size
    tmp=$(mktemp "$SANDBOX/blob.XXXXXX")
    printf '%s' "$content" >"$tmp"
    id=$(sha256sum "$tmp" | awk '{print $1}')
    size=$(stat -c %s "$tmp")
    mkdir -p "$root/blobs/${id:0:2}/${id:2:2}"
    cp "$tmp" "$root/blobs/${id:0:2}/${id:2:2}/$id"
    chmod 600 "$root/blobs/${id:0:2}/${id:2:2}/$id"
    rm -f "$tmp"
    printf '%s %s\n' "$id" "$size"
}

make_bundle() {
    local dir=$1 content=$2 snapshot=$3 created=$4 line id size
    mkdir -p "$dir/blobs"
    chmod 700 "$dir" "$dir/blobs"
    line=$(make_blob "$dir" "$content")
    id=${line% *}
    size=${line#* }
    make_db "$dir/metadata.db" "$id" "$size"
    printf '%s %s\n' "$id" "$size" >"$dir/blobs.manifest"
    chmod 600 "$dir/blobs.manifest"
    {
        echo "source=$SANDBOX/root"
        echo "snapshot=$snapshot"
        echo "storage=sqlite"
        echo "created=$created"
        echo "blobs=1"
        echo "bytes=$size"
        echo "verified=1"
    } >"$dir/bundle.info"
    chmod 600 "$dir/bundle.info"
    "$VERIFY" -q "$dir"
}

make_checkpoint() {
    local dir=$1 number=$2 content=$3 line id size
    line=$(make_blob "$dir" "$content")
    id=${line% *}
    size=${line#* }
    make_db "$dir/checkpoint.$number.db" "$id" "$size"
    printf '%s %s\n' "$id" "$size" >"$dir/checkpoint.$number.blobs"
    chmod 600 "$dir/checkpoint.$number.blobs"
}

run_prune() {
    local out=$1
    shift
    "$PRUNE" "$@" >"$out" 2>&1
}

# ---------------------------------------------------------------------------
# help and usage
# ---------------------------------------------------------------------------

help_out=$SANDBOX/help.out
if "$PRUNE" --help >"$help_out" 2>&1; then ok "help exits 0"; else not_ok "help exits 0"; fi
check_contains "help names --apply" "--apply" "$help_out"
check_contains "help names --keep" "--keep" "$help_out"
check_contains "help names --dir" "--dir" "$help_out"

rc=0
"$PRUNE" >"$SANDBOX/no-dir.out" 2>&1 || rc=$?
check "missing --dir is a usage error" test "$rc" -eq 2

rc=0
"$PRUNE" --dir "$SANDBOX" --keep 0 >"$SANDBOX/bad-keep.out" 2>&1 || rc=$?
check "zero --keep is a usage error" test "$rc" -eq 2

rc=0
"$PRUNE" --dir "$SANDBOX" --bogus >"$SANDBOX/bogus.out" 2>&1 || rc=$?
check "unknown option is a usage error" test "$rc" -eq 2

# ---------------------------------------------------------------------------
# a single verified bundle is never removed
# ---------------------------------------------------------------------------

only=$SANDBOX/only-one
mkdir -p "$only"
make_bundle "$only/bundle-a" "only copy" "checkpoint.1.db" "2026-01-01T00:00:00Z"
run_prune "$SANDBOX/only.out" --dir "$only" --apply
check "only bundle survives --apply" test -d "$only/bundle-a"
check_contains "only bundle is reported as kept" "removed 0 bundle" "$SANDBOX/only.out"

# ---------------------------------------------------------------------------
# bundle retention: five verified bundles, keep three
# ---------------------------------------------------------------------------

bundles=$SANDBOX/bundles
mkdir -p "$bundles"
for n in 1 2 3 4 5; do
    make_bundle "$bundles/bundle-$n" "bundle content $n" "checkpoint.$n.db" "2026-01-0${n}T00:00:00Z"
done

run_prune "$SANDBOX/bundles-dry.out" --dir "$bundles"
check "dry-run keeps every bundle" test -d "$bundles/bundle-1"
check_contains "dry-run reports the oldest bundle" "bundle bundle-1: would remove" "$SANDBOX/bundles-dry.out"
check_contains "dry-run reports two removals" "would remove 2 bundle" "$SANDBOX/bundles-dry.out"

run_prune "$SANDBOX/bundles-apply.out" --dir "$bundles" --apply
check "apply removes oldest bundle" test ! -e "$bundles/bundle-1"
check "apply removes second oldest bundle" test ! -e "$bundles/bundle-2"
check "apply keeps third bundle" test -d "$bundles/bundle-3"
check "apply keeps newest bundle" test -d "$bundles/bundle-5"
check_contains "apply reports two removals" "removed 2 bundle" "$SANDBOX/bundles-apply.out"

# ---------------------------------------------------------------------------
# a corrupt bundle is kept for investigation
# ---------------------------------------------------------------------------

corrupt=$SANDBOX/corrupt
mkdir -p "$corrupt"
for n in 1 2 3 4 5; do
    make_bundle "$corrupt/bundle-$n" "corrupt content $n" "checkpoint.$n.db" "2026-02-0${n}T00:00:00Z"
done
victim=$(find "$corrupt/bundle-1/blobs" -type f -print -quit)
rm -f "$victim"
run_prune "$SANDBOX/corrupt.out" --dir "$corrupt" --apply
check "corrupt bundle is kept" test -d "$corrupt/bundle-1"
check "older verified bundle is removed" test ! -e "$corrupt/bundle-2"
check "newest bundle is kept" test -d "$corrupt/bundle-5"
check_contains "corrupt bundle is reported" "bundle bundle-1: keep (verification failed" "$SANDBOX/corrupt.out"

# ---------------------------------------------------------------------------
# a bundle without verified bundle.info is kept
# ---------------------------------------------------------------------------

noinfo=$SANDBOX/noinfo
mkdir -p "$noinfo"
for n in 1 2 3 4 5; do
    make_bundle "$noinfo/bundle-$n" "noinfo content $n" "checkpoint.$n.db" "2026-03-0${n}T00:00:00Z"
done
rm -f "$noinfo/bundle-1/bundle.info"
run_prune "$SANDBOX/noinfo.out" --dir "$noinfo" --apply
check "bundle without info is kept" test -d "$noinfo/bundle-1"
check "older eligible bundle is removed" test ! -e "$noinfo/bundle-2"
check_contains "missing bundle.info is reported" "bundle.info missing or not verified" "$SANDBOX/noinfo.out"

# ---------------------------------------------------------------------------
# checkpoints are only pruned with a verified bundle as proof
# ---------------------------------------------------------------------------

noproof=$SANDBOX/noproof
mkdir -p "$noproof"
for n in 1 2 3 4 5; do
    make_checkpoint "$noproof" "$n" "checkpoint content $n"
done
run_prune "$SANDBOX/noproof.out" --dir "$noproof" --apply
for n in 1 2 3 4 5; do
    check "checkpoint $n survives without proof" test -f "$noproof/checkpoint.$n.db"
done
check_contains "no proof is reported" "no verified bundle proves a replacement" "$SANDBOX/noproof.out"

proof=$SANDBOX/proof
mkdir -p "$proof"
for n in 1 2 3 4 5; do
    make_checkpoint "$proof" "$n" "proof checkpoint content $n"
done
make_bundle "$proof/bundle-a" "proof bundle" "checkpoint.5.db" "2026-04-05T00:00:00Z"

run_prune "$SANDBOX/proof-dry.out" --dir "$proof"
check "checkpoint dry-run keeps old checkpoints" test -f "$proof/checkpoint.1.db"
check_contains "checkpoint dry-run lists checkpoint.1" "checkpoint.1: would remove" "$SANDBOX/proof-dry.out"

run_prune "$SANDBOX/proof-apply.out" --dir "$proof" --apply
check "proof removes checkpoint 1" test ! -e "$proof/checkpoint.1.db"
check "proof removes checkpoint 1 manifest" test ! -e "$proof/checkpoint.1.blobs"
check "proof removes checkpoint 2" test ! -e "$proof/checkpoint.2.db"
check "proof keeps checkpoint 3" test -f "$proof/checkpoint.3.db"
check "proof keeps bundle-producing checkpoint 5" test -f "$proof/checkpoint.5.db"
check "proof keeps the bundle" test -d "$proof/bundle-a"
check_contains "checkpoint apply reports two removals" "removed 0 bundle(s) and 2 checkpoint pair(s)" "$SANDBOX/proof-apply.out"

# ---------------------------------------------------------------------------
# the bundle-producing checkpoint is protected below --keep
# ---------------------------------------------------------------------------

protected=$SANDBOX/protected
mkdir -p "$protected"
for n in 1 2 3 4 5; do
    make_checkpoint "$protected" "$n" "protected checkpoint content $n"
done
make_bundle "$protected/bundle-a" "protected bundle" "checkpoint.2.db" "2026-05-02T00:00:00Z"
run_prune "$SANDBOX/protected.out" --dir "$protected" --keep 1 --apply
check "protected checkpoint 1 is removed" test ! -e "$protected/checkpoint.1.db"
check "bundle-producing checkpoint 2 is kept" test -f "$protected/checkpoint.2.db"
check "newer checkpoint 4 is kept" test -f "$protected/checkpoint.4.db"
check "newest checkpoint 5 is kept" test -f "$protected/checkpoint.5.db"

# ---------------------------------------------------------------------------
# --store proves checkpoints in a different directory
# ---------------------------------------------------------------------------

live=$SANDBOX/live
store=$SANDBOX/store
mkdir -p "$live" "$store"
for n in 1 2 3 4 5; do
    make_checkpoint "$live" "$n" "store checkpoint content $n"
done
make_bundle "$store/bundle-a" "store bundle" "checkpoint.5.db" "2026-06-05T00:00:00Z"
run_prune "$SANDBOX/store.out" --dir "$live" --store "$store" --apply
check "store mode removes checkpoint 1" test ! -e "$live/checkpoint.1.db"
check "store mode keeps checkpoint 5" test -f "$live/checkpoint.5.db"
check "store bundle is never removed" test -d "$store/bundle-a"
check_contains "store bundle is reported as proof" "bundle-a remains" "$SANDBOX/store.out"

# ---------------------------------------------------------------------------
# summary
# ---------------------------------------------------------------------------

printf '\n%d passed, %d failed\n' "$PASS" "$FAIL"
(( FAIL == 0 ))
