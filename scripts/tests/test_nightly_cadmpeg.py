"""Check the nightly's cadmpeg fallback decisions."""

import importlib.util
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("nightly_cadmpeg", ROOT / "scripts/nightly-cadmpeg.py")
NIGHTLY = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(NIGHTLY)

SELECT = "error: failed to select a version for `cadmpeg-ir`."


class Decide(unittest.TestCase):
    def test_passing_probe_uses_main(self):
        self.assertEqual(NIGHTLY.decide(0, "warning: x"), {"mode": "main", "error": ""})

    def test_failing_probe_falls_back_with_first_error(self):
        log = f"Updating git repository\n{SELECT}\n    required by package\nerror: later\n"
        self.assertEqual(NIGHTLY.decide(101, log), {"mode": "pinned", "error": SELECT})

    def test_compiler_error_code_counts(self):
        log = "Compiling a\nerror[E0432]: unresolved import `x`\n --> src/lib.rs\n"
        self.assertEqual(NIGHTLY.first_error(log), "error[E0432]: unresolved import `x`")

    def test_falls_back_to_any_error_mention_then_last_line(self):
        self.assertEqual(NIGHTLY.first_error("ok\nlinker Error here\n"), "linker Error here")
        self.assertEqual(NIGHTLY.first_error("a\nb\n"), "b")
        self.assertEqual(NIGHTLY.first_error(""), "no output from the build check")

    def test_colored_cargo_error_wins_over_thiserror_download(self):
        log = ("\x1b[1m\x1b[92m  Downloaded\x1b[0m thiserror v2.0.21\n"
               "\x1b[1m\x1b[91merror\x1b[0m: failed to select a version for `cadmpeg-ir`.\n")
        self.assertEqual(NIGHTLY.decide(101, log), {"mode": "pinned", "error": SELECT})

    def test_colored_compiler_error(self):
        self.assertEqual(NIGHTLY.first_error("\x1b[31merror[E0432]\x1b[0m: missing import"),
                         "error[E0432]: missing import")

    def test_long_error_is_cut(self):
        self.assertEqual(len(NIGHTLY.first_error("error: " + "x" * 1000)), NIGHTLY.MAX_ERROR)


class Pinned(unittest.TestCase):
    def test_reads_rev(self):
        toml = 'cadmpeg-ir = { git = "https://github.com/cadmpeg/cadmpeg", rev = "abc123" }\n'
        self.assertEqual(NIGHTLY.pinned_rev(toml), "abc123")

    def test_missing_pin_is_an_error(self):
        with self.assertRaises(ValueError):
            NIGHTLY.pinned_rev("[workspace]\n")


class Notes(unittest.TestCase):
    def test_notes_say_that_fewer_steps_rebuild(self):
        for mode in ("main", "pinned"):
            text = NIGHTLY.notes(mode, "d" * 40, "c" * 40, "abc1234", "2026-11-29", "")
            self.assertIn("fewer shape steps than Dutchman 0.6.2", text)

    def test_main_notes_name_cadmpeg_main(self):
        text = NIGHTLY.notes("main", "d" * 40, "c" * 40, "p" * 7, "2026-11-29", "")
        self.assertIn("cadmpeg main @ " + "c" * 40, text)
        self.assertIn("d" * 40, text)
        self.assertNotIn("First error", text)

    def test_pinned_notes_say_which_cadmpeg_and_why(self):
        text = NIGHTLY.notes("pinned", "d" * 40, "c" * 40, "abc1234", "2026-11-29", SELECT)
        self.assertIn("cadmpeg @ abc1234", text)
        self.assertIn("cadmpeg main doesn't build with Dutchman main yet", text)
        self.assertIn(SELECT, text)
        # The next run compares both main commits against these notes.
        self.assertIn("d" * 40, text)
        self.assertIn("c" * 40, text)


class Issue(unittest.TestCase):
    def test_actions(self):
        cases = [
            (("success", "true", "main", "success"), "close"),
            (("success", "true", "pinned", "success"), "open"),
            (("success", "true", "main", "failure"), "open"),
            (("success", "true", "pinned", "skipped"), "open"),
            (("success", "true", "", "cancelled"), "open"),
            (("failure", "", "", "skipped"), "open"),
            (("success", "false", "", "skipped"), "none"),
        ]
        for args, want in cases:
            with self.subTest(args=args):
                self.assertEqual(NIGHTLY.issue(*args), want)

    def test_workflow_passes_publication_result_to_body(self):
        workflow = (ROOT / ".github/workflows/nightly.yml").read_text()
        self.assertIn('issue-body "$action" "$MODE" "$RUN_URL" "$CADMPEG_ERROR" "$PUBLISH_RESULT"',
                      workflow)

    def test_bodies(self):
        url = "https://github.com/o/r/actions/runs/1"
        self.assertIn(url, NIGHTLY.issue_body("close", "main", url, "", "success"))
        pinned = NIGHTLY.issue_body("open", "pinned", url, SELECT, "success")
        self.assertIn(SELECT, pinned)
        self.assertIn("pins", pinned)
        self.assertIn("No nightly could be published", NIGHTLY.issue_body("open", "main", url, "", "failure"))

    def test_failed_pinned_publication_does_not_claim_a_build_was_published(self):
        for result in ("failure", "skipped", "cancelled"):
            with self.subTest(result=result):
                body = NIGHTLY.issue_body("open", "pinned", "https://example.test/run", SELECT, result)
                self.assertIn("No nightly could be published", body)
                self.assertIn("failed the compatibility probe", body)
                self.assertIn(SELECT, body)
                self.assertNotIn("The nightly was built", body)


if __name__ == "__main__":
    unittest.main()
