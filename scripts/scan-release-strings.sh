#!/usr/bin/env bash
# Scan built release binaries for vendor-expressive markers.
#
# The allowed compatibility surface is the p4 wire protocol, command names,
# field names and short functional tokens. Vendor help/manual prose, product
# marketing text and copied notices are not allowed in shipped binaries.
#
# This is a release gate, not a source check: run it on the binaries that go
# into the tarball. Any hit is a review item; fix or prove it is a short
# functional compatibility token before releasing.

set -euo pipefail

usage() {
    cat <<'EOF'
Usage: scripts/scan-release-strings.sh [--pattern REGEX] [BINARY...]

Scan release binaries for vendor-expressive strings. With no binaries, scans
the default release binaries that exist under target/release.

Options:
  --pattern REGEX   Override the default detection regex.
  -h, --help        Show this help.

Exit status:
  0  no marker found
  1  marker found (review every hit)
  2  usage or input error
EOF
}

pattern='# A Perforce [A-Za-z ]+ Specification|The Perforce user name|Perforce File Type Mapping|Copyright .*Perforce|Helix Core|P4Merge|P4Admin|P4Web|All rights reserved'
binaries=()

while [ "$#" -gt 0 ]; do
    case "$1" in
        -h|--help)
            usage
            exit 0
            ;;
        --pattern)
            if [ "$#" -lt 2 ] || [ -z "$2" ]; then
                echo "scan-release-strings: --pattern needs a value" >&2
                exit 2
            fi
            pattern=$2
            shift 2
            ;;
        --pattern=*)
            pattern=${1#*=}
            shift
            ;;
        -*)
            echo "scan-release-strings: unknown option: $1" >&2
            usage >&2
            exit 2
            ;;
        *)
            binaries+=("$1")
            shift
            ;;
    esac
done

if [ "${#binaries[@]}" -eq 0 ]; then
    root=$(cd "$(dirname "$0")/.." && pwd)
    for name in forcecraft forcecraft-proxy forcecraft-broker forcecraft-gui; do
        candidate="$root/target/release/$name"
        if [ -f "$candidate" ]; then
            binaries+=("$candidate")
        fi
    done
fi

if [ "${#binaries[@]}" -eq 0 ]; then
    echo "scan-release-strings: no binaries to scan; build the release bins first" >&2
    exit 2
fi

for binary in "${binaries[@]}"; do
    if [ ! -f "$binary" ]; then
        echo "scan-release-strings: not a file: $binary" >&2
        exit 2
    fi
done

if command -v strings >/dev/null 2>&1; then
    extract() {
        strings -a -n 6 "$1"
    }
else
    extract() {
        # Portable fallback: keep printable runs from the raw bytes.
        LC_ALL=C tr -c '[:print:]\n' '\n' <"$1"
    }
fi

hits=0
for binary in "${binaries[@]}"; do
    while IFS= read -r hit; do
        if [ -n "$hit" ]; then
            printf '%s: %s\n' "$binary" "$hit"
            hits=$((hits + 1))
        fi
    done < <(extract "$binary" | grep -E -n -- "$pattern" || true)
done

if [ "$hits" -gt 0 ]; then
    echo "scan-release-strings: $hits marker(s) found; review each hit before release" >&2
    exit 1
fi

echo "scan-release-strings: clean: ${#binaries[@]} binary(ies) scanned"
