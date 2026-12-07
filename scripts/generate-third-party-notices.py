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


def collect(metadata: dict) -> tuple[list[dict], dict[str, dict]]:
    records = []
    texts: dict[str, dict] = {}

    for package in registry_packages(metadata):
        base = Path(package["manifest_path"]).parent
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
            group["packages"].add(
                (package.get("name", ""), package.get("version", ""))
            )
            hashes.add(digest)

        records.append(
            {
                "name": package.get("name", ""),
                "version": package.get("version", ""),
                "licence": package.get("license") or "NOASSERTION",
                "files": files,
                "hashes": hashes,
            }
        )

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
        "expressions and the licence files found in each crate package. The",
        "licence texts follow, grouped by content hash, so identical texts appear",
        "once. This file deliberately contains no timestamps or host paths.",
        "",
        "Component and licence index",
        "---------------------------",
        "",
        "| Package | Version | Declared licence | Licence files |",
        "| --- | --- | --- | --- |",
    ]

    for record in records:
        if record["files"]:
            files = ", ".join(
                "`%s`" % relative for relative, _digest in record["files"]
            )
        else:
            files = "none shipped in the crate"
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
        help="generate the output and fail when it is empty or lacks the "
        "required Apache, MIT, MPL, OFL and UFL markers",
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
