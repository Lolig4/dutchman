//! Explicit endpoint helpers and derived curves in synthetic sketch fixtures.
use serde_json::{json, Value};

fn endpoint(curve: &Value, role: &str) -> Option<Value> {
    let value = &curve["value"];
    if role == "center" {
        return value.get("center").cloned();
    }
    match curve["kind"].as_str()? {
        "line" => value.get(role).cloned(),
        "arc" => {
            let angle = value.get(role)?.as_f64()?;
            let radius = value["radius"].as_f64()?;
            let u = value["center"]["u"].as_f64()? + radius * angle.cos();
            let v = value["center"]["v"].as_f64()? + radius * angle.sin();
            Some(json!({"u":u,"v":v}))
        }
        "nurbs" => {
            let degree = usize::try_from(value["degree"].as_u64()?).ok()?;
            let knots = value["knots"].as_array()?;
            let bound = if role == "start" {
                knots.first()?
            } else {
                knots.last()?
            };
            let clamped = if role == "start" {
                knots.iter().take(degree + 1).all(|k| k == bound)
            } else {
                knots.iter().rev().take(degree + 1).all(|k| k == bound)
            };
            if !clamped || value["periodic"] == true {
                return None;
            }
            let points = value["poles"]["points"].as_array()?;
            let point = if role == "start" {
                points.first()?
            } else {
                points.last()?
            };
            Some(point.get("point").unwrap_or(point).clone())
        }
        _ => None,
    }
}
fn locus(locus: &Value, wire: &mut Value) -> Option<Value> {
    let role = locus["kind"].as_str()?;
    if role == "entity" {
        return Some(locus.clone());
    }
    if !matches!(role, "start" | "end" | "center") {
        return None;
    }
    let id = &locus["value"];
    let entities = wire["design"]["sketch_entities"].as_array_mut()?;
    let source = entities.iter().find(|e| e["id"] == *id)?.clone();
    let curve = match source["definition"]["kind"].as_str()? {
        "free" => &source["definition"]["value"],
        "defined" => &source["definition"]["value"]["solved"],
        _ => return None,
    };
    // State both endpoints, so their references cannot shift when one is absent.
    let ends: &[&str] = if role == "center" {
        &["center"]
    } else {
        &["start", "end"]
    };
    for &end in ends {
        if entities.iter().any(|e| {
            e["roles"].as_array().is_some_and(|roles| {
                roles
                    .iter()
                    .any(|r| r["of"] == *id && r["role"]["kind"] == end)
            })
        }) {
            continue;
        }
        let point = endpoint(curve, end)?;
        let key = id.as_str()?.replace('#', "_");
        let helper_id = format!("test:endpoint:sketch-entity#{key}-{end}");
        if let Some(existing) = entities.iter_mut().find(|entity| entity["id"] == helper_id) {
            existing["roles"] = json!([{"of":id,"role":{"kind":end}}]);
            continue;
        }
        entities.push(json!({"id":helper_id,
            "sketch":source["sketch"],"construction":true,"roles":[{"of":id,"role":{"kind":end}}],
            "definition":{"kind":"free","value":{"kind":"point","value":point}},
            "native_options":{},"source_settings":{}}));
    }
    let helper = entities.iter().find(|e| {
        e["roles"].as_array().is_some_and(|roles| {
            roles
                .iter()
                .any(|r| r["of"] == *id && r["role"]["kind"] == role)
        })
    })?;
    Some(json!({"kind":"entity","value":helper["id"]}))
}

/// An auxiliary construction segment shares its ends with the source points.
/// Endpoint roles preserve that identity when the points move; this is not a
/// second, independently solved copy of their coordinates.
fn midpoint_segment(
    first: &Value,
    second: &Value,
    center: &Value,
    key: &str,
    sketch: &Value,
    wire: &mut Value,
) -> Option<String> {
    let first = locus(first, wire)?;
    let second = locus(second, wire)?;
    let entities = wire["design"]["sketch_entities"].as_array_mut()?;
    let point = |operand: &Value| {
        let entity = entities
            .iter()
            .find(|entity| entity["id"] == operand["value"])?;
        let curve = &entity["definition"]["value"];
        (entity["sketch"] == *sketch && curve["kind"] == "point" && entity["roles"].is_array())
            .then(|| curve["value"].clone())
    };
    let (start, end) = (point(&first)?, point(&second)?);
    let center = point(center)?;
    let middle_u = start["u"].as_f64()? * 0.5 + end["u"].as_f64()? * 0.5;
    let middle_v = start["v"].as_f64()? * 0.5 + end["v"].as_f64()? * 0.5;
    if (middle_u - center["u"].as_f64()?).hypot(middle_v - center["v"].as_f64()?) > 1e-6 {
        return None;
    }
    if start == end {
        return None;
    }
    let id = format!("test:segment:sketch-entity#{}", key.replace('#', "_"));
    let line = json!({"id":id,"sketch":sketch,"construction":true,"roles":[],
        "definition":{"kind":"free","value":{"kind":"line","value":{"start":start,"end":end}}},
        "native_options":{},"source_settings":{}});
    if let Some(existing) = entities.iter_mut().find(|entity| entity["id"] == id) {
        *existing = line;
    } else {
        entities.push(line);
    }
    for (operand, role) in [(first, "start"), (second, "end")] {
        let point = entities
            .iter_mut()
            .find(|entity| entity["id"] == operand["value"])?;
        let roles = point["roles"].as_array_mut()?;
        let binding = json!({"of":id,"role":{"kind":role}});
        if !roles.contains(&binding) {
            roles.push(binding);
        }
    }
    Some(id)
}

pub(super) fn prepare(row: &Value, wire: &mut Value) -> Option<Value> {
    let mut row = row.clone();
    let id = row["id"].clone();
    let sketch = row["sketch"].clone();
    let d = &mut row["definition"];
    if d["kind"] == "distance_loci_value" && d["parameter"].is_string() {
        d["kind"] = json!("distance_loci");
    }
    if d["kind"] == "repeated_distance" {
        for measurement in d["measurements"].as_array_mut()? {
            for key in ["first", "second"] {
                if let Some(mapped) = locus(&measurement[key], wire) {
                    measurement[key] = mapped;
                }
            }
        }
    }
    match d["kind"].as_str()? {
        "equal_distance" => {
            for pair in ["first", "second"] {
                for end in ["first", "second"] {
                    if let Some(mapped) = locus(&d[pair][end], wire) {
                        d[pair][end] = mapped;
                    }
                }
            }
        }
        "point_symmetric" => {
            let translated = (|| -> Option<Value> {
                let center = locus(&d["center"], wire)?;
                let line = midpoint_segment(
                    &d["first"],
                    &d["second"],
                    &center,
                    id.as_str()?,
                    &sketch,
                    wire,
                )?;
                Some(json!({"kind":"midpoint","point":center,"entity":line}))
            })();
            if let Some(translated) = translated {
                *d = translated;
            }
        }
        "point_coordinate_values" => {
            let translated = (|| -> Option<Value> {
                let mapped = locus(&d["point"], wire)?;
                let point = wire["design"]["sketch_entities"]
                    .as_array()?
                    .iter()
                    .find(|entity| entity["id"] == mapped["value"])?;
                let curve = &point["definition"]["value"];
                let coordinates = [curve["value"]["u"].as_f64()?, curve["value"]["v"].as_f64()?];
                let stated = [d["values"][0].as_f64()?, d["values"][1].as_f64()?];
                // A fixed solved point states these literal coordinates exactly. Do not
                // replace a different coordinate requirement by fixing the current shape.
                if curve["kind"] == "point"
                    && coordinates
                        .iter()
                        .zip(stated)
                        .all(|(a, b)| (a - b).abs() <= 1e-6)
                {
                    return Some(if stated.iter().all(|v| v.abs() <= 1e-6) {
                        json!({"kind":"coincident_loci","loci":[mapped,{"kind":"frame","value":"origin"}]})
                    } else {
                        json!({"kind":"fixed","entity":mapped["value"]})
                    });
                }
                None
            })();
            if let Some(translated) = translated {
                *d = translated;
            }
        }
        "at_intersection" => {
            if let Some(mapped) = locus(&d["point"], wire) {
                d["point"] = mapped;
            }
        }
        "projected_copy" => {
            let source = d["source"].clone();
            let target = wire["design"]["sketch_entities"]
                .as_array_mut()?
                .iter_mut()
                .find(|e| e["id"] == d["result"])?;
            let solved = if target["definition"]["kind"] == "defined" {
                target["definition"]["value"]["solved"].clone()
            } else {
                target["definition"]["value"].clone()
            };
            let selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
                "target":{"kind":"sketch_entity","value":source}}]}});
            let form =
                json!({"kind":"derived","value":{"mode":{"kind":"project"},"source":selection}});
            target["definition"] = json!({"kind":"defined","value":{"form":form,"solved":solved}});
            return None;
        }
        "coincident_loci" => {
            let input = d["loci"]
                .as_array()
                .cloned()
                .unwrap_or_else(|| vec![d["first"].clone(), d["second"].clone()]);
            let mapped: Option<Vec<_>> = input.iter().map(|value| locus(value, wire)).collect();
            if let Some(mapped) = mapped {
                d["loci"] = json!(mapped);
            }
        }
        "same_coordinate" => {
            for field in ["first", "second"] {
                if let Some(mapped) = locus(&d["relation"][field], wire) {
                    d["relation"][field] = mapped;
                }
            }
        }
        "polar_distance"
        | "midpoint_coordinate"
        | "distance_loci"
        | "horizontal_distance"
        | "vertical_distance"
        | "tangent_loci" => {
            d["first_curve"] = d["first"]["value"].clone();
            d["second_curve"] = d["second"]["value"].clone();
            for field in ["first", "second"] {
                if let Some(mapped) = locus(&d[field], wire) {
                    d[field] = mapped;
                }
            }
        }
        _ => {}
    }
    Some(row)
}
