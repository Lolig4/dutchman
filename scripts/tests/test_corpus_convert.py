import io
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock
import zipfile

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
import corpus_convert  # noqa: E402


class ClassifyTest(unittest.TestCase):
    def test_a_written_design_with_parts_left_out_is_converted(self):
        partial = {"ok": False, "output": {"format": "solidcraft"}, "verification": {"status": "partial"}}
        self.assertEqual(corpus_convert.classify(3, partial, ""), "converted")
        self.assertEqual(corpus_convert.classify(0, {"ok": True}, ""), "converted")

    def test_a_design_that_was_not_written_is_failed(self):
        refused = {"ok": False, "error": {"message": "cannot read"}}
        for code, report in ((1, refused), (3, refused), (3, None), (0, None)):
            self.assertEqual(corpus_convert.classify(code, report, ""), "failed")


def design(path, features, occurrences=(), blobs=None):
    with zipfile.ZipFile(path, "w") as z:
        z.writestr("document.json", json.dumps({"features": features, "occurrences": list(occurrences)}))
        for name, text in (blobs or {}).items():
            z.writestr(name, text)


class DesignCountsTest(unittest.TestCase):
    def counts(self, *args, **kwargs):
        with tempfile.TemporaryDirectory() as folder:
            path = os.path.join(folder, "a.sc")
            design(path, *args, **kwargs)
            return corpus_convert.design_counts(path)

    def test_imported_solids_and_placed_parts(self):
        solids = "#1=MANIFOLD_SOLID_BREP('a',#2);\n#3=BREP_WITH_VOIDS('b',#4);\n"
        self.assertEqual(self.counts([{"type": "import", "step_blob": "blobs/a.step", "component": 2}],
                                     [{"component": 2}, {"component": 2}, {"component": 9}],
                                     {"blobs/a.step": solids}), {"solids": 2, "parts": 2})

    def test_a_holder_around_nothing_is_empty(self):
        self.assertEqual(self.counts([{"type": "import", "step_blob": "blobs/a.step", "component": 1}],
                                     [{"component": 1}], {"blobs/a.step": "#1=PRODUCT('a');"}),
                         {"solids": 0, "parts": 0})
        self.assertEqual(self.counts([{"type": "sketch"}]), {"solids": 0, "parts": 0})

    def test_surfaces_are_a_part_without_a_solid(self):
        self.assertEqual(self.counts([{"type": "import", "step_blob": "blobs/a.step", "component": 1}],
                                     [{"component": 1}], {"blobs/a.step": "#1=SHELL_BASED_SURFACE_MODEL('',(#2));"}),
                         {"solids": 0, "parts": 1})

    def test_steps_that_make_a_body_count_without_an_import(self):
        self.assertEqual(self.counts([{"type": "extrude"}, {"type": "extrude", "suppressed": True}]),
                         {"solids": 1, "parts": 0})

    def test_an_unreadable_design_has_no_counts(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "a.sc"
            path.write_text("not a design")
            self.assertEqual(corpus_convert.design_counts(path), {})

    def test_a_block_boundary_neither_hides_nor_repeats_a_solid(self):
        text = b"x" * 30 + b"MANIFOLD_SOLID_BREP(" + b"y" * 90 + b"BREP_WITH_VOIDS (" + b"z" * 9
        for block in range(1, len(text) + 1):
            self.assertEqual(corpus_convert.count_shapes(io.BytesIO(text), block), (2, 0), block)


class ChunkTest(unittest.TestCase):
    """Runs a whole chunk with a made-up converter; needs /usr/bin/time, as the workflow does."""

    CONVERTER = """#!/usr/bin/env python3
import json, sys, zipfile
source, out = sys.argv[2], sys.argv[sys.argv.index("-o") + 1]
if "bad" in source:
    print(json.dumps({"ok": False, "error": {"message": "cannot read"}})); sys.exit(1)
with zipfile.ZipFile(out, "w") as z:
    z.writestr("document.json", json.dumps({"features": [{"type": "box"}]}))
print(json.dumps({"ok": True}))
"""

    @unittest.skipUnless(os.path.exists("/usr/bin/time"), "needs /usr/bin/time")
    def test_a_parallel_chunk_writes_every_result(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            converter = root / "dutchman"
            converter.write_text(self.CONVERTER)
            converter.chmod(0o755)
            names = ["a.f3d", "bad.f3d", "c.iam", "gone.f3d"]
            files = [{"id": n, "source": "o/r", "path": n, "size": 1, "preset": "standard", "sha": "s"}
                     for n in names]
            files[2]["with"] = ["a.f3d"]
            (root / "plan.json").write_text(json.dumps({"chunks": [
                {"chunk": "001", "parallel": True, "files": files}]}))
            checkout = root / "checkout"
            checkout.mkdir()

            def fetch(work, repo, sha, paths):
                self.assertEqual(paths, ["a.f3d", "bad.f3d", "c.iam", "gone.f3d"])
                for name in names[:3]:
                    (checkout / name).write_text("x")
                return str(checkout)

            argv = ["x", "--plan", str(root / "plan.json"), "--chunk", "001", "--dutchman", str(converter),
                    "--out", str(root / "out")]
            with mock.patch.object(corpus_convert, "fetch_repo", fetch), mock.patch.object(sys, "argv", argv), \
                    mock.patch("sys.stdout", io.StringIO()):
                corpus_convert.main()
            metas = {n: json.loads((root / "out" / (n + ".meta.json")).read_text()) for n in names}
            # An assembly may still read a part file after that file's own conversion.
            self.assertEqual([p.name for p in checkout.iterdir()], ["a.f3d"])
        self.assertEqual([metas[n]["status"] for n in names], ["converted", "failed", "converted", "failed"])
        self.assertEqual((metas["a.f3d"]["solids"], metas["a.f3d"]["parts"]), (1, 0))
        self.assertGreater(metas["a.f3d"]["peak_rss_kb"], 0)
        self.assertEqual([bool(metas[n].get("not_run")) for n in names], [False, False, False, True])


if __name__ == "__main__":
    unittest.main()
