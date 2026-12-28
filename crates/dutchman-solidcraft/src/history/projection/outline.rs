//! The outline a sketch of whole linked faces holds.
//!
//! Such a sketch is written with its links alone, and SolidCraft draws the outlines when it
//! evaluates them. A design saved by SolidCraft holds them too, with the model edge behind each
//! curve: when an edit cuts a face in pieces that share its name, the piece with the same
//! outline is still that face. Without an outline the sketch would fail there.

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use super::super::History;
use super::{consumers, look, observe, observed, put, unchanged, Observed, Runner};

const OTHER: &str = "SolidCraft shows another sketch";

/// Writes into every sketch that is only links to faces the outlines SolidCraft evaluates for
/// it, where that changes no step.
pub(in crate::history) fn hold(history: &mut History, run: &mut Runner<'_>) {
    let bare: Vec<(usize, Vec<u64>)> = history
        .features
        .iter()
        .enumerate()
        .filter(|(_, feature)| is_bare(feature))
        .filter_map(|(at, feature)| {
            let id = feature.get("id")?.as_u64()?;
            let steps = std::iter::once(id).chain(consumers(history, id));
            Some((at, steps.collect()))
        })
        .collect();
    let mut written: Vec<(usize, Vec<u64>, Value, Observed)> = Vec::new();
    let shown = shown_all(history, &bare, run);
    for ((at, steps), shown) in bare.into_iter().zip(shown) {
        let Some(feature) = history.features.get(at) else {
            continue;
        };
        let outlined = shown.and_then(|shown| {
            let sketch = shown.get(1).ok_or(OTHER)?;
            Ok((observed(&steps, &shown)?, outlined(feature, sketch)?))
        });
        if let Ok((before, outlined)) = outlined {
            written.push((at, steps, feature.clone(), before));
            put(history, at, &outlined);
        }
    }
    let steps: Vec<&[u64]> = written.iter().map(|(_, s, ..)| s.as_slice()).collect();
    let after = super::observe_all(history, &steps, run);
    let mut again = Vec::new();
    for ((at, steps, bare, before), after) in written.iter().zip(after) {
        if after.and_then(|after| unchanged(before, &after)).is_err() {
            let outlined = history.features.get(*at).cloned();
            put(history, *at, bare);
            again.extend(outlined.map(|outlined| (*at, steps, bare, before, outlined)));
        }
    }
    // One sketch's trouble must not take the others with it.
    for (at, steps, bare, before, outlined) in again {
        put(history, at, &outlined);
        let after = observe(history, steps, run);
        if after.and_then(|after| unchanged(before, &after)).is_err() {
            put(history, at, bare);
        }
    }
}

/// Whether the sketch `feature` is links to faces and nothing else.
fn is_bare(feature: &Value) -> bool {
    let rows = |key: &str| {
        feature
            .pointer(&format!("/sketch/{key}"))
            .and_then(Value::as_array)
    };
    feature.get("type").and_then(Value::as_str) == Some("sketch")
        && rows("curves").is_some_and(Vec::is_empty)
        && rows("constraints").is_none_or(Vec::is_empty)
        && rows("points").is_some_and(|points| points.len() == 1)
        && rows("links").is_some_and(|links| {
            !links.is_empty()
                && links.iter().all(|link| {
                    link.pointer("/source/type").and_then(Value::as_str) == Some("face")
                })
        })
}

/// What [`look`] shows of each sketch and its consumers, in one replay where that goes.
fn shown_all(
    history: &History,
    all: &[(usize, Vec<u64>)],
    run: &mut Runner<'_>,
) -> Vec<Result<Vec<Value>, String>> {
    if all.is_empty() {
        return Vec::new();
    }
    let script: Vec<Value> = all.iter().flat_map(|(_, steps)| look(steps)).collect();
    let steps: Vec<u64> = all.iter().flat_map(|(_, steps)| steps.clone()).collect();
    let results = run(history, &steps, &script);
    if let Ok(results) = results.as_ref().map(Vec::as_slice) {
        if results.len() == script.len() {
            let mut rest = results;
            return all
                .iter()
                .map(|(_, steps)| {
                    let (own, after) = rest.split_at(look(steps).len().min(rest.len()));
                    rest = after;
                    Ok(own.to_vec())
                })
                .collect();
        }
    }
    all.iter()
        .map(|(_, steps)| run(history, steps, &look(steps)))
        .collect()
}

/// The sketch `feature` with the points and curves it is `shown` with, under the same ids and in
/// the same order: later steps name what they made by them.
fn outlined(feature: &Value, shown: &Value) -> Result<Value, String> {
    let rows = |key: &str| shown.get(key).and_then(Value::as_array).ok_or(OTHER);
    let text = |row: &Value, key: &str| row.get(key).and_then(Value::as_str).map(str::to_owned);
    let mut places = BTreeMap::new();
    let mut highest: BTreeMap<String, u64> = BTreeMap::new();
    let mut note = |id: &str| {
        let digits = id.trim_start_matches(|c: char| !c.is_ascii_digit());
        if let (Ok(number), Some(prefix)) = (digits.parse::<u64>(), id.strip_suffix(digits)) {
            let held = highest.entry(prefix.to_owned()).or_default();
            *held = (*held).max(number);
        }
    };
    let mut points = Vec::new();
    for (place, row) in rows("points")?.iter().enumerate() {
        let id = text(row, "id").ok_or(OTHER)?;
        let mut point = json!({"id": id, "pos": row.get("at").ok_or(OTHER)?, "fixed": true});
        if let Some(link) = text(row, "link") {
            point["link"] = json!(link);
        }
        note(&id);
        points.push(point);
        places.insert(id, place);
    }
    let mut curves = Vec::new();
    for row in rows("curves")? {
        let id = text(row, "id").ok_or(OTHER)?;
        let kind = text(row, "type").ok_or(OTHER)?;
        let ends: &[(&str, &str)] = match kind.as_str() {
            "line" => &[("a", "start"), ("b", "end")],
            "arc" => &[("a", "start"), ("b", "end"), ("c", "center")],
            "circle" => &[("c", "center")],
            _ => return Err("a face it takes has edges that can't be written".to_owned()),
        };
        let mut curve = json!({"id": id, "type": kind, "link": text(row, "link").ok_or(OTHER)?,
            "construction": row.get("construction").and_then(Value::as_bool).unwrap_or(false)});
        for (field, key) in ends {
            let end = text(row, key).ok_or(OTHER)?;
            curve[*field] = json!(places.get(&end).ok_or(OTHER)?);
        }
        if kind == "circle" {
            curve["r"] = row.get("radius").ok_or(OTHER)?.clone();
        }
        note(&id);
        curves.push(curve);
    }
    let made = rows("links")?;
    let mut feature = feature.clone();
    let sketch = feature
        .get_mut("sketch")
        .and_then(Value::as_object_mut)
        .ok_or(OTHER)?;
    for link in sketch
        .get_mut("links")
        .and_then(Value::as_array_mut)
        .ok_or(OTHER)?
    {
        let id = text(link, "id").ok_or(OTHER)?;
        let made = made
            .iter()
            .find(|made| text(made, "id").as_ref() == Some(&id))
            .ok_or(OTHER)?;
        if !curves.iter().any(|curve| curve["link"] == json!(id)) {
            return Err(OTHER.to_owned());
        }
        note(&id);
        let link = link.as_object_mut().ok_or(OTHER)?;
        for key in ["curve_edges", "curve_sides"] {
            let named = made
                .get(key)
                .filter(|v| v.as_array().is_some_and(|v| !v.is_empty()));
            if let Some(named) = named {
                link.insert(key.to_owned(), named.clone());
            }
        }
    }
    let counters: Map<String, Value> = highest.into_iter().map(|(k, n)| (k, json!(n))).collect();
    sketch.insert("points".to_owned(), json!(points));
    sketch.insert("curves".to_owned(), json!(curves));
    sketch.insert("counters".to_owned(), Value::Object(counters));
    Ok(feature)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bare() -> History {
        let mut history = History::default();
        history.features = vec![
            json!({"id": 3, "type": "sketch", "name": "Face Sketch3", "sketch": {
                "points": [{"id": "origin", "pos": [0.0, 0.0], "fixed": true}],
                "curves": [], "constraints": [],
                "links": [{"id": "j1", "kind": "project", "face_name": "F1:side:l1",
                    "source": {"type": "face", "body": "Body1", "at": [1.0, 0.0, 0.0]}}]}}),
            json!({"id": 4, "type": "extrude", "sketch": 3}),
        ];
        history
    }

    /// Shows the sketch with a half disk on it; the extrude's body is `volume` large once the
    /// outline is held.
    fn half_disk(
        volume: f64,
        kind: &'static str,
    ) -> impl FnMut(&History, &[u64], &[Value]) -> Result<Vec<Value>, String> {
        move |history, _, script| {
            let held = !is_bare(&history.features[0]);
            let point = |id: &str, at: [f64; 2]| json!({"id": id, "at": at, "link": "j1"});
            Ok(script
                .iter()
                .map(|command| match command["command"].as_str() {
                    Some("sketch.inspect") => json!({"status": "solved", "dof": 0,
                        "constraints": [],
                        "points": [{"id": "origin", "at": [0.0, 0.0], "link": null},
                            point("p1", [0.0, 0.0]), point("p2", [2.0, 0.0]),
                            point("p3", [-2.0, 0.0])],
                        "curves": [
                            {"id": "a1", "type": kind, "center": "p1", "start": "p2",
                                "end": "p3", "link": "j1", "construction": false},
                            {"id": "l1", "type": "line", "start": "p3", "end": "p2",
                                "link": "j1", "construction": false}],
                        "links": [{"id": "j1", "curve_edges": ["F1:side:l1|F2:side:c1", "E"],
                            "curve_sides": [["F2:side:c1"], []]}]}),
                    Some("document.inspect") => json!({"bodies": [{"name": "Body1", "faces": 6,
                        "volume_mm3": if held { volume } else { 8.0 }}]}),
                    _ => json!({}),
                })
                .collect())
        }
    }

    #[test]
    fn a_sketch_of_linked_faces_holds_the_outline_solidcraft_draws() {
        let mut history = bare();
        hold(&mut history, &mut half_disk(8.0, "arc"));
        let sketch = &history.features[0]["sketch"];
        assert_eq!(
            sketch["curves"],
            json!([
                {"id": "a1", "type": "arc", "a": 2, "b": 3, "c": 1, "link": "j1",
                    "construction": false},
                {"id": "l1", "type": "line", "a": 3, "b": 2, "link": "j1",
                    "construction": false}
            ])
        );
        assert_eq!(
            sketch["points"][3],
            json!({"id": "p3", "pos": [-2.0, 0.0], "link": "j1", "fixed": true})
        );
        assert_eq!(sketch["points"][0].get("link"), None);
        assert_eq!(
            sketch["links"],
            json!([{"id": "j1", "kind": "project", "face_name": "F1:side:l1",
                "source": {"type": "face", "body": "Body1", "at": [1.0, 0.0, 0.0]},
                "curve_edges": ["F1:side:l1|F2:side:c1", "E"],
                "curve_sides": [["F2:side:c1"], []]}])
        );
        assert_eq!(sketch["counters"], json!({"a": 1, "j": 1, "l": 1, "p": 3}));
    }

    #[test]
    fn an_outline_is_not_held_where_it_changes_a_step_or_cannot_be_written() {
        for (volume, kind) in [(9.0, "arc"), (8.0, "spline")] {
            let mut history = bare();
            hold(&mut history, &mut half_disk(volume, kind));
            assert_eq!(history.features, bare().features);
        }
    }

    #[test]
    fn a_sketch_with_curves_of_its_own_is_left_alone() {
        let mut history = bare();
        history.features[0]["sketch"]["curves"] = json!([{"id": "l1", "type": "line"}]);
        let drawn = history.features.clone();
        hold(&mut history, &mut |_: &History, _: &[u64], _: &[Value]| {
            panic!("nothing to ask")
        });
        assert_eq!(history.features, drawn);
    }
}
