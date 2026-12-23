"""The daily check's fixed selection, planned from made-up repositories."""
import copy
import os
import sys
import unittest
from unittest import mock

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
import corpus_plan  # noqa: E402

MB = 1024 * 1024
CORPUS = {"source": [{"repo": "o/a", "license": "MIT"},
                     {"repo": "o/b", "license": "GPL-3.0", "exclude": ["old/*"]}]}
SETTINGS = {"light_mb": 4, "heavy_files": 2, "light_files": 3, "format": [
    {"name": "Fusion", "globs": ["*.f3d"], "files": 4, "largest": 2},
    {"name": "Assembly", "globs": ["*.iam"], "files": 1, "largest": 1, "with": ["*.ipt"]},
    {"name": "Rhino", "globs": ["*.3dm"], "files": 3, "largest": 1}]}
TREES = {"o/a": [("big.f3d", 90 * MB), ("mid.f3d", 50 * MB), ("small.f3d", 3 * MB), ("tiny.F3D", MB)],
         "o/b": [("cad/one.f3d", 2 * MB), ("old/huge.f3d", 900 * MB), ("m/top.iam", MB),
                 ("m/in/bolt.ipt", MB), ("elsewhere.ipt", MB)]}


class DailyPlanTest(unittest.TestCase):
    def plan(self, previous=None, settings=SETTINGS, licences=None, heads="head"):
        licences = licences or {"o/a": "MIT", "o/b": "GPL-3.0"}

        def api(path, jq=None):
            repo = "/".join(path.split("/")[1:3])
            if path.endswith("/license"):
                if licences[repo] is None:
                    raise RuntimeError("server error")
                return licences[repo]
            return "main" if jq == ".default_branch" else f"{heads}-{repo}"

        self.listed = []
        def tree(repo, sha):
            self.listed.append((repo, sha))
            return TREES[repo]

        with mock.patch.object(corpus_plan, "gh_api", api), mock.patch.object(corpus_plan, "list_tree", tree):
            return corpus_plan.plan_daily(CORPUS, settings, copy.deepcopy(previous))

    def files(self, plan):
        return {f["path"]: f for c in plan["chunks"] for f in c["files"]}

    def test_largest_first_then_each_source_in_turn(self):
        files = self.files(self.plan())
        self.assertEqual(set(files), {"big.f3d", "mid.f3d", "small.f3d", "cad/one.f3d", "m/top.iam"})
        self.assertEqual(files["m/top.iam"]["with"], ["m/in/bolt.ipt"])
        self.assertEqual(len({f["id"] for f in files.values()}), len(files))

    def test_large_files_convert_one_at_a_time(self):
        plan = self.plan()
        shape = [(c["parallel"], sorted(f["path"] for f in c["files"])) for c in plan["chunks"]]
        self.assertEqual(shape, [(False, ["big.f3d", "mid.f3d"]),
                                 (True, ["cad/one.f3d", "m/top.iam", "small.f3d"])])

    def test_formats_without_a_file_are_named(self):
        self.assertEqual([(f["name"], f["files"]) for f in self.plan()["formats"]],
                         [("Fusion", 4), ("Assembly", 1), ("Rhino", 0)])

    def test_the_last_green_plan_is_used_again(self):
        first = self.plan()
        self.assertEqual(self.plan(first, heads="newer"), first)
        self.assertEqual(self.listed, [])

    def test_changed_settings_choose_again_at_the_same_commits(self):
        settings = copy.deepcopy(SETTINGS)
        settings["format"][0]["files"] = 5
        plan = self.plan(self.plan(), settings, heads="newer")
        self.assertIn("tiny.F3D", self.files(plan))
        self.assertEqual(self.listed, [("o/a", "head-o/a"), ("o/b", "head-o/b")])

    def test_a_relicensed_source_drops_out(self):
        changed = {"o/a": "MIT", "o/b": "NOASSERTION"}
        for previous in (None, self.plan()):
            plan = self.plan(previous, licences=changed)
            self.assertEqual({f["source"] for f in self.files(plan).values()}, {"o/a"})
            self.assertEqual(plan["sources"][1]["status"], "skipped")

    def test_a_failed_licence_look_never_shrinks_the_selection(self):
        failed = {"o/a": "MIT", "o/b": None}
        first = self.plan()
        self.assertEqual(self.files(self.plan(first, licences=failed)), self.files(first))
        with self.assertRaises(RuntimeError):
            self.plan(licences=failed)


if __name__ == "__main__":
    unittest.main()
