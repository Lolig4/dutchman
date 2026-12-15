import importlib.util
import pathlib
import unittest

SCRIPT = pathlib.Path(__file__).resolve().parent.parent / 'check-message-wording.py'
spec = importlib.util.spec_from_file_location('wording', SCRIPT)
check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check)


class MessageWordingCheck(unittest.TestCase):
    def test_prose(self):
        for word in ('corrupt', 'invalid', 'broken', 'bad', 'CORRUPTED'):
            with self.subTest(word=word):
                self.assertEqual(len(list(check.spans(f'The file is {word}.'))), 1)
        self.assertEqual(list(check.spans('This file is not supported yet; export STEP.')), [])

    def test_identifiers(self):
        for text in ('invalid', 'invalid-input', 'bad_file', 'a `invalid-input` code'):
            self.assertEqual(list(check.spans(text)), [])

    def test_rust_comments_raw_strings_and_test_scopes(self):
        source = '''// "bad file"
/* "corrupt file" */
#[cfg(test)]
mod tests { fn sample() { let x = "broken file"; } }
fn real() { report(r##"bad file"##); }
#[test]
fn standalone() { report("invalid file"); }
fn after() { report("corrupt file"); }
'''
        self.assertEqual([source[a:b] for _, a, b in check.production_literals(source)],
                         ['bad file', 'corrupt file'])

    def test_multiline_line_numbers(self):
        source = '\nlet reason = "first line\\ninvalid file";'
        self.assertEqual(next(check.production_literals(source))[0], 2)

    def test_allowlist_is_narrow(self):
        allow = {'a.rs': ['=Broken pipe']}
        self.assertTrue(check.english.is_allowed('a.rs', 'Broken pipe', 0, 6, allow))
        self.assertFalse(check.english.is_allowed('a.rs', 'Broken file', 0, 6, allow))
        self.assertFalse(check.english.is_allowed('b.rs', 'Broken pipe', 0, 6, allow))


if __name__ == '__main__':
    unittest.main()
