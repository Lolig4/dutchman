"""Keep Dutchman's loss-code vocabulary in the JSON reference.

Scan literals, including constants and format! templates, rather than maintaining
an independent list of emitted codes. Reader-owned cadmpeg codes are families.
"""
import re
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
# Namespaces used by Dutchman's mapping/writing losses. Reader namespaces are
# checked too when Dutchman defines a mapping loss in one of them.
CODE = re.compile(
    r'"((?:history|geometry|project|design|openscad|camtools)/[a-z][a-z0-9.{}_-]*'
    r'|(?:dutchman|onshape|alibre)/[a-z][a-z0-9_-]*\.[a-z0-9.{}_-]+)"'
)


def collect(source):
    # Test modules contain deliberately invented codes and are not emitters.
    source = re.split(r'#\[cfg\(test\)\](?:\s*#\[[^\]\n]*\])*\s*mod\s+\w+\s*\{', source)[0]
    source = re.sub(r'(?m)^\s*//.*$', '', source)
    codes = set()
    for code in CODE.findall(source):
        if code.endswith(('.', '.json')):
            continue  # Prefix matching in presentation/telemetry code.
        if '{suffix}' in code:
            # The CAM mapper's code(suffix) helper builds a finite vocabulary.
            codes.update(code.replace('{suffix}', suffix) for suffix in
                         re.findall(r'\bcode\("([a-z-]+)"\)', source))
        else:
            codes.add(code)
    return codes


def test_only_modules(paths):
    """Files declared as `#[cfg(test)] mod name;` hold tests, not emitters."""
    found = set()
    for path in paths:
        text = path.read_text()
        here = path.parent if path.name in {'mod.rs', 'lib.rs', 'main.rs'} else path.with_suffix('')
        for name in re.findall(r'#\[cfg\(test\)\](?:\s*#\[[^\]\n]*\])*\s*mod\s+(\w+)\s*;', text):
            found.update({here / f'{name}.rs', here / name / 'mod.rs'})
    return found


class LossCodeDocs(unittest.TestCase):
    def test_defined_loss_codes_are_documented(self):
        docs = (ROOT / 'docs/json.md').read_text()
        codes = set()
        paths = sorted((ROOT / 'crates').glob('*/src/**/*.rs'))
        tests_only = test_only_modules(paths)
        for path in paths:
            if (path in tests_only or 'tests' in path.parts or 'test' in path.stem
                    or path.parts[-3] == 'dutchman-telemetry'
                    or path.name in {'anon.rs', 'oauth.rs'}):
                continue
            codes.update(collect(path.read_text()))
        self.assertGreater(len(codes), 50, 'loss-code discovery stopped finding emitters')
        missing = sorted(code for code in codes if f'`{code}`' not in docs)
        self.assertEqual([], missing, 'Document these loss codes and their meanings in docs/json.md')

    def test_files_of_test_only_modules_are_skipped(self):
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp) / 'src'
            (src / 'part').mkdir(parents=True)
            (src / 'lib.rs').write_text('mod part;\n#[cfg(test)]\nmod checks;\n')
            (src / 'part.rs').write_text('#[cfg(test)]\n#[allow(dead_code)]\nmod cases;\nmod real;\n')
            paths = [src / 'lib.rs', src / 'part.rs']
            found = test_only_modules(paths)
            self.assertIn(src / 'checks.rs', found)
            self.assertIn(src / 'part' / 'cases.rs', found)
            self.assertNotIn(src / 'part' / 'real.rs', found)
            self.assertNotIn(src / 'part.rs', found)

    def test_collect_constants_and_formatted_codes(self):
        source = '''
        const CODE: &str = "history/new-loss";
        let code = |suffix| format!("camtools/tool.{suffix}");
        code("renamed"); code("approximated");
        #[cfg(test)] mod tests { let fake = "history/fake-loss"; }
        '''
        self.assertEqual(collect(source), {
            'history/new-loss', 'camtools/tool.renamed', 'camtools/tool.approximated',
        })


if __name__ == '__main__':
    unittest.main()
