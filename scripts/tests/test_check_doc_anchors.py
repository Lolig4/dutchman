import importlib.util
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location('check_doc_anchors', ROOT / 'scripts/check-doc-anchors.py')
mod = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(mod)


class AnchorsTests(unittest.TestCase):
    def test_github_headings(self):
        text = '# Hello, *World*!\n## Hello, World!\n## Hello, World!-1\n## Hello, World!\nCafé `code`\n===\n'
        self.assertEqual(mod.anchors(text), {
            'hello-world', 'hello-world-1', 'hello-world-1-1',
            'hello-world-2', 'café-code',
        })

    def test_code_comments_and_explicit_anchors(self):
        text = ('<!-- # Hidden -->\n```md\n# Hidden\n[x](missing)\n```\n'
                '~~~\n# Hidden\n~~~\n<a id="custom"></a>\n# Real\n`[x](missing)`\n')
        self.assertEqual(mod.anchors(text), {'custom', 'real'})
        self.assertEqual(list(mod.links(text)), [])

    def test_destinations(self):
        text = ('[inline](file(one).md#heading "title")\n'
                '[angle](<a file.md>)\n![image](image.png)\n'
                '[named][ref]\n[ref][]\n[ref]\n[ref]: target.md\n'
                '<a href="page.md#one">page</a>\n<img src="image.png">\n')
        urls = [url for url, _ in mod.links(text)]
        for url in ('file(one).md#heading', 'a file.md', 'image.png', 'target.md', 'page.md#one'):
            self.assertIn(url, urls)
        self.assertEqual(urls.count('target.md'), 3)

    def test_repository_resolution_and_diagnostics(self):
        # Keep synthetic fixtures inside the lane's scratch directory.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'docs/nested').mkdir(parents=True)
            (root / 'release-notes').mkdir()
            (root / 'README.md').write_text('[ok](docs/a%20file.md#hello-1)\n[bad](missing.md)\n')
            (root / 'CONTRIBUTING.md').write_text('[web](https://example.test/no)\n[mail](mailto:a@example.test)\n')
            (root / 'docs/a file.md').write_text('# Hello\n# Hello\n[bad](#missing)\n')
            (root / 'docs/nested/test.md').write_text('[up](../../README.md)\n')
            (root / 'release-notes/1.md').write_text('[bad](../gone.md)\n')
            files, errors = mod.check(root)
            self.assertEqual(len(files), 5)
            self.assertEqual(len(errors), 3)
            self.assertIn('README.md:2: missing.md: file does not exist', errors)
            self.assertIn('docs/a file.md:3: #missing: heading does not exist', errors)


if __name__ == '__main__':
    unittest.main()
