"""Exercise the required status check with real event/result combinations."""
import json
import os
import re
from pathlib import Path
import subprocess
import sys
import unittest

ROOT = Path(__file__).resolve().parents[2]


class CiResultTests(unittest.TestCase):
    def test_pin_requires_corpus_on_pr_and_merge_group(self):
        for event in ("pull_request", "merge_group"):
            self.assertEqual(self.check_results(event, pin=True).returncode, 0)
            self.assertNotEqual(self.check_results(event, pin=True, failed="pin-corpus").returncode, 0)
            self.assertEqual(self.check_results(event).returncode, 0)

    def check_results(self, event, release=False, failed=None, results=None, docs=False, platform=False,
                      placements=False, pin=False, lockfile=False, plugin=False, plugin_label=False, macos=False,
                      passed=(), slow=True):
        """A green run for this selection, with `results` changed and `failed` skipped. `slow` is whether
        a pull request runs the slow checks itself."""
        full = event not in ("pull_request", "merge_group")
        pull_request = event == "pull_request"
        flags = {"full": full, "queue_checks": slow, "code": not docs, "rust": not docs, "docker": not docs,
                 "platform": platform, "pin": pin, "placements": full or placements,
                 "placements_queue": full or placements, "lockfile": full or lockfile, "plugin": full or plugin,
                 "plugin_size": not docs and (full or plugin or plugin_label), "macos": full or macos}
        active = {"changes", "release-notes"} | ({"docs"} if docs else {"fmt", "clippy", "test"})
        if slow and not docs:
            active.add("solidcraft-roundtrip")
        for chosen, jobs in ((flags["plugin_size"] and slow, {"plugin-size"}),
                             (flags["plugin"] and slow and not docs, {"plugin-host"}),
                             (event == "merge_group" and not docs, {"wasm"}),
                             (full, {"wasm", "msrv", "test-macos", "docker", "test-arm", "placements"}),
                             (event == "workflow_dispatch" and release, {"release-build"}),
                             (pin and slow, {"pin-corpus"}), (lockfile and slow, {"msrv"}),
                             (placements and slow, {"placements"}), (platform and slow, {"test"}),
                             (macos and pull_request, {"test-macos"})):
            if chosen:
                active |= jobs
        jobs = active | {"pin-corpus", "docs", "test-arm-again", "release-build", "wasm", "msrv", "plugin-size",
                         "plugin-host", "solidcraft-roundtrip", "test-macos", "docker", "test-arm", "placements",
                         "fmt", "clippy", "test"}
        needs = {job: {"result": "success" if job in active else "skipped", "outputs": {}} for job in jobs}
        needs["changes"]["outputs"] = {key: str(value).lower() for key, value in flags.items()}
        needs["changes"]["outputs"]["queue_passed"] = json.dumps(list(passed))
        for job, result in (results or {}).items():
            if result is None:
                del needs[job]
            else:
                needs[job]["result"] = result
        if failed:
            needs[failed]["result"] = "skipped"
        return subprocess.run(
            [sys.executable, str(ROOT / "scripts/ci-needed-jobs.py"), "check"], text=True, capture_output=True,
            env={**os.environ, "EVENT": event, "RELEASE_BUILDS": str(release).lower(), "BASE_REF": "main",
                 "LABELS": "[]", "RESULTS": json.dumps(needs), "GITHUB_STEP_SUMMARY": os.devnull},
            timeout=10,
        )

    def test_jobs_the_queue_passed_must_be_skipped_on_main_only(self):
        skipped = {job: "skipped" for job in ("fmt", "clippy", "solidcraft-roundtrip")}
        everything = ("fmt", "clippy", "test", "solidcraft-roundtrip")
        self.assertEqual(self.check_results("push", results=skipped, passed=everything).returncode, 0)
        # The platform legs stay required, and a skip without the queue's proof fails.
        for job in ("test", "test-macos", "test-arm", "wasm", "placements"):
            self.assertNotEqual(self.check_results("push", results={**skipped, job: "skipped"},
                                                   passed=everything).returncode, 0, job)
        self.assertNotEqual(self.check_results("push", results=skipped).returncode, 0)
        self.assertNotEqual(self.check_results("push", results=skipped, passed=("fmt", "clippy")).returncode, 0)
        for event in ("pull_request", "merge_group", "workflow_dispatch"):
            self.assertNotEqual(self.check_results(event, results=skipped, passed=everything).returncode, 0, event)

    def test_size_job_matches_required_selection(self):
        workflow = (ROOT / ".github/workflows/ci.yml").read_text()
        block = workflow.split("  plugin-size:\n", 1)[1]
        job_if = next(line.strip()[4:] for line in block.splitlines()
                      if line.startswith("    if: "))
        self.assertEqual(job_if, "(github.event_name != 'schedule' || vars.RELEASE_WINDOW != '1')"
                         " && (needs.changes.outputs.queue_checks == 'true'"
                         " && needs.changes.outputs.plugin_size == 'true')")
        condition = next(line.strip()[len("plugin_size: ${{ "):-len(" }}")]
                         for line in workflow.splitlines()
                         if line.strip().startswith("plugin_size: ${{ "))
        for event in ("pull_request", "merge_group", "push"):
            for code in (False, True):
                for plugin, label, slow in ((False, False, True), (True, False, True), (False, True, True),
                                            (False, True, False)):
                    with self.subTest(event=event, code=code, plugin=plugin, label=label, slow=slow):
                        expression = condition
                        values = {
                            "contains(fromJSON(steps.labels.outputs.labels || '[]'), 'plugin-size')": label,
                            "github.event_name": event,
                            "steps.slow.outputs.queue_checks": str(slow).lower(),
                            "steps.diff.outputs.code": str(code).lower(),
                            "steps.diff.outputs.plugin": str(plugin).lower(),
                        }
                        for key, value in values.items():
                            expression = expression.replace(key, repr(value))
                        scheduled = eval(expression.replace("&&", "and").replace("||", "or"),
                                         {"__builtins__": {}})
                        self.assertEqual(scheduled, code and
                                         (event == "push" or plugin or (label and slow)))

    def test_without_a_plugin_change_prs_and_the_queue_skip_the_size_check(self):
        for event in ("pull_request", "merge_group"):
            result = self.check_results(event, results={"plugin-size": "skipped"})
            self.assertEqual(result.returncode, 0, result.stderr)

    def test_plugin_pr_and_label_require_size_check(self):
        for selection in ({"plugin": True}, {"plugin_label": True}):
            with self.subTest(selection=selection):
                result = self.check_results("pull_request", **selection)
                self.assertEqual(result.returncode, 0, result.stderr)
                for outcome in ("failure", "skipped"):
                    result = self.check_results("pull_request", **selection,
                                                results={"plugin-size": outcome})
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn("plugin-size", result.stderr)

    def test_main_and_a_plugin_change_in_the_queue_require_the_size_check(self):
        for event, plugin in (("merge_group", True), ("push", False)):
            for outcome in ("failure", "skipped"):
                with self.subTest(event=event, outcome=outcome):
                    result = self.check_results(event, plugin=plugin, results={"plugin-size": outcome})
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn("plugin-size", result.stderr)

    def test_queue_does_not_require_release_packaging(self):
        result = self.check_results("merge_group")
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_queue_still_requires_tests(self):
        result = self.check_results("merge_group", failed="test")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("test", result.stderr)

    def test_dispatch_without_release_packaging(self):
        result = self.check_results("workflow_dispatch")
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_dispatch_requires_requested_release_packaging(self):
        result = self.check_results("workflow_dispatch", release=True, failed="release-build")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("release-build", result.stderr)

    def test_dispatch_accepts_successful_release_packaging(self):
        result = self.check_results("workflow_dispatch", release=True)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_fast_pr(self):
        result = self.check_results("pull_request")
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_queue_skips_platform_and_image_checks(self):
        for job in ("test-arm", "msrv"):
            with self.subTest(job=job):
                result = self.check_results("merge_group", results={job: "success"})
                self.assertNotEqual(result.returncode, 0)

    def test_a_pin_or_assembly_pr_requires_the_placement_sets(self):
        result = self.check_results("pull_request", placements=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        result = self.check_results("pull_request", placements=True, failed="placements")
        self.assertNotEqual(result.returncode, 0)
        # Without the filter a pull request does not run them, and a run would be unexpected.
        result = self.check_results("pull_request", results={"placements": "success"})
        self.assertNotEqual(result.returncode, 0)

    def test_a_cargo_lock_change_requires_the_msrv_build(self):
        for event in ("pull_request", "merge_group"):
            with self.subTest(event=event):
                result = self.check_results(event, lockfile=True)
                self.assertEqual(result.returncode, 0, result.stderr)
                result = self.check_results(event, lockfile=True, failed="msrv")
                self.assertNotEqual(result.returncode, 0)

    def test_prs_and_the_queue_require_the_solidcraft_replay(self):
        for event in ("pull_request", "merge_group"):
            result = self.check_results(event, failed="solidcraft-roundtrip")
            self.assertNotEqual(result.returncode, 0)

    def test_the_queue_requires_placements_only_for_conversion_code(self):
        result = self.check_results("merge_group", placements=True, failed="placements")
        self.assertNotEqual(result.returncode, 0)
        result = self.check_results("merge_group")
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_conversion_code_selects_placements_in_the_queue(self):
        workflow = (ROOT / ".github/workflows/ci.yml").read_text()
        pattern = re.search(r"\n\s+queued='([^']+)'", workflow).group(1)
        for path in ("crates/dutchman-core/src/decode.rs", "crates/dutchman-solidcraft/src/step.rs",
                     "crates/dutchman/src/cli.rs", "corpus/placements/railcore.json"):
            self.assertRegex(path, pattern)
        for path in ("docs/guide.md", "crates/dutchman-gui/src/app.rs", "scripts/changelog.py",
                     "crates/dutchman/tests/all/cli.rs", "crates/dutchman-solidcraft/tests/all/history.rs"):
            self.assertNotRegex(path, pattern)

    def test_docs_only_queue_requires_focused_docs_checks(self):
        result = self.check_results("merge_group", docs=True)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_main_and_tags_require_full_matrix(self):
        for event in ("push", "schedule", "workflow_dispatch"):
            for job in ("test-arm", "test-macos", "wasm", "msrv", "solidcraft-roundtrip", "placements"):
                with self.subTest(event=event, job=job):
                    result = self.check_results(event, failed=job)
                    self.assertNotEqual(result.returncode, 0)

    def test_image_build_is_not_waited_for(self):
        # release-image.yml checks the published image; a slow build must not hold ci-result.
        workflow = (ROOT / ".github/workflows/ci.yml").read_text()
        block = workflow.split("  ci-result:\n", 1)[1].split("\n    if:", 1)[0]
        self.assertNotIn("docker", block)
        for event in ("push", "schedule", "workflow_dispatch"):
            for outcome in ("failure", "cancelled", "skipped"):
                with self.subTest(event=event, outcome=outcome):
                    result = self.check_results(event, results={"docker": outcome})
                    self.assertEqual(result.returncode, 0, result.stderr)

    def test_merge_group_does_not_schedule_moved_jobs(self):
        workflow = (ROOT / ".github/workflows/ci.yml").read_text()
        for job in ("test-arm", "test-arm-again", "msrv", "wasm", "solidcraft-roundtrip", "docker"):
            block = workflow.split("  " + job + ":\n", 1)[1]
            condition = next(line.strip()[4:] for line in block.splitlines() if line.startswith("    if: "))
            values = {"always()": True, "cancelled()": False, "github.event_name": "merge_group",
                      "needs.changes.outputs.queue_checks": "true",
                      "needs.changes.outputs.full": "false", "needs.changes.outputs.code": "true",
                      "needs.changes.outputs.rust": "true", "needs.changes.outputs.docker": "true",
                      "needs.changes.outputs.platform": "true",
                      "needs.changes.outputs.lockfile": "false", "needs.changes.outputs.roundtrip_passed": "false",
                      "needs.changes.outputs.wasm_passed": "false",
                      "needs.placements.result": "success", "needs.test-arm.result": "failure"}
            for key, value in values.items():
                condition = condition.replace(key, repr(value))
            condition = re.sub(r"!(?!=)", "not ", condition.replace("&&", "and").replace("||", "or"))
            with self.subTest(job=job):
                # The SolidCraft replay and the wasm builds are the jobs the queue runs for every code change.
                scheduled = eval(condition, {"__builtins__": {}})
                self.assertEqual(scheduled, job in ("solidcraft-roundtrip", "wasm"))

    def test_full_ci_accepts_retry_after_timeout_or_shutdown(self):
        # A timeout can appear as failure or cancelled in the needs context.
        # The retry itself verifies the Actions job conclusion before testing.
        for first in ("failure", "cancelled"):
            with self.subTest(first=first):
                result = self.check_results("push", results={
                    "test-arm": first, "test-arm-again": "success",
                })
                self.assertEqual(result.returncode, 0, result.stderr)

    def test_full_ci_rejects_timeout_without_successful_retry(self):
        for first in ("failure", "cancelled"):
            for retry in ("failure", "cancelled", "skipped"):
                with self.subTest(first=first, retry=retry):
                    result = self.check_results("push", results={
                        "test-arm": first, "test-arm-again": retry,
                    })
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn("test-arm", result.stderr)

    def test_selected_pr_requires_platform_results(self):
        result = self.check_results("pull_request", platform=True, macos=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        for job in ("test-macos", "solidcraft-roundtrip"):
            result = self.check_results("pull_request", platform=True, macos=True, failed=job)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(job, result.stderr)

    def test_platform_pr_without_macos_changes_skips_macos(self):
        result = self.check_results("pull_request", platform=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        result = self.check_results("pull_request", platform=True, results={"test-macos": "success"})
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("test-macos", result.stderr)

    def test_queue_does_not_run_macos(self):
        # A hosted macOS runner is rarely free, so the queue never waits for one: macOS runs
        # on main, nightly and on pull requests that touch macOS paths.
        self.assertEqual(self.check_results("merge_group").returncode, 0)
        result = self.check_results("merge_group", results={"test-macos": "success"})
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("test-macos", result.stderr)

    def test_queue_runs_the_tests_when_the_windows_selector_matches(self):
        result = self.check_results("merge_group", platform=True)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_test_documentation_still_runs_selected_platform_checks(self):
        for event in ("pull_request", "merge_group"):
            result = self.check_results(event, docs=True, platform=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertNotEqual(self.check_results(event, docs=True, platform=True, failed="test").returncode, 0)
