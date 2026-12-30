#!/usr/bin/env bash
#
# Inspect a ForceCraft release tarball for the files the release checklist
# requires. This is a packaging gate, not a build: it reads the archive only.
#
# The checks cover the shipped binaries, the two Linux installers (server and
# clients), the original icon, the SBOM and the notice set (NOTICE, LICENSE,
# ASSETS.md, the third-party index, the MPL/font notices and the generated full
# licence texts). It also rejects unsafe, nested and unexpected entries.
#
# Usage: scripts/check-release-tarball.sh [ARCHIVE]
#        Default ARCHIVE: forcecraft-linux-x86_64.tar.gz
#
# The expected layout is documented in docs/release-clean-room.md, section 4.

set -euo pipefail
cd "$(dirname -- "${BASH_SOURCE[0]}")/.."

usage() {
    cat <<'EOF'
Usage: scripts/check-release-tarball.sh [ARCHIVE]

Inspect ARCHIVE for the files and notice material a ForceCraft release must
ship. ARCHIVE defaults to forcecraft-linux-x86_64.tar.gz in the repository
root.

Exit status is 0 when every required entry is present, non-empty and free of
forbidden paths; otherwise the script prints each problem and exits 1.
EOF
}

die() {
    echo "check-release-tarball: $*" >&2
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

archive=${1:-forcecraft-linux-x86_64.tar.gz}
[[ -f $archive ]] || die "archive not found: $archive"

command -v tar >/dev/null 2>&1 || die "tar not found"

# Read the entry names once. A leading "./" is normalised away so the expected
# names below match whether the archive was built with or without it.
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

has_entry() {
    local wanted=$1
    [[ -n ${raw_by_name[$wanted]+x} ]]
}

problems=()

# Binaries, the server and client installers, the original icon and build
# metadata promised by the 17-entry flat archive. Unpacking writes no
# association or desktop entry; the client installer is an explicit opt-in.
required=(
    forcecraft
    forcecraft-proxy
    forcecraft-broker
    fcc
    forcecraft-gui
    install-server-linux.sh
    install-client-linux.sh
    forcecraft.svg
    INSTALLATION_INSTRUCTIONS.md
    USER-GUIDE.md
    forcecraft-sbom.cdx.json
)

# Notice and licence material required by the clean-room release gate.
notices=(
    NOTICE
    LICENSE
    ASSETS.md
    THIRD-PARTY.md
    THIRD-PARTY-NOTICES.md
    THIRD-PARTY-LICENSES.txt
)

# The client installer must advertise exactly these supported types. The same
# list is documented in docs/os-integration.md; a change here is a packaging
# decision.
desktop_types=(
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

for name in "${required[@]}" "${notices[@]}"; do
    has_entry "$name" || problems+=("missing required entry: $name")
done
expected_count=$((${#required[@]} + ${#notices[@]}))
((${#entries[@]} == expected_count)) \
    || problems+=("expected $expected_count flat entries, found ${#entries[@]}")

# Reject paths that never belong in a published archive. The single allowed
# icon is the original `forcecraft.svg` at the archive root, copied from
# assets/logo/forcecraft-mark.svg and installed into the user icon directory.
for entry in "${entries[@]}"; do
    if [[ $entry == forcecraft.svg ]]; then
        continue
    fi
    case $entry in
        /*|..|../*|*/../*|*/*)
            problems+=("unsafe or non-flat path: $entry")
            continue
            ;;
    esac
    case $entry in
        target|.git|.github|__pycache__|*.pyc|.DS_Store|*~|*.swp)
            problems+=("non-release entry: $entry")
            ;;
        *.desktop|*.xml|*.png|*.svg|*.ico)
            problems+=("association or icon entry must not ship: $entry")
            ;;
    esac
    has_entry "$entry" || problems+=("unexpected entry: $entry")
done

# Required files must carry their expected content, so an empty placeholder
# cannot satisfy the gate.
check_content() {
    local name=$1 pattern=$2
    has_entry "$name" || return 0
    # Read the whole member instead of using grep -q: grep would exit on the
    # first match, tar would take SIGPIPE, and pipefail would report a false
    # failure on a large notice file.
    if ! tar -xOzf "$archive" "${raw_by_name[$name]}" 2>/dev/null \
        | grep -E -- "$pattern" >/dev/null; then
        problems+=("$name does not contain: $pattern")
    fi
}

check_content install-server-linux.sh '--uninstall'
check_content install-server-linux.sh 'forcecraft'
check_content install-client-linux.sh 'Install the ForceCraft end-user client'
check_content install-client-linux.sh 'MIME_LIST=\$\(IFS'
for type in "${desktop_types[@]}"; do
    check_content install-client-linux.sh "$type"
done
check_content install-client-linux.sh 'unsupported MIME type'
check_content install-client-linux.sh 'mime_refusal_reason'
check_content install-client-linux.sh '--mime'
check_content install-client-linux.sh '--default'
check_content install-client-linux.sh '--no-gui'
check_content install-client-linux.sh '--no-cli'
check_content install-client-linux.sh '--dry-run'
check_content install-client-linux.sh '--source-dir'
check_content install-client-linux.sh '--uninstall'
check_content install-client-linux.sh 'Icon=forcecraft'
check_content USER-GUIDE.md '# ForceCraft user guide'
check_content USER-GUIDE.md 'install-client-linux.sh'
check_content USER-GUIDE.md '.forcecraft_gui.conf'
check_content USER-GUIDE.md '--uninstall'
check_content forcecraft.svg '<svg'
if has_entry forcecraft.svg \
    && ! cmp -s <(tar -xOzf "$archive" "${raw_by_name[forcecraft.svg]}" 2>/dev/null) \
        assets/logo/forcecraft-mark.svg; then
    problems+=("forcecraft.svg is not the original ForceCraft mark")
fi
check_content NOTICE 'ForceCraft'
check_content LICENSE 'licen[cs]e'
check_content ASSETS.md 'Asset provenance'
check_content THIRD-PARTY.md 'Third-party dependency licences'
check_content THIRD-PARTY-NOTICES.md 'MPL-2.0'
check_content THIRD-PARTY-NOTICES.md 'OFL-1.1'
check_content THIRD-PARTY-NOTICES.md 'UFL-1.0'
check_content THIRD-PARTY-LICENSES.txt 'Component and licence index'
check_content THIRD-PARTY-LICENSES.txt 'Apache License'
check_content THIRD-PARTY-LICENSES.txt 'Permission is hereby granted, free of charge'
check_content THIRD-PARTY-LICENSES.txt 'Mozilla Public License Version 2\.0'
check_content THIRD-PARTY-LICENSES.txt 'SIL OPEN FONT LICENSE Version 1\.1'
check_content THIRD-PARTY-LICENSES.txt 'UBUNTU FONT LICENCE Version 1\.0'

if ((${#problems[@]})); then
    echo "check-release-tarball: $archive failed" >&2
    for problem in "${problems[@]}"; do
        echo "  $problem" >&2
    done
    exit 1
fi

echo "check-release-tarball: ok ($archive, ${#entries[@]} entries, notices present)"
