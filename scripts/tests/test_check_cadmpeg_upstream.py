"""check-cadmpeg-upstream.py against a small repository made here: no network, GitHub answers are given."""

import importlib.util
import subprocess
import tempfile
import unittest
from unittest.mock import patch
from pathlib import Path

spec = importlib.util.spec_from_file_location("pin_check", Path(__file__).resolve().parent.parent / "check-cadmpeg-upstream.py")
pin_check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(pin_check)

STATES = {1: "merged", 2: "open", 3: "closed"}


class ForkOnlyCommits(unittest.TestCase):
    def setUp(self):
        real_check = pin_check.check
        github = patch.object(pin_check, "check", side_effect=lambda *args, **kwargs:
                              real_check(*args, **{**kwargs, "state": STATES.get}))
        github.start()
        self.addCleanup(github.stop)
        self.temp = tempfile.TemporaryDirectory()
        self.repo = self.temp.name
        self.git("init", "-q", "-b", "main")
        self.commit("base")
        self.git("checkout", "-q", "-b", "fork")

    def tearDown(self):
        self.temp.cleanup()

    def git(self, *args):
        identity = ["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false"]
        return subprocess.run(["git", "-C", self.repo, *identity, *args], check=True, capture_output=True, text=True, timeout=10).stdout.strip()

    def commit(self, message):
        path = Path(self.repo, f"f{len(list(Path(self.repo).iterdir()))}")
        path.write_text(message)
        self.git("add", path.name)
        self.git("commit", "-q", "-m", message)
        return self.git("rev-parse", "HEAD")

    def failing(self):
        total, failing = pin_check.check(self.repo, "main", "fork", state=STATES.get)
        return total, [(subject, why) for _, subject, why in failing]

    def test_trailers(self):
        self.commit("merged\n\nUpstream: cadmpeg/cadmpeg#1")
        self.commit("open\n\nUpstream: cadmpeg/cadmpeg#2")
        self.commit("kept here\n\nUpstream: none: only our build needs it")
        self.commit("closed\n\nUpstream: cadmpeg/cadmpeg#3")
        self.commit("silent")
        self.commit("no reason\n\nUpstream: none:")
        total, failing = self.failing()
        self.assertEqual(total, 6)
        self.assertEqual(failing, [("closed", "#3 is closed"), ("silent", "no Upstream line"), ("no reason", "no Upstream line")])

    def test_a_cherry_pick_passes_on_its_source(self):
        source = self.commit("source\n\nUpstream: cadmpeg/cadmpeg#2")
        self.git("checkout", "-q", "main")
        self.git("checkout", "-q", "-b", "stack")
        self.commit(f"picked\n\n(cherry picked from commit {source})")
        total, failing = pin_check.check(self.repo, "main", "stack", state=STATES.get)
        self.assertEqual((total, failing), (1, []))

    def test_an_unanswered_question_is_not_a_pass(self):
        self.commit("unknown\n\nUpstream: cadmpeg/cadmpeg#9")
        self.assertEqual(self.failing()[1], [("unknown", "#9 is unverified (GitHub did not answer)")])

    def test_warning_refusal_and_override(self):
        self.commit("silent")
        args = ["--repo", self.repo, "--upstream-ref", "main", "--pin", "fork"]
        self.assertEqual(pin_check.main(args), 0)
        self.assertEqual(pin_check.main(args + ["--strict"]), 1)
        self.assertEqual(pin_check.main(args + ["--strict", "--override", "release day"]), 0)

    def test_pinned_rev(self):
        line = 'cadmpeg-core = { git = "https://github.com/raykholo/cadmpeg", rev = "%s" }\n' % ("a" * 40)
        self.assertEqual(pin_check.pinned_rev(line), "a" * 40)
        self.assertIsNone(pin_check.pinned_rev('cadmpeg-core = { git = "https://github.com/cadmpeg/cadmpeg", rev = "%s" }' % ("a" * 40)))


if __name__ == "__main__":
    unittest.main()
