"""Check the nextest report script against synthetic JUnit files."""
import contextlib
import importlib.util
import io
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("ci_test_report", ROOT / "scripts/ci-test-report.py")
report = importlib.util.module_from_spec(spec)
spec.loader.exec_module(report)


def junit(*cases):
    return '<?xml version="1.0"?><testsuites><testsuite name="core">' + "".join(cases) + "</testsuite></testsuites>"


PASS = '<testcase name="m::tests::ok" classname="core"/>'
FLAKY = '<testcase name="m::tests::flaky" classname="core"><flakyFailure message="x"/></testcase>'
RERUN = '<testcase name="m::tests::rerun" classname="core"><rerunFailure message="x"/></testcase>'
FAIL = '<testcase name="m::tests::bad" classname="core"><failure message="x"/><rerunFailure message="x"/></testcase>'


class ReportTests(unittest.TestCase):
    def run_report(self, xml, event="pull_request", known="", nextest="0", doc="0"):
        with tempfile.TemporaryDirectory() as d:
            d = Path(d)
            junit_path = d / "junit.xml"
            if xml is not None:
                junit_path.write_text(xml)
            known_path = d / "known.txt"
            known_path.write_text(known)
            summary, flaky = d / "summary.md", d / "flaky.txt"
            code = report.report(junit_path, known_path, event, nextest, doc, str(summary), flaky)
            return (
                code,
                summary.read_text() if summary.exists() else "",
                flaky.read_text() if flaky.exists() else None,
            )

    def test_all_pass(self):
        code, summary, flaky = self.run_report(junit(PASS))
        self.assertEqual(code, 0)
        self.assertIn("All tests passed", summary)
        self.assertIsNone(flaky)

    def test_flaky_passes_and_is_listed(self):
        code, summary, flaky = self.run_report(junit(PASS, FLAKY, RERUN))
        self.assertEqual(code, 0)
        self.assertIn("Flaky (passed on retry)", summary)
        self.assertEqual(flaky, "core m::tests::flaky\ncore m::tests::rerun\n")

    def test_real_failure_fails(self):
        code, summary, _ = self.run_report(junit(PASS, FAIL), nextest="100")
        self.assertEqual(code, 1)
        self.assertIn("m::tests::bad", summary)

    def test_known_failure_allowed_in_merge_group(self):
        known = "# reason\ncore::m::tests::bad\n"
        code, summary, _ = self.run_report(junit(PASS, FAIL), "merge_group", known, nextest="100")
        self.assertEqual(code, 0)
        self.assertIn("Known failing (allowed)", summary)

    def test_known_failure_fails_in_pull_request(self):
        known = "core::m::tests::bad\n"
        code, _, _ = self.run_report(junit(PASS, FAIL), "pull_request", known, nextest="100")
        self.assertEqual(code, 1)

    def test_unlisted_failure_fails_in_merge_group(self):
        code, _, _ = self.run_report(junit(FAIL), "merge_group", "core::other\n", nextest="100")
        self.assertEqual(code, 1)

    def test_missing_junit_fails(self):
        code, summary, _ = self.run_report(None, nextest="101")
        self.assertEqual(code, 1)
        self.assertIn("did not run", summary)

    def test_nextest_failure_without_listed_test_fails(self):
        code, _, _ = self.run_report(junit(PASS), nextest="1")
        self.assertEqual(code, 1)

    def test_doc_test_failure_fails(self):
        code, _, _ = self.run_report(junit(PASS), doc="101")
        self.assertEqual(code, 1)

    def test_bad_xml_fails(self):
        code, _, _ = self.run_report("<testsuites>")
        self.assertEqual(code, 1)

    def test_the_reason_reaches_the_step_log_too(self):
        log = io.StringIO()
        with contextlib.redirect_stdout(log):
            code, summary, _ = self.run_report(None)
        self.assertEqual(code, 1)
        self.assertIn("No test report at", log.getvalue())
        self.assertEqual(log.getvalue(), summary)

    def test_every_reader_uses_the_checkout_report(self):
        # nextest ignores CARGO_TARGET_DIR for its report, so a path built from it is never there.
        self.assertEqual(report.JUNIT.relative_to(report.ROOT).as_posix(), "target/nextest/ci/junit.xml")
        workflow = (report.ROOT / ".github/workflows/ci.yml").read_text()
        uses = [line for line in workflow.splitlines() if "junit.xml" in line]
        self.assertTrue(uses)
        for line in uses:
            self.assertNotIn("CARGO_TARGET_DIR", line)


    def test_every_reader_uses_the_checkout_report(self):
        # nextest ignores CARGO_TARGET_DIR for its report, so a path built from it is never there.
        self.assertEqual(report.JUNIT.relative_to(report.ROOT).as_posix(), "target/nextest/ci/junit.xml")
        workflow = (report.ROOT / ".github/workflows/ci.yml").read_text()
        uses = [line for line in workflow.splitlines() if "junit.xml" in line]
        self.assertTrue(uses)
        for line in uses:
            self.assertNotIn("CARGO_TARGET_DIR", line)


if __name__ == "__main__":
    unittest.main()
