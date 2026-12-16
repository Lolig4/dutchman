"""Synthetic process results for CLI integrations."""
import importlib.util
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


def load(name):
    spec = importlib.util.spec_from_file_location(name, ROOT / 'scripts' / (name + '.py'))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class ConversionExitTests(unittest.TestCase):
    def test_corpus_keeps_partial_report(self):
        converter = load('corpus_convert')
        report = {'ok': False, 'completeness': {'unplaced': {'Panel': 2}},
                  'verification': {'status': 'partial'}}
        self.assertEqual(converter.classify(3, report, ''), 'converted')
        self.assertEqual(converter.classify(1, report, ''), 'failed')
        self.assertEqual(converter.classify(3, None, ''), 'failed')
        meta = dict(id='synthetic', source='test', path='panel.f3d', status='converted', exit_code=3)
        row = load('corpus_report').summarize(meta, report, '')
        self.assertEqual(row['unplaced'], {'Panel': 2})
        self.assertIn('Unplaced part: Panel (2)', row['blockers'])

    def test_workflow_recovery_requires_three(self):
        # Execute each workflow's actual recovery condition with a synthetic validator.
        for name in ('gate', 'placements'):
            for line in (ROOT / '.github/workflows' / (name + '.yml')).read_text().splitlines():
                if '|| { status=$?;' not in line:
                    continue
                recovery = line.strip().removeprefix('|| ').removesuffix(' \\')
                recovery = recovery.split('&& python3')[0] + '&& true; }'
                for code in (0, 1, 2, 3, 130):
                    result = subprocess.run(['bash', '-c', f'(exit {code}) || {recovery}'])
                    self.assertEqual(result.returncode == 0, code in (0, 3))

    def test_roundtrip_continues_after_three(self):
        with tempfile.TemporaryDirectory() as directory:
            folder = Path(directory)
            converter, evaluator = folder / 'convert', folder / 'eval'
            converter.write_text('#!/bin/sh\nexit 3\n')
            evaluator.write_text('#!/bin/sh\necho opened >&2\nexit 1\n')
            converter.chmod(0o755)
            evaluator.chmod(0o755)
            result = subprocess.run(['bash', str(ROOT / 'scripts/solidcraft-roundtrip.sh'),
                                     str(evaluator), str(converter), 'synthetic=1:6:0,0,0:1,1,1'],
                                    capture_output=True, text=True)
            self.assertIn('Converted with unplaced parts', result.stderr)
            self.assertIn('opened', result.stderr)
            self.assertEqual(result.returncode, 1)  # Evaluation failures still fail.
