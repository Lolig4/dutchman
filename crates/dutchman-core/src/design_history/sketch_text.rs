//! Sketch text. A design states it as a defined sketch entity, and a source reader that could
//! not state one there may still hold the record natively. Both are turned into the text row
//! the writer reads, and what a row cannot carry is named in the report.

use super::font;
use super::json::{kind, payload, rows, text};
use crate::{Report, Severity};
use cadmpeg_ir::CadIr;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// The native `sketch_texts` and `design_sketch_placements` rows of an f3d source.
#[derive(Default)]
pub(super) struct Native {
    texts: Vec<Value>,
    placements: Vec<Value>,
    /// Where the fonts that texts name are looked for.
    fonts: Vec<PathBuf>,
}

impl Native {
    pub(super) fn read(ir: &CadIr) -> Self {
        let mut native = Self {
            fonts: font::system_dirs(),
            ..Self::default()
        };
        let Some(space) = ir.native.namespace_any("f3d") else {
            return native;
        };
        for (arena, records) in space.arenas() {
            let into = match arena.as_str() {
                "sketch_texts" => &mut native.texts,
                "design_sketch_placements" => &mut native.placements,
                _ => continue,
            };
            into.extend(
                records
                    .iter()
                    .filter_map(|record| serde_json::to_value(record).ok()),
            );
        }
        native
    }
}

/// Puts every sketch text of `design` into the form the sketch projection reads.
pub(super) fn project(design: &mut Value, native: &Native, report: &mut Report) {
    add_native(design, native, report);
    let records: BTreeMap<&str, &Value> = native
        .texts
        .iter()
        .filter_map(|record| Some((text(record, "id")?, record)))
        .collect();
    let sketch_names: BTreeMap<String, String> = rows(design, "sketches")
        .filter_map(|sketch| {
            let id = text(sketch, "id")?;
            Some((id.to_owned(), text(sketch, "name")?.to_owned()))
        })
        .collect();
    let lines: BTreeMap<String, [[f64; 2]; 2]> = rows(design, "sketch_entities")
        .filter_map(|entity| Some((text(entity, "id")?.to_owned(), line_of(entity)?)))
        .collect();
    let Some(entities) = design
        .get_mut("sketch_entities")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for entity in entities {
        let Some(form) = text_form(entity) else {
            continue;
        };
        let record = text(entity, "native_ref").and_then(|id| records.get(id).copied());
        let subject = text(entity, "sketch")
            .and_then(|sketch| sketch_names.get(sketch))
            .map_or("sketch", String::as_str);
        let mut notes = Vec::new();
        // A form this cannot read stays as it is, and the sketch projection refuses it.
        let Some(curve) = curve(form, entity, record, &lines, &native.fonts, &mut notes) else {
            continue;
        };
        for note in notes {
            report.push(Severity::Degraded, subject, format!("sketch text: {note}"));
        }
        if let Some(object) = entity.as_object_mut() {
            object.insert(
                "definition".to_owned(),
                json!({"kind": "free", "value": {"kind": "text", "value": curve}}),
            );
        }
    }
}

/// The text form of a defined entity.
fn text_form(entity: &Value) -> Option<&Value> {
    let definition = entity.get("definition")?;
    if kind(definition) != Some("defined") {
        return None;
    }
    let form = payload(definition).get("form")?;
    (kind(form) == Some("text")).then(|| payload(form))
}

fn line_of(entity: &Value) -> Option<[[f64; 2]; 2]> {
    let definition = entity.get("definition")?;
    let curve = match kind(definition)? {
        "free" => payload(definition),
        _ => payload(definition).get("solved")?,
    };
    if kind(curve) != Some("line") {
        return None;
    }
    let end = |key: &str| {
        let point = payload(curve).get(key)?;
        Some([point.get("u")?.as_f64()?, point.get("v")?.as_f64()?])
    };
    Some([end("start")?, end("end")?])
}

/// The stated value of a dimension that is a literal.
fn literal(dimension: Option<&Value>) -> Option<f64> {
    dimension
        .filter(|value| kind(value) == Some("literal"))
        .and_then(|value| payload(value).as_f64())
}

/// Weights from here on are written bold.
const BOLD_FROM: i64 = 550;

/// The capital height of `family` as a fraction of its font size. An f3d record states the
/// font size, while SolidCraft and the neutral row take the capital height. That the record's
/// height is the font size is inferred from the width of the frame a record draws around its
/// text: it fits the text set at that size, and not at that capital height.
fn capital_ratio(family: &str, bold: bool, fonts: &[PathBuf], notes: &mut Vec<String>) -> f64 {
    if let Some(ratio) = font::capital_ratio(fonts, family, bold) {
        return ratio;
    }
    // SolidCraft carries this one itself; the others are the published values of two fonts
    // the source ships, and Arial's stands for any other.
    let ratio = match family {
        "Liberation Sans" => return 1409.0 / 2048.0,
        "Verdana" => 1489.0 / 2048.0,
        _ => 1467.0 / 2048.0,
    };
    notes.push(format!(
        "the font {family:?} is not found on this machine; the letter size is set with a \
         capital height of {ratio:.3} of the font size, and SolidCraft sets the text in its \
         built-in font until the font is installed"
    ));
    ratio
}

/// The text row of a text form. `record` is the source's own record, when it has one.
fn curve(
    form: &Value,
    entity: &Value,
    record: Option<&Value>,
    lines: &BTreeMap<String, [[f64; 2]; 2]>,
    fonts: &[PathBuf],
    notes: &mut Vec<String>,
) -> Option<Value> {
    let stated = form.get("text")?;
    let content = text(stated, "content")?;
    let font = text(stated, "font");
    let from_record = |key: &str| record.and_then(|record| record.get(key));
    let angle = literal(stated.get("angle"))
        .or_else(|| from_record("rotation").and_then(Value::as_f64))
        .unwrap_or(0.0);
    let weight = entity
        .pointer("/native_options/f3d:font_weight/value/value")
        .or_else(|| from_record("font_weight"))
        .and_then(Value::as_i64);
    let height = match from_record("height").and_then(Value::as_f64) {
        Some(size) => {
            if stated.get("height").and_then(kind) == Some("parameter") {
                notes.push(
                    "the height follows a parameter in the source; it is written as its value"
                        .to_owned(),
                );
            }
            let bold = weight.is_some_and(|weight| weight >= BOLD_FROM);
            size * capital_ratio(font.unwrap_or_default(), bold, fonts, notes)
        }
        None => literal(stated.get("height"))?,
    };
    let align = |key: &str| {
        stated
            .get(key)
            .filter(|value| !value.is_null())
            .and_then(kind)
    };
    let horizontal = align("horizontal").map(|side| match side {
        "start" => ("left", 0.0),
        "center" => ("center", 0.5),
        "end" => ("right", 1.0),
        other => (other, 0.0),
    });
    let vertical = align("vertical").map(|side| match side {
        "start" => ("bottom", 0.0),
        "center" => ("middle", 0.5),
        "end" => ("top", 1.0),
        "baseline" => ("baseline", 0.0),
        other => (other, 0.0),
    });
    let layout = form.get("layout").filter(|value| !value.is_null());
    let anchor = entity_anchor(from_record("anchor"));
    // Aligned text is placed against its frame: at the frame's side that the alignment names.
    let boxed = layout
        .filter(|layout| kind(layout) == Some("frame"))
        .and_then(|layout| {
            let ids = payload(layout).as_array()?;
            let ends: Vec<[f64; 2]> = ids
                .iter()
                .filter_map(|id| lines.get(id.as_str()?))
                .flatten()
                .copied()
                .collect();
            frame_point(
                &ends,
                angle,
                horizontal.map_or(0.0, |(_, at)| at),
                vertical.map_or(0.0, |(_, at)| at),
            )
        });
    let aligned = horizontal.is_some_and(|(_, at)| at != 0.0)
        || vertical.is_some_and(|(_, at)| at != 0.0);
    let at = match boxed {
        Some(at) => Some(at),
        None => {
            if aligned && anchor.is_some() {
                notes.push(
                    "it has no frame to align against, so the alignment is applied at its anchor"
                        .to_owned(),
                );
            }
            anchor
        }
    };
    if layout.is_some_and(|layout| kind(layout) == Some("path")) {
        notes.push("text along a curve is not mapped".to_owned());
    }
    let mut curve = Map::new();
    curve.insert("text".to_owned(), json!(content));
    curve.insert("height".to_owned(), json!(height));
    if let Some(font) = font {
        curve.insert("font_family".to_owned(), json!(font));
    }
    if let Some(weight) = weight {
        curve.insert("font_weight".to_owned(), json!(weight));
    }
    if let Some(factor) = literal(stated.get("width_factor")) {
        curve.insert("width_factor".to_owned(), json!(factor));
    }
    if let Some((side, _)) = horizontal {
        curve.insert("horizontal_alignment".to_owned(), json!({"kind": side}));
    }
    if let Some((side, _)) = vertical {
        curve.insert("vertical_alignment".to_owned(), json!({"kind": side}));
    }
    // Text along a curve has no place of its own; the writer names it and leaves it out.
    if let Some([u, v]) = at.filter(|_| layout.is_none_or(|layout| kind(layout) != Some("path"))) {
        curve.insert(
            "placement".to_owned(),
            json!({"anchor": {"u": u, "v": v}, "rotation": angle}),
        );
    }
    Some(Value::Object(curve))
}

fn entity_anchor(anchor: Option<&Value>) -> Option<[f64; 2]> {
    let anchor = anchor?;
    Some([anchor.get("u")?.as_f64()?, anchor.get("v")?.as_f64()?])
}

/// The point of the box around `ends`, turned by `angle`, at the fractions `across` and `up`.
fn frame_point(ends: &[[f64; 2]], angle: f64, across: f64, up: f64) -> Option<[f64; 2]> {
    let (sin, cos) = angle.sin_cos();
    let mut low = [f64::INFINITY; 2];
    let mut high = [f64::NEG_INFINITY; 2];
    for [u, v] in ends {
        let local = [u * cos + v * sin, v * cos - u * sin];
        low = [low[0].min(local[0]), low[1].min(local[1])];
        high = [high[0].max(local[0]), high[1].max(local[1])];
    }
    if ends.is_empty() {
        return None;
    }
    let x = low[0] + across * (high[0] - low[0]);
    let y = low[1] + up * (high[1] - low[1]);
    Some([x * cos - y * sin, x * sin + y * cos])
}

/// Adds the native text records the design holds no text entity for.
fn add_native(design: &mut Value, native: &Native, report: &mut Report) {
    if native.texts.is_empty() {
        return;
    }
    // The stream and the sketch's own number name a sketch in both arenas.
    let stream = |id: &str| {
        id.rsplit_once(':')
            .map_or("", |(stream, _)| stream)
            .to_owned()
    };
    let mut sketches = BTreeMap::new();
    for sketch in rows(design, "sketches") {
        let (Some(id), Some(source)) = (text(sketch, "id"), text(sketch, "native_ref")) else {
            continue;
        };
        let number = native
            .placements
            .iter()
            .find(|placement| text(placement, "id") == Some(source))
            .and_then(|placement| text(placement, "entity_id"))
            .and_then(|entity| entity.rsplit_once('_'))
            .and_then(|(_, number)| number.parse::<u64>().ok());
        if let Some(number) = number {
            sketches.insert((stream(source), number), id.to_owned());
        }
    }
    let Some(entities) = design
        .get_mut("sketch_entities")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for record in &native.texts {
        let Some(source) = text(record, "id") else {
            continue;
        };
        let stated = |entity: &Value| text(entity, "native_ref") == Some(source);
        if entities
            .iter()
            .any(|entity| stated(entity) && text_form(entity).is_some())
        {
            continue;
        }
        let owner = record.get("owner_reference").and_then(Value::as_u64);
        let Some(sketch) = owner.and_then(|owner| sketches.get(&(stream(source), owner))) else {
            report.push(
                Severity::Degraded,
                "sketch",
                "a sketch text belongs to no planar sketch of the design and is left out"
                    .to_owned(),
            );
            continue;
        };
        let (Some(content), Some(height)) = (
            text(record, "text"),
            record.get("height").and_then(Value::as_f64),
        ) else {
            report.push(
                Severity::Degraded,
                "sketch",
                "a sketch text record is incomplete and is left out".to_owned(),
            );
            continue;
        };
        let mut stated_text = json!({
            "content": content,
            "height": {"kind": "literal", "value": height},
        });
        if let Some(fields) = stated_text.as_object_mut() {
            if let Some(font) = text(record, "font_family") {
                fields.insert("font".to_owned(), json!(font));
            }
            if let Some(factor) = record
                .get("width_factor")
                .and_then(Value::as_f64)
                .filter(|factor| *factor > 0.0)
            {
                fields.insert(
                    "width_factor".to_owned(),
                    json!({"kind": "literal", "value": factor}),
                );
            }
            // The record's alignment codes: 1 left or top, 2 right or bottom, 3 the middle.
            let code = |key: &str| record.get(key).and_then(Value::as_u64);
            let horizontal = code("horizontal_alignment").and_then(|code| match code {
                1 => Some("start"),
                2 => Some("end"),
                3 => Some("center"),
                _ => None,
            });
            let vertical = code("vertical_alignment").and_then(|code| match code {
                1 => Some("end"),
                2 => Some("start"),
                3 => Some("center"),
                _ => None,
            });
            for (key, side) in [("horizontal", horizontal), ("vertical", vertical)] {
                if let Some(side) = side {
                    fields.insert(key.to_owned(), json!({"kind": side}));
                }
            }
        }
        report.push(
            Severity::Degraded,
            "sketch",
            "sketch text: the reader does not decode this text's style or orientation, so \
             italic, underline or mirroring, where set, are not carried"
                .to_owned(),
        );
        // A form of another kind the reader made of the same record gives way to the text.
        entities.retain(|entity| !stated(entity));
        entities.push(json!({
            "id": format!("{sketch}:{source}"),
            "sketch": sketch,
            "definition": {"kind": "defined", "value": {"form": {"kind": "text",
                "value": {"text": stated_text}}}},
            "construction": false,
            "native_ref": source,
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn native(text: Value) -> Native {
        Native {
            fonts: Vec::new(),
            texts: vec![text],
            placements: vec![json!({"id": "f3d:s:design-sketch-placement#1", "entity_id": "0_7"})],
        }
    }

    fn design(entities: Value) -> Value {
        json!({
            "sketches": [{"id": "sketch", "native_ref": "f3d:s:design-sketch-placement#1"}],
            "sketch_entities": entities,
        })
    }

    fn record() -> Value {
        json!({"id": "f3d:s:sketch-text#2", "owner_reference": 7, "text": "AB",
            "font_family": "Arial", "font_weight": 700, "height": 2.048, "rotation": 0.0,
            "anchor": {"u": 1.0, "v": 2.0}})
    }

    fn row(design: &Value) -> &Value {
        rows(design, "sketch_entities")
            .filter_map(|entity| entity.pointer("/definition/value"))
            .find(|curve| curve["kind"] == "text")
            .and_then(|curve| curve.get("value"))
            .expect("a text row")
    }

    #[test]
    fn a_native_text_the_reader_did_not_state_is_added_to_its_sketch() {
        let mut design = design(json!([]));
        let mut report = Report::default();
        project(&mut design, &native(record()), &mut report);
        let row = row(&design);
        assert_eq!(row["text"], "AB");
        assert_eq!(row["font_family"], "Arial");
        assert_eq!(row["font_weight"], 700);
        assert!((row["height"].as_f64().unwrap() - 1.467).abs() < 1e-9);
        assert_eq!(row["placement"]["anchor"], json!({"u": 1.0, "v": 2.0}));
        assert_eq!(rows(&design, "sketch_entities").count(), 1);
        // The style the reader did not decode, and the font that is not at hand.
        assert_eq!(report.losses().len(), 2);
    }

    #[test]
    fn a_text_of_no_sketch_is_named_and_left_out() {
        let mut design = design(json!([]));
        let mut report = Report::default();
        let mut stray = record();
        stray["owner_reference"] = json!(8);
        project(&mut design, &native(stray), &mut report);
        assert_eq!(rows(&design, "sketch_entities").count(), 0);
        assert!(report.losses()[0].detail.contains("no planar sketch"));
    }

    #[test]
    fn an_aligned_text_is_placed_against_its_frame() {
        let line = |id: &str, a: [f64; 2], b: [f64; 2]| {
            json!({"id": id, "sketch": "sketch", "definition": {"kind": "free", "value": {
                "kind": "line", "value": {"start": {"u": a[0], "v": a[1]},
                "end": {"u": b[0], "v": b[1]}}}}})
        };
        let mut design = design(json!([
            line("low", [0.0, 0.0], [10.0, 0.0]),
            line("high", [10.0, 4.0], [0.0, 4.0]),
            {"id": "t", "sketch": "sketch", "definition": {"kind": "defined", "value": {"form": {
                "kind": "text", "value": {"text": {"content": "AB", "font": "Other",
                    "height": {"kind": "literal", "value": 3.0},
                    "horizontal": {"kind": "center"}, "vertical": {"kind": "end"}},
                    "layout": {"kind": "frame", "value": ["low", "high"]}}}}}}
        ]));
        let mut report = Report::default();
        project(&mut design, &Native::default(), &mut report);
        let row = row(&design);
        // With no record of its own the stated height is the capital height.
        assert_eq!(row["height"], 3.0);
        assert_eq!(row["placement"]["anchor"], json!({"u": 5.0, "v": 4.0}));
        assert_eq!(row["vertical_alignment"]["kind"], "top");
        assert!(report.losses().is_empty());
    }

    #[test]
    fn a_font_that_is_not_found_is_named() {
        let mut design = design(json!([]));
        let mut report = Report::default();
        let mut other = record();
        other["font_family"] = json!("Other");
        project(&mut design, &native(other), &mut report);
        assert!(
            report
                .losses()
                .iter()
                .any(|loss| loss.detail.contains("\"Other\" is not found"))
        );
    }
}
