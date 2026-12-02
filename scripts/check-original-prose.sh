#!/usr/bin/env bash
#
# Reject known vendor help prose in source. Compatibility tokens (field names,
# p4/P4* names, short functional messages) are allowed; form headers, manuals
# and help prose must be original. See docs/clean-room.md.

set -euo pipefail
cd "$(dirname -- "${BASH_SOURCE[0]}")/.."

status=0

check() {
    local description=$1
    shift
    if grep -rIn --include='*.rs' -E "$@" Server/src Client 2>/dev/null; then
        echo "original-prose: $description" >&2
        status=1
    fi
}

check "vendor specification header found" '# A Perforce'
check "vendor typemap header found" 'Perforce File Type'
check "vendor specification prose found" 'Perforce .* Specification'
check "verbatim-reference note found" 'shipped reference wording|verbatim .*reference (text|output)'

if ((status != 0)); then
    echo "" >&2
    echo "Rewrite the prose and keep the fields/syntax. See docs/agents/original-prose.md." >&2
    exit 1
fi

echo "original-prose: ok"
