"""Select platform-sensitive changes for the Windows tests."""
import importlib.util
import itertools
from pathlib import Path
import re
import subprocess
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location('platform_tests', ROOT / 'scripts/ci-platform-tests.py')
SELECTOR = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(SELECTOR)


class PlatformTests(unittest.TestCase):
    def test_test_layouts_and_manifests(self):
        for path in ('crates/a/tests/http.rs', 'scripts/tests/test_guard.py',
                     'Cargo.toml', 'Cargo.lock', '.github/workflows/ci.yml'):
            self.assertEqual(SELECTOR.required({path: ('', '# comment')}), False)

    def test_platform_lines_in_either_revision(self):
        for code in ('#[cfg(windows)]', '#[cfg(unix)]', 'std::process::Command',
                     'use std::fs;', 'std::path::PathBuf', 'path.join("x")'):
            for texts in ((code, ''), ('', code)):
                self.assertTrue(SELECTOR.required({'crates/a/src/lib.rs': texts}))

    def test_changed_lines_only(self):
        before = 'use std::fs;\nfn value() -> u8 { 1 }'
        self.assertFalse(SELECTOR.required({'crates/a/src/lib.rs':
                                         (before, before.replace('{ 1 }', '{ 2 }'))}))

    def test_platform_modules_and_packaging(self):
        for path in ('crates/dutchman/src/platform/windows.rs',
                     'crates/dutchman/src/onshape.rs', 'assets/windows/dutchman.wxs'):
            self.assertTrue(SELECTOR.required({path: ('old', 'new')}))

    def test_platform_dependency_changes(self):
        for path, text in (('Cargo.toml', '[target.\'cfg(windows)\'.dependencies]\nwinapi = "1"'),
                           ('Cargo.lock', '[[package]]\nname = "windows-sys"\nversion = "1"')):
            self.assertTrue(SELECTOR.required({path: ('', text)}))
        self.assertFalse(SELECTOR.required({'Cargo.toml': ('', '[dependencies]\nserde = "1"')}))

    def test_windows_label(self):
        with patch.object(SELECTOR.subprocess, 'run', return_value=subprocess.CompletedProcess([], 0)), \
             patch.object(SELECTOR.subprocess, 'check_output', return_value=b''):
            self.assertEqual(SELECTOR.select('base', labels=('windows',)), True)

    def test_other_writer_and_docs_changes_keep_existing_coverage(self):
        for path in ('docs/guide.md', 'crates/a/src/math.rs', 'crates/dutchman-solidcraft/src/document.rs'):
            self.assertEqual(SELECTOR.required({path: ('fn old() {}', 'fn new() {}')}), False)
        code = 'if target >= V0_25_1 { old(); }'
        self.assertEqual(SELECTOR.required({'crates/dutchman-solidcraft/src/document.rs':
                                          (code, code + '\n// explanation')}), False)

    def test_unchanged_inline_tests_do_not_expand_math_changes(self):
        before = 'fn number() -> u8 { 1 }\n#[cfg(test)] mod checks { #[test] fn smoke() {} }'
        after = before.replace('{ 1 }', '{ 2 }')
        self.assertEqual(SELECTOR.required({'crates/a/src/math.rs': (before, after)}), False)
        after = before.replace('fn smoke() {}', 'fn smoke() { assert!(true); }')
        self.assertEqual(SELECTOR.required({'crates/a/src/math.rs': (before, after)}), False)

    def test_docs_examples_do_not_select_platform_coverage(self):
        self.assertEqual(SELECTOR.required({'docs/guide.md': ('', 'Use std::fs or #[cfg(windows)]')}), False)

    def test_unreadable_diff_fails_open(self):
        with patch.object(SELECTOR.subprocess, 'run', return_value=subprocess.CompletedProcess([], 0)), \
             patch.object(SELECTOR.subprocess, 'check_output', side_effect=subprocess.CalledProcessError(1, 'git')):
            self.assertEqual(SELECTOR.select('base'), True)

    def test_multiline_cfg_changes(self):
        before = '#[cfg(\n target_os = "windows"\n)]'
        after = before.replace('windows', 'linux')
        self.assertTrue(SELECTOR.required({'crates/a/src/lib.rs': (before, after)}))

    def test_missing_base_fails_open(self):
        with patch.object(SELECTOR.subprocess, 'run', return_value=subprocess.CompletedProcess([], 1)):
            self.assertEqual(SELECTOR.select('missing'), True)

    def test_deletion_and_rename_read_both_trees(self):
        def run(args, **kwargs):
            if args[1] == 'cat-file':
                return subprocess.CompletedProcess(args, 0)
            revision = args[-1]
            return subprocess.CompletedProcess(args, 0 if revision.startswith('base:') else 1,
                                               stdout=b'use std::fs;')
        with patch.object(SELECTOR.subprocess, 'run', side_effect=run), \
             patch.object(SELECTOR.subprocess, 'check_output', return_value=b'crates/a/src/old.rs\0') as diff:
            self.assertEqual(SELECTOR.select('base'), True)
            diff.assert_called_once_with(['git', 'diff', '--no-renames', '--name-only', '-z', 'base', 'HEAD'])

    def test_workflow_conditions_and_matrices(self):
        workflow = (ROOT / '.github/workflows/ci.yml').read_text()
        for event in ('pull_request', 'merge_group', 'push'):
            # `again`: the merge queue passed the Linux set on this commit, which only a push to main sees.
            # `slow`: the run includes the slow checks, which an ordinary pull request leaves to the queue.
            for selected, again, slow in itertools.product((False, True), repeat=3):
                if (again and (event != 'push' or selected)) or (not slow and event != 'pull_request'):
                    continue
                values = {'github.event_name': event, 'needs.changes.outputs.full': str(event == 'push').lower(),
                          'needs.changes.outputs.code': 'true', 'needs.changes.outputs.rust': 'true',
                          'needs.changes.outputs.platform': str(selected).lower(),
                          'needs.changes.outputs.queue_checks': str(slow).lower(),
                          'needs.changes.outputs.macos': str(selected).lower(),
                          'needs.changes.outputs.test_passed': str(again).lower(),
                          'needs.changes.outputs.roundtrip_passed': str(again).lower()}
                def evaluate(expression):
                    for key, value in values.items():
                        expression = expression.replace(key, repr(value))
                    return eval(expression.replace('&&', 'and').replace('||', 'or'), {'__builtins__': {}})
                def condition(job):
                    block = workflow.split('  ' + job + ':\n', 1)[1]
                    return next(line[8:] for line in block.splitlines() if line.startswith('    if: '))
                self.assertEqual(evaluate(condition('test-macos')),
                                 event == 'push' or (event == 'pull_request' and selected))
                self.assertEqual(evaluate(condition('solidcraft-roundtrip')), slow and not again)
                test = workflow.split('  test:\n', 1)[1].split('  test-arm:', 1)[0]
                expression = re.search(r'fromJSON\((.*)\)', test).group(1)
                self.assertEqual('windows-latest' in evaluate(expression),
                                 event == 'push' or (slow and selected))
                self.assertEqual('ubuntu-latest' in evaluate(expression), not again)
                roundtrip = workflow.split('  solidcraft-roundtrip:\n', 1)[1].split('  placements:', 1)[0]
                self.assertIn('- version: "0.18.2"', roundtrip)
                self.assertIn('- version: newest', roundtrip)
