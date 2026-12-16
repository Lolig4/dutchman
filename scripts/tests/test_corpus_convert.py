import os
import sys
import unittest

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


if __name__ == "__main__":
    unittest.main()
