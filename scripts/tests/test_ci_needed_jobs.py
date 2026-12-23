"""Which checks a pull request leaves to the merge queue, and what ci-result accepts."""
import importlib.util
import itertools
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest

from test_ci_flyer_jobs import jobs as workflow_jobs
from test_release_window import condition, evaluate

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/ci-needed-jobs.py"
SPEC = importlib.util.spec_from_file_location("ci_needed_jobs", SCRIPT)
CI = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CI)
WORKFLOW = (ROOT / ".github/workflows/ci.yml").read_text()
JOBS = dict(workflow_jobs(WORKFLOW))
GATED = [job.strip() for job in re.search(r"(?m)^    needs: \[(.+)\]$", JOBS["ci-result"])[1].split(",")]
SLOW_JOBS = {"solidcraft-roundtrip", "placements", "pin-corpus", "plugin-size", "plugin-host", "msrv"}


def outputs(**on):
    """The changes job's outputs, all false but those given."""
    flags = {**dict.fromkeys((*CI.FLAGS, "placements_queue"), False), **on}
    return {**{key: str(value).lower() for key, value in flags.items()}, "queue_passed": "[]"}


# A code change that needs every slow check.
EVERYTHING = dict(code=True, rust=True, platform=True, pin=True, placements=True, placements_queue=True,
                  lockfile=True, plugin=True, plugin_size=True)


def green(event, flags):
    needed = CI.needed(event, flags)
    results = {job: {"result": "success" if needed.get(job) else "skipped", "outputs": {}} for job in GATED}
    results["changes"]["outputs"] = flags
    return results


class DecideTests(unittest.TestCase):
    def reason(self, *paths, base="main", labels=(), event="pull_request"):
        return CI.reason_for_slow_checks(event, base, list(paths), list(labels))

    def test_an_ordinary_pull_request_waits_for_the_queue(self):
        self.assertIsNone(self.reason("crates/dutchman-core/src/decode.rs", "docs/guide.md"))
        self.assertIsNone(self.reason("crates/dutchman/src/cli.rs", labels=("windows", "plugin-size")))
        self.assertIsNone(self.reason("docs/guide.md", base="some-branch"))
        self.assertIsNone(self.reason())

    def test_a_release_base_and_the_label_run_them(self):
        self.assertIn("release-0.3", self.reason("docs/guide.md", base="release-0.3"))
        self.assertIn("ci-full", self.reason("docs/guide.md", labels=("docs", "ci-full")))

    def test_ci_and_cargo_files_run_them(self):
        for path in ("Cargo.lock", "Cargo.toml", "crates/dutchman/Cargo.toml", ".github/workflows/ci.yml",
                     ".github/hosted-linux-jobs.txt"):
            self.assertIn(path, self.reason("docs/guide.md", path), path)
        for path in ("docs/Cargo.toml.md", "docs/.github/x"):
            self.assertIsNone(self.reason(path), path)

    def test_scripts_run_them_only_when_ci_uses_them(self):
        used = CI.scripts_ci_uses(["scripts/not-there.py"])

        def reason(path):
            return CI.reason_for_slow_checks("pull_request", "main", [path], [], lambda paths: used)
        for path in ("scripts/ci-needed-jobs.py", "scripts/placements.py", "scripts/pin-corpus.json",
                     "scripts/solidcraft-roundtrip.sh",
                     # Named by another script, not by a workflow.
                     "scripts/known-failing.txt",
                     # The round trip runs this one.
                     "scripts/tests/test_written_design_compare.py"):
            self.assertIn(path, reason(path) or "", path)
        for path in ("scripts/make-sync-icons.sh", "scripts/nightly-cadmpeg.py", "scripts/tests/test_changelog.py",
                     "scripts/not-there.py"):
            self.assertIsNone(reason(path), path)
        self.assertIn("which CI uses", self.reason("scripts/placements.py"))

    def test_a_deleted_script_counts_while_ci_still_names_it(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            (root / ".github/workflows").mkdir(parents=True)
            (root / "scripts").mkdir()
            (root / ".github/workflows/ci.yml").write_text("run: bash scripts/kept.sh\n")
            (root / "scripts/kept.sh").write_text("python3 scripts/gone.py\n")
            self.assertEqual(CI.scripts_ci_uses(["scripts/gone.py", "scripts/other.py"], root),
                             {"scripts/kept.sh", "scripts/gone.py"})

    def test_other_events_always_run_them(self):
        for event in ("merge_group", "push", "schedule", "workflow_dispatch"):
            self.assertTrue(self.reason(event=event, base=""), event)

    def test_the_command_reads_the_diff_and_fails_open(self):
        with tempfile.TemporaryDirectory() as folder:
            def git(*args):
                subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.com", *args],
                               cwd=folder, check=True, capture_output=True)

            def decide(base, labels="[]"):
                done = subprocess.run([sys.executable, str(SCRIPT), "decide", "--base", base], cwd=folder, text=True,
                                      capture_output=True, check=True,
                                      env={**os.environ, "EVENT": "pull_request", "BASE_REF": "main", "LABELS": labels})
                return done.stdout

            git("init", "-q")
            (Path(folder) / "Cargo.lock").write_text("a\n")
            git("add", "-A"), git("commit", "-qm", "one")
            (Path(folder) / "guide.md").write_text("b\n")
            git("add", "-A"), git("commit", "-qm", "two")
            # A rename away from a Cargo file still counts.
            git("mv", "Cargo.lock", "old.txt"), git("commit", "-qm", "three")
            self.assertEqual(decide("HEAD^1"), "queue_checks=true\n")
            self.assertEqual(decide("HEAD"), "queue_checks=false\n")
            self.assertEqual(decide("HEAD", '["ci-full"]'), "queue_checks=true\n")
            self.assertEqual(decide("HEAD", "null"), "queue_checks=false\n")
            self.assertEqual(decide("missing"), "queue_checks=true\n")


class NeededTests(unittest.TestCase):
    def test_ci_result_waits_for_exactly_the_jobs_the_script_knows(self):
        self.assertEqual(set(GATED), CI.needed("push", outputs()).keys() | {"test-arm", "test-arm-again"})

    def test_every_job_condition_matches_the_script(self):
        flags = ("queue_checks", "code", "platform", "pin", "placements", "lockfile", "plugin", "macos")
        conditions = {job: condition(JOBS[job]) for job in CI.needed("push", outputs())
                      if job not in ("changes", "release-notes", "release-build")}
        for event, *values in itertools.product(("pull_request", "merge_group", "push"),
                                                *[(False, True)] * len(flags)):
            chosen = dict(zip(flags, values))
            full = event == "push"
            if full and not all(values) or event == "merge_group" and not chosen["queue_checks"]:
                continue
            chosen["plugin_size"] = chosen["code"] and chosen["plugin"]
            given = outputs(full=full, rust=chosen["code"], **chosen)
            context = {f"needs.changes.outputs.{key}": value for key, value in given.items()}
            context["github.event_name"] = event
            needed = CI.needed(event, given)
            for job, expression in conditions.items():
                if bool(evaluate(expression, context)) != needed[job]:
                    self.fail(f"{job} differs for {event} with {chosen}")

    def test_every_slow_job_uses_the_one_output(self):
        for job in SLOW_JOBS | {"test"}:
            self.assertIn("needs.changes.outputs.queue_checks", condition(JOBS[job]), job)
        self.assertEqual({job.split(" ")[0] for job in CI.SLOW}, SLOW_JOBS | {"test"})

    def test_an_ordinary_pull_request_runs_only_the_quick_checks(self):
        needed = CI.needed("pull_request", outputs(**EVERYTHING))
        self.assertEqual({job for job, run in needed.items() if run},
                         {"changes", "release-notes", "fmt", "clippy", "test"})
        needed = CI.needed("pull_request", outputs(queue_checks=True, **EVERYTHING))
        self.assertLess(SLOW_JOBS, {job for job, run in needed.items() if run})


class ResultTests(unittest.TestCase):
    QUEUE = outputs(queue_checks=True, **EVERYTHING)

    def test_a_green_queue_run_passes(self):
        self.assertEqual(CI.problems("merge_group", green("merge_group", self.QUEUE)), {})

    def test_the_queue_rejects_a_needed_job_that_did_not_succeed(self):
        for job in SLOW_JOBS | {"changes", "fmt", "clippy", "test", "release-notes", "wasm"}:
            for result in ("failure", "cancelled", "skipped", "", None):
                with self.subTest(job=job, result=result):
                    results = green("merge_group", self.QUEUE)
                    if result is None:
                        del results[job]
                    else:
                        results[job]["result"] = result
                    self.assertIn(job, CI.problems("merge_group", results))

    def test_a_docs_only_change_in_the_queue_needs_the_docs_job(self):
        results = green("merge_group", outputs(queue_checks=True))
        self.assertEqual({job for job, value in results.items() if value["result"] == "success"},
                         {"changes", "release-notes", "docs"})
        self.assertEqual(CI.problems("merge_group", results), {})
        results["docs"]["result"] = "skipped"
        self.assertEqual(CI.problems("merge_group", results), {"docs": "skipped (expected success)"})

    def test_a_missing_answer_is_not_a_no(self):
        for flag in CI.FLAGS:
            for value in ("", None):
                with self.subTest(flag=flag, value=value):
                    flags = {**outputs(queue_checks=True, code=True), flag: value}
                    self.assertIn("changes", CI.problems("merge_group", green("merge_group", flags)))

    def test_the_queue_cannot_leave_the_slow_checks_out(self):
        flags = outputs(**{**EVERYTHING, "queue_checks": False})
        self.assertIn("changes", CI.problems("merge_group", green("merge_group", flags)))

    def test_plugin_host_counts_before_a_merge_only(self):
        results = green("merge_group", self.QUEUE)
        results["plugin-host"]["result"] = "failure"
        self.assertIn("plugin-host", CI.problems("merge_group", results))
        everything = outputs(full=True, queue_checks=True, docker=True, macos=True, **EVERYTHING)
        results = green("push", everything)
        results["test-arm"]["result"] = "success"
        self.assertEqual(CI.problems("push", results), {})
        results["plugin-host"]["result"] = "failure"
        self.assertEqual(CI.problems("push", results), {})

    def check(self, flags, base="main", labels=(), event="pull_request"):
        with tempfile.TemporaryDirectory() as folder:
            file = Path(folder) / "summary.md"
            done = subprocess.run([sys.executable, str(SCRIPT), "check"], text=True, capture_output=True,
                                  env={**os.environ, "EVENT": event, "BASE_REF": base, "LABELS": json.dumps(labels),
                                       "RESULTS": json.dumps(green(event, flags)), "GITHUB_STEP_SUMMARY": str(file)})
            self.assertEqual(done.returncode, 0, done.stderr)
            return file.read_text() if file.exists() else ""

    def test_the_pull_request_summary_names_the_checks_that_run_later(self):
        text = self.check(outputs(**EVERYTHING), labels=["windows"])
        for job in CI.SLOW + ("wasm",):
            self.assertIn(f"- `{job}`\n", text)
        self.assertIn("add the `ci-full` label", text)
        self.assertIn("`windows` count only together with `ci-full`", text)
        # Conversion code that is not assembly code: only the queue checks its placements.
        text = self.check(outputs(code=True, rust=True, placements_queue=True))
        self.assertEqual(re.findall(r"- `(.+)`", text), ["placements", "solidcraft-roundtrip", "wasm"])

    def test_the_summary_when_little_or_nothing_is_left(self):
        text = self.check(outputs(queue_checks=True, **EVERYTHING), labels=["ci-full"])
        self.assertEqual(re.findall(r"- `(.+)`", text), ["wasm"])
        self.assertNotIn("label", text)
        self.assertIn("no further checks", self.check(outputs()))
        self.assertIn("release branches", self.check(outputs(queue_checks=True, **EVERYTHING), base="release-0.3"))
        self.assertEqual(self.check(self.QUEUE, event="merge_group"), "")


class LabelTests(unittest.TestCase):
    def test_a_label_starts_no_ci_run(self):
        # GitHub reads ci-result from the commit's newest CI run, so a label must not start one.
        self.assertIn("    types: [opened, synchronize, reopened]\n", WORKFLOW)
        self.assertNotRegex(WORKFLOW, r"github\.event\.(label|action)\b")

    def test_the_required_check_always_reports_under_its_own_name(self):
        head = JOBS["ci-result"].split("steps:")[0]
        self.assertNotRegex(head, r"(?m)^    name:")
        for event in ("pull_request", "merge_group", "push"):
            self.assertTrue(evaluate(condition(JOBS["ci-result"]), {"github.event_name": event}), event)

    def test_every_reader_sees_the_current_labels(self):
        # A repeated run keeps its first event, which lacks a label added since.
        for path in (ROOT / ".github/workflows").glob("*.yml"):
            if path.name in ("ci.yml", "pin-corpus.yml", "placements.yml"):
                self.assertNotIn("pull_request.labels", path.read_text(), path.name)
        steps = JOBS["changes"].split("    steps:\n")[1]
        self.assertLess(steps.index("id: labels"), steps.index("steps.labels.outputs.labels"))
        self.assertIn("LABELS: ${{ steps.labels.outputs.labels }}", steps)
        self.assertIn("LABELS: ${{ needs.changes.outputs.labels }}", JOBS["ci-result"])
        self.assertIn("      labels: ${{ steps.labels.outputs.labels }}\n", JOBS["changes"])
        self.assertIn("      pull-requests: read\n", JOBS["changes"])

    def test_no_other_workflow_has_a_job_with_the_required_name(self):
        for path in (ROOT / ".github/workflows").glob("*.yml"):
            if path.name != "ci.yml":
                text = path.read_text()
                self.assertNotIn("ci-result", dict(workflow_jobs(text)), path.name)
                self.assertNotRegex(text, r"(?m)^    name:.*ci-result", path.name)


if __name__ == "__main__":
    unittest.main()
