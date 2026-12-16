"""scripts/release-branch.sh moves latest-release to newer versions only, by number."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/release-branch.sh"
# A throwaway repository: a fixed identity and no user or system configuration (or hooks).
ENV = {
    **os.environ,
    "GIT_CONFIG_GLOBAL": os.devnull,
    "GIT_CONFIG_NOSYSTEM": "1",
    "GIT_AUTHOR_NAME": "Release test",
    "GIT_AUTHOR_EMAIL": "release-test@example.com",
    "GIT_COMMITTER_NAME": "Release test",
    "GIT_COMMITTER_EMAIL": "release-test@example.com",
}


class ReleaseBranch(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.remote = Path(folder.name) / "remote.git"
        self.clone = Path(folder.name) / "clone"
        self.git("init", "-q", "--bare", str(self.remote), cwd=folder.name)
        self.git("init", "-q", str(self.clone), cwd=folder.name)
        self.git("remote", "add", "origin", str(self.remote))
        # main: root - main - v0.4.0 - v0.10.0. A release branch off root: v0.3.0 - v0.3.1,
        # which main never merges (as with the real v0.3.0 and v0.4.0).
        root = self.commit("root")
        self.main = self.commit("main", root)
        self.v030 = self.commit("release 0.3.0", root)
        self.v031 = self.commit("fix 0.3.1", self.v030)
        self.v040 = self.commit("release 0.4.0", self.main)
        for tag, commit in [
            ("v0.3.0", self.v030),
            ("v0.3.0-rc.10", self.v030),
            ("v0.3.1", self.v031),
            ("v0.4.0", self.v040),
            ("v0.4.0-rc.7", self.v040),
            ("v0.10.0", self.commit("release 0.10.0", self.v040)),
        ]:
            self.git("tag", tag, commit)

    def git(self, *args, cwd=None):
        result = subprocess.run(["git", *args], cwd=cwd or self.clone, env=ENV,
                                check=True, capture_output=True, text=True, timeout=10)
        return result.stdout.strip()

    def commit(self, message, *parents):
        tree = self.git("hash-object", "-t", "tree", "-w", "--stdin")
        args = ["commit-tree", tree, "-m", message]
        for parent in parents:
            args += ["-p", parent]
        return self.git(*args)

    def move(self, tag):
        result = subprocess.run(["bash", str(SCRIPT), tag], cwd=self.clone, env=ENV,
                                check=True, capture_output=True, text=True, timeout=10)
        return result.stdout.strip()

    def branch(self):
        return self.git("rev-parse", "refs/heads/latest-release", cwd=self.remote)

    def test_the_first_release_creates_the_branch(self):
        out = self.move("v0.3.0")
        self.assertEqual(self.branch(), self.v030)
        self.assertIn("now points at v0.3.0", out)

    def test_a_newer_release_on_main_replaces_one_tagged_on_a_release_branch(self):
        self.move("v0.3.0")
        out = self.move("v0.4.0")
        self.assertEqual(self.branch(), self.v040)
        self.assertIn(f"now points at v0.4.0 ({self.v040})", out)

    def test_a_fix_release_for_an_older_line_leaves_the_branch(self):
        self.move("v0.4.0")
        out = self.move("v0.3.1")
        self.assertEqual(self.branch(), self.v040)
        self.assertIn("holds v0.4.0, which is not older than v0.3.1", out)

    def test_versions_compare_as_numbers(self):
        self.move("v0.10.0")
        self.move("v0.4.0")
        self.assertEqual(self.git("tag", "--points-at", self.branch()), "v0.10.0")

    def test_a_fix_release_on_its_own_line_moves_the_branch(self):
        self.move("v0.3.0")
        self.move("v0.3.1")
        self.assertEqual(self.branch(), self.v031)

    def test_the_same_release_again_changes_nothing(self):
        self.move("v0.4.0")
        out = self.move("v0.4.0")
        self.assertEqual(self.branch(), self.v040)
        self.assertIn("already points at v0.4.0", out)

    def test_a_candidate_tag_never_moves_the_branch(self):
        self.move("v0.3.0")
        out = self.move("v0.4.0-rc.7")
        self.assertEqual(self.branch(), self.v030)
        self.assertIn("not a final release tag", out)

    def test_a_branch_moved_to_an_untagged_commit_does_not_hold_it_back(self):
        self.git("push", "-q", "origin", f"{self.main}:refs/heads/latest-release")
        self.move("v0.3.0")
        self.assertEqual(self.branch(), self.v030)

    def test_a_missing_tag_stops_without_moving_the_branch(self):
        self.move("v0.3.0")
        result = subprocess.run(["bash", str(SCRIPT), "v9.9.9"], cwd=self.clone, env=ENV,
                                capture_output=True, text=True, timeout=10)
        self.assertEqual(result.returncode, 1)
        self.assertIn("There is no tag v9.9.9", result.stderr)
        self.assertEqual(self.branch(), self.v030)


if __name__ == "__main__":
    unittest.main()
