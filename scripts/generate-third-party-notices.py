#!/usr/bin/env python3
"""Generate the combined third-party licence file for a ForceCraft release.

The input is the locked Cargo dependency graph. For every resolved registry
package the generator reads the licence files shipped inside the crate package
and emits one deterministic document with an index, the unique licence texts
grouped by content hash, and the packages that use each text. The output must
stay free of timestamps, host paths and generated metadata so a rerun over an
unchanged lockfile is byte-identical.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
import textwrap
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
DEFAULT_OUTPUT = "THIRD-PARTY-LICENSES.txt"

# Basenames defined by the release gate. Font files in the embedded-font crate
# are included separately because some notices do not start with these words.
LICENCE_NAME = re.compile(
    r"^(?:LICENSE|COPYING|NOTICE|UNLICENSE|OFL|UFL)", re.IGNORECASE
)
FONT_CRATE = "epaint_default_fonts"
SKIP_DIRECTORIES = {".git", "target", "node_modules"}

# Canonical texts for crates that declare a licence but ship no licence file.
# The files and their provenance are documented in third-party/licence-texts/.
LICENCE_TEXT_DIR = REPO_ROOT / "third-party" / "licence-texts"
FALLBACK_LICENCES = {
    "MIT": "MIT.txt",
    "Apache-2.0": "Apache-2.0.txt",
    "Zlib": "Zlib.txt",
    "BSL-1.0": "BSL-1.0.txt",
    "CC0-1.0": "CC0-1.0.txt",
}
# A copyleft alternative is not relied on when the same expression offers a
# permissive option. The index still records the declared expression.
NOT_RELIED_ON_ALTERNATIVES = {"LGPL-2.1-or-later"}

# Phrases that only occur in the full upstream texts, not merely in a licence
# expression in the index. Keep these in sync with check-release-tarball.sh.
MARKERS = {
    "Apache-2.0": r"Apache License\s+Version 2\.0",
    "MIT": r"Permission is hereby granted, free of charge",
    "MPL-2.0": r"Mozilla Public License Version 2\.0",
    "OFL-1.1": r"SIL OPEN FONT LICENSE Version 1\.1",
    "UFL-1.0": r"UBUNTU FONT LICENCE Version 1\.0",
}


class NoticeError(Exception):
    """A release-blocking problem while collecting or checking notices."""


def run_cargo_metadata() -> dict:
    command = ["cargo", "metadata", "--format-version", "1", "--locked"]
    try:
        result = subprocess.run(
            command,
            cwd=REPO_ROOT,
            check=True,
            capture_output=True,
            text=True,
        )
    except FileNotFoundError as error:
        raise NoticeError("cargo not found; install the Rust toolchain") from error
    except subprocess.CalledProcessError as error:
        detail = (error.stderr or "").strip()
        if detail:
            print(detail, file=sys.stderr)
        raise NoticeError(
            "cargo metadata failed; is Cargo.lock current and the crate cache populated? "
            "try: cargo fetch --locked"
        ) from error
    try:
        return json.loads(result.stdout)
    except json.JSONDecodeError as error:
        raise NoticeError("cargo metadata did not return valid JSON") from error


def registry_packages(metadata: dict) -> list[dict]:
    packages = [
        package
        for package in metadata.get("packages") or []
        if (package.get("source") or "").startswith("registry+")
    ]
    if not packages:
        raise NoticeError("cargo metadata reported no registry packages")
    return sorted(
        packages,
        key=lambda package: (
            package.get("name", ""),
            package.get("version", ""),
            package.get("id", ""),
        ),
    )


def licence_files(package: dict) -> list[Path]:
    manifest = package.get("manifest_path")
    if not manifest:
        raise NoticeError(
            "package %s %s has no manifest path"
            % (package.get("name"), package.get("version"))
        )
    base = Path(manifest).parent
    if not base.is_dir():
        raise NoticeError(
            "source for %s %s is not in the local Cargo cache: %s; "
            "run cargo fetch --locked first"
            % (package.get("name"), package.get("version"), base)
        )

    found: set[Path] = set()
    for root, directories, filenames in os.walk(base):
        directories[:] = sorted(
            name for name in directories if name not in SKIP_DIRECTORIES
        )
        for filename in sorted(filenames):
            if LICENCE_NAME.match(filename):
                found.add(Path(root) / filename)

    # The embedded-font crate keeps its font notices in fonts/. Include every
    # text notice there, not only the names that match LICENCE_NAME.
    if package.get("name") == FONT_CRATE:
        fonts = base / "fonts"
        if fonts.is_dir():
            for entry in sorted(fonts.iterdir()):
                if entry.is_file() and entry.suffix.lower() == ".txt":
                    found.add(entry)

    return sorted(found, key=lambda path: path.relative_to(base).as_posix())


def normalise_text(path: Path) -> str:
    raw = path.read_bytes()
    text = raw.decode("utf-8", errors="replace")
    if text.startswith("\ufeff"):
        text = text[1:]
    text = text.replace("\r\n", "\n").replace("\r", "\n").strip("\n")
    return text + "\n" if text else ""


def expression_atoms(expression: str) -> list[str]:
    """Return the licence identifiers in an SPDX-style expression."""
    tokens = re.findall(
        r"\(|\)|AND|OR|WITH|[^\s()]+",
        expression.replace("/", " OR "),
    )
    atoms: list[str] = []
    index = 0
    while index < len(tokens):
        token = tokens[index]
        if token in {"AND", "OR", "WITH", "(", ")"}:
            index += 1
            continue
        atoms.append(token)
        # Skip "WITH <exception>" so the exception is not treated as a licence.
        if index + 1 < len(tokens) and tokens[index + 1] == "WITH":
            index += 3
        else:
            index += 1
    return list(dict.fromkeys(atoms))


def fallback_plan(expression: str) -> list[str]:
    """Return the identifiers whose canonical text a fallback needs.

    A disjunction contributes every permissive option except a copyleft
    alternative that the project does not rely on. A conjunction contributes
    every operand. An identifier without a mapped canonical text is a
    release-blocking gap rather than silently missing notice text.
    """
    atoms = expression_atoms(expression)
    if not atoms:
        raise NoticeError("cannot read licence expression: %r" % expression)

    disjunctive = (
        re.search(r"\bOR\b", expression.replace("/", " OR ")) is not None
        and re.search(r"\bAND\b", expression) is None
    )
    relied = [
        atom
        for atom in atoms
        if not (
            disjunctive
            and atom in NOT_RELIED_ON_ALTERNATIVES
            and len(atoms) > 1
        )
    ]

    missing = [atom for atom in relied if atom not in FALLBACK_LICENCES]
    if missing:
        raise NoticeError(
            "no shipped licence text or documented fallback for %s in %r; "
            "add a canonical text under third-party/licence-texts/"
            % (", ".join(missing), expression)
        )
    return relied


def read_fallback_text(identifier: str) -> tuple[str, str]:
    filename = FALLBACK_LICENCES[identifier]
    path = LICENCE_TEXT_DIR / filename
    if not path.is_file():
        raise NoticeError(
            "canonical fallback text is missing: %s (for %s)"
            % (path.relative_to(REPO_ROOT).as_posix(), identifier)
        )
    content = normalise_text(path)
    if not content:
        raise NoticeError("canonical fallback text is empty: %s" % filename)
    return filename, content


def validate_coverage(records: list[dict]) -> None:
    """Fail when a declared licence has no shipped text and no fallback."""
    gaps = [
        "%s %s: %s"
        % (record["name"], record["version"], record["licence"])
        for record in records
        if not record["has_text"]
    ]
    if gaps:
        raise NoticeError(
            "declared licences without a shipped text or documented fallback:\n  "
            + "\n  ".join(gaps)
        )


def collect(metadata: dict) -> tuple[list[dict], dict[str, dict]]:
    records = []
    texts: dict[str, dict] = {}
    coverage_gaps: list[str] = []

    for package in registry_packages(metadata):
        base = Path(package["manifest_path"]).parent
        name = package.get("name", "")
        version = package.get("version", "")
        licence = package.get("license") or "NOASSERTION"
        files = []
        hashes: set[str] = set()
        for path in licence_files(package):
            relative = path.relative_to(base).as_posix()
            content = normalise_text(path)
            digest = hashlib.sha256(content.encode("utf-8")).hexdigest()
            files.append((relative, digest if content else None))
            if not content:
                continue
            group = texts.setdefault(digest, {"content": content, "packages": set()})
            group["packages"].add((name, version))
            hashes.add(digest)

        fallback: list[str] = []
        if not hashes:
            try:
                fallback = fallback_plan(package.get("license") or "")
            except NoticeError as error:
                coverage_gaps.append("%s %s: %s" % (name, version, error))
            for identifier in fallback:
                try:
                    _filename, content = read_fallback_text(identifier)
                except NoticeError as error:
                    coverage_gaps.append("%s %s: %s" % (name, version, error))
                    continue
                digest = hashlib.sha256(content.encode("utf-8")).hexdigest()
                group = texts.setdefault(
                    digest,
                    {"content": content, "packages": set(), "fallbacks": set()},
                )
                group["packages"].add((name, version))
                group.setdefault("fallbacks", set()).add(identifier)
                hashes.add(digest)

        records.append(
            {
                "name": name,
                "version": version,
                "licence": licence,
                "files": files,
                "fallback": fallback,
                "hashes": hashes,
                "has_text": bool(hashes),
            }
        )

    if coverage_gaps:
        raise NoticeError(
            "declared licences without a shipped text or documented fallback:\n  "
            + "\n  ".join(coverage_gaps)
        )
    validate_coverage(records)
    if not texts:
        raise NoticeError("no licence texts were found in the registry packages")
    return records, texts


def fill_list(items: list[str], width: int = 78) -> str:
    return textwrap.fill(
        ", ".join(items),
        width=width,
        initial_indent="  ",
        subsequent_indent="  ",
    )


def render(records: list[dict], texts: dict[str, dict]) -> str:
    lines = [
        "ForceCraft third-party licence texts",
        "====================================",
        "",
        "ForceCraft is distributed under AGPL-3.0-only. The project licence is",
        "in LICENSE; the reviewable notice summary is in THIRD-PARTY-NOTICES.md,",
        "and the dependency inventory is in THIRD-PARTY.md.",
        "",
        "This file is generated from the locked Cargo dependency graph. Regenerate",
        "it from the repository root with:",
        "",
        "    python3 scripts/generate-third-party-notices.py \\",
        "        --output THIRD-PARTY-LICENSES.txt",
        "",
        "The index lists the resolved registry packages, their declared licence",
        "expressions and the licence files found in each crate package. When a",
        "package ships no licence file, the index names the canonical fallback",
        "text used instead. The licence texts follow, grouped by content hash, so",
        "identical texts appear once. This file deliberately contains no",
        "timestamps or host paths.",
        "",
        "Component and licence index",
        "---------------------------",
        "",
        "| Package | Version | Declared licence | Licence files |",
        "| --- | --- | --- | --- |",
    ]

    for record in records:
        parts = []
        if record["files"]:
            parts.append(
                ", ".join(
                    "`%s`" % relative for relative, _digest in record["files"]
                )
            )
        if record["fallback"]:
            parts.append(
                "canonical fallback: "
                + ", ".join("`%s`" % identifier for identifier in record["fallback"])
            )
        files = "; ".join(parts) if parts else "none shipped in the crate"
        lines.append(
            "| `%s` | %s | %s | %s |"
            % (
                record["name"],
                record["version"],
                record["licence"].replace("|", "\\|"),
                files.replace("|", "\\|"),
            )
        )

    lines.extend(
        [
            "",
            "Licence texts",
            "-------------",
            "",
            "Each entry is one unique text, identified by the SHA-256 digest of",
            "its normalised content, followed by the packages that ship it.",
            "",
        ]
    )

    for digest in sorted(texts):
        group = texts[digest]
        packages = sorted(group["packages"])
        lines.append("### sha256:%s" % digest)
        lines.append("")
        lines.append("Packages:")
        lines.append(fill_list(["%s %s" % item for item in packages]))
        fallbacks = sorted(group.get("fallbacks", ()))
        if fallbacks:
            lines.append("")
            lines.append("Canonical fallback for: %s" % ", ".join(fallbacks))
            lines.append(
                "Source: third-party/licence-texts/ (SPDX canonical text; "
                "no copyright holder attributed)."
            )
        lines.append("")
        lines.append("-" * 78)
        lines.append(group["content"].rstrip("\n"))
        lines.append("")

    return "\n".join(lines) + "\n"


def write_output(output: Path, content: str) -> None:
    directory = output.parent
    if directory and not directory.exists():
        directory.mkdir(parents=True, exist_ok=True)
    descriptor, temporary = tempfile.mkstemp(
        prefix=output.name + ".", suffix=".tmp", dir=str(directory or ".")
    )
    try:
        with os.fdopen(descriptor, "w", encoding="utf-8", newline="\n") as handle:
            handle.write(content)
        os.chmod(temporary, 0o644)
        os.replace(temporary, output)
    except BaseException:
        try:
            os.unlink(temporary)
        except FileNotFoundError:
            pass
        raise


def check_output(output: Path, records: list[dict], texts: dict[str, dict]) -> None:
    if not output.is_file():
        raise NoticeError("output is missing: %s" % output)
    data = output.read_bytes()
    if not data:
        raise NoticeError("output is empty: %s" % output)
    text = data.decode("utf-8", errors="replace")

    if "Component and licence index" not in text:
        raise NoticeError("output has no component and licence index")
    if "Licence texts" not in text:
        raise NoticeError("output has no licence text section")

    missing = [
        name
        for name, pattern in MARKERS.items()
        if not re.search(pattern, text, re.IGNORECASE)
    ]
    if missing:
        raise NoticeError(
            "output lacks required licence markers: %s" % ", ".join(missing)
        )

    print(
        "third-party-licenses-check: ok (%d packages, %d unique texts, %d bytes, "
        "markers: %s)"
        % (len(records), len(texts), len(data), ", ".join(MARKERS))
    )


def parse_args(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Generate a deterministic combined third-party licence file."
    )
    parser.add_argument(
        "--output",
        default=DEFAULT_OUTPUT,
        help="write the combined notices to PATH (default: %(default)s)",
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="generate the output and fail when a declared licence has no "
        "shipped text or documented fallback, when the output is empty, or "
        "when it lacks the required Apache, MIT, MPL, OFL and UFL markers",
    )
    return parser.parse_args(argv)


def main(argv: list[str]) -> int:
    args = parse_args(argv)
    output = Path(args.output)
    try:
        metadata = run_cargo_metadata()
        records, texts = collect(metadata)
        content = render(records, texts)
        write_output(output, content)
        if args.check:
            check_output(output, records, texts)
        else:
            print(
                "third-party-licenses: wrote %s (%d packages, %d unique texts)"
                % (output, len(records), len(texts))
            )
    except NoticeError as error:
        print("third-party-licenses: %s" % error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
