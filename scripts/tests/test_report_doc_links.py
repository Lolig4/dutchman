"""Keep documentation references emitted in desktop reports resolvable offline."""

import re
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
DOC = re.compile(r"docs/([\w/-]+\.md(?:#[\w-]+)?)")
PAGE = re.compile(r'page:\s*"([\w/-]+\.md(?:#[\w-]+)?)"')


def anchors(markdown):
    """GitHub heading slugs (including duplicate suffixes) and explicit HTML ids."""
    result = set(re.findall(r'(?:id|name)=[\"\']([^\"\']+)', markdown))
    counts = {}
    fenced = False
    for line in markdown.splitlines():
        if line.lstrip().startswith(('```', '~~~')):
            fenced = not fenced
        if fenced:
            continue
        heading = re.match(r'^#{1,6}\s+(.+?)(?:\s+#+)?$', line)
        if heading:
            text = re.sub(r'<[^>]+>', '', heading.group(1)).lower()
            slug = re.sub(r'[^\w\- ]', '', text).replace(' ', '-')
            count = counts.get(slug, 0)
            counts[slug] = count + 1
            result.add(f'{slug}-{count}' if count else slug)
    return result


def report_targets(root):
    # Scan report producers as well as the desktop: raw loss prose is passed through
    # when no plain-note row matches it. Read source instead of converting CAD files,
    # so even messages for rare failures and unsupported features are covered.
    for crate in ('dutchman', 'dutchman-core', 'dutchman-solidcraft', 'dutchman-gui'):
        for source in sorted((root / 'crates' / crate / 'src').rglob('*.rs')):
            if source.name == 'tests.rs' or 'tests' in source.parts:
                continue  # Updater fixtures name deliberately nonexistent documentation.
            for number, line in enumerate(source.read_text().splitlines(), 1):
                if line.lstrip().startswith(('//', '*')):
                    continue
                for match in DOC.finditer(line):
                    yield source, number, match.group(1)
                for match in PAGE.finditer(line):
                    yield source, number, match.group(1)
    for source in sorted((root / 'crates/dutchman-gui/locales').glob('*.json')):
        for match in DOC.finditer(source.read_text()):
            yield source, 0, match.group(1)


class ReportDocLinks(unittest.TestCase):
    def test_report_documentation_targets_exist(self):
        targets = list(report_targets(ROOT))
        self.assertTrue(targets, 'No report documentation references were checked')
        self.assertIn('fusion.md#linked-components', {target for _, _, target in targets})
        self.assertIn('desktop.md#provided-as-is-and-your-files',
                      {target for _, _, target in targets})
        for source, line, target in targets:
            with self.subTest(source=str(source.relative_to(ROOT)), line=line, target=target):
                page, _, fragment = target.partition('#')
                path = ROOT / 'docs' / page
                self.assertTrue(path.is_file(), f'Missing documentation page: {target}')
                if fragment:
                    self.assertIn(fragment, anchors(path.read_text()), target)

    def test_reference_forms(self):
        self.assertEqual(DOC.findall(
            'See docs/fusion.md#linked-components. '
            'https://github.com/dutchman-cad/dutchman/blob/{rev}/docs/desktop.md#privacy'
        ), ['fusion.md#linked-components', 'desktop.md#privacy'])
        self.assertEqual(PAGE.findall('page: "onshape.md",'), ['onshape.md'])

    def test_heading_and_explicit_anchors(self):
        self.assertEqual(
            anchors('# Hello, `world`!\n## Hello, world!\n<a id="old-link"></a>\n'
                    '```\n# Not a heading\n```\n'),
            {'hello-world', 'hello-world-1', 'old-link'},
        )
