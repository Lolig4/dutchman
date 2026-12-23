"""The daily check of public designs: what counts as a regression, with made-up results."""
import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/public-regressions.py"
SPEC = importlib.util.spec_from_file_location("public_regressions", SCRIPT)
check = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(check)
WINDOW_SPEC = importlib.util.spec_from_file_location("release_window", ROOT / "scripts/tests/test_release_window.py")
window = importlib.util.module_from_spec(WINDOW_SPEC)
WINDOW_SPEC.loader.exec_module(window)

GB = 1024 * 1024  # in the kB the results use


def row(path="cad/part.f3d", source="owner/designs", status="converted", **fields):
    result = {"source": source, "path": path, "status": status, "wall_s": 30.0, "peak_rss_kb": GB,
              "solids": 2, "parts": 0, "history_rebuilt": 5}
    if status != "converted":
        result.update(solids=None, parts=None, history_rebuilt=None,
                      error={"message": "a number in the file is not finite"})
    result.update(fields)
    return result


class Case(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def write(self, name, content):
        path = self.folder / name
        path.write_text(content if isinstance(content, str) else json.dumps(content))
        return str(path)

    def run_check(self, before, after, *extra, accepted=None, plan=None):
        """(exit code, stdout lines, stderr) of the script's main."""
        args = ["--after", self.write("after.json", after if isinstance(after, str) else {"files": after})]
        if before is not None:
            args += ["--before", self.write("before.json",
                                            before if isinstance(before, str) else {"files": before})]
        if accepted is not None:
            args += ["--accepted", self.write("accepted.txt", accepted)]
        if plan is not None:
            args += ["--plan", self.write("plan.json", {"chunks": [{"files": plan}]})]
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = check.main([*args, *extra])
        return code, out.getvalue().splitlines(), err.getvalue()

    def assert_regressed(self, before, after, *words, extra=()):
        code, lines, _ = self.run_check([before], [after], *extra)
        self.assertEqual(code, 1, lines)
        self.assertEqual(len(lines), 2, lines)
        for word in ("REGRESSED", before["source"], before["path"], *words):
            self.assertIn(word, lines[0])

    def assert_passes(self, before, after, *extra):
        code, lines, _ = self.run_check([before], [after], *extra)
        self.assertEqual(code, 0, lines)
        return lines


class RuleTests(Case):
    def test_same_results_pass_without_a_line(self):
        self.assertEqual(self.assert_passes(row(), row()), ["1 planned = 1 gave a file + 0 failed + 0 timed out + 0 needs memory + 0 not tried; "
                          "1 compared, 0 regressed"])

    def test_no_file_now(self):
        self.assert_regressed(row(), row(status="failed"), "gives no file",
                              "now: a number in the file is not finite")
        self.assert_regressed(row(), row(status="needs_memory", error={"message": "needs about 20 GB"}),
                              "more memory than the runner has", "now: needs about 20 GB")

    def test_a_timeout(self):
        self.assert_regressed(row(), row(status="timeout", wall_s=900.0, error={"message": "timed out"}),
                              "ran out of time", "now: timed out")
        self.assert_passes(row(status="timeout"), row(status="timeout"))

    def test_an_error_stays_on_one_line_and_is_cut(self):
        _, lines, _ = self.run_check([row()], [row(status="failed", error={"message": "a\n::error::b" + "x" * 900})])
        self.assertEqual(len(lines), 2)
        self.assertLess(len(lines[0]), 500)
        self.assert_regressed(row(), row(status="failed", error=None), "now: no message")

    def test_an_empty_file_now(self):
        empty = row(solids=0, parts=0)
        self.assert_regressed(row(), empty, "no solids and no parts")
        # Earlier results that hold no counts still mean the design gave something.
        self.assert_regressed(row(solids=None, parts=None), empty, "no solids and no parts")
        # A design of sketches only was as empty before; surfaces only is a part without a solid.
        self.assert_passes(empty, empty)
        self.assert_passes(row(), row(solids=0, parts=1))

    def test_a_file_that_cannot_be_read_now(self):
        unread = row(solids=None, parts=None)
        self.assert_regressed(row(), unread, "wrote a file that can't be read")
        self.assert_regressed(row(solids=0, parts=0), unread, "can't be read")
        self.assert_passes(unread, unread)
        self.assert_passes(unread, row())

    def test_fewer_solids_or_parts_are_named_and_pass(self):
        for extra in ((), ("--fail-on-lost-steps",)):
            lines = self.assert_passes(row(solids=10, parts=10), row(solids=1, parts=1), *extra)
            self.assertRegex(lines[0], r"^note .*solids 10 -> 1; parts 10 -> 1")
        self.assertIn("solids 2 -> 0", self.assert_passes(row(), row(solids=0, parts=1))[0])
        self.assertEqual(len(self.assert_passes(row(), row(solids=3, parts=1))), 1)
        _, lines, _ = self.run_check([row()], [row(solids=1)],
                                     accepted="owner/designs/cad/part.f3d | merged | 2026-12-21")
        self.assertFalse(any(line.startswith("unused") for line in lines), lines)

    def test_memory_that_was_not_measured_is_named(self):
        lines = self.assert_passes(row(), row(peak_rss_kb=None))
        self.assertRegex(lines[0], r"^note .*peak memory was not measured, was 1.0 GB")

    def test_memory(self):
        self.assert_regressed(row(peak_rss_kb=2 * GB), row(peak_rss_kb=3 * GB + 1), "memory 2.0 GB -> 3.0 GB")
        self.assert_passes(row(peak_rss_kb=2 * GB), row(peak_rss_kb=3 * GB))  # exactly 1.5 times
        self.assert_passes(row(peak_rss_kb=GB), row(peak_rss_kb=2 * GB))  # exactly 2 GB
        self.assert_regressed(row(peak_rss_kb=GB), row(peak_rss_kb=2 * GB + 1), "memory")
        self.assert_passes(row(peak_rss_kb=None), row(peak_rss_kb=9 * GB))

    def test_time(self):
        self.assert_regressed(row(wall_s=40.0), row(wall_s=81.0), "time 40 s -> 81 s")
        self.assert_passes(row(wall_s=40.0), row(wall_s=80.0))
        self.assert_passes(row(wall_s=5.0), row(wall_s=60.0))
        self.assert_regressed(row(wall_s=0.0), row(wall_s=61.0), "time")
        self.assert_passes(row(wall_s=None), row(wall_s=500.0))

    def test_several_changes_share_the_line(self):
        self.assert_regressed(row(), row(wall_s=100.0, peak_rss_kb=4 * GB), "memory", "; time")

    def test_lost_steps_are_listed_and_fail_only_when_asked(self):
        lines = self.assert_passes(row(), row(history_rebuilt=3))
        self.assertRegex(lines[0], r"^note .*rebuilt steps 5 -> 3")
        self.assert_regressed(row(), row(history_rebuilt=3), "rebuilt steps 5 -> 3",
                              extra=["--fail-on-lost-steps"])
        self.assert_regressed(row(), row(history_rebuilt=None), "5 -> 0", extra=["--fail-on-lost-steps"])
        self.assert_passes(row(), row(history_rebuilt=6), "--fail-on-lost-steps")

    def test_better_results_pass(self):
        lines = self.assert_passes(row(status="failed"), row())
        self.assertIn("gave no file, now gives a file", lines[0])


class MissingDesignTests(Case):
    def test_new_and_removed_designs_are_listed_and_pass(self):
        code, lines, _ = self.run_check([row(), row("old.f3d")], [row(), row("new.f3d", status="failed")])
        self.assertEqual(code, 0)
        self.assertRegex(lines[0], r"^note .*new\.f3d  new here; gives no file  now: a number")
        self.assertRegex(lines[1], r"^note .*old\.f3d  no longer converted here")

    def test_a_planned_design_without_a_result_fails(self):
        code, lines, _ = self.run_check([row(), row("lost.f3d")], [row()], plan=[row(), row("lost.f3d")])
        self.assertEqual(code, 1)
        self.assertRegex(lines[0], r"^REGRESSED .*lost\.f3d  was not tried: its job left no result")

    def test_a_design_that_was_not_tried_fails(self):
        for after in (row(status="failed", not_run=True, error={"message": "could not fetch the file"}),
                      row(status="skipped", error={"message": "chunk time budget used up"})):
            self.assert_regressed(row(), after, "was not tried", after["error"]["message"])

    def test_first_run(self):
        code, lines, _ = self.run_check(None, [row(status="failed")])
        self.assertEqual((code, lines), (0, ["1 planned = 0 gave a file + 1 failed + 0 timed out + 0 needs memory + "
                                          "0 not tried; no earlier results to compare with, 0 regressed"]))
        self.assertEqual(self.run_check(None, [row(status="skipped")])[0], 1)
        self.assertEqual(self.run_check(None, [], plan=[row()])[0], 1)


class TotalTests(Case):
    def test_every_planned_design_is_counted_once(self):
        rows = [row("a.f3d"), row("b.f3d", status="failed"), row("c.f3d", status="timeout"),
                row("d.f3d", status="needs_memory"), row("e.f3d", status="skipped"),
                row("f.f3d", status="failed", not_run=True)]
        _, lines, _ = self.run_check(rows, rows, plan=[*rows, row("g.f3d")])
        self.assertEqual(lines[-1].split(";")[0],
                         "7 planned = 1 gave a file + 1 failed + 1 timed out + 1 needs memory + 3 not tried")
        # The two that were not tried are not compared.
        self.assertIn("; 4 compared, ", lines[-1])

    def test_counts_that_do_not_add_up_are_refused(self):
        for after, plan in (([row(), row("extra.f3d")], [row()]), ([row(status="odd")], None)):
            code, lines, err = self.run_check(None, after, plan=plan)
            self.assertEqual((code, lines), (2, []))
            self.assertIn("don't add up", err)


class AcceptedTests(Case):
    LINE = "owner/designs/cad/part.f3d | refused on purpose | 2026-12-21\n"

    def test_an_accepted_change_passes(self):
        code, lines, _ = self.run_check([row()], [row(status="failed")], accepted="# why\n\n" + self.LINE)
        self.assertEqual(code, 0)
        self.assertRegex(lines[0], r"^accepted .*gives no file.*accepted 2026-12-21: refused on purpose")
        self.assertNotIn("unused", "".join(lines))

    def test_only_the_named_design_is_accepted(self):
        after = [row(status="failed"), row("b.f3d", status="failed")]
        code, lines, _ = self.run_check([row(), row("b.f3d")], after, accepted=self.LINE)
        self.assertEqual(code, 1)
        self.assertRegex(lines[0], r"^REGRESSED .*b\.f3d")

    def test_a_line_that_matches_nothing_is_reported(self):
        for before in (row(), row(status="failed")):
            code, lines, _ = self.run_check([before], [row()], accepted=self.LINE)
            self.assertEqual(code, 0)
            self.assertTrue(any(l.startswith("unused  owner/designs/cad/part.f3d") for l in lines), lines)

    def test_an_accepted_line_for_lost_steps_is_used(self):
        _, lines, _ = self.run_check([row()], [row(history_rebuilt=1)], accepted=self.LINE)
        self.assertFalse(any(l.startswith("unused") for l in lines))

    def test_a_name_may_hold_the_separator(self):
        code, _, _ = self.run_check([row("a | b.f3d")], [row("a | b.f3d", status="failed")],
                                    accepted="owner/designs/a | b.f3d | known | 2026-12-21")
        self.assertEqual(code, 0)

    def test_a_line_without_a_reason_or_date_is_refused(self):
        for line in ("owner/designs/x.f3d", "owner/designs/x.f3d | | 2026-12-21",
                     "owner/designs/x.f3d | why | soon", self.LINE + self.LINE):
            code, _, err = self.run_check([row()], [row()], accepted=line)
            self.assertEqual(code, 2, line)
            self.assertIn("accepted.txt:", err)

    def test_the_repository_file_reads(self):
        check.read_accepted(ROOT / "corpus/accepted-regressions.txt")


class BadInputTests(Case):
    def test_broken_results_say_so(self):
        good = [row()]
        for broken in ('{"files": [', "", "[]", '{"files": 3}', '{"files": [3]}', '{"files": [{"source": "a"}]}',
                       '{"files": [{"source": "a", "path": "b"}]}', json.dumps({"files": good + good})):
            for before, after in ((broken, good), (good, broken)):
                code, lines, err = self.run_check(before, after)
                self.assertEqual((code, lines), (2, []), broken)
                self.assertIn("Could not compare", err)

    def test_missing_file_and_no_designs(self):
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(check.main(["--after", str(self.folder / "none.json")]), 2)
        self.assertEqual(self.run_check(None, [])[0], 2)

    def test_odd_numbers_are_not_compared(self):
        for odd in ("12", True, float("nan"), float("inf"), [1]):
            self.assert_passes(row(), row(wall_s=odd, peak_rss_kb=odd, solids=odd))


class ReportTests(Case):
    def test_issue_and_report(self):
        issue, report = self.folder / "issue.md", self.folder / "report.md"
        extra = ["--issue", str(issue), "--report", str(report), "--run-url", "https://example/run"]
        self.run_check([row()], [row()], *extra)
        self.assertFalse(issue.exists())
        after = [row(status="failed", error={"message": "```\n@someone"}), row("new.f3d")]
        self.run_check([row()], after, *extra)
        text = issue.read_text()
        self.assertIn("https://example/run", text)
        self.assertNotIn("new.f3d", text)
        self.assertEqual(text.count("```"), 2)  # nothing in an error closes the block
        self.assertIn("new.f3d", report.read_text())

    def test_a_long_list_fits_an_issue(self):
        text = check.issue_text(["x" * 700] * 500, "", "accepted.txt")
        self.assertLess(len(text), 65536)
        self.assertIn("420 more", text)


class WorkflowTests(unittest.TestCase):
    TEXT = (ROOT / ".github/workflows/public-regressions.yml").read_text()

    def job(self, name):
        return re.search(rf"^  {name}:\n((?:    .*\n|\n|  #.*\n)+)", self.TEXT, re.M)[1]

    def test_only_the_issue_job_may_write(self):
        self.assertEqual(re.findall(r"^ +([\w-]+): write$", self.TEXT, re.M), ["issues"])
        self.assertIn("issues: write", self.job("report"))
        self.assertNotIn("secrets.", self.TEXT)

    def held(self, name, context):
        """Whether the job's own condition lets it run."""
        expression = window.condition(self.job(name))
        if not window.re.search(r"\b(always|cancelled|failure|success)\s*\(", expression):
            # Without a status function, a job runs only when everything it needs succeeded.
            needs = window.re.search(r"^    needs: (.+)$", self.job(name), window.re.M)
            if needs and any(context.get(f"needs.{n}.result") != "success"
                             for n in needs[1].strip("[]").split(", ")):
                return False
        return bool(window.evaluate(expression or "true", context))

    def run_jobs(self, window_at, event="schedule", failing=()):
        """The jobs that run when `window_at(job)` says whether the window is set as it starts."""
        context, ran = {"github.event_name": event, "github.ref": "refs/heads/main"}, []
        for name in ("changes", "build", "plan", "convert", "compare", "report"):
            context["vars.RELEASE_WINDOW"] = "1" if window_at(name) else ""
            runs = self.held(name, context)
            context[f"needs.{name}.result"] = (("failure" if name in failing else "success")
                                               if runs else "skipped")
            if runs:
                ran.append(name)
                context["needs.changes.outputs.run"] = "true"
        return ran

    def test_a_window_set_during_a_run_stops_the_later_jobs(self):
        jobs = ["changes", "build", "plan", "convert", "compare", "report"]
        self.assertEqual(self.run_jobs(lambda job: False), jobs)
        for first in range(len(jobs)):
            later = jobs[first:]
            self.assertEqual(self.run_jobs(lambda job: job in later), jobs[:first], jobs[first])
            self.assertEqual(self.run_jobs(lambda job: job in later, event="workflow_dispatch"), jobs)

    def test_a_window_that_skipped_a_job_claims_nothing(self):
        # Set, then cleared before the comparison: the designs it held back are not a regression.
        for held in (["build"], ["plan"], ["convert"], ["build", "plan"]):
            ran = self.run_jobs(lambda job: job in held)
            self.assertNotIn("compare", ran, held)
            self.assertNotIn("report", ran, held)

    def test_a_job_that_failed_is_still_reported(self):
        for failing in ("changes", "build", "plan", "compare"):
            self.assertIn("report", self.run_jobs(lambda job: False, failing=[failing]), failing)
        self.assertIn("compare", self.run_jobs(lambda job: False, failing=["convert"]))

    def test_conversions_leave_hosted_jobs_free(self):
        self.assertIn("\n      max-parallel: 4\n", self.job("convert"))

    def compare_step(self, before, issue, ref="refs/heads/main"):
        """Runs the comparison's shell step with a stand-in `gh`; (exit code, issue text)."""
        step = self.job("compare").split("- name: Compare with the last green run")[1]
        script = window.re.search(r"^        run: \|\n((?:          .*\n|\n)+)", step, window.re.M)[1]
        script = window.re.sub(r"^          ", "", script, flags=window.re.M)
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            for name in ("plan", "result", "bin"):
                (folder / name).mkdir()
            for name in ("scripts", "corpus"):
                (folder / name).symlink_to(ROOT / name)
            results = json.dumps({"files": [row()]})
            (folder / "result/results.json").write_text(results)
            (folder / "plan/plan.json").write_text(json.dumps({"chunks": [{"files": [row()]}]}))
            if before:
                (folder / "plan/before.json").write_text(results)
            gh = folder / "bin/gh"
            gh.write_text(f"#!/bin/sh\necho {issue}\n")
            gh.chmod(0o755)
            env = {**os.environ, "PATH": f"{folder / 'bin'}{os.pathsep}{os.environ['PATH']}",
                   "GITHUB_REF": ref, "GITHUB_REPOSITORY": "owner/name", "RUN_URL": "https://example/run",
                   "GITHUB_STEP_SUMMARY": str(folder / "summary.md"), "PYTHONDONTWRITEBYTECODE": "1"}
            done = subprocess.run(["bash", "-e", "-c", script], cwd=folder, env=env, capture_output=True,
                                  text=True)
            text = folder / "result/issue.md"
            return done.returncode, text.read_text() if text.exists() else ""

    def test_without_earlier_results_an_open_issue_stays_open(self):
        # A failed comparison records nothing and never reaches the closing comment.
        code, text = self.compare_step(before=False, issue="7")
        self.assertEqual(code, 1)
        self.assertIn("nothing to compare with", text)
        self.assertNotIn("as well as before", text)
        self.assertEqual(self.compare_step(before=False, issue=""), (0, ""))
        self.assertEqual(self.compare_step(before=True, issue="7"), (0, ""))
        self.assertEqual(self.compare_step(before=False, issue="7", ref="refs/heads/topic"), (0, ""))

    def test_the_issue_does_not_claim_a_comparison_that_did_not_happen(self):
        text = check.issue_text(["x"], "", "accepted.txt", compared=False)
        self.assertIn("no earlier results to compare with", text)
        self.assertNotIn("than in the last green check", text)

    def test_only_a_green_run_on_main_becomes_the_reference(self):
        step = self.job("compare").split("- uses:")[-1]
        self.assertIn("name: public-regressions-green", step)
        self.assertIn("if: success() && github.ref == 'refs/heads/main'", step)

    def test_shell_steps_parse(self):
        steps = re.findall(r"^        run: \|\n((?:          .*\n|\n)+)", self.TEXT, re.M)
        self.assertGreater(len(steps), 5)
        for step in steps:
            script = re.sub(r"^          ", "", step, flags=re.M)
            script = re.sub(r"\$\{\{.*?\}\}", "value", script)
            done = subprocess.run(["bash", "-n"], input=script, text=True, capture_output=True)
            self.assertEqual(done.returncode, 0, done.stderr + script)

    def test_selection_names_every_format_once(self):
        with (ROOT / "corpus/daily.toml").open("rb") as f:
            settings = tomllib.load(f)
        globs = [g for fmt in settings["format"] for g in fmt["globs"]]
        self.assertEqual(len(globs), len(set(globs)))
        for fmt in settings["format"]:
            self.assertGreaterEqual(fmt["files"], 3, fmt["name"])
            self.assertGreaterEqual(fmt["largest"], 1, fmt["name"])
        # Every file type docs/formats.md says is read from one file of a CAD program.
        table = (ROOT / "docs/formats.md").read_text().split("<!-- /formats -->")[0]
        for line in table.splitlines():
            if "| Reads geometry |" in line:
                for ext in re.findall(r"`(\.[^`]+)`", line.split("|")[2]):
                    if ext != ".prt.N":
                        self.assertIn("*" + ext.lower(), globs)


if __name__ == "__main__":
    unittest.main()
