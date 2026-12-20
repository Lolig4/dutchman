//! Import-report catalog. Unknown reader diagnostics retain their original wording.
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Locale {
    English,
    German,
}

/// The sole host-language seam. With today's host (no tag), return English.
/// When SolidCraft supplies its UI language, pass that explicit top-level `locale`
/// here for every import, including imports that bypass the dialog. Never consult
/// the environment or stored conversion preferences.
pub(crate) fn host_locale(tag: Option<&str>) -> Locale {
    if tag
        .and_then(|tag| tag.split(['-', '_']).next())
        .is_some_and(|language| language.eq_ignore_ascii_case("de"))
    {
        Locale::German
    } else {
        Locale::English
    }
}

pub(crate) fn text(source: &str, locale: Locale) -> String {
    if locale == Locale::English {
        return source.to_owned();
    }
    let catalog = include_str!("../locales/report-de.tsv");
    // Longer English keys first, so a short key ("file reader") never rewrites part
    // of a longer phrase that has its own row.
    let mut rows: Vec<(&str, &str)> = catalog
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row.0.len()));
    let mut result = source.to_owned();
    for (english, german) in rows {
        result = result.replace(english, german);
    }
    // Counted assembly diagnostics from both current and older producers. The
    // core has already expanded optional English endings before this boundary.
    result = result.replace("1 component instance was", "1 Komponenteninstanz wurde");
    result = result.replace("component instances were", "Komponenteninstanzen wurden");
    result = result.replace("1 component instance", "1 Komponenteninstanz");
    result = result.replace("component instances", "Komponenteninstanzen");
    result
}

/// Translate human prose only. Identifiers, schema values, file/feature names and
/// severity protocol enums are deliberately outside the catalog.
pub(crate) fn translate(value: &Value, locale: Locale) -> Value {
    if locale == Locale::English {
        return value.clone();
    }
    match value {
        Value::Array(values) => Value::Array(values.iter().map(|v| translate(v, locale)).collect()),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, value)| {
                    let prose = matches!(
                        key.as_str(),
                        "subject"
                            | "summary"
                            | "title"
                            | "message"
                            | "result"
                            | "reason"
                            | "level"
                            | "help"
                            | "meaning"
                            | "editable_part"
                            | "placement_summary"
                            | "use_the_dutchman_app"
                    );
                    let translated = if prose {
                        value
                            .as_str()
                            .map(|source| {
                                let mut translated = text(source, locale);
                                let max = match key.as_str() {
                                    "summary" => 240,
                                    "title" => 120,
                                    "message" => 1024,
                                    _ => usize::MAX,
                                };
                                let mut end = translated.len().min(max);
                                while !translated.is_char_boundary(end) {
                                    end -= 1;
                                }
                                translated.truncate(end);
                                Value::String(translated)
                            })
                            .unwrap_or_else(|| translate(value, locale))
                    } else {
                        translate(value, locale)
                    };
                    (key.clone(), translated)
                })
                .collect(),
        ),
        _ => value.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // English literals are frozen independently of the German catalog.
    #[test]
    fn all_catalog_literals_keep_english_and_have_german() {
        for english in include_str!("../locales/report-en.txt").lines() {
            assert_eq!(text(english, Locale::English), english);
            let german = text(english, Locale::German);
            assert!(!german.trim().is_empty(), "{english}");
            assert_ne!(german, english, "{english}");
        }
        let pinned: Vec<_> = include_str!("../locales/report-plain-en.txt")
            .lines()
            .collect();
        let current: Vec<_> = dutchman_core::PLAIN_NOTES
            .iter()
            .map(|row| row.sentence)
            .collect();
        assert_eq!(current, pinned);
        for english in pinned {
            assert_eq!(text(english, Locale::English), english);
            assert_ne!(text(english, Locale::German), english, "{english}");
        }
    }

    #[test]
    fn folded_descriptions_follow_counts_in_both_languages() {
        for (singular, plural, one, many) in [
            (
                "technical note from the file reader",
                "technical notes from the file reader",
                "technischer Hinweis des Dateilesers",
                "technische Hinweise des Dateilesers",
            ),
            (
                "approximate curve carrier",
                "approximate curve carriers",
                "angenäherter Kurventräger",
                "angenäherte Kurventräger",
            ),
            (
                "sketch relation not read",
                "sketch relations not read",
                "nicht gelesene Skizzenbeziehung",
                "nicht gelesene Skizzenbeziehungen",
            ),
            (
                "appearance scope not resolved",
                "appearance scopes not resolved",
                "nicht zugeordneter Darstellungsbereich",
                "nicht zugeordnete Darstellungsbereiche",
            ),
        ] {
            for (count, noun, german) in [(1, singular, one), (3, plural, many)] {
                let english = format!("{count} {noun}");
                assert_eq!(text(&english, Locale::English), english);
                assert_eq!(text(&english, Locale::German), format!("{count} {german}"));
            }
        }
    }

    #[test]
    fn explicit_tags_only() {
        for tag in [None, Some("en-US"), Some("fr")] {
            assert_eq!(host_locale(tag), Locale::English);
        }
        for tag in ["de", "de-DE", "DE_at"] {
            assert_eq!(host_locale(Some(tag)), Locale::German);
        }
    }

    #[test]
    fn counted_instances_in_both_languages() {
        for (source, german) in [
            (
                "1 component instance was omitted",
                "1 Komponenteninstanz wurde ausgelassen",
            ),
            (
                "3 component instances were omitted",
                "3 Komponenteninstanzen wurden ausgelassen",
            ),
        ] {
            assert_eq!(text(source, Locale::English), source);
            assert_eq!(text(source, Locale::German), german);
        }
    }

    #[test]
    fn catalog_keeps_identifiers_and_unknown_diagnostics() {
        let source = serde_json::json!({"severity":"dropped", "code":"Info", "name":"Converted", "message":"A reader-specific diagnostic"});
        assert_eq!(translate(&source, Locale::German), source);
    }

    #[test]
    fn every_summary_status_and_row_type_has_pinned_wording() {
        for english in [
            "Converted",
            "Converted, no history",
            "Partly converted",
            "Incomplete",
            "Info",
            "Degraded",
            "Dropped",
            "Not needed",
            "Left out",
            "Not supported yet",
            "Checked against the original shape",
            "Partly checked",
            "The rebuilt shape differs",
            "Not checked",
            "Original shape kept without editable history",
            "No editable history to check",
        ] {
            assert_eq!(text(english, Locale::English), english);
            assert_ne!(text(english, Locale::German), english);
            assert!(!text(english, Locale::German).is_empty());
        }
        for english in [
            "Converted; Losses: 1 Info, 1 Degraded, 1 Dropped",
            "Converted; Losses: 3 Info, 3 Degraded, 3 Dropped",
        ] {
            assert_eq!(text(english, Locale::English), english);
            assert_ne!(text(english, Locale::German), english);
        }
    }

    #[test]
    fn short_types_and_summary() {
        assert_eq!(
            text("Converted; Losses: 3 Dropped", Locale::German),
            "Konvertiert; Verluste: 3 Fehlt"
        );
        assert_eq!(text("Dropped", Locale::German), "Fehlt");
        assert_eq!(text("Degraded", Locale::German), "Geändert");
        assert_eq!(text("Info", Locale::German), "Hinweis");
        assert_eq!(
            text("Converted; Losses: 1 Dropped", Locale::German),
            "Konvertiert; Verluste: 1 Fehlt"
        );
    }
}
