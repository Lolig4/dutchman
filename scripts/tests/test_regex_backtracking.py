"""Compatibility and bounded-time checks for ambiguous script patterns."""
import ast
import importlib.util
import itertools
from pathlib import Path
import re
import subprocess
import sys
import unittest

SCRIPTS = Path(__file__).resolve().parents[1]


def pattern(file, prefix):
    tree = ast.parse((SCRIPTS / file).read_text())
    return next(node.value for node in ast.walk(tree)
                if isinstance(node, ast.Constant) and isinstance(node.value, str)
                and node.value.startswith(prefix))


def load(file):
    spec = importlib.util.spec_from_file_location('regex_subject', SCRIPTS / file)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


TIMELINE = pattern('written-design-compare.py', r'timeline feature')
ARRAY = pattern('check-version-gates.py', r'\[\s*')
CONDITION = pattern('tests/test_release_window.py', '^    if:')
OLD_TIMELINE = r'timeline feature\(s\) failed[^\n]*\n((?:  [^\n]*\n?)+)'
OLD_ARRAY = r'\[\s*(\d+)\s*,\s*(\d+)\s*(?:,\s*(\d+)\s*,?)?\s*\]'
OLD_CONDITION = r'^    if:\s*([^\n]*)(\n(?:(?:      [^\n]*|[ \t]*)\n)*)?'


def old_expected(body):
    result = set()
    active = False
    for line in body.splitlines():
        heading = re.match(r'^#{1,6}\s+(.+?)\s*#*$', line)
        if heading:
            active = heading[1].strip().lower() == 'expected changes'
        elif active:
            match = re.match(r'^\s*[-*]\s+`?([^`]+?)`?\s*:\s*(\S.*)$', line)
            if match:
                result.add(match[1].strip())
    return result


class RegexBacktrackingTests(unittest.TestCase):
    def test_compatibility(self):
        compare = load('compare-pin-corpus.py')
        for size in range(6):
            for chars in itertools.product(' a`:', repeat=size):
                body = '# expected changes\n- ' + ''.join(chars)
                self.assertEqual(compare.expected_changes(body), old_expected(body), repr(body))
        for tail in ('', ' ', '###', ' ###', '### ', '\t##\t'):
            body = '# expected changes' + tail + '\n- file: reason'
            self.assertEqual(compare.expected_changes(body), old_expected(body))
        for old, new, prefix, alphabet in (
            (OLD_TIMELINE, TIMELINE, 'timeline feature(s) failed\n', ' a\n'),
            (OLD_ARRAY, ARRAY, '[1,2', ' 3,]'),
            (OLD_CONDITION, CONDITION, '    if: true\n', ' \t\nx'),
        ):
            for size in range(6):
                for chars in itertools.product(alphabet, repeat=size):
                    text = prefix + ''.join(chars)
                    self.assertEqual(re.findall(old, text, re.M), re.findall(new, text, re.M), repr(text))

    def test_long_adversarial_inputs(self):
        # A child deadline stops regressions even if the regex engine holds the GIL.
        subprocess.run([sys.executable, '-B', str(Path(__file__).resolve()), '--probe'],
                       check=True, timeout=5)


def probe():
    n = 100_000
    assert re.search(TIMELINE, 'timeline feature(s) failed\n  ' + ' ' * n)
    assert not re.search(ARRAY, '[1,2' + ' ' * n + '!')
    assert re.search(CONDITION, '    if: true\n' + ' ' * n + '!', re.M)
    compare = load('compare-pin-corpus.py')
    assert compare.expected_changes('# expected changes' + ' ' * n + '#\n- file: reason') == {'file'}
    assert not compare.expected_changes('# expected changes\n- ' + 'a' * n + ' ' * n + '!')


if __name__ == '__main__':
    if '--probe' in sys.argv:
        probe()
    else:
        unittest.main()
