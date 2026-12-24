use super::report_catalog;
use dutchman_core::{counted_text, Check, FeatureStatus, Loss, Mode, PlainView, Report, Severity};
use serde_json::{json, Value};

/// How a loss reads in the default view (see `dutchman_core::PLAIN_NOTES`).
fn view(loss: &Loss) -> PlainView {
    dutchman_core::plain_view(
        loss.severity,
        loss.code.as_deref(),
        &loss.subject,
        &loss.detail,
    )
}

/// The losses the default view lists; the others are in `details.losses` only.
fn shown(report: &Report) -> Vec<&Loss> {
    report
        .losses()
        .iter()
        .filter(|loss| view(loss).shown)
        .collect()
}
/// Reader notes without a plain-language row belong together in the visible list.
fn folded(loss: &Loss) -> bool {
    loss.severity != Severity::Dropped
        && loss.code.as_deref().is_some_and(|code| code.contains('/'))
        && !view(loss).rewritten
}

fn visible_count(report: &Report) -> usize {
    let losses = shown(report);
    losses.iter().filter(|loss| !folded(loss)).count()
        + usize::from(losses.iter().any(|loss| folded(loss)))
}

/// Within a severity, put missing shapes before history, then parameters.
fn priority(loss: &Loss) -> u8 {
    let subject = loss.subject.rsplit(": ").next().unwrap_or_default();
    let code = loss.code.as_deref().unwrap_or_default();
    if matches!(subject, "geometry" | "body")
        || loss.detail.contains("SolidCraft reported geometry loss")
    {
        0
    } else if subject.contains("feature")
        || subject.contains("history")
        || code.starts_with("history/")
    {
        1
    } else if subject.contains("parameter") || code.contains("parameter") {
        2
    } else {
        3
    }
}

fn reader_notes(losses: &[&Loss]) -> Value {
    let mut families = std::collections::BTreeMap::<String, usize>::new();
    for loss in losses {
        let code = loss.code.as_deref().unwrap_or_default();
        let family = code.split_once('/').map_or(code, |(_, family)| family);
        let label = match family {
            "geometry.carrier-approximated" => "approximate curve carrier(s)".to_owned(),
            "sketch.listed-curve-relation-dropped" => "sketch relation(s) not read".to_owned(),
            "appearance.native-scope-unresolved" => "appearance scope(s) not resolved".to_owned(),
            _ => family.replace(['.', '-', '_'], " "),
        };
        let count = families.entry(label).or_default();
        *count = count.saturating_add(1);
    }
    let suffix = ". Full list under Details.";
    let mut message = String::new();
    for (family, count) in families {
        let entry = counted_text(&format!("{count} {family}"));
        let separator = if message.is_empty() { "" } else { ", " };
        if message
            .len()
            .saturating_add(separator.len())
            .saturating_add(entry.len())
            > 1023 - suffix.len() - ", …".len()
        {
            message.push_str(", …");
            break;
        }
        message.push_str(separator);
        message.push_str(&entry);
    }
    message.push_str(suffix);
    json!({
        "severity": "degraded",
        "title": counted_text(&format!("{} technical note(s) from the file reader", losses.len())),
        "code": "dutchman.reader-notes",
        "subject": "file reader",
        "message": message,
    })
}

/// The loss report SolidCraft shows: a one-line summary, prioritized items, and plain-language
/// conversion details.
///
/// A plugin limit the person has reached gets one more item, first in the list, with the line
/// that sends them to the Dutchman app: an opened Onshape download (`onshape`), or an assembly
/// that is missing parts.
pub(crate) fn host(report: &Report, onshape: bool) -> Value {
    const MAX_ITEMS: usize = 4096;
    let app = app_line(report, onshape);
    let reserved = usize::from(app.is_some());
    let mut losses = shown(report);
    // Stable sorting retains source order within each severity and subject group.
    losses.sort_by_key(|loss| {
        let severity = match loss.severity {
            Severity::Dropped => 0,
            Severity::Degraded => 1,
            Severity::Info => 2,
        };
        (severity, priority(loss))
    });
    let technical: Vec<_> = losses.iter().copied().filter(|loss| folded(loss)).collect();
    let total = losses.len() - technical.len() + usize::from(!technical.is_empty());
    let mut items: Vec<_> = losses
        .into_iter()
        .filter(|loss| !folded(loss))
        .take(MAX_ITEMS - reserved)
        .map(|loss| {
            let code = loss.code.as_deref().unwrap_or_default();
            // A cadmpeg loss's subject is its code: say it once, under the code.
            let subject = if loss.subject == code { "" } else { loss.subject.as_str() };
            json!({
                "severity": match loss.severity { Severity::Info=>"info", Severity::Degraded=>"degraded", Severity::Dropped=>"dropped" },
                // The plain sentence leads; the code and message below it are the details.
                "title": clip(&crate::notice::plain(&view(loss).summary), 120),
                "code": clip(code, 128),
                "subject": clip(&crate::notice::plain(subject), 256),
                // The host refuses a blank message.
                "message": clip(&crate::notice::plain(if loss.detail.trim().is_empty() { "No further detail" } else { &loss.detail }), 1024),
            })
        })
        .collect();
    if !technical.is_empty() {
        let after_dropped = items
            .iter()
            .take_while(|item| item.get("severity").and_then(Value::as_str) == Some("dropped"))
            .count();
        items.insert(after_dropped, reader_notes(&technical));
    }
    let truncated = total > MAX_ITEMS - reserved;
    items.truncate(MAX_ITEMS - reserved - usize::from(truncated));
    let mut details = readable(report);
    if let Some(line) = &app {
        items.insert(
            0,
            json!({"severity": "info", "title": "Use the Dutchman app", "code": APP_CODE, "subject": "plugin limits", "message": clip(line, 1024)}),
        );
        if let Some(details) = details.as_object_mut() {
            details.insert("use_the_dutchman_app".into(), json!(line));
        }
    }
    let mut host =
        json!({"summary": clip(&summary(report), 240), "items": items, "details": details});
    if truncated {
        truncation(&mut host, total, false);
    }
    host
}

/// The code of the item that sends a person to the Dutchman app.
const APP_CODE: &str = "dutchman.app";

/// The line to the app for what this conversion could not do: the Onshape download, else
/// missing parts. Nothing when the plugin did everything the file asked for.
fn app_line(report: &Report, onshape: bool) -> Option<String> {
    if onshape {
        Some(crate::notice::onshape_needs_app())
    } else if report.completeness().is_some_and(|c| {
        !c.parts_without_files().is_empty() && c.left_out.iter().all(|part| part.file.is_none())
    }) {
        None
    } else if status(report) == "Incomplete" {
        Some(crate::notice::missing_parts_need_app())
    } else {
        None
    }
}

/// Reserve a row for the omission notice; it participates in both host limits.
fn truncation(host: &mut Value, total: usize, details_omitted: bool) {
    if let Some(items) = host.get_mut("items").and_then(Value::as_array_mut) {
        if items.last().is_some_and(|item| {
            item.get("code").and_then(Value::as_str) == Some("dutchman.report.truncated")
        }) {
            items.pop();
        }
        if items.len() == 4096 {
            items.pop();
        }
        let listed = items
            .iter()
            .filter(|item| item.get("code").and_then(Value::as_str) != Some(APP_CODE))
            .count();
        let omitted = total.saturating_sub(listed);
        let detail = if details_omitted {
            "Full loss details are omitted."
        } else {
            "Full loss details remain under Details."
        };
        items.push(json!({
            "severity":"info", "title":"Conversion report shortened",
            "code":"dutchman.report.truncated", "subject":"report",
            "message":format!("{omitted} loss rows omitted from items; dropped and degraded losses are listed first. {detail} Convert fewer parts for a smaller report.")
        }));
        if let Some(details) = host.get_mut("details").and_then(Value::as_object_mut) {
            details.insert(
                "truncation".into(),
                json!({"omitted_items":omitted,"details_losses_omitted":details_omitted}),
            );
        }
    }
}

#[cfg(test)]
pub(crate) fn encode(report: &Report, onshape: bool) -> Result<String, dutchman_core::Error> {
    encode_locale(report, onshape, report_catalog::Locale::English)
}

pub(crate) fn encode_locale(
    report: &Report,
    onshape: bool,
    locale: report_catalog::Locale,
) -> Result<String, dutchman_core::Error> {
    let encode = |value: &Value| {
        serde_json::to_string(&report_catalog::translate(value, locale))
            .map_err(|e| dutchman_core::Error::Encode(e.to_string()))
    };
    let mut host = host(report, onshape);
    let text = encode(&host)?;
    if text.len() <= crate::MAX_REPORT_BYTES {
        return Ok(text);
    }
    if let Some(details) = host.get_mut("details").and_then(Value::as_object_mut) {
        details.remove("losses");
    }
    loop {
        truncation(&mut host, visible_count(report), true);
        let text = encode(&host)?;
        if text.len() <= crate::MAX_REPORT_BYTES {
            return Ok(text);
        }
        let items = host
            .get_mut("items")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| dutchman_core::Error::Encode("Missing report items".into()))?;
        if items.len() <= 1 {
            return Err(dutchman_core::Error::Encode(
                "Conversion report exceeds 1 MiB; convert fewer parts at once".into(),
            ));
        }
        items.pop(); // The notice is regenerated after reducing loss rows.
        items.truncate(items.len() / 2);
    }
}

fn status(report: &Report) -> &'static str {
    if report.missing_links_message().is_some()
        || report.completeness().is_some_and(|c| !c.is_complete())
    {
        return "Incomplete";
    }
    match report.outcome() {
        Some(o) if matches!(o.check, Check::Flattened(_)) => "Converted, no history",
        Some(o) => match o.mode {
            Mode::History => "Converted",
            Mode::PartialHistory => "Partly converted",
            Mode::Import => "Converted, no history",
        },
        None => "Converted",
    }
}
fn summary(report: &Report) -> String {
    if let Some(why) = report.missing_links_message() {
        return format!("Incomplete. {why}");
    }
    if let Some(message) = report.incomplete_message() {
        return format!("Incomplete. {message}");
    }
    let counts: Vec<_> = [
        (Severity::Info, "Info"),
        (Severity::Degraded, "Degraded"),
        (Severity::Dropped, "Dropped"),
    ]
    .into_iter()
    .filter_map(|(severity, label)| {
        let count = shown(report)
            .iter()
            .filter(|l| l.severity == severity)
            .count();
        (count > 0).then(|| format!("{count} {label}"))
    })
    .collect();
    if counts.is_empty() {
        status(report).into()
    } else {
        format!("{}; Losses: {}", status(report), counts.join(", "))
    }
}
fn verification(check: &Check) -> Value {
    let (result, reason) = match check {
        Check::Verified => ("Checked against the original shape", None),
        Check::Partial(s) => ("Partly checked", Some(s)),
        Check::Differs(s) => ("The rebuilt shape differs", Some(s)),
        Check::Unverified(s) => ("Not checked", Some(s)),
        Check::Flattened(s) => ("Original shape kept without editable history", Some(s)),
        Check::NotApplicable(s) => ("No editable history to check", Some(s)),
    };
    let meaning =
        matches!(check, Check::Unverified(_) | Check::Partial(_)).then_some(UNVERIFIED_MEANING);
    let mut shape_check =
        json!({"result": result, "reason": reason.map(|s| crate::notice::plain(s))});
    if let (Some(meaning), Some(object)) = (meaning, shape_check.as_object_mut()) {
        object.insert("meaning".to_string(), json!(meaning));
    }
    shape_check
}

/// What an unchecked history is, said next to it: not a warning, but what was not checked and
/// how to check it. The plugin runs without SolidCraft's command line, so it never replays a
/// history itself.
const UNVERIFIED_MEANING: &str = "Not checked means this history was written without SolidCraft replaying it and comparing the result with the original shape. It is not a warning that the history is wrong. The plugin cannot run that check; to check it, convert the file with Dutchman Convert with \"Check feature history in SolidCraft\" turned on, and add a STEP export of the same design.";
/// The host renders every details field, so keep machine enums out of this surface.
pub(crate) fn readable(report: &Report) -> Value {
    json!({
        "schema": "dutchman.plugin.report/2",
        "result": status(report),
        "help": crate::notice::help(),
        "shape_check": report.outcome().map(|o| verification(&o.check)),
        "editable_part": report.outcome().filter(|o| o.mode == Mode::PartialHistory && !o.features.iter().any(|f| f.imported)).and_then(|o| dutchman_core::RestImported::of(&o.features)).map(|rest| crate::notice::plain(&rest.sentence())),
        "features": report.outcome().map(|o| o.features.iter().map(|f| json!({
            "name": f.name.as_deref().map(crate::notice::plain),
            "feature": crate::notice::plain(&f.kind.replace('_', " ")),
            "result": match f.status { FeatureStatus::Mapped if f.imported => "Imported", FeatureStatus::Mapped => "Converted", FeatureStatus::NotNeeded => "Not needed", FeatureStatus::LeftOut => "Left out", FeatureStatus::Blocked => "Not supported yet" },
            "reason": f.reason.as_deref().map(crate::notice::plain)
        })).collect::<Vec<_>>()),
        "assembly": report.completeness().map(|c| json!({"placed_parts": c.placed, "empty_parts": c.placed_empty, "unplaced_parts": c.unplaced.iter().map(|(name, count)| json!({"part": crate::notice::plain(name), "placements": count})).collect::<Vec<_>>(), "placement_summary": c.unplaced_message(), "summary": dutchman_core::Completeness::summary_headline(c.placed, c.placements(), c.placed_empty), "missing_parts": c.left_out.iter().map(|p| json!({"part": p.file.as_deref().or(p.part_without_file.as_deref()).map(crate::notice::plain), "reason": crate::notice::plain(&p.reason), "placements": p.count})).collect::<Vec<_>>()})),
        "parts": report.parts().iter().map(|p| json!({"name": crate::notice::plain(&p.name), "shape_check": verification(&p.check), "converted_features": p.mapped, "source_features": p.total})).collect::<Vec<_>>(),
        "losses": report.losses().iter().map(|l| json!({"level": match l.severity { Severity::Info => "Info", Severity::Degraded => "Degraded", Severity::Dropped => "Dropped" }, "part_or_feature": crate::notice::plain(&l.subject), "reason": crate::notice::plain(&l.detail), "summary": crate::notice::plain(&view(l).summary), "shown_by_default": view(l).shown})).collect::<Vec<_>>()
    })
}

/// At most `max` bytes, cut at a character boundary.
fn clip(text: &str, max: usize) -> String {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or_default().to_owned()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn default_catalog_preserves_report_bytes_and_german_counts() {
        use super::report_catalog::{host_locale, Locale};
        for count in [1, 3] {
            let mut report = Report::default();
            let noun = if count == 1 {
                "instance was"
            } else {
                "instances were"
            };
            report.push(
                Severity::Dropped,
                "assembly",
                format!("{count} component {noun} omitted"),
            );
            let original = serde_json::to_string(&host(&report, false)).unwrap();
            assert_eq!(
                encode_locale(&report, false, host_locale(None)).unwrap(),
                original
            );
            assert_eq!(
                encode_locale(&report, false, Locale::English).unwrap(),
                original
            );
            let german: Value =
                serde_json::from_str(&encode_locale(&report, false, Locale::German).unwrap())
                    .unwrap();
            let expected = if count == 1 {
                "1 Komponenteninstanz wurde ausgelassen"
            } else {
                "3 Komponenteninstanzen wurden ausgelassen"
            };
            assert_eq!(german["items"][0]["title"], expected);
            assert_eq!(german["items"][0]["message"], expected);
            assert_eq!(german["summary"], "Konvertiert; Verluste: 1 Fehlt");
            assert_eq!(german["items"][0]["severity"], "dropped");
        }
    }

    #[test]
    fn geometry_precedes_parameters_and_preserves_source_order_within_groups() {
        let mut report = Report::default();
        report.push(
            Severity::Dropped,
            "parameters",
            "First parameter expression",
        );
        report.push(
            Severity::Dropped,
            "parameters",
            "Second parameter expression",
        );
        report.push(Severity::Dropped, "feature history", "History left out");
        report.push(
            Severity::Dropped,
            "geometry",
            "SolidCraft reported geometry loss: not imported",
        );
        report.push(Severity::Dropped, "Part: body", "Another body left out");
        let value = host(&report, false);
        let items = value["items"].as_array().unwrap();
        assert_eq!(items[0]["subject"], "geometry");
        assert_eq!(items[1]["subject"], "Part: body");
        assert_eq!(items[2]["subject"], "feature history");
        assert_eq!(items[3]["message"], "First parameter expression");
        assert_eq!(items[4]["message"], "Second parameter expression");
    }

    #[test]
    fn unrewritten_reader_notes_fold_but_all_details_remain() {
        let mut report = Report::default();
        let codes = [
            "sldprt/geometry.carrier-approximated",
            "sldprt/sketch.listed-curve-relation-dropped",
            "sldprt/appearance.native-scope-unresolved",
        ];
        for code in codes {
            report.push_coded(Severity::Degraded, code, code, "Reader detail");
        }
        let value = host(&report, false);
        let items = value["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["severity"], "degraded");
        assert_eq!(items[0]["title"], "3 technical notes from the file reader");
        let message = items[0]["message"].as_str().unwrap();
        assert!(message.contains("1 approximate curve carrier"));
        assert!(message.contains("1 sketch relation not read"));
        assert!(message.contains("1 appearance scope not resolved"));
        assert!(message.contains("Full list under Details"));
        assert!(message.len() < 1024);
        let details = value["details"]["losses"].as_array().unwrap();
        assert_eq!(details.len(), 3);
        for detail in details {
            assert_eq!(detail["part_or_feature"], "a part of the design");
            assert_eq!(detail["reason"], "Reader detail");
        }
    }

    #[test]
    fn folded_reader_note_titles_and_categories_use_the_count() {
        for (code, singular, plural) in [
            (
                "sldprt/geometry.carrier-approximated",
                "approximate curve carrier",
                "approximate curve carriers",
            ),
            (
                "sldprt/sketch.listed-curve-relation-dropped",
                "sketch relation not read",
                "sketch relations not read",
            ),
            (
                "sldprt/appearance.native-scope-unresolved",
                "appearance scope not resolved",
                "appearance scopes not resolved",
            ),
        ] {
            for (count, noun, category) in [(1, "note", singular), (3, "notes", plural)] {
                let mut report = Report::default();
                for _ in 0..count {
                    report.push_coded(Severity::Degraded, code, code, "Reader detail");
                }
                let value = host(&report, false);
                let items = value["items"].as_array().unwrap();
                assert_eq!(items.len(), 1);
                assert_eq!(
                    items[0]["title"],
                    format!("{count} technical {noun} from the file reader")
                );
                assert_eq!(
                    items[0]["message"],
                    format!("{count} {category}. Full list under Details.")
                );
            }
        }
    }

    #[test]
    fn rewritten_and_dropped_reader_losses_stay_individual() {
        let mut report = Report::default();
        report.push_coded(
            Severity::Info,
            "reader",
            "sldprt/unknown.note",
            "Technical detail",
        );
        report.push_coded(
            Severity::Degraded,
            "feature",
            "history/body-fallback-imported",
            "Stored result imported",
        );
        report.push_coded(
            Severity::Dropped,
            "body",
            "sldprt/unknown.dropped",
            "Body left out",
        );
        let value = host(&report, false);
        let items = value["items"].as_array().unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0]["code"], "sldprt/unknown.dropped");
        assert_eq!(items[1]["title"], "1 technical note from the file reader");
        assert_eq!(items[2]["code"], "history/body-fallback-imported");
    }

    #[test]
    fn folded_row_counts_once_toward_truncation() {
        let mut report = Report::default();
        for _ in 0..4096 {
            report.push(Severity::Dropped, "parameter", "Expression left out");
        }
        for _ in 0..3 {
            report.push_coded(
                Severity::Degraded,
                "reader",
                "sldprt/unknown.note",
                "Detail",
            );
        }
        let value = host(&report, true);
        let items = value["items"].as_array().unwrap();
        assert_eq!(items.len(), 4096);
        assert_eq!(items[0]["code"], APP_CODE);
        assert_eq!(items.last().unwrap()["code"], "dutchman.report.truncated");
        assert_eq!(value["details"]["truncation"]["omitted_items"], 3);
        assert_eq!(value["details"]["losses"].as_array().unwrap().len(), 4099);
    }

    #[test]
    fn pathless_parts_share_the_incomplete_message_without_asking_for_a_file() {
        let mut report = Report::default();
        report.set_completeness(dutchman_core::Completeness {
            placed: 1,
            left_out: vec![dutchman_core::LeftOutGroup {
                file: None,
                part_without_file: Some("Inside".into()),
                reason: "No separate file".into(),
                stage: dutchman_core::Stage::Input,
                count: 3,
            }],
            ..Default::default()
        });
        let message = report.incomplete_message().unwrap();
        assert_eq!(summary(&report), format!("Incomplete. {message}"));
        assert!(app_line(&report, false).is_none());
        let value = host(&report, false);
        assert_eq!(value["details"]["result"], "Incomplete");
        assert_eq!(
            value["details"]["assembly"]["missing_parts"][0]["part"],
            "Inside"
        );
        assert_eq!(
            value["details"]["assembly"]["missing_parts"][0]["placements"],
            3
        );
    }

    #[test]
    fn unproven_positions_make_the_import_report_incomplete() {
        let mut report = Report::default();
        report.set_completeness(dutchman_core::Completeness {
            unplaced: [("Panel".into(), 1)].into(),
            ..Default::default()
        });
        let value = host(&report, false);
        assert_eq!(
            value["summary"],
            "Incomplete. 1 part couldn't be placed (its position in the archive couldn't be read)."
        );
        assert_eq!(value["details"]["result"], "Incomplete");
        assert_eq!(
            value["details"]["assembly"]["unplaced_parts"][0]["part"],
            "Panel"
        );
    }

    #[test]
    fn missing_inserted_designs_make_the_import_report_incomplete() {
        let mut report = Report::default();
        report.record_missing_inserted_designs(&["Washer".into()]);
        let value = host(&report, false);
        // The host's one-line summary is at most 240 bytes: it keeps the start of the sentence.
        let summary = value["summary"].as_str().unwrap();
        assert!(summary.len() <= 240, "{summary}");
        assert!(
            summary.starts_with(
                "Incomplete. 1 inserted component comes from other Fusion designs that this .f3d \
                 doesn't contain; convert the whole export folder (or its zip) so the inserted"
            ),
            "{summary}"
        );
        assert_eq!(value["details"]["result"], "Incomplete");
    }

    #[test]
    fn fusion_configuration_and_dimension_notes_lead_with_their_whole_sentence() {
        let mut report = Report::default();
        for (code, message) in [
            (
                "f3d/configuration.active-row-unbound",
                "1 Design configuration root record was retained without an admitted active row of a unique table document.",
            ),
            (
                "f3d/dimension.companion-untyped",
                "2 payload-bearing Design dimension companions were retained without a typed locus frame.",
            ),
        ] {
            report.push_coded(Severity::Degraded, code, code, message);
        }
        let value = host(&report, false);
        let items = value["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        for item in items {
            let code = item["code"].as_str().unwrap();
            let sentence = dutchman_core::row_for(Some(code), code, "")
                .unwrap()
                .sentence;
            // Not clipped: the title is the whole sentence, and the raw message is the detail.
            assert_eq!(item["title"], sentence, "{code}");
            assert_ne!(item["message"], sentence, "{code}");
        }
    }

    #[test]
    fn late_severe_losses_survive_item_and_byte_compaction() {
        let mut report = Report::default();
        for _ in 0..4096 {
            report.push(Severity::Info, "decode", "i".repeat(1024));
        }
        report.push(Severity::Degraded, "appearance", "Late appearance changed");
        report.push(Severity::Dropped, "shape", "Late shape dropped");
        assert!(serde_json::to_vec(&host(&report, false)).unwrap().len() > crate::MAX_REPORT_BYTES);
        let text = encode(&report, false).unwrap();
        assert!(text.len() <= crate::MAX_REPORT_BYTES);
        let value: Value = serde_json::from_str(&text).unwrap();
        let items = value["items"].as_array().unwrap();
        assert!(items.len() <= 4096);
        assert_eq!(items[0]["message"], "Late shape dropped");
        assert_eq!(items[1]["message"], "Late appearance changed");
        assert_eq!(items.last().unwrap()["code"], "dutchman.report.truncated");
        assert_eq!(
            value["details"]["truncation"]["omitted_items"],
            4098 - (items.len() - 1)
        );
        assert_eq!(
            value["details"]["truncation"]["details_losses_omitted"],
            true
        );
        assert!(value["details"].get("losses").is_none());
    }
}
