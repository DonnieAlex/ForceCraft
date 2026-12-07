#!/usr/bin/env bash
#
# Inspect a ForceCraft source archive for the AGPL Corresponding Source the
# release publishes. The archive is produced with
#
#     git archive --format=tar.gz --prefix=forcecraft-<version>/ HEAD
#
# so it contains the tracked tree only: no target/, no .git/ and no untracked
# local files. This is a packaging gate, not a build; it reads the archive only.
#
# Usage: scripts/check-source-archive.sh [ARCHIVE]
#        Default ARCHIVE: the single forcecraft-*-source.tar.gz in the root.
#
# The expected layout is documented in docs/release-clean-room.md, section 4.

set -euo pipefail
cd "$(dirname -- "${BASH_SOURCE[0]}")/.."

usage() {
    cat <<'EOF'
Usage: scripts/check-source-archive.sh [ARCHIVE]

Inspect ARCHIVE for the tracked ForceCraft tree a source release must carry.
ARCHIVE defaults to the single forcecraft-*-source.tar.gz in the repository
root.

Exit status is 0 when every required file and directory is present and no
target/ or .git/ path is included; otherwise the script prints each problem and
exits 1.
EOF
}

die() {
    echo "check-source-archive: $*" >&2
    exit 1
}

case ${1:-} in
    -h|--help)
        usage
        exit 0
        ;;
    -*)
        die "unknown option: $1 (try --help)"
        ;;
esac
(($# <= 1)) || die "unexpected argument: $2 (try --help)"

archive=${1:-}
if [[ -z $archive ]]; then
    shopt -s nullglob
    candidates=(forcecraft-*-source.tar.gz)
    shopt -u nullglob
    ((${#candidates[@]} == 1)) \
        || die "expected one forcecraft-*-source.tar.gz, found ${#candidates[@]}"
    archive=${candidates[0]}
fi
[[ -f $archive ]] || die "archive not found: $archive"

command -v tar >/dev/null 2>&1 || die "tar not found"

# Read the entry names once. A leading "./" is normalised away.
mapfile -t raw_entries < <(tar -tzf "$archive") || die "cannot list $archive"
declare -A raw_by_name=()
entries=()
for raw in "${raw_entries[@]}"; do
    entry=${raw#./}
    [[ -n $entry ]] || continue
    entries+=("$entry")
    raw_by_name["$entry"]=$raw
done
((${#entries[@]} > 0)) || die "archive is empty: $archive"

# git archive roots the tree in forcecraft-<version>/. Accept that prefix, or a
# flat archive, but not an unrelated top-level directory.
prefix=""
first=${entries[0]}
top=${first%%/*}
if [[ $top == forcecraft-* && $first == */* ]]; then
    prefix="$top/"
fi

has_entry() {
    local wanted=$1
    [[ -n ${raw_by_name[${prefix}${wanted}]+x} ]]
}

has_tree() {
    local directory=$1 entry
    for entry in "${entries[@]}"; do
        if [[ $entry == "${prefix}${directory}/"* ]]; then
            return 0
        fi
    done
    return 1
}

problems=()

# The files that make the archive a buildable, licensed source drop.
required=(
    LICENSE
    NOTICE
    Cargo.toml
    Cargo.lock
)

# The workspace members and the release documentation.
trees=(
    Server
    Client
    Gui
    docs
)

for name in "${required[@]}"; do
    has_entry "$name" || problems+=("missing required entry: ${prefix}${name}")
done
for directory in "${trees[@]}"; do
    has_tree "$directory" \
        || problems+=("missing required directory: ${prefix}${directory}/")
done

# Required files must carry content, so an empty placeholder cannot satisfy
# the gate.
for name in "${required[@]}"; do
    has_entry "$name" || continue
    bytes=$(tar -xOzf "$archive" "${raw_by_name[${prefix}${name}]}" 2>/dev/null | wc -c)
    ((bytes > 0)) || problems+=("empty required entry: ${prefix}${name}")
done

# Reject build output, repository metadata and unsafe paths.
for entry in "${entries[@]}"; do
    case $entry in
        /*|..|../*|*/../*)
            problems+=("unsafe path: $entry")
            ;;
    esac
    case "/${entry}/" in
        */target/*|*/.git/*)
            problems+=("non-source entry: $entry")
            ;;
    esac
done

if ((${#problems[@]})); then
    echo "check-source-archive: $archive failed" >&2
    for problem in "${problems[@]}"; do
        echo "  $problem" >&2
    done
    exit 1
fi

echo "check-source-archive: ok ($archive, ${#entries[@]} entries, prefix '${prefix:-none}')"
