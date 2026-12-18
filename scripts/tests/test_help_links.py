"""Offline regression coverage for the docs references shipped in front ends."""

import importlib.util
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("help_links", ROOT / "scripts/check-help-links.py")
mod = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(mod)


class HelpLinks(unittest.TestCase):
    def test_shipped_links(self):
        references = list(mod.source_links(ROOT))
        self.assertGreater(len(references), 10)
        self.assertEqual(mod.check(ROOT, references), [])

    def test_missing_page_and_heading(self):
        failures = mod.check(ROOT, [
            ("message", "docs/no-such-help-page.md"),
            ("help", "docs/web.md#no-such-heading"),
            ("template", "docs/web.md#open-in-solidcraft"),
        ])
        self.assertEqual(len(failures), 2)
        self.assertIn("page does not exist", failures[1])
        self.assertIn("heading does not exist", failures[0])

    def test_heading_slugs(self):
        self.assertEqual(mod.anchors(
            '# Provided as is, and your files\n## `Open` in SolidCraft!\n'
            '## Repeat\n## Repeat\n```md\n# Not a heading\n```\n'
            'Setext heading\n---\n'
        ), {'provided-as-is-and-your-files', 'open-in-solidcraft',
            'repeat', 'repeat-1', 'setext-heading'})

    def test_paths_in_urls_and_binary_strings(self):
        self.assertEqual(mod.links(
            'https://github.com/dutchman-cad/dutchman/blob/main/docs/web.md#open-in-solidcraft'
            '\x00see docs/report-anon.md).'
        ), {'docs/web.md#open-in-solidcraft', 'docs/report-anon.md'})

    def test_binary_strings_check_only_this_repository(self):
        self.assertEqual(mod.binary_links(
            'https://github.com/dutchman-cad/dutchman/blob/main/docs/web.md#open-in-solidcraft'
            '\x00see docs/formats/iges.md and docs/render-jobs.md.'
        ), {'docs/web.md#open-in-solidcraft'})
