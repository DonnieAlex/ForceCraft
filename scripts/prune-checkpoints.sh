#!/usr/bin/env bash
#
# Conservative pruning for ForceCraft checkpoints and backup bundles.
#
# This helper is dry-run by default. It only removes a copy after the checks in
# docs/backup-retention.md succeed at removal time, and it refuses to reduce a
# directory below the policy minimums.
#
# Usage:
#   scripts/prune-checkpoints.sh --dir DIR [--store DIR] [--keep N] [--apply]
#   scripts/prune-checkpoints.sh --help
#
# The directory named by --dir is scanned for live-root checkpoint pairs
# (checkpoint.N.db plus checkpoint.N.blobs) and for bundle directories
# (metadata.db, blobs.manifest and blobs/). Bundle directories in --store are
# used only as proof that a checkpoint may be removed; they are never deleted
# unless --store and --dir are the same directory.
#
# A bundle is deleted only when verify-backup.sh passes on it and on a newer
# verified bundle, and at least three verified bundles remain. A checkpoint is
# deleted only when a verified bundle records it as an older snapshot of the
# newest verified bundle, the checkpoint itself still opens and its manifest is
# readable, and the newest three checkpoints remain.
#
# Nothing here touches a running server, invokes the client, builds a binary or
# contacts the network. Run it during a quiet period, and keep an off-host copy;
# see docs/backup-retention.md before pointing it at production data.

set -euo pipefail

SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
VERIFY_SCRIPT=${VERIFY_BACKUP:-$SCRIPT_DIR/verify-backup.sh}

MIN_VERIFIED_BUNDLES=3
MIN_CHECKPOINTS=1
DEFAULT_KEEP=3

DIR=""
STORE=""
KEEP=$DEFAULT_KEEP
APPLY=0

usage() {
    cat <<'USAGE'
Usage: scripts/prune-checkpoints.sh --dir DIR [--store DIR] [--keep N] [--apply]

Dry-run pruning for ForceCraft checkpoint pairs and backup bundles.

Options:
  --dir DIR     directory to scan and prune; required
  --store DIR   directory of verified bundles used as proof for checkpoint
                removal (default: the same as --dir); bundles found only here
                are never deleted
  --keep N      newest copies of each kind to retain (default: 3)
  --apply       actually remove the listed copies; without it nothing changes
  -h, --help    print this help and exit

Safety rules:
  - A bundle must pass scripts/verify-backup.sh now, a newer verified bundle
    must also pass, and at least three verified bundles must remain.
  - A checkpoint must have a readable database and manifest, must be older than
    the checkpoint recorded by the newest verified bundle, and the newest three
    checkpoints are always retained.
  - A copy that fails verification is kept for investigation, never deleted.
  - The only verified bundle, the newest verified bundle and the last
    checkpoint are never removed.

Exit status: 0 success, 1 a removal or verification failure, 2 usage error.
USAGE
}

log() { printf 'prune-checkpoints: %s\n' "$*"; }
warn() { printf 'prune-checkpoints: warning: %s\n' "$*" >&2; }

die_usage() {
    printf 'prune-checkpoints: %s\n' "$*" >&2
    printf "prune-checkpoints: try 'scripts/prune-checkpoints.sh --help' for usage\n" >&2
    exit 2
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --dir)
            [[ $# -ge 2 && -n ${2:-} ]] || die_usage "--dir needs a directory"
            DIR=$2
            shift 2
            ;;
        --store)
            [[ $# -ge 2 && -n ${2:-} ]] || die_usage "--store needs a directory"
            STORE=$2
            shift 2
            ;;
        --keep)
            [[ $# -ge 2 && -n ${2:-} ]] || die_usage "--keep needs a number"
            KEEP=$2
            shift 2
            ;;
        --apply)
            APPLY=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            die_usage "unknown option: $1"
            ;;
    esac
done

[[ -n $DIR ]] || die_usage "missing required --dir DIR"
[[ $KEEP =~ ^[0-9]+$ ]] || die_usage "--keep must be a positive integer"
(( KEEP >= 1 )) || die_usage "--keep must be at least 1 (the policy minimum is ${MIN_VERIFIED_BUNDLES} verified bundles and the newest checkpoint)"
[[ -d $DIR ]] || die_usage "--dir is not a directory: $DIR"
[[ -z $STORE || -d $STORE ]] || die_usage "--store is not a directory: $STORE"
[[ -x $VERIFY_SCRIPT ]] || die_usage "verifier not found or not executable: $VERIFY_SCRIPT"

DIR=$(cd "$DIR" && pwd -P) || die_usage "cannot resolve --dir: $DIR"
[[ $DIR != / ]] || die_usage "--dir must not be the filesystem root"
STORE=${STORE:-$DIR}
STORE=$(cd "$STORE" && pwd -P) || die_usage "cannot resolve --store: $STORE"

if ! command -v sqlite3 >/dev/null 2>&1 && ! command -v python3 >/dev/null 2>&1; then
    die_usage "sqlite3 or python3 is required to inspect checkpoint databases"
fi

# ---------------------------------------------------------------------------
# inventory
# ---------------------------------------------------------------------------

declare -a BUNDLE_PATHS=()
declare -A BUNDLE_CREATED=()
declare -A BUNDLE_VERIFIED=()
declare -A BUNDLE_INFO_OK=()
declare -A BUNDLE_ELIGIBLE=()
declare -A BUNDLE_SEEN=()

is_bundle_dir() {
    local path=$1
    [[ -d $path && ! -L $path && -f $path/metadata.db && -f $path/blobs.manifest && -d $path/blobs ]]
}

# bundle_info_ok PATH: the record written at creation time must still say the
# bundle was verified and identify the snapshot it came from.
bundle_info_ok() {
    local path=$1 info=$1/bundle.info
    [[ -f $info && ! -L $info && -r $info ]] || return 1
    grep -qx 'verified=1' "$info" || return 1
    grep -q '^snapshot=.\+' "$info" || return 1
    grep -q '^created=.\+' "$info" || return 1
    grep -q '^source=.\+' "$info" || return 1
}

bundle_created() {
    local path=$1 info=$1/bundle.info created=""
    if [[ -f $info && -r $info ]]; then
        created=$(sed -n 's/^created=//p' "$info" 2>/dev/null | head -n 1 || true)
    fi
    if [[ -n $created ]]; then
        printf '%s\n' "$created"
    else
        printf '0000-00-00T00:00:00Z\n'
    fi
}

add_bundle() {
    local path=$1
    is_bundle_dir "$path" || return 0
    [[ -z ${BUNDLE_SEEN[$path]+x} ]] || return 0
    BUNDLE_SEEN[$path]=1
    BUNDLE_PATHS+=("$path")
    BUNDLE_CREATED[$path]=$(bundle_created "$path")
}

scan_bundles() {
    local base=$1 path
    [[ -d $base ]] || return 0
    while IFS= read -r -d '' path; do
        add_bundle "$path"
    done < <(find "$base" -mindepth 1 -maxdepth 1 -type d -print0)
}

scan_bundles "$DIR"
if [[ $STORE != "$DIR" ]]; then
    scan_bundles "$STORE"
fi

verify_bundles() {
    local path
    for path in "${BUNDLE_PATHS[@]}"; do
        if "$VERIFY_SCRIPT" -q "$path" >/dev/null 2>&1; then
            BUNDLE_VERIFIED[$path]=1
        else
            BUNDLE_VERIFIED[$path]=0
        fi
        if bundle_info_ok "$path"; then
            BUNDLE_INFO_OK[$path]=1
        else
            BUNDLE_INFO_OK[$path]=0
        fi
        if [[ ${BUNDLE_VERIFIED[$path]} -eq 1 && ${BUNDLE_INFO_OK[$path]} -eq 1 ]]; then
            BUNDLE_ELIGIBLE[$path]=1
        else
            BUNDLE_ELIGIBLE[$path]=0
        fi
    done
}
verify_bundles

# Eligible bundles in --store, newest first; they prove a checkpoint is not the
# only recovery point.
declare -a PROOF_SORTED=()
if (( ${#BUNDLE_PATHS[@]} > 0 )); then
    mapfile -t PROOF_SORTED < <(
        for path in "${BUNDLE_PATHS[@]}"; do
            [[ $(dirname -- "$path") == "$STORE" ]] || continue
            [[ ${BUNDLE_ELIGIBLE[$path]} -eq 1 ]] || continue
            printf '%s\t%s\n' "${BUNDLE_CREATED[$path]}" "$path"
        done | LC_ALL=C sort -r | cut -f2-
    )
fi

# ---------------------------------------------------------------------------
# checkpoint inventory
# ---------------------------------------------------------------------------

declare -a CKPT_NUMS=()
declare -A CKPT_DB=()
declare -A CKPT_BLOBS=()
declare -A CKPT_PAIR_OK=()

scan_checkpoints() {
    local base=$1 path name num blobs
    while IFS= read -r -d '' path; do
        name=${path##*/}
        [[ $name == checkpoint.*.db ]] || continue
        num=${name#checkpoint.}
        num=${num%.db}
        [[ $num =~ ^[0-9]+$ ]] || {
            warn "ignoring checkpoint with a non-numeric number: $name"
            continue
        }
        blobs="$base/checkpoint.$num.blobs"
        [[ -z ${CKPT_DB[$num]+x} ]] || continue
        CKPT_NUMS+=("$num")
        CKPT_DB[$num]=$path
        CKPT_BLOBS[$num]=$blobs
        if [[ -f $blobs && ! -L $blobs ]]; then
            CKPT_PAIR_OK[$num]=1
        else
            CKPT_PAIR_OK[$num]=0
        fi
    done < <(find "$base" -mindepth 1 -maxdepth 1 -type f -name 'checkpoint.*.db' -print0)

    # An orphaned manifest is evidence of an interrupted checkpoint; keep it.
    while IFS= read -r -d '' path; do
        name=${path##*/}
        [[ $name == checkpoint.*.blobs ]] || continue
        num=${name#checkpoint.}
        num=${num%.blobs}
        [[ $num =~ ^[0-9]+$ ]] || continue
        [[ -f $base/checkpoint.$num.db ]] || warn "keeping orphan checkpoint manifest: $path"
    done < <(find "$base" -mindepth 1 -maxdepth 1 -type f -name 'checkpoint.*.blobs' -print0)
}
scan_checkpoints "$DIR"

declare -a CKPT_SORTED=()
if (( ${#CKPT_NUMS[@]} > 0 )); then
    mapfile -t CKPT_SORTED < <(printf '%s\n' "${CKPT_NUMS[@]}" | LC_ALL=C sort -rn)
fi

# ---------------------------------------------------------------------------
# verification helpers
# ---------------------------------------------------------------------------

# verify_checkpoint DB MANIFEST: the snapshot must open and the manifest must
# parse. When the live blobs/ tree is next to the checkpoint, every referenced
# blob must also be present with the recorded size.
verify_checkpoint() {
    local db=$1 manifest=$2 line id size digest extra blob actual
    [[ -f $db && ! -L $db && -r $db ]] || return 1
    [[ -f $manifest && ! -L $manifest && -r $manifest ]] || return 1

    while IFS= read -r line || [[ -n $line ]]; do
        [[ -n ${line//[[:space:]]/} ]] || continue
        read -r id size digest extra <<<"$line"
        [[ ${id:-} =~ ^(c1\.)?([0-9a-f]{64})$ ]] || return 1
        local hex=${BASH_REMATCH[2]}
        [[ ${size:-} =~ ^[0-9]+$ ]] || return 1
        [[ -z ${extra:-} ]] || return 1
        if [[ -n ${digest:-} ]]; then
            [[ $digest =~ ^[0-9A-Fa-f]{32}$ || $digest =~ ^[0-9A-Fa-f]{64}$ ]] || return 1
        fi
        if [[ -d $DIR/blobs ]]; then
            blob=$DIR/blobs/${hex:0:2}/${hex:2:2}/$id
            [[ -f $blob && ! -L $blob ]] || return 1
            actual=$(stat -c %s -- "$blob" 2>/dev/null) || return 1
            [[ $actual == "$size" ]] || return 1
        fi
    done <"$manifest"

    if command -v sqlite3 >/dev/null 2>&1; then
        sqlite3 -readonly "$db" \
            'SELECT count(*) FROM files; SELECT count(*) FROM revisions; SELECT count(*) FROM changes; SELECT count(*) FROM specs; SELECT count(*) FROM meta;' \
            >/dev/null 2>&1
    elif command -v python3 >/dev/null 2>&1; then
        python3 - "$db" >/dev/null 2>&1 <<'PY'
import sqlite3
import sys

conn = sqlite3.connect(f"file:{sys.argv[1]}?mode=ro", uri=True)
for table in ("files", "revisions", "changes", "specs", "meta"):
    conn.execute(f"SELECT count(*) FROM {table}").fetchone()
PY
    else
        return 2
    fi
}

# Newest verified bundle in --store, and the checkpoint it records. A bundle
# built from metadata.db rather than a checkpoint gives no checkpoint proof.
PROOF_NEWEST=""
PROOF_CHECKPOINT=""
if (( ${#PROOF_SORTED[@]} > 0 )); then
    PROOF_NEWEST=${PROOF_SORTED[0]}
    snapshot=$(sed -n 's/^snapshot=//p' "$PROOF_NEWEST/bundle.info" 2>/dev/null | head -n 1 || true)
    snapshot=${snapshot%.db}
    if [[ $snapshot =~ ^checkpoint\.([0-9]+)$ ]]; then
        PROOF_CHECKPOINT=${BASH_REMATCH[1]}
    fi
fi

# ---------------------------------------------------------------------------
# plan
# ---------------------------------------------------------------------------

BUNDLE_KEEP=$KEEP
(( BUNDLE_KEEP < MIN_VERIFIED_BUNDLES )) && BUNDLE_KEEP=$MIN_VERIFIED_BUNDLES

declare -a VERIFIED_CANDIDATES=()
if (( ${#BUNDLE_PATHS[@]} > 0 )); then
    mapfile -t VERIFIED_CANDIDATES < <(
        for path in "${BUNDLE_PATHS[@]}"; do
            [[ $(dirname -- "$path") == "$DIR" ]] || continue
            [[ ${BUNDLE_ELIGIBLE[$path]} -eq 1 ]] || continue
            printf '%s\t%s\n' "${BUNDLE_CREATED[$path]}" "$path"
        done | LC_ALL=C sort -r | cut -f2-
    )
fi

declare -A KEEP_BUNDLE=()
declare -a BUNDLE_DELETE=()
declare -a BUNDLE_KEEP_UNVERIFIED=()
declare -a BUNDLE_KEEP_NO_INFO=()
i=0
for path in "${VERIFIED_CANDIDATES[@]}"; do
    if (( i < BUNDLE_KEEP )); then
        KEEP_BUNDLE[$path]=1
    else
        BUNDLE_DELETE+=("$path")
    fi
    i=$((i + 1))
done

for path in "${BUNDLE_PATHS[@]}"; do
    [[ $(dirname -- "$path") == "$DIR" ]] || continue
    if [[ ${BUNDLE_VERIFIED[$path]} -ne 1 ]]; then
        BUNDLE_KEEP_UNVERIFIED+=("$path")
    elif [[ ${BUNDLE_INFO_OK[$path]} -ne 1 ]]; then
        BUNDLE_KEEP_NO_INFO+=("$path")
    fi
done

CKPT_KEEP_COUNT=$KEEP
(( CKPT_KEEP_COUNT < MIN_CHECKPOINTS )) && CKPT_KEEP_COUNT=$MIN_CHECKPOINTS

declare -a CKPT_DELETE=()
declare -a CKPT_KEEP_REASON=()
declare -A KEEP_CHECKPOINT=()
i=0
for num in "${CKPT_SORTED[@]}"; do
    if (( i < CKPT_KEEP_COUNT )); then
        KEEP_CHECKPOINT[$num]=1
        CKPT_KEEP_REASON+=("checkpoint.$num: keep (newest ${CKPT_KEEP_COUNT})")
    fi
    i=$((i + 1))
done

if (( ${#CKPT_SORTED[@]} > 0 )); then
    if [[ -z $PROOF_CHECKPOINT ]]; then
        if [[ -n $PROOF_NEWEST ]]; then
            CKPT_KEEP_REASON+=("keep all checkpoints: newest verified bundle $PROOF_NEWEST was not built from a checkpoint")
        else
            CKPT_KEEP_REASON+=("keep all checkpoints: no verified bundle proves a replacement")
        fi
    else
        for num in "${CKPT_SORTED[@]}"; do
            [[ -z ${KEEP_CHECKPOINT[$num]+x} ]] || continue
            if (( num >= PROOF_CHECKPOINT )); then
                CKPT_KEEP_REASON+=("checkpoint.$num: keep (protected by bundle $PROOF_NEWEST)")
                continue
            fi
            if [[ ${CKPT_PAIR_OK[$num]:-0} -ne 1 ]]; then
                CKPT_KEEP_REASON+=("checkpoint.$num: keep (missing or unsafe .db/.blobs pair)")
                continue
            fi
            if verify_checkpoint "${CKPT_DB[$num]}" "${CKPT_BLOBS[$num]}"; then
                CKPT_DELETE+=("$num")
            else
                CKPT_KEEP_REASON+=("checkpoint.$num: keep (verification failed)")
            fi
        done
    fi
fi

# ---------------------------------------------------------------------------
# report and apply
# ---------------------------------------------------------------------------

if (( APPLY == 1 )); then
    log "mode: apply"
else
    log "mode: dry-run (pass --apply to remove the listed copies)"
fi
log "dir: $DIR"
log "store: $STORE"
log "keep: $KEEP (policy floor: $MIN_VERIFIED_BUNDLES verified bundles, $MIN_CHECKPOINTS checkpoint)"

removed_bundles=0
removed_checkpoints=0
failures=0

for path in "${VERIFIED_CANDIDATES[@]}"; do
    [[ -n ${KEEP_BUNDLE[$path]+x} ]] || continue
    log "bundle ${path##*/}: keep (newest $BUNDLE_KEEP verified)"
done
for path in "${BUNDLE_KEEP_UNVERIFIED[@]}"; do
    log "bundle ${path##*/}: keep (verification failed; kept for investigation)"
done
for path in "${BUNDLE_KEEP_NO_INFO[@]}"; do
    log "bundle ${path##*/}: keep (bundle.info missing or not verified)"
done

for path in "${BUNDLE_DELETE[@]}"; do
    replacement=${VERIFIED_CANDIDATES[0]}
    if [[ $replacement == "$path" ]]; then
        log "bundle ${path##*/}: keep (would be the only verified copy)"
        continue
    fi
    if (( APPLY == 1 )); then
        if ! "$VERIFY_SCRIPT" -q "$path" >/dev/null 2>&1; then
            warn "bundle ${path##*/}: verification failed at deletion time; keeping it"
            failures=$((failures + 1))
            continue
        fi
        if ! "$VERIFY_SCRIPT" -q "$replacement" >/dev/null 2>&1; then
            warn "bundle ${path##*/}: replacement ${replacement##*/} no longer verifies; keeping it"
            failures=$((failures + 1))
            continue
        fi
        if rm -rf -- "$path"; then
            log "bundle ${path##*/}: removed (verified; newer verified ${replacement##*/} remains)"
            removed_bundles=$((removed_bundles + 1))
        else
            warn "bundle ${path##*/}: removal failed"
            failures=$((failures + 1))
        fi
    else
        log "bundle ${path##*/}: would remove (verified; newer verified ${replacement##*/} remains)"
        removed_bundles=$((removed_bundles + 1))
    fi
done

for reason in "${CKPT_KEEP_REASON[@]}"; do
    log "$reason"
done

for num in "${CKPT_DELETE[@]}"; do
    db=${CKPT_DB[$num]}
    manifest=${CKPT_BLOBS[$num]}
    if (( APPLY == 1 )); then
        if ! verify_checkpoint "$db" "$manifest"; then
            warn "checkpoint.$num: verification failed at deletion time; keeping it"
            failures=$((failures + 1))
            continue
        fi
        if rm -f -- "$db" "$manifest"; then
            log "checkpoint.$num: removed (verified; bundle $PROOF_NEWEST remains)"
            removed_checkpoints=$((removed_checkpoints + 1))
        else
            warn "checkpoint.$num: removal failed"
            failures=$((failures + 1))
        fi
    else
        log "checkpoint.$num: would remove (verified; bundle $PROOF_NEWEST remains)"
        removed_checkpoints=$((removed_checkpoints + 1))
    fi
done

if (( APPLY == 1 )); then
    log "summary: removed $removed_bundles bundle(s) and $removed_checkpoints checkpoint pair(s)"
else
    log "summary: would remove $removed_bundles bundle(s) and $removed_checkpoints checkpoint pair(s)"
fi

if (( failures > 0 )); then
    warn "$failures removal(s) were refused or failed; nothing unsafe was deleted"
    exit 1
fi
exit 0
