"""On main, only what the merge queue passed on the same commit is left out."""
import importlib.util
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("queue_passed", ROOT / "scripts/queue-passed.py")
queue = importlib.util.module_from_spec(spec)
spec.loader.exec_module(queue)

MAIN = {"GITHUB_EVENT_NAME": "push", "GITHUB_REF": "refs/heads/main",
        "GITHUB_REPOSITORY": "owner/repo", "GITHUB_SHA": "abc"}
GREEN = {"fmt": "success", "clippy": "success", "test (ubuntu-latest)": "success", "changes": "success",
         "solidcraft-roundtrip (newest)": "success", "solidcraft-roundtrip (0.18.2)": "success",
         # The queue lists these too, under the name `test`.
         "test (macos-latest)": "skipped", "test (ubuntu-24.04-arm)": "skipped",
         "wasm": "success", "placements / placements (railcore)": "success", "ci-result": "success"}


class QueuePassedTests(unittest.TestCase):
    def passed(self, jobs=GREEN, env=MAIN, sha="abc", event="merge_group", changed=False):
        def request(path):
            if "/jobs?" in path:
                return {"jobs": [{"name": name, "conclusion": result} for name, result in jobs.items()]}
            self.assertIn("event=merge_group&head_sha=abc&", path)
            return {"workflow_runs": [{"id": 7, "head_sha": sha, "event": event}]}
        return queue.queue_passed(env, request, lambda *_: changed)

    def test_the_linux_set_is_not_repeated(self):
        self.assertEqual(self.passed(), ["clippy", "fmt", "solidcraft-roundtrip", "test", "wasm"])

    def test_cache_savers_run_again_when_the_cargo_files_changed(self):
        self.assertEqual(self.passed(changed=True), ["fmt", "solidcraft-roundtrip", "wasm"])

    def test_one_red_leg_repeats_the_job(self):
        self.assertNotIn("solidcraft-roundtrip", self.passed({**GREEN, "solidcraft-roundtrip (0.18.2)": "failure"}))

    def test_the_linux_tests_must_have_run(self):
        for result in ("skipped", "failure", "cancelled", None):
            self.assertNotIn("test", self.passed({**GREEN, "test (ubuntu-latest)": result}), result)
        self.assertNotIn("test", self.passed({**GREEN, "test (ubuntu-latest)": "skipped",
                                              "test (macos-latest)": "success"}))

    def test_nothing_is_left_out_without_the_queues_green_result_on_this_commit(self):
        self.assertEqual(self.passed({**GREEN, "ci-result": "failure"}), [])
        self.assertEqual(self.passed(sha="other"), [])
        self.assertEqual(self.passed(event="pull_request"), [])

    def test_only_pushes_to_main_leave_jobs_out(self):
        for change in ({"GITHUB_EVENT_NAME": "schedule"}, {"GITHUB_EVENT_NAME": "workflow_dispatch"},
                       {"GITHUB_EVENT_NAME": "merge_group"}, {"GITHUB_REF": "refs/tags/v1.0.0"}):
            self.assertEqual(self.passed(env={**MAIN, **change}), [], change)

    def test_every_job_left_out_exists_and_asks(self):
        text = (ROOT / ".github/workflows/ci.yml").read_text()
        outputs = {"fmt": "fmt_passed", "clippy": "clippy_passed", "test": "test_passed",
                   "solidcraft-roundtrip": "roundtrip_passed", "wasm": "wasm_passed"}
        self.assertEqual(set(outputs), queue.REPEATED)
        for job, output in outputs.items():
            self.assertIn(f"{output}: ${{{{ contains(fromJSON(steps.queue.outputs.queue_passed || '[]'), '{job}') }}}}", text)
            block = text.split(f"\n  {job}:\n", 1)[1].split("\n    steps:", 1)[0]
            self.assertIn(f"needs.changes.outputs.{output}", block)


if __name__ == "__main__":
    unittest.main()
