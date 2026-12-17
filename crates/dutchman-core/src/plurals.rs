//! Human wording for count messages, including notes from older dependency releases.

/// Expand optional plural endings in count messages from older producers.
/// Counts may precede qualifiers (for example, "1 component instance(s)").
pub fn counted_text(text: &str) -> String {
    let mut count = None;
    let mut words = Vec::new();
    let mut singular_verb = false;
    for word in text.split_inclusive(char::is_whitespace) {
        let token = word.trim_end();
        let whitespace = word.get(token.len()..).unwrap_or_default();
        if let Ok(number) = token.parse::<u64>() {
            count = Some(number);
        }
        let optional = token.contains("(s)") || token.contains("(es)");
        let singular = count == Some(1);
        if token.parse::<u64>().is_ok() {
            singular_verb = false;
        }
        let mut rendered = token.to_owned();
        if optional {
            rendered = rendered
                .replace("(s)", if singular { "" } else { "s" })
                .replace("(es)", if singular { "" } else { "es" });
            singular_verb = singular;
        } else if singular_verb {
            let replacement = match token {
                "are" => Some("is"),
                "were" => Some("was"),
                "have" => Some("has"),
                "retain" => Some("retains"),
                _ => None,
            };
            if let Some(replacement) = replacement {
                rendered = replacement.to_owned();
                // A following coordinated verb can refer to the same subject.
            }
        }
        words.push(rendered + whitespace);
    }
    words.concat()
}

#[cfg(test)]
mod tests {
    use super::counted_text;

    #[test]
    fn report_normalizes_legacy_notes() {
        let mut report = crate::Report::default();
        report.push(
            crate::Severity::Dropped,
            "assembly",
            "1 component instance(s) were omitted",
        );
        assert_eq!(
            report.losses().first().map(|loss| loss.detail.as_str()),
            Some("1 component instance was omitted")
        );
    }

    #[test]
    fn legacy_counts_use_real_words() {
        for (input, expected) in [
            (
                "1 component instance(s) omitted",
                "1 component instance omitted",
            ),
            (
                "2 component instance(s) omitted",
                "2 component instances omitted",
            ),
            ("0 box(es) were omitted", "0 boxes were omitted"),
            (
                "1 configuration state(s) are inferred",
                "1 configuration state is inferred",
            ),
            ("1 record(s) were retained", "1 record was retained"),
            (
                "1 sketch dimension(s) retain native operands",
                "1 sketch dimension retains native operands",
            ),
            ("1 part(s) and 2 file(s)", "1 part and 2 files"),
        ] {
            assert_eq!(counted_text(input), expected);
        }
    }
}
