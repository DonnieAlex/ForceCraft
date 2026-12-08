#!/usr/bin/env python3
"""Targeted tests for the third-party notice generator.

The tests exercise licence-expression parsing, the documented fallback policy
and the coverage check that blocks a declared licence without a shipped text or
a canonical fallback. They use only temporary package directories and the
canonical texts in the repository; no registry, network or Cargo build is
involved.
"""

from __future__ import annotations

import importlib.util
import sys
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent.parent
SCRIPT = REPO_ROOT / "scripts" / "generate-third-party-notices.py"

spec = importlib.util.spec_from_file_location("notice_generator", SCRIPT)
notices = importlib.util.module_from_spec(spec)
assert spec.loader is not None
spec.loader.exec_module(notices)


def package_metadata(directory: Path, name: str, version: str, licence: str) -> dict:
    manifest = directory / name / "Cargo.toml"
    manifest.parent.mkdir(parents=True)
    manifest.write_text(
        '[package]\nname = "%s"\nversion = "%s"\n' % (name, version),
        encoding="utf-8",
    )
    return {
        "packages": [
            {
                "name": name,
                "version": version,
                "source": "registry+https://example.invalid/index",
                "manifest_path": str(manifest),
                "license": licence,
            }
        ]
    }


class ExpressionTests(unittest.TestCase):
    def test_slash_form_is_a_disjunction(self):
        self.assertEqual(
            notices.expression_atoms("MIT/Apache-2.0"),
            ["MIT", "Apache-2.0"],
        )

    def test_exception_is_not_a_licence_identifier(self):
        self.assertEqual(
            notices.expression_atoms("Apache-2.0 WITH LLVM-exception"),
            ["Apache-2.0"],
        )

    def test_disjunction_keeps_every_permissive_option(self):
        self.assertEqual(
            notices.fallback_plan("MIT OR Apache-2.0"),
            ["MIT", "Apache-2.0"],
        )

    def test_unused_copyleft_alternative_is_skipped(self):
        self.assertEqual(
            notices.fallback_plan(
                "MIT OR Apache-2.0 OR LGPL-2.1-or-later"
            ),
            ["MIT", "Apache-2.0"],
        )

    def test_conjunction_requires_every_operand(self):
        self.assertEqual(
            notices.fallback_plan("MIT AND Apache-2.0"),
            ["MIT", "Apache-2.0"],
        )

    def test_unknown_identifier_is_a_gap(self):
        with self.assertRaises(notices.NoticeError):
            notices.fallback_plan("MIT OR LicenseRef-Not-Documented-1.0")

    def test_empty_expression_is_a_gap(self):
        with self.assertRaises(notices.NoticeError):
            notices.fallback_plan("")


class FallbackFileTests(unittest.TestCase):
    def test_every_mapping_has_a_non_empty_text(self):
        for identifier, filename in notices.FALLBACK_LICENCES.items():
            with self.subTest(identifier=identifier):
                path = notices.LICENCE_TEXT_DIR / filename
                self.assertTrue(path.is_file(), path)
                self.assertTrue(notices.normalise_text(path).strip(), path)


class CoverageTests(unittest.TestCase):
    def test_validate_coverage_rejects_an_untexted_record(self):
        with self.assertRaises(notices.NoticeError):
            notices.validate_coverage(
                [
                    {
                        "name": "gap",
                        "version": "1.0.0",
                        "licence": "MIT",
                        "has_text": False,
                    }
                ]
            )

    def test_validate_coverage_accepts_a_texted_record(self):
        notices.validate_coverage(
            [
                {
                    "name": "covered",
                    "version": "1.0.0",
                    "licence": "MIT",
                    "has_text": True,
                }
            ]
        )

    def test_collect_uses_the_canonical_fallback(self):
        with tempfile.TemporaryDirectory() as temporary:
            metadata = package_metadata(
                Path(temporary), "no-files", "1.0.0", "MIT OR Apache-2.0"
            )
            records, texts = notices.collect(metadata)

        self.assertEqual(records[0]["fallback"], ["MIT", "Apache-2.0"])
        self.assertFalse(records[0]["files"])
        self.assertTrue(records[0]["has_text"])
        fallback_ids = set()
        for group in texts.values():
            fallback_ids.update(group.get("fallbacks", ()))
        self.assertEqual(fallback_ids, {"MIT", "Apache-2.0"})

    def test_collect_rejects_an_undocumented_expression(self):
        with tempfile.TemporaryDirectory() as temporary:
            metadata = package_metadata(
                Path(temporary), "gap", "1.0.0", "LicenseRef-Not-Documented-1.0"
            )
            with self.assertRaises(notices.NoticeError):
                notices.collect(metadata)


if __name__ == "__main__":
    unittest.main(verbosity=2)
