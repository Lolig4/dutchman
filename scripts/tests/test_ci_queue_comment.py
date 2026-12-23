"""A failed merge queue run writes one comment, and a log line in it stays text."""
import importlib.util
import json
from pathlib import Path
import re
import subprocess
import unittest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("queue_comment", ROOT / "scripts/queue-failure-comment.py")
QUEUE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(QUEUE)

STAMP = "2026-12-22T10:00:00.1234567Z "
BRANCH = "gh-readonly-queue/main/pr-42-" + "a" * 40


def job(number, name, conclusion):
    return {"id": number, "name": name, "conclusion": conclusion}


class Api:
    """Answers like `gh api` and keeps what was posted."""

    def __init__(self, jobs, logs=None, comments=()):
        self.jobs, self.logs, self.comments, self.posted = jobs, logs or {}, list(comments), []

    def __call__(self, path, *args, payload=None):
        if payload is not None:
            self.posted.append((path, json.loads(payload)["body"]))
            self.comments.append(self.posted[-1][1])
            return b"{}"
        if path.endswith("/logs"):
            log = self.logs.get(int(path.split("/")[-2]))
            if log is None:
                raise subprocess.CalledProcessError(1, "gh")
            return log.encode()
        if "/comments" in path:
            return json.dumps([[{"body": body} for body in self.comments]]).encode()
        return json.dumps([{"jobs": self.jobs}]).encode()


class QueueCommentTests(unittest.TestCase):
    def test_the_number_comes_only_from_a_main_queue_branch(self):
        self.assertEqual(QUEUE.pull_number(BRANCH), 42)
        for branch in ("main", "gh-readonly-queue/main/pr-x-abc", "gh-readonly-queue/main/pr-42-abc$(id)",
                       "x/" + BRANCH, BRANCH + "\n"):
            self.assertIsNone(QUEUE.pull_number(branch), branch)
        api = Api([job(1, "fmt", "failure")])
        QUEUE.report("o/r", 7, "main", api)
        self.assertEqual(api.posted, [])

    def test_one_comment_names_the_job_its_error_and_the_link(self):
        api = Api([job(1, "fmt", "success"), job(2, "test (windows-latest)", "failure"),
                   job(3, "placements / placements (railcore)", "cancelled"), job(4, "msrv", "skipped"),
                   job(5, "ci-result", "failure")],
                  {2: f"{STAMP}error[E0425]: cannot find value `x`\n"})
        QUEUE.report("o/r", 7, BRANCH, api)
        QUEUE.report("o/r", 7, BRANCH, api)
        self.assertEqual(len(api.posted), 1)
        path, body = api.posted[0]
        self.assertEqual(path, "repos/o/r/issues/42/comments")
        self.assertIn("`test (windows-latest)`: [open the job](https://github.com/o/r/actions/runs/7/job/2)", body)
        self.assertIn("```text\nerror[E0425]: cannot find value x\n```", body)
        # A job stopped at its time limit has no error line and here no log.
        self.assertIn("`placements / placements (railcore)`, stopped before it finished", body)
        for name in ("fmt", "msrv", "ci-result"):
            self.assertNotIn(f"`{name}`", body)
        QUEUE.report("o/r", 8, BRANCH, api)
        self.assertEqual(len(api.posted), 2)

    def test_ci_result_is_named_when_it_alone_failed(self):
        api = Api([job(5, "ci-result", "failure")],
                  {5: f"{STAMP}##[error]unexpected job results: msrv: skipped (expected success)\n"})
        QUEUE.report("o/r", 7, BRANCH, api)
        self.assertIn("```text\nunexpected job results: msrv: skipped (expected success)\n```", api.posted[0][1])

    def test_the_first_error_line(self):
        for expected, lines in (
            ("crate a::b failed", ["##[group]Run cargo", "\x1b[36;1mecho \"##[error]not this\"\x1b[0m", "##[endgroup]",
                                   "all well", "##[error]crate a::b failed", "error: later"]),
            ("FAIL [   0.1s] core::all decode::x", ["\x1b[31;1m        FAIL\x1b[0m [   0.1s] core::all decode::x",
                                                    "##[error]Process completed with exit code 1."]),
            ("Process completed with exit code 143.", ["fine", "##[error]Process completed with exit code 143."]),
            ("", ["fine"]),
        ):
            self.assertEqual(QUEUE.first_error("\n".join(STAMP + line for line in lines)), expected)

    def test_a_hostile_log_line_stays_text(self):
        hostile = "error: ```\u2028`x` \"quoted\" 'single' $(touch /tmp/pwned) ${{ github.token }} @someone \x07" + "y" * 500
        api = Api([job(2, "test ```", "failure")], {2: STAMP + hostile + "\n"})
        QUEUE.report("o/r", 7, BRANCH, api)
        body = api.posted[0][1]
        line = re.search(r"```text\n(.*)\n```\n", body)[1]
        self.assertTrue(line.startswith("error:  x \"quoted\" 'single' $(touch /tmp/pwned)"), line)
        self.assertLessEqual(len(line), 200)
        self.assertNotRegex(line, "[`\x07\u2028]")
        self.assertEqual(body.count("```"), 2)

    def test_the_workflow_keeps_untrusted_text_out_of_the_shell(self):
        text = (ROOT / ".github/workflows/merge-queue-failure.yml").read_text()
        job_text = text.split("\njobs:\n", 1)[1]
        self.assertIn("\npermissions: {}\n", text)
        self.assertIn("    permissions:\n      actions: read\n      pull-requests: write\n    runs-on:", job_text)
        for command in re.findall(r"(?m)^ +(?:- )?run: (.*)$", job_text):
            self.assertNotIn("${{", command)
        # It must run main's script with the write token, never the tested change's.
        self.assertNotIn("ref:", job_text)
        self.assertIn("workflow_run.event == 'merge_group'", job_text)
        ci = (ROOT / ".github/workflows/ci.yml").read_text()
        self.assertTrue(ci.startswith("name: CI\n"))
        self.assertIn("workflows: [CI]\n", text)


if __name__ == "__main__":
    unittest.main()
