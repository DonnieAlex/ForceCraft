#!/usr/bin/env bash
#
# Generate a deterministic CycloneDX 1.5 JSON software bill of materials from
# the locked Cargo dependency graph.
#
# The graph comes from `cargo metadata --locked --offline`, so the script never
# contacts a registry, a hosted SBOM service or any other network endpoint. The
# crates named by Cargo.lock must already be in the local Cargo cache; run
# `cargo fetch --locked` once on a cold checkout.
#
# The output lists every resolved crate with its version and declared licence,
# marks the workspace packages, and records the dependency edges. Components,
# licence expressions, dependency references and property lists are sorted and
# the JSON keys are emitted in a fixed order, so two runs over the same lockfile
# produce identical bytes. No timestamp is embedded.

set -euo pipefail
cd "$(dirname -- "${BASH_SOURCE[0]}")/.."

usage() {
    cat <<'EOF'
Usage: scripts/generate-sbom.sh [--output PATH] [--check]

Generate a deterministic CycloneDX 1.5 JSON SBOM from the locked Cargo graph.

Options:
  --output PATH  Write the SBOM to PATH.
                 Default: target/sbom/forcecraft-sbom.cdx.json
  --check        Generate twice in a temporary directory, compare the files
                 byte for byte, validate that each one parses as JSON and has a
                 positive component count, then exit without writing the normal
                 output.
  -h, --help     Show this help and exit.

The script needs cargo and python3 (or python). It reads the local Cargo cache with
`cargo metadata --locked --offline`; it does not use the network. On a cold
checkout run `cargo fetch --locked` first.
EOF
}

die() {
    echo "generate-sbom: $*" >&2
    exit 1
}

output="target/sbom/forcecraft-sbom.cdx.json"
check=0

while (($#)); do
    case $1 in
        -h|--help)
            usage
            exit 0
            ;;
        --check)
            check=1
            shift
            ;;
        --output)
            (($# >= 2)) || die "--output needs a path"
            output=$2
            shift 2
            ;;
        --output=*)
            output=${1#--output=}
            shift
            ;;
        -*)
            die "unknown option: $1 (try --help)"
            ;;
        *)
            die "unexpected argument: $1 (try --help)"
            ;;
    esac
done

[[ -n $output ]] || die "--output cannot be empty"

command -v cargo >/dev/null 2>&1 || die "cargo not found"
python_cmd=
for candidate in python3 python; do
    if command -v "$candidate" >/dev/null 2>&1; then
        python_cmd=$candidate
        break
    fi
done
[[ -n $python_cmd ]] || die "python3 (or python) not found"

tmpdir=$(mktemp -d "${TMPDIR:-/tmp}/fc-sbom.XXXXXX")
trap 'rm -rf -- "$tmpdir"' EXIT HUP INT TERM

metadata=$tmpdir/metadata.json
if ! cargo metadata --format-version 1 --locked --offline >"$metadata" 2>"$tmpdir/cargo.err"; then
    cat "$tmpdir/cargo.err" >&2 || true
    die "cargo metadata failed; is the lockfile current and the dependency cache populated? try: cargo fetch --locked"
fi

# Render the CycloneDX document. Arguments: <metadata.json> <output.json>
generate() {
    "$python_cmd" - "$1" "$2" <<'PY'
import hashlib
import json
import os
import re
import sys
import uuid

metadata_path, output_path = sys.argv[1], sys.argv[2]
with open(metadata_path, encoding="utf-8") as handle:
    data = json.load(handle)

packages = data.get("packages") or []
nodes = (data.get("resolve") or {}).get("nodes") or []
members = set(data.get("workspace_members") or [])
if not packages:
    raise SystemExit("generate-sbom: cargo metadata reported no packages")

by_id = {}
for package in packages:
    ref = "pkg:cargo/%s@%s" % (package["name"], package["version"])
    if ref in by_id.values():
        raise SystemExit("generate-sbom: duplicate package reference: " + ref)
    by_id[package["id"]] = ref


def licence_expression(value):
    # Cargo still accepts the legacy slash form for an OR choice.
    return re.sub(r"\s*/\s*", " OR ", value.strip())


def licence_entry(package):
    expression = package.get("license")
    if expression:
        return {"expression": licence_expression(expression)}
    licence_file = package.get("license_file")
    if licence_file:
        return {"license": {"name": "LicenseRef-file-" + os.path.basename(licence_file)}}
    return {"license": {"name": "NOASSERTION"}}


components = []
for package in sorted(packages, key=lambda item: (item["name"], item["version"], item["id"])):
    ref = by_id[package["id"]]
    is_member = package["id"] in members
    component = {
        "type": "application" if is_member else "library",
        "bom-ref": ref,
        "name": package["name"],
        "version": package["version"],
        "purl": ref,
        "licenses": [licence_entry(package)],
    }
    properties = []
    if is_member:
        properties.append({"name": "forcecraft:workspace", "value": "true"})
    source = package.get("source")
    if source:
        properties.append({"name": "cargo:source", "value": source})
    if properties:
        component["properties"] = sorted(properties, key=lambda item: item["name"])
    repository = package.get("repository")
    if repository:
        component["externalReferences"] = [{"type": "vcs", "url": repository}]
    components.append(component)

workspace = sorted(
    (package for package in packages if package["id"] in members),
    key=lambda item: (item["name"], item["version"]),
)
if not workspace:
    raise SystemExit("generate-sbom: cargo metadata reported no workspace packages")
workspace_versions = {package["version"] for package in workspace}
workspace_version = workspace_versions.pop() if len(workspace_versions) == 1 else "workspace"

subject = {
    "type": "application",
    "bom-ref": "forcecraft:workspace",
    "name": "ForceCraft",
    "version": workspace_version,
    "properties": [
        {
            "name": "forcecraft:workspace-members",
            "value": ",".join(package["name"] for package in workspace),
        }
    ],
}

# A content-derived UUID keeps the serial number stable for an unchanged graph
# and distinct for a changed one.
serial_key = "\n".join(sorted(by_id.values()))
serial = "urn:uuid:" + str(
    uuid.uuid5(
        uuid.NAMESPACE_URL,
        "https://forcecraft.invalid/sbom/" + hashlib.sha256(serial_key.encode("utf-8")).hexdigest(),
    )
)

dependencies = []
for node in sorted(nodes, key=lambda item: by_id.get(item["id"], item["id"])):
    ref = by_id.get(node["id"])
    if not ref:
        continue
    depends_on = sorted(
        {
            by_id[dependency["pkg"]]
            for dependency in node.get("deps") or []
            if dependency.get("pkg") in by_id
        }
    )
    dependencies.append({"ref": ref, "dependsOn": depends_on})

document = {
    "bomFormat": "CycloneDX",
    "specVersion": "1.5",
    "serialNumber": serial,
    "version": 1,
    "metadata": {
        "tools": {
            "components": [
                {
                    "type": "application",
                    "name": "generate-sbom.sh",
                    "version": "1",
                }
            ]
        },
        "component": subject,
    },
    "components": components,
    "dependencies": dependencies,
}

directory = os.path.dirname(os.path.abspath(output_path))
os.makedirs(directory, exist_ok=True)
temporary = output_path + ".tmp"
with open(temporary, "w", encoding="utf-8", newline="\n") as handle:
    json.dump(document, handle, indent=2, sort_keys=True, ensure_ascii=False)
    handle.write("\n")
os.replace(temporary, output_path)
PY
}

# Validate the generated document and print its component count.
validate() {
    "$python_cmd" - "$1" <<'PY'
import json
import sys

with open(sys.argv[1], encoding="utf-8") as handle:
    document = json.load(handle)

if document.get("bomFormat") != "CycloneDX":
    raise SystemExit("generate-sbom: unexpected bomFormat")
if document.get("specVersion") != "1.5":
    raise SystemExit("generate-sbom: unexpected specVersion")
components = document.get("components") or []
if not components:
    raise SystemExit("generate-sbom: no components in the SBOM")
if not document.get("dependencies"):
    raise SystemExit("generate-sbom: no dependency entries in the SBOM")
print(len(components))
PY
}

if ((check)); then
    first=$tmpdir/check-a.json
    second=$tmpdir/check-b.json
    second_metadata=$tmpdir/metadata-b.json
    if ! cargo metadata --format-version 1 --locked --offline >"$second_metadata" 2>"$tmpdir/cargo-b.err"; then
        cat "$tmpdir/cargo-b.err" >&2 || true
        die "second cargo metadata run failed"
    fi
    generate "$metadata" "$first"
    generate "$second_metadata" "$second"
    if ! cmp -s -- "$first" "$second"; then
        echo "generate-sbom: determinism check failed; reruns differ" >&2
        diff -u -- "$first" "$second" >&2 || true
        exit 1
    fi
    count=$(validate "$first")
    validate "$second" >/dev/null
    echo "sbom-check: ok (${count} components, deterministic rerun, JSON valid)"
    exit 0
fi

generate "$metadata" "$output"
count=$(validate "$output")
echo "sbom: wrote ${output} (${count} components, CycloneDX 1.5)"
