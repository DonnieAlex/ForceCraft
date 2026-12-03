#!/usr/bin/env bash
#
# Read-only check for the numbered GUI evidence set.
#
# Every file in docs/gui-parity/evidence/EV-010/ whose name starts with a number
# must have a unique number, the numbers must run without gaps from 1 to the
# highest number, and the file must be named by the evidence index. This keeps
# the set citable: a duplicate number cannot identify one artifact, a gap hides
# a missing record, and an orphan is evidence nobody can find from the index.
#
# The check never writes, moves or renames anything. Failures list every
# problem; the tree is left untouched for a human to fix.
#
# Usage:
#   scripts/check-evidence-index.sh [--quiet] [--dir DIR]
#
# Exit status:
#   0  numbered set is complete and indexed
#   1  duplicate, missing/gapped or orphaned numbered file
#   2  usage or environment error

set -euo pipefail

ROOT=$(cd "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
DIR="$ROOT/docs/gui-parity/evidence/EV-010"
QUIET=0

usage() {
    cat <<'EOF'
Usage: scripts/check-evidence-index.sh [--quiet] [--dir DIR]

Read-only validation of the numbered EV-010 evidence files.

Checks:
  - every NNN-name file has a unique number;
  - the numbers are contiguous from 1 to the highest number (no gaps);
  - every numbered file is named by the evidence index
    (docs/gui-parity/evidence/EV-010/README.md or
    docs/gui-parity/EVIDENCE.md).

Options:
  -q, --quiet    print only failures
      --dir DIR  check another evidence directory (default: EV-010)
  -h, --help     print this help and exit

Exit status:
  0  the numbered set is complete and indexed
  1  duplicate, missing/gapped or orphaned numbered file
  2  usage or environment error
EOF
}

usage_error() {
    echo "evidence-index: $*" >&2
    echo "evidence-index: try 'scripts/check-evidence-index.sh --help' for usage" >&2
    exit 2
}

while (( $# > 0 )); do
    case "$1" in
        -q|--quiet) QUIET=1; shift ;;
        -h|--help) usage; exit 0 ;;
        --dir)
            (( $# >= 2 )) || usage_error "--dir needs a directory"
            DIR=$2
            shift 2
            ;;
        --dir=*)
            DIR=${1#*=}
            shift
            ;;
        --)
            shift
            (( $# == 0 )) || usage_error "unexpected argument: $1"
            ;;
        -*)
            usage_error "unknown option: $1"
            ;;
        *)
            usage_error "unexpected argument: $1"
            ;;
    esac
done

[[ -d "$DIR" ]] || { echo "evidence-index: not a directory: $DIR" >&2; exit 2; }

INDEX_FILES=(
    "$DIR/README.md"
    "$ROOT/docs/gui-parity/EVIDENCE.md"
)
for index in "${INDEX_FILES[@]}"; do
    [[ -f "$index" ]] || {
        echo "evidence-index: missing evidence index: $index" >&2
        exit 2
    }
done

# Only direct children with a leading number and a dash are evidence records.
mapfile -t FILES < <(
    find "$DIR" -maxdepth 1 -type f -printf '%f\n' \
        | LC_ALL=C grep -E '^[0-9]+-' \
        | LC_ALL=C sort -V
)

if (( ${#FILES[@]} == 0 )); then
    echo "evidence-index: no numbered files found in $DIR" >&2
    exit 1
fi

declare -A count=()
declare -A names=()

for base in "${FILES[@]}"; do
    prefix=${base%%-*}
    number=$((10#$prefix))
    if (( number < 1 )); then
        echo "evidence-index: invalid number '$prefix' in $base (numbers start at 1)" >&2
        exit 1
    fi
    count[$number]=$(( ${count[$number]:-0} + 1 ))
    if [[ -n ${names[$number]:-} ]]; then
        names[$number]+=", $base"
    else
        names[$number]=$base
    fi
done

status=0

for number in $(printf '%s\n' "${!count[@]}" | LC_ALL=C sort -n); do
    if (( count[$number] > 1 )); then
        echo "evidence-index: duplicate number $number: ${names[$number]}" >&2
        status=1
    fi
done

highest=$(printf '%s\n' "${!count[@]}" | LC_ALL=C sort -n | tail -n 1)
for (( number = 1; number <= highest; number++ )); do
    if [[ -z ${count[$number]:-} ]]; then
        printf -v padded '%03d' "$number"
        echo "evidence-index: missing number $number (no $padded-* file)" >&2
        status=1
    fi
done

for base in "${FILES[@]}"; do
    referenced=0
    for index in "${INDEX_FILES[@]}"; do
        if grep -Fq -- "$base" "$index"; then
            referenced=1
            break
        fi
    done
    if (( referenced == 0 )); then
        echo "evidence-index: orphaned file $base is not named by the evidence index" >&2
        status=1
    fi
done

if (( status != 0 )); then
    echo "" >&2
    echo "Fix duplicates by assigning the next free number; fill gaps and name every" >&2
    echo "file in docs/gui-parity/evidence/EV-010/README.md. Never renumber a cited" >&2
    echo "record without updating its references." >&2
    exit 1
fi

if (( QUIET == 0 )); then
    echo "evidence-index: ok: ${#FILES[@]} numbered files, contiguous 1..$highest, all indexed"
fi
