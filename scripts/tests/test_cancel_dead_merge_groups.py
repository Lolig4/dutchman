import contextlib
import importlib.util
import io
import os
import unittest
from pathlib import Path
from unittest import mock

SCRIPT = Path(__file__).resolve().parents[1] / "cancel-dead-merge-groups.py"
spec = importlib.util.spec_from_file_location("cancel_dead_merge_groups", SCRIPT)
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)

LIVE = "gh-readonly-queue/main/pr-2-bbb"
DEAD = "gh-readonly-queue/main/pr-2-aaa"


def run(number, branch, status="queued", event="merge_group"):
    return {"id": number, "head_branch": branch, "status": status, "event": event}


class DeadRuns(unittest.TestCase):
    def test_only_active_runs_of_deleted_groups(self):
        runs = [
            run(1, DEAD),
            run(2, DEAD, status="in_progress"),
            run(3, LIVE),
            run(4, DEAD, status="completed"),
            run(5, "feature", event="pull_request"),
            run(6, DEAD, event="workflow_dispatch"),
            run(7, DEAD),
            run(8, None),
        ]
        self.assertEqual([r["id"] for r in module.dead_runs(runs, [LIVE], own_run="7")], [1, 2])


class Main(unittest.TestCase):
    def call(self, refs, argv=()):
        calls = []

        def request(method, path):
            calls.append((method, path))
            if method == "POST":
                return None
            if path.startswith("git/"):
                if isinstance(refs, Exception):
                    raise refs
                return [{"ref": f"refs/heads/{name}"} for name in refs]
            return {"workflow_runs": [run(1, DEAD), run(3, LIVE)] if "status=queued" in path else []}

        env = {"GITHUB_RUN_ID": "9", "GITHUB_REPOSITORY": "o/r", "GH_TOKEN": "x"}
        with mock.patch.object(module, "request", request), mock.patch.dict(os.environ, env):
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(module.main(list(argv)), 0)
        return calls

    def test_cancels_the_dead_group_only(self):
        calls = self.call([LIVE])
        self.assertEqual([p for m, p in calls if m == "POST"], ["actions/runs/1/cancel"])

    def test_lists_the_runs_before_the_branches(self):
        reads = [p for m, p in self.call([LIVE]) if m == "GET"]
        self.assertTrue(reads[-1].startswith("git/matching-refs/"))
        self.assertTrue(all(p.startswith("actions/runs") for p in reads[:-1]))

    def test_nothing_is_cancelled_when_branches_cannot_be_listed(self):
        self.assertNotIn("POST", [m for m, _ in self.call(OSError("502"))])

    def test_nothing_is_cancelled_when_the_list_is_cut_short(self):
        with mock.patch.object(module, "PER_PAGE", 1), mock.patch.object(module, "MAX_PAGES", 1):
            self.assertNotIn("POST", [m for m, _ in self.call([LIVE])])

    def test_dry_run_cancels_nothing(self):
        self.assertNotIn("POST", [m for m, _ in self.call([LIVE], ["--dry-run"])])


if __name__ == "__main__":
    unittest.main()
