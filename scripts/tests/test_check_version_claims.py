"""Synthetic prose and Rust constants for the version claim guard."""
import importlib.util
from pathlib import Path
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location('version_claims', ROOT / 'scripts/check-version-claims.py')
GUARD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(GUARD)


class VersionClaimTests(unittest.TestCase):
    def test_constants_are_read_independently(self):
        self.assertEqual(GUARD.versions('''
            pub const NEWEST_SOLIDCRAFT: [u64; 2] = [1, 12];
            pub const DEFAULT_SOLIDCRAFT: [u64; 2] = [1, 9];
        '''), {'newest': '1.12', 'default': '1.9'})

    def test_missing_constant_fails_closed(self):
        with self.assertRaisesRegex(ValueError, 'NEWEST_SOLIDCRAFT'):
            GUARD.versions('')

    def test_explicit_claims(self):
        cases = [
            ('SolidCraft 0.52 by default', 'default', '0.52'),
            ('SolidCraft 0.60 is the default target', 'default', '0.60'),
            ('default target stays at 0.52', 'default', '0.52'),
            ('default SolidCraft (currently 0.60)', 'default', '0.60'),
            ('default (currently 0.60)', 'default', '0.60'),
            ('newest supported SolidCraft release (0.64)', 'newest', '0.64'),
            ('SolidCraft 0.62 as the newest supported target', 'newest', '0.62'),
            ('0.64 is the newest release', 'newest', '0.64'),
            ('SolidCraft 0.64 (newest)', 'newest', '0.64'),
            ('The newest known release is 0.64.', 'newest', '0.64'),
            ('newest known minor, currently `[0, 64]`', 'newest', '0.64'),
            ('DEFAULT_SOLIDCRAFT (currently 0.60)', 'default', '0.60'),
        ]
        for prose, kind, version in cases:
            with self.subTest(prose=prose):
                self.assertIn((kind, version, 1), list(GUARD.claims(prose)))

    def test_wrapping_markdown_and_line_numbers(self):
        self.assertEqual(list(GUARD.claims('Intro\n**default target** stays at\n`0.52`.')),
                         [('default', '0.52', 3)])

    def test_unrelated_versions_and_feature_gates(self):
        prose = '''Targets down to SolidCraft 0.18.2 remain selectable.
Select an older target with --solidcraft-version 0.52.
SolidCraft 0.44 or newer retains links.
Targets before SolidCraft 0.25.1 get .solidcraft by default.
The newest 50 logs are kept. Default timeout is 120.
SolidCraft 0.64 is supported; the default target is 0.60.
'''
        self.assertEqual(list(GUARD.claims(prose)), [('default', '0.60', 6)])

    def test_repository_claims_and_scope(self):
        self.assertEqual(GUARD.check(ROOT), [])
        paths = {str(p.relative_to(ROOT)) for p in GUARD.doc_files(ROOT)}
        self.assertIn('README.md', paths)
        self.assertIn('docs/guide.md', paths)
        self.assertIn('skills/dutchman-converting/SKILL.md', paths)
        # A release folds the notes into CHANGELOG.md, so name whichever are there now.
        notes = {f'changelog.d/{p.name}' for p in (ROOT / 'changelog.d').glob('*.md')}
        self.assertLessEqual(notes, paths)
        self.assertNotIn('CHANGELOG.md', paths)

    def test_reports_stale_claims_with_expected_versions(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / 'crates/dutchman-solidcraft/src/verify.rs'
            source.parent.mkdir(parents=True)
            source.write_text("pub const NEWEST_SOLIDCRAFT: [u64; 2] = [0, 64];\n"
                              "pub const DEFAULT_SOLIDCRAFT: [u64; 2] = [0, 60];\n")
            (root / 'README.md').write_text(
                'SolidCraft 0.52 by default. The newest supported target is 0.62.\n'
                'Older targets down to 0.18.2 remain supported.\n')
            errors = GUARD.check(root)
            self.assertEqual(len(errors), 2)
            self.assertIn('README.md:1: default SolidCraft claim says 0.52; use 0.60', errors[0])
            self.assertIn('README.md:1: newest SolidCraft claim says 0.62; use 0.64', errors[1])

    def test_ci_runs_guard_in_release_notes(self):
        workflow = (ROOT / '.github/workflows/ci.yml').read_text()
        job = workflow.split('  release-notes:', 1)[1].split('\n  clippy:', 1)[0]
        self.assertIn('python3 scripts/check-version-claims.py', job)
