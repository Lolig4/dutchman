"""Synthetic release-note policy examples."""
import importlib.util
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("check_release_notes", ROOT / "scripts/check-release-notes.py")
notes = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(notes)


class ReleaseNoteCheck(unittest.TestCase):
    def errors(self, body):
        return [message for _, message in notes.check(body)]

    def test_seven_bold_highlights_with_wrapping_pass(self):
        text = "## Breaking changes\n\nNone.\n\n## What's new\n\n"
        text += "- **Clearer reports.** Colors, shapes,\n  and layers stay visible.\n" * 7
        text += "\n## Fixed\n\n- Plain bullets work here.\n"
        self.assertEqual(notes.check(text), [])

    def test_eighth_bullet_fails(self):
        self.assertIn("keep What's new to at most 7 bullets", self.errors(
            "## What's new\n" + "- **Reports.** Clearer.\n" * 8))

    def test_each_list_marker_requires_bold_lead(self):
        for marker in ("-", "*", "+", "1.", "2)"):
            with self.subTest(marker=marker):
                self.assertTrue(self.errors(f"## What's new\n{marker} Plain **later bold**.\n"))
                self.assertFalse(self.errors(f"## What's new\n{marker} **Clearer reports.** Details.\n"))

    def test_missing_and_duplicate_sections_fail(self):
        self.assertTrue(self.errors("Intro only."))
        self.assertTrue(self.errors("## What's new\n## What's new\n"))

    def test_breaking_changes_must_come_first(self):
        self.assertIn("put Breaking changes before What's new", self.errors(
            "## What's new\n## Breaking changes\n"))

    def test_shared_prose_rules(self):
        self.assertIn("use US spelling", self.errors("## What's new\n- **Colours.** More.\n"))
        self.assertIn("add a serial comma before the final and/or", self.errors(
            "## What's new\n- **Shapes.** Circles, squares\n  and triangles.\n"))

    def test_fragment_paths_and_names_fail(self):
        for reference in ("changelog.d/internal-name.md", "`internal-name.md`"):
            self.assertTrue(notes.check("## What's new\n- **Reports.** " + reference,
                                        ["internal-name.md"]))
        self.assertFalse(notes.check("## What's new\n- **Reports.** See docs/guide.md.",
                                     ["internal-name.md"]))

    def test_fenced_examples_do_not_count_as_highlights(self):
        self.assertFalse(self.errors("## What's new\n```md\n- Example\n```\n"))
