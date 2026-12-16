import contextlib
import io
import importlib.util
from unittest.mock import patch
import pathlib
import tempfile
import unittest

SCRIPT = pathlib.Path(__file__).resolve().parent.parent / "check-safe-output.py"
spec = importlib.util.spec_from_file_location("check_safe_output", SCRIPT)
check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check)


class SafeOutputCheck(unittest.TestCase):
    def count(self, text):
        with tempfile.TemporaryDirectory() as folder:
            path = pathlib.Path(folder) / "x.rs"
            path.write_text(text, encoding="utf-8")
            return check.count(path)

    def test_a_planted_direct_write_is_counted(self):
        self.assertEqual(self.count('fn f() { std::fs::write("a", b"b").unwrap(); }\n'), 1)
        self.assertEqual(self.count("let f = std::fs::File::create(p)?;\n"), 1)
        self.assertEqual(self.count("let o = std::fs::OpenOptions::new();\n"), 1)
        self.assertEqual(self.count("std::fs::remove_file(p).ok();\n"), 1)

    def test_tests_and_comments_are_not(self):
        self.assertEqual(self.count("// std::fs::write(a, b)\n"), 0)
        self.assertEqual(self.count("fn a() {}\n#[cfg(test)]\nmod t { fn f() { std::fs::write(a, b); } }\n"), 0)

    def test_the_repository_is_within_its_allowlist(self):
        allow = check.allowed()
        for name, n in check.counts().items():
            self.assertEqual(n, allow.get(name, 0), name)



GUARD = check


class SafeOutputTests(unittest.TestCase):
    def check_allowance(self, found, allowed):
        output = io.StringIO()
        with patch.object(GUARD, 'counts', return_value=found), \
                patch.object(GUARD, 'allowed', return_value=allowed), \
                patch.object(GUARD.sys, 'argv', ['check-safe-output.py']), \
                contextlib.redirect_stdout(output):
            result = GUARD.main()
        return result, output.getvalue()

    def test_over_allowance_fails(self):
        result, output = self.check_allowance({'file.rs': 3}, {'file.rs': 2})
        self.assertEqual(result, 1)
        self.assertIn('file.rs: 3 direct file write/rename/delete call(s), 2 allowed', output)

    def test_under_allowance_fails_with_exact_count(self):
        for count in (0, 1):
            with self.subTest(count=count):
                found = {'file.rs': count} if count else {}
                result, output = self.check_allowance(found, {'file.rs': 2})
                self.assertEqual(result, 1)
                self.assertIn(f'lower the allowance for file.rs to {count}', output)
                self.assertNotIn('note:', output)

    def test_exact_allowance_passes(self):
        result, output = self.check_allowance({'file.rs': 2}, {'file.rs': 2})
        self.assertEqual(result, 0)
        self.assertEqual(output, '')

    def test_unlisted_calls_fail(self):
        result, output = self.check_allowance({'file.rs': 1}, {})
        self.assertEqual(result, 1)
        self.assertIn('0 allowed', output)


if __name__ == '__main__':
    unittest.main()
