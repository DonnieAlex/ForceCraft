#!/usr/bin/env bash
#
# Audit the licences declared by the locked Rust dependency graph.
#
# The check reads `cargo metadata` (no build), prints the direct dependencies of
# each workspace member and rejects a resolved crate whose licence can only be
# satisfied by a copyleft-only or otherwise incompatible term. MPL-2.0 and
# font licences are reported as review items; they are compatible when the
# notices in docs/third-party.md are shipped.
#
# Uses the local Cargo cache. Set CARGO_NET_OFFLINE=true to forbid a fetch when
# a target-specific crate is not cached yet.

set -euo pipefail
cd "$(dirname -- "${BASH_SOURCE[0]}")/.."

if ! command -v cargo >/dev/null 2>&1; then
    echo "third-party-licenses: cargo not found" >&2
    exit 1
fi
if ! command -v python3 >/dev/null 2>&1; then
    echo "third-party-licenses: python3 not found" >&2
    exit 1
fi

tmp=$(mktemp "${TMPDIR:-/tmp}/fc-metadata.XXXXXX.json")
trap 'rm -f -- "$tmp"' EXIT

if ! cargo metadata --format-version 1 --locked >"$tmp" 2>/dev/null; then
    echo "third-party-licenses: cargo metadata failed (is the lockfile current?)" >&2
    exit 1
fi

python3 - "$tmp" <<'PY'
import json
import sys

ALLOWED = {
    "MIT", "Apache-2.0", "ISC", "BSD-2-Clause", "BSD-3-Clause", "Zlib",
    "BSL-1.0", "Unicode-3.0", "CC0-1.0", "0BSD", "Unlicense", "OFL-1.1",
    "LicenseRef-UFL-1.0", "LLVM-exception",
}
REVIEW = {"MPL-2.0"}
COPYLEFT = {
    "GPL-2.0", "GPL-2.0-only", "GPL-2.0-or-later", "GPL-3.0",
    "GPL-3.0-only", "GPL-3.0-or-later", "AGPL-3.0", "AGPL-3.0-only",
    "AGPL-3.0-or-later", "LGPL-2.0", "LGPL-2.1", "LGPL-2.1-only",
    "LGPL-2.1-or-later", "LGPL-3.0", "SSPL-1.0",
}
OK, UNKNOWN, BAD = 0, 1, 2

data = json.load(open(sys.argv[1]))
byid = {p["id"]: p for p in data["packages"]}
nodes = {n["id"]: n for n in data["resolve"]["nodes"]}
members = [p for p in data["packages"] if p.get("source") is None]
member_ids = {p["id"] for p in members}


def tokenize(expr):
    expr = expr.replace("/", " OR ")
    return expr.replace("(", " ( ").replace(")", " ) ").split()


def atom_status(tokens, i):
    name = tokens[i]
    i += 1
    if i < len(tokens) and tokens[i] == "WITH":
        name = name + " WITH " + tokens[i + 1]
        i += 2
    if name in ALLOWED:
        return OK, i
    if name in REVIEW:
        return UNKNOWN, i
    if name in COPYLEFT:
        return BAD, i
    return UNKNOWN, i


def parse_or(tokens, i):
    status, i = parse_and(tokens, i)
    while i < len(tokens) and tokens[i] == "OR":
        right, i = parse_and(tokens, i + 1)
        status = min(status, right)
    return status, i


def parse_and(tokens, i):
    status, i = parse_factor(tokens, i)
    while i < len(tokens) and tokens[i] == "AND":
        right, i = parse_factor(tokens, i + 1)
        status = max(status, right)
    return status, i


def parse_factor(tokens, i):
    if tokens[i] == "(":
        status, i = parse_or(tokens, i + 1)
        if i < len(tokens) and tokens[i] == ")":
            i += 1
        return status, i
    return atom_status(tokens, i)


def classify(pkg):
    expr = pkg.get("license")
    if not expr:
        if pkg.get("license_file"):
            return BAD, "file:" + pkg["license_file"]
        return BAD, "UNKNOWN"
    try:
        tokens = tokenize(expr)
        status, end = parse_or(tokens, 0)
        if end != len(tokens):
            return UNKNOWN, expr
        return status, expr
    except (IndexError, KeyError):
        return UNKNOWN, expr


def reachable(root):
    seen, stack = set(), [root]
    while stack:
        pid = stack.pop()
        if pid in seen:
            continue
        seen.add(pid)
        node = nodes.get(pid)
        if node:
            stack.extend(d["pkg"] for d in node["deps"])
    return seen


print("direct dependencies")
for member in sorted(members, key=lambda p: p.get("name", "")):
    print("  " + member["name"])
    node = nodes.get(member["id"], {})
    for dep in sorted(node.get("deps", []), key=lambda d: d["name"]):
        pkg = byid[dep["pkg"]]
        if pkg["id"] in member_ids:
            print("    %-16s %-9s workspace path dependency" % (dep["name"], pkg["version"]))
            continue
        status, expr = classify(pkg)
        mark = {OK: "", UNKNOWN: " [review]", BAD: " [INCOMPATIBLE]"}[status]
        print("    %-16s %-9s %s%s" % (dep["name"], pkg["version"], expr, mark))

status_names = {OK: "ok", UNKNOWN: "review", BAD: "incompatible"}
reviews, bad = [], []
for member in sorted(members, key=lambda p: p.get("name", "")):
    for pid in reachable(member["id"]):
        if pid in member_ids:
            continue
        pkg = byid[pid]
        status, expr = classify(pkg)
        item = (pkg["name"], pkg["version"], expr, member["name"])
        if status == BAD:
            bad.append(item)
        elif status == UNKNOWN:
            reviews.append(item)

if reviews:
    print("\ntransitive licences for manual review")
    for name, version, expr, member in sorted(set(reviews)):
        print("  %-22s %-9s %-40s %s" % (name, version, expr, member))
if bad:
    print("\nincompatible licences", file=sys.stderr)
    for name, version, expr, member in sorted(set(bad)):
        print("  %-22s %-9s %-40s %s" % (name, version, expr, member), file=sys.stderr)
    print("Update the dependency or record a reviewed exception in docs/third-party.md.",
          file=sys.stderr)
    sys.exit(1)

count = len(byid) - len(members)
print("\nthird-party-licenses: ok (%d registry packages, %d review, 0 incompatible)"
      % (count, len(set(reviews))))
PY
