"""Keep desktop catalog coverage and literal widget text in the CI script checks."""
import importlib.util
from pathlib import Path
import unittest

SPEC = importlib.util.spec_from_file_location(
    'german_ui', Path(__file__).resolve().parents[1] / 'check-german-ui.py'
)
audit = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(audit)


class GermanUiTests(unittest.TestCase):
    def test_catalogs_and_widget_literals(self):
        self.assertEqual(audit.audit(), [])

    def test_nested_and_multiline_widgets_cannot_bypass_catalogs(self):
        source = '''
        // ui.label("Comment");
        ui.label(RichText::new("English"));
        dialog.set_title(
            "Title"
        );
        ui.checkbox(&mut enabled, "Enabled");
        ui.label(format!("Found {} files", count));
        ui.label(i18n::format(locale, Text::Count, &[("count", count)]));
        ui.label(crate::i18n::current_text(crate::i18n::Text::Translated));
        ui.label(format!("{path}"));
        '''
        self.assertEqual(
            {value for _, value in audit.literals(source).values()},
            {'English', 'Title', 'Enabled', 'Found {} files'},
        )

    def test_raw_literals_and_code_after_test_items_are_checked(self):
        source = '\n'.join([
            '#[cfg(test)] mod tests { fn sample() { ui.label("Test"); } }',
            'fn window() { ui.label(r#"English raw text"#); }',
        ])
        source = audit.production_source(source)
        self.assertEqual(
            {value for _, value in audit.literals(source).values()},
            {'English raw text'},
        )

    def test_widget_keys_need_direct_production_references(self):
        definitions = 'DownloadFile => "ui.audit_0",'
        self.assertEqual(
            audit.unreferenced_widget_keys(definitions, 'ui.label("Download file");'),
            ['ui.audit_0: Text::DownloadFile has no production call site'],
        )
        self.assertEqual(
            audit.unreferenced_widget_keys(
                definitions, 'ui.label(i18n::current_text(Text::DownloadFile));'
            ),
            [],
        )
