"""The ci-full label starts a pull request's CI run again, and only that label does."""
import contextlib
import importlib.util
import io
import os
from pathlib import Path
import re
import unittest
from unittest import mock
import urllib.error

from test_ci_flyer_jobs import jobs
from test_release_window import condition

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("restart_ci", ROOT / "scripts/restart-ci.py")
module = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(module)
WORKFLOW = (ROOT / ".github/workflows/ci-full.yml").read_text()


def run(number, status="completed", conclusion="success", pulls=(7,)):
    return {"id": number, "status": status, "conclusion": conclusion, "html_url": f"run/{number}",
            "pull_requests": [{"number": pull} for pull in pulls]}


class GitHub:
    """A pull request and its CI runs. `on_cancel` changes something while a cancelled run stops."""

    def __init__(self, runs, labels=("ci-full",), state="open", on_cancel=None, stops=True, refusals=0,
                 cancel_error=None):
        self.runs, self.labels, self.state, self.sha = list(runs), list(labels), state, "aaa"
        self.on_cancel, self.stops, self.refusals, self.cancel_error = on_cancel, stops, refusals, cancel_error
        self.posts = []

    def __call__(self, method, path):
        if method == "POST":
            self.posts.append(path)
            number, action = path.split("/")[-2:]
            if action == "rerun" and self.refusals:
                self.refusals -= 1
                raise urllib.error.HTTPError(path, 403, "already running", None, None)
            if action == "cancel":
                if self.stops:
                    next(r for r in self.runs if r["id"] == int(number)).update(
                        status="completed", conclusion="cancelled")
                if self.on_cancel:
                    self.on_cancel(self)
                if self.cancel_error:
                    raise urllib.error.HTTPError(path, self.cancel_error, "refused", None, None)
            return None
        if path == "pulls/7":
            return {"state": self.state, "head": {"sha": self.sha}, "labels": [{"name": n} for n in self.labels]}
        if path.startswith("actions/workflows/ci.yml/runs?"):
            assert "event=pull_request&" in path
            return {"workflow_runs": [dict(r) for r in self.runs] if f"head_sha={self.sha}&" in path else []}
        return dict(next(r for r in self.runs if path == f"actions/runs/{r['id']}"))


class RestartTests(unittest.TestCase):
    def restart(self, github, code=0):
        with mock.patch.object(module, "request", github), mock.patch.object(module.time, "sleep"), \
                mock.patch.dict(os.environ, {"PULL": "7"}), contextlib.redirect_stdout(io.StringIO()) as out:
            self.assertEqual(module.main(), code, out.getvalue())
        self.output = out.getvalue()
        return [path.removeprefix("actions/runs/") for path in github.posts]

    def test_the_newest_finished_run_is_repeated(self):
        self.assertEqual(self.restart(GitHub([run(1), run(3, conclusion="failure"), run(2)])), ["3/rerun"])

    def test_a_running_one_is_stopped_first(self):
        for status in ("in_progress", "queued"):
            self.assertEqual(self.restart(GitHub([run(1, status, None)])), ["1/cancel", "1/rerun"])
        # It finished just before the cancel arrived.
        self.assertEqual(self.restart(GitHub([run(1, "in_progress", None)], cancel_error=409)),
                         ["1/cancel", "1/rerun"])

    def test_a_newer_commit_or_run_is_left_alone(self):
        def push(github):
            github.sha = "bbb"

        def reopen(github):
            github.runs.append(run(2, "queued", None))
        for change in (push, reopen):
            self.assertEqual(self.restart(GitHub([run(1, "in_progress", None)], on_cancel=change)), ["1/cancel"])

    def test_a_run_it_stopped_is_repeated_even_when_the_label_is_gone(self):
        github = GitHub([run(1, "in_progress", None)], on_cancel=lambda github: github.labels.clear())
        self.assertEqual(self.restart(github), ["1/cancel", "1/rerun"])

    def test_nothing_happens_without_the_label_a_run_or_an_approval(self):
        for github in (GitHub([run(1)], labels=["hold"]), GitHub([run(1)], state="closed"), GitHub([]),
                       GitHub([run(1, conclusion="action_required", pulls=())])):
            self.assertEqual(self.restart(github), [])

    def test_a_fork_run_counts_and_another_pull_requests_run_does_not(self):
        self.assertEqual(self.restart(GitHub([run(1, pulls=())])), ["1/rerun"])
        self.assertEqual(self.restart(GitHub([run(1), run(2, pulls=(8,))])), ["1/rerun"])

    def test_a_failure_is_reported(self):
        self.assertEqual(self.restart(GitHub([run(1)], refusals=2)), ["1/rerun"] * 3)
        self.restart(GitHub([run(1)], refusals=99), code=1)
        self.assertIn("::error::CI was not started again", self.output)
        self.assertEqual(self.restart(GitHub([run(1, "in_progress", None)], stops=False), code=1), ["1/cancel"])


class WorkflowTests(unittest.TestCase):
    def test_only_the_ci_full_label_restarts_ci(self):
        self.assertIn("  pull_request:\n    types: [labeled]\n", WORKFLOW)
        # GitHub refuses the whole workflow on a public repository (a startup failure).
        self.assertNotRegex(WORKFLOW, r"(?m)^  pull_request_target:")
        found = dict(jobs(WORKFLOW))
        self.assertEqual(list(found), ["restart-ci"])
        # A fork's pull request gets a read-only token, so only a run by hand starts CI for one.
        self.assertEqual(condition(found["restart-ci"]),
                         f"github.event_name == 'workflow_dispatch' || github.event.label.name == '{module.LABEL}'"
                         " && github.event.pull_request.head.repo.full_name == github.repository")
        # Another label must not cancel a restart that is under way.
        self.assertRegex(WORKFLOW, r"(?m)^  group: .*pull_request\.number.*github\.event\.label\.name")

    def test_nothing_from_the_pull_request_runs_with_its_write_access(self):
        self.assertEqual(re.findall(r"(?m)^ +ref: (.+)$", WORKFLOW),
                         ["${{ github.event.repository.default_branch }}"])
        self.assertNotRegex(WORKFLOW, r"head\.(sha|ref)|github\.head_ref|refs/pull|secrets\.")
        for line in re.findall(r"(?m)^ +run: (.+)$", WORKFLOW):
            self.assertNotIn("${{", line)
        self.assertEqual(re.findall(r"(?m)^ +([\w-]+): write$", WORKFLOW), ["actions"])


if __name__ == "__main__":
    unittest.main()
