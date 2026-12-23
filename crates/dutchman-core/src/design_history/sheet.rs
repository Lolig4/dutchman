//! Sheet-metal operands carried over from the design-first sheet reader.
use serde_json::{json, Value};

use super::json::{kind, payload, text};
use super::parameters::Binder;
use super::sketch::Sketches;
use super::Plan;

pub(super) fn project(
    sheet: &Value,
    feature: &str,
    plan: &Plan,
    sketches: &Sketches<'_>,
    binder: &Binder<'_>,
) -> Result<(Value, Vec<String>), String> {
    let source_settings = unread_source_settings(sheet, plan);
    if source_settings > 0 && !checked_construction(sheet) {
        return Err("sheet-metal source_settings are not supported yet; their construction has no established SolidCraft equivalent".into());
    }
    let mut row = if sheet.pointer("/kind/kind").and_then(Value::as_str) == Some("flange") {
        flange(sheet, feature, plan, binder)?
    } else {
        operation(sheet, feature, sketches, binder, plan)?
    };
    if unread_options(sheet, plan) || source_settings > 0 {
        if let Some(fields) = row.get_mut("value").and_then(Value::as_object_mut) {
            fields.insert("unread_sheet_options".into(), json!(true));
            if source_settings > 0 {
                fields.insert(
                    "unread_source_settings_count".into(),
                    json!(source_settings),
                );
            }
        }
    }
    let mut dependencies = Vec::new();
    if let Some(sketch) = row
        .pointer("/value/profile/value")
        .and_then(Value::as_str)
        .or_else(|| {
            row.pointer("/value/profile/value/sketch")
                .and_then(Value::as_str)
        })
        .or_else(|| {
            row.pointer("/value/construction/profile/value/sketch")
                .and_then(Value::as_str)
        })
    {
        dependencies.push(super::ops::carrier(sketch, feature, plan, sketches)?.to_owned());
    }
    Ok((row, dependencies))
}

// Only constructions whose rebuilt geometry can be checked may defer option maps.
fn checked_construction(sheet: &Value) -> bool {
    matches!(
        sheet.pointer("/kind/kind").and_then(Value::as_str),
        Some("wall" | "contour_flange" | "flange")
    )
}

fn unread_options(sheet: &Value, plan: &Plan) -> bool {
    let nonempty = |value: &Value| {
        value
            .get("native_options")
            .and_then(Value::as_object)
            .is_some_and(|fields| !fields.is_empty())
    };
    nonempty(sheet)
        || sheet.pointer("/kind/value/rule").is_some_and(|rule| {
            nonempty(rule)
                || rule.as_str().is_some_and(|id| {
                    super::json::rows(&plan.design, "sheet_metal_rules")
                        .any(|rule| text(rule, "id") == Some(id) && nonempty(rule))
                })
        })
}

// NativeOption states value types, not codec-key semantics. Typed shape operands
// still pass through their own checks before any opaque settings can be deferred.
fn unread_source_settings(sheet: &Value, plan: &Plan) -> usize {
    let count = |value: &Value| {
        value
            .get("source_settings")
            .and_then(Value::as_object)
            .map_or(0, |fields| fields.len())
    };
    let rule_count = sheet.pointer("/kind/value/rule").map_or(0, |rule| {
        if let Some(id) = rule.as_str() {
            super::json::rows(&plan.design, "sheet_metal_rules")
                .find(|rule| text(rule, "id") == Some(id))
                .map_or(0, count)
        } else {
            count(rule)
        }
    });
    count(sheet).saturating_add(rule_count)
}

// Rules are operands, not opaque native settings. Keep unknown settings visible.
fn rule(data: &Value, row: &mut Value, plan: &Plan, binder: &Binder<'_>) -> Result<(), String> {
    let Some(rule) = data.get("rule").filter(|v| !v.is_null()) else {
        return Ok(());
    };
    let resolved;
    let rule = if rule.is_object() {
        rule
    } else {
        let id = rule
            .as_str()
            .ok_or("its sheet-metal rule is not resolved yet")?;
        let rules = plan
            .design
            .get("sheet_metal_rules")
            .and_then(Value::as_array)
            .filter(|rows| rows.len() <= 100_000)
            .ok_or("its sheet-metal rule is not resolved yet")?;
        let mut matches = rules.iter().filter(|rule| text(rule, "id") == Some(id));
        let rule = matches
            .next()
            .ok_or("its sheet-metal rule is not resolved yet")?;
        if matches.next().is_some() {
            return Err("its sheet-metal rule identity is ambiguous".into());
        }
        super::ops::refuse_stated(
            rule,
            &[
                "id",
                "scope",
                "name",
                "thickness",
                "bend",
                "allowance",
                "native_ref",
                "native_options",
                "source_settings",
            ],
            &[],
        )?;
        let bend = rule
            .get("bend")
            .ok_or("its sheet-metal rule bend is missing")?;
        super::ops::refuse_stated(bend, &["radius", "radius_side"], &[])?;
        if bend.get("radius").is_some() && text(bend, "radius_side") != Some("inside") {
            return Err("its sheet-metal rule radius side is not supported yet".into());
        }
        let allowance = rule.get("allowance").filter(|v| !v.is_null());
        if allowance.is_some_and(|v| kind(v) != Some("k_factor")) {
            return Err("its sheet-metal rule allowance is not supported yet".into());
        }
        resolved = json!({"thickness":rule.get("thickness"), "bend_radius":bend.get("radius"),
        "k_factor":allowance.map(payload)});
        &resolved
    };
    super::ops::refuse_stated(rule, &["thickness", "bend_radius", "k_factor"], &[])
        .map_err(|why| format!("its sheet-metal rule: {why}"))?;
    for (source, target) in [
        ("thickness", "thickness"),
        ("bend_radius", "bend_radius"),
        ("k_factor", "neutral_factor"),
    ] {
        // An operation can state a bend radius of its own in place of its rule's.
        if source == "bend_radius" && row.get(target).is_some() {
            continue;
        }
        if let Some(value) = rule.get(source).filter(|v| !v.is_null()) {
            let value = binder
                .number(value)
                .map_err(|why| format!("its sheet-metal rule {source}: {why}"))?;
            if (source == "thickness" && value <= 0.0)
                || (source == "bend_radius" && value < 0.0)
                || (source == "k_factor" && !(0.0..=1.0).contains(&value))
            {
                return Err(format!(
                    "its sheet-metal rule {source} is outside the supported range"
                ));
            }
            if row
                .get(target)
                .is_some_and(|old| old.as_f64() != Some(value))
            {
                return Err(format!(
                    "its sheet-metal rule {source} conflicts with the operation"
                ));
            }
            if let Some(fields) = row.as_object_mut() {
                fields.insert(target.into(), json!(value));
            }
        }
    }
    Ok(())
}

fn operation(
    sheet: &Value,
    feature: &str,
    sketches: &Sketches<'_>,
    binder: &Binder<'_>,
    plan: &Plan,
) -> Result<Value, String> {
    super::ops::refuse_stated(sheet, &["kind", "native_options", "source_settings"], &[])?;
    for key in ["native_options", "source_settings"] {
        if checked_construction(sheet) && sheet.get(key).is_some_and(Value::is_object) {
            continue;
        }
        if sheet
            .get(key)
            .and_then(Value::as_object)
            .is_none_or(|v| !v.is_empty())
        {
            let names = sheet
                .get(key)
                .and_then(Value::as_object)
                .map(|fields| {
                    fields
                        .keys()
                        .take(8)
                        .map(|key| key.chars().take(128).collect::<String>())
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_else(|| "unresolved fields".into());
            return Err(format!("sheet-metal {key} ({names}) are not supported yet; their construction has no established SolidCraft equivalent"));
        }
    }
    let operation = sheet.get("kind").ok_or("a sheet-metal kind is missing")?;
    let data = payload(operation);
    match kind(operation) {
        Some("hem") => {
            let reason = if data.get("side").is_none() {
                "a hem with unresolved fold direction is not supported yet"
            } else {
                match kind(data.get("form").unwrap_or(&Value::Null)) {
                    Some("rolled") => "a rolled hem is not supported yet",
                    Some("teardrop") => "a teardrop hem is not supported yet",
                    Some("native") if data.pointer("/form/value").and_then(Value::as_str) == Some("gap_length") => "an unresolved flat-or-open hem is not supported yet",
                    Some("native") if data.pointer("/form/value").and_then(Value::as_str).is_some_and(|v| matches!(v, "flat developed length" | "open developed length")) => "a hem specified by developed length is not supported yet; SolidCraft requires length to the outer face",
                    _ => "this hem form is not supported yet",
                }
            };
            Err(reason.into())
        }
        Some("wall") => {
            super::ops::refuse_stated(data, &["profile", "thickness", "side", "rule"], &[])?;
            let mut rule_operands = json!({});
            rule(data, &mut rule_operands, plan, binder)?;
            super::ops::profile(data.get("profile"), feature, plan, sketches)?;
            let (profile, _) =
                super::ops::swept_profile(data.get("profile"), feature, plan, sketches, false)?;
            let mut row = json!({"profile":profile});
            if let Some(v) = data.get("thickness") {
                if let Some(fields) = row.as_object_mut() {
                    fields.insert("thickness".into(), json!(binder.number(v)?));
                }
            }
            if let Some(v) = data.get("side") {
                let side = match v.as_str() {
                    Some("along") => "forward",
                    Some("against") => "reverse",
                    Some("symmetric") => "symmetric",
                    _ => return Err("its sheet thickness side is not supported yet".into()),
                };
                if let Some(fields) = row.as_object_mut() {
                    fields.insert("side".into(), json!(side));
                }
            }
            rule(data, &mut row, plan, binder)?;
            Ok(json!({"kind":"sheet_metal_base_flange", "value":row}))
        }
        Some("contour_flange") => {
            super::ops::refuse_stated(
                data,
                &["profile", "extent", "thickness", "bend", "rule"],
                &[("vertex_bends", "vertex bends")],
            )?;
            let thickness = data
                .get("thickness")
                .ok_or("its contour thickness is missing")?;
            if kind(thickness) == Some("symmetric") {
                return Err("its contour thickness is centered on its profile".into());
            }
            if kind(thickness) != Some("one_side") {
                return Err("its contour thickness is not on one side".into());
            }
            let thickness = payload(thickness);
            let side = match thickness.get("side").and_then(kind) {
                Some("left") => "left",
                Some("right") => "right",
                _ => return Err("its contour thickness side is not supported yet".into()),
            };
            let bend = data.get("bend").ok_or("its contour bend is missing")?;
            super::ops::refuse_stated(bend, &["radius", "radius_side"], &[])?;
            if text(bend, "radius_side") != Some("inside") {
                return Err("its contour inside radius is not stated".into());
            }
            let (extent, reversed) = super::extent::extrude(
                data.get("extent").ok_or("its contour extent is missing")?,
                binder,
            )?;
            let selection = data
                .get("profile")
                .ok_or("its contour profile is missing")?;
            if selection.pointer("/at/kind").and_then(Value::as_str) != Some("input")
                || selection.pointer("/picks/kind").and_then(Value::as_str) != Some("named")
                || selection.get("native").is_some()
            {
                return Err("its contour profile has no complete input selection".into());
            }
            let picks = selection
                .pointer("/picks/value")
                .and_then(Value::as_array)
                .filter(|v| !v.is_empty() && v.len() <= 10_000)
                .ok_or("its contour profile picks are missing or too numerous")?;
            let mut sketch = None;
            let mut entities = Vec::new();
            for pick in picks {
                let target = pick.get("target").ok_or("its contour target is missing")?;
                if kind(target) != Some("sketch_entity")
                    || pick.as_object().is_none_or(|v| v.len() != 1)
                {
                    return Err("its contour profile is not an ordered sketch-entity chain".into());
                }
                let id = payload(target)
                    .as_str()
                    .ok_or("its contour entity identity is missing")?;
                let owner = sketches
                    .sketch_of(id)
                    .ok_or("its contour entity is missing")?;
                if sketch.is_some_and(|s| s != owner) {
                    return Err("its contour entities belong to different sketches".into());
                }
                sketch = Some(owner);
                entities.push(id);
            }
            let sketch = sketch.ok_or("its contour sketch is missing")?;
            let (record, _, _) = sketches.build(sketch)?;
            let direction = record
                .pointer("/placement/frame/normal")
                .and_then(super::json::vector)
                .ok_or("its contour travel frame is not resolved")?;
            let direction = if reversed {
                direction.map(|n| -n)
            } else {
                direction
            };
            let thickness = binder.number(
                thickness
                    .get("value")
                    .ok_or("its contour thickness is missing")?,
            )?;
            let radius =
                binder.number(bend.get("radius").ok_or("its contour radius is missing")?)?;
            let mut construction = json!({
                "profile":{"kind":"sketch_entities","value":{"sketch":sketch,"entities":entities}},
                "direction":super::json::xyz(direction),"extent":extent,"thickness":thickness,"inside_radius":radius,"side":side
            });
            let mut operands = json!({"thickness":thickness,"bend_radius":radius});
            rule(data, &mut operands, plan, binder)?;
            if let (Some(factor), Some(fields)) =
                (operands.get("neutral_factor"), construction.as_object_mut())
            {
                fields.insert("neutral_factor".into(), factor.clone());
            }
            Ok(json!({"kind":"sheet_metal_contour_flange","value":{"construction":construction}}))
        }
        Some("attached_plate") => {
            super::ops::refuse_stated(data, &["profile", "thickness", "side", "attachment"], &[])?;
            let profile = profile(
                data.get("profile")
                    .ok_or("its attached-plate profile is missing")?,
            )?;
            let side = match text(data, "side") {
                Some("along") => "forward",
                Some("against") => "reverse",
                Some("symmetric") => "symmetric",
                _ => {
                    return Err(
                        "its attached-plate thickness side is missing or not supported yet".into(),
                    )
                }
            };
            let attachment = attachment(data, feature, plan, binder)?;
            Ok(json!({"kind":"sheet_metal_attached_plate","value":{
                "profile":profile,"thickness":binder.number(data.get("thickness").ok_or("its attached-plate thickness is missing")?)?,
                "side":side,"attachment":attachment}}))
        }
        Some("bend") | Some("attached_bend") => {
            super::ops::refuse_stated(
                data,
                &[
                    "plate",
                    "attachment",
                    "inside_radius",
                    "relief",
                    "transition",
                    "transition_form",
                    "transition_radius",
                ],
                &[],
            )?;
            let plate =
                text(data, "plate").ok_or("its attached bend plate reference is missing")?;
            let attachment = attachment(data, feature, plan, binder)?;
            let mut row = json!({"plate":plate,"attachment":attachment,
                "inside_radius":binder.number(data.get("inside_radius").ok_or("its attached bend inside_radius is missing")?)?});
            if data.get("transition_form").is_some() || data.get("transition_radius").is_some() {
                let mut transition = serde_json::Map::new();
                if let Some(form) = data.get("transition_form") {
                    transition.insert("form".into(), form.clone());
                }
                if let Some(radius) = data.get("transition_radius") {
                    transition.insert("radius".into(), json!(binder.number(radius)?));
                }
                if let Some(fields) = row.as_object_mut() {
                    fields.insert("transition".into(), Value::Object(transition));
                }
            }
            for key in ["relief", "transition"] {
                if let Some(value) = data.get(key) {
                    let mut value = value.clone();
                    let allowed: &[&str] = if key == "relief" {
                        &["form", "width", "depth", "minimum_remnant", "seam_gap"]
                    } else {
                        &["form", "radius"]
                    };
                    super::ops::refuse_stated(&value, allowed, &[])?;
                    if let Some(fields) = value.as_object_mut() {
                        for (name, operand) in fields.iter_mut() {
                            if name != "form" {
                                *operand = json!(binder.number(operand)?);
                            }
                        }
                    }
                    if let Some(fields) = row.as_object_mut() {
                        fields.insert(key.into(), value);
                    }
                }
            }
            Ok(json!({"kind":"sheet_metal_bend","value":row}))
        }
        Some("unchanged_corner") => unchanged_corner(data),
        Some("flange") => {
            Err("its edge flange needs complete historical input edge geometry".into())
        }
        Some("flat_pattern") => {
            super::ops::refuse_stated(data, &[], &[])?;
            Ok(json!({"kind":"native", "value":{"kind":"FlatPattern","parameters":{}}}))
        }
        Some(other) => Err(format!(
            "sheet-metal {other} operands are not supported yet"
        )),
        None => Err("a sheet-metal kind is missing".into()),
    }
}

// Use the same complete named selection and input-state membership proof as a flange.
fn attachment(
    data: &Value,
    feature: &str,
    plan: &Plan,
    binder: &Binder<'_>,
) -> Result<Value, String> {
    let edges = data
        .get("attachment")
        .ok_or("its attached sheet attachment selection is missing")?;
    let sheet = json!({"kind":{"kind":"flange","value":{"edges":edges,"bend":{"radius_side":"inside"}}},
        "native_options":{},"source_settings":{}});
    let row = flange(&sheet, feature, plan, binder)?;
    row.pointer("/value/edges")
        .cloned()
        .ok_or_else(|| "its attachment edges are missing".into())
}

fn profile(value: &Value) -> Result<Value, String> {
    let selection = value;
    if selection.pointer("/at/kind").and_then(Value::as_str) != Some("input")
        || selection.pointer("/picks/kind").and_then(Value::as_str) != Some("named")
        || selection.get("native").is_some()
    {
        return Err("its sheet profile has no complete input selection".into());
    }
    let picks = selection
        .pointer("/picks/value")
        .and_then(Value::as_array)
        .ok_or("its sheet profile picks are missing")?;
    let [pick] = picks.as_slice() else {
        return Err("its sheet profile is not one whole sketch".into());
    };
    let target = pick
        .get("target")
        .ok_or("its sheet profile target is missing")?;
    if kind(target) != Some("sketch") || pick.as_object().is_none_or(|p| p.len() != 1) {
        return Err("its sheet profile is not one whole sketch".into());
    }
    Ok(json!({"kind":"sketch", "value":payload(target)}))
}

fn flange(sheet: &Value, feature: &str, plan: &Plan, binder: &Binder<'_>) -> Result<Value, String> {
    super::ops::refuse_stated(sheet, &["kind", "native_options", "source_settings"], &[])?;
    for key in ["native_options", "source_settings"] {
        if checked_construction(sheet) && sheet.get(key).is_some_and(Value::is_object) {
            continue;
        }
        if sheet
            .get(key)
            .and_then(Value::as_object)
            .is_none_or(|v| !v.is_empty())
        {
            let names = sheet
                .get(key)
                .and_then(Value::as_object)
                .map(|fields| {
                    fields
                        .keys()
                        .take(8)
                        .map(|key| key.chars().take(128).collect::<String>())
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_else(|| "unresolved fields".into());
            return Err(format!("sheet-metal {key} ({names}) are not supported yet; their construction has no established SolidCraft equivalent"));
        }
    }
    if sheet
        .pointer("/native_options/f3d:flange_flipped")
        .is_some()
    {
        return Err(
            "its flange is flipped to the other side of the sheet; this is not supported yet"
                .into(),
        );
    }
    let data = sheet
        .pointer("/kind/value")
        .ok_or("its flange operands are missing")?;
    super::ops::refuse_stated(
        data,
        &[
            "rule",
            "edges",
            "height",
            "angle",
            "width",
            "bend",
            "height_datum",
            "position",
        ],
        &[],
    )?;
    let selection = data.get("edges").ok_or("its flange edges are missing")?;
    if selection.pointer("/at/kind").and_then(Value::as_str) != Some("input") {
        return Err("its edge pick can't be matched to the model before it".into());
    }
    if selection.pointer("/picks/kind").and_then(Value::as_str) != Some("named")
        || selection.get("native").is_some()
    {
        return Err("its flange edges need a complete named input selection".into());
    }
    let picks = selection
        .pointer("/picks/value")
        .and_then(Value::as_array)
        .filter(|v| !v.is_empty() && v.len() <= 4)
        .ok_or("a flange needs one to four resolved input edges")?;
    let mut edges = Vec::new();
    for pick in picks {
        let target = pick
            .get("target")
            .ok_or("its flange edge target is missing")?;
        let edge = if let Some(resolved) = pick.get("resolved") {
            super::ops::refuse_stated(pick, &["target", "resolved"], &[])?;
            let [identity] = resolved
                .as_array()
                .map(Vec::as_slice)
                .ok_or("its flange edge identities are malformed")?
            else {
                return Err("its flange needs one identity per input edge".into());
            };
            if !super::body::topology_target(target, "edge") || kind(identity) != Some("edge") {
                return Err("its flange does not select whole named input edges".into());
            }
            payload(identity)
        } else {
            if kind(target) != Some("edge") || pick.as_object().is_none_or(|v| v.len() != 1) {
                return Err("its flange does not select whole named input edges".into());
            }
            payload(target)
        }
        .as_str()
        .ok_or("its flange input edge identity is missing")?;
        if edges.contains(&edge) {
            return Err("its flange edge is repeated".into());
        }
        edges.push(edge);
    }
    let mut states = plan
        .input_topologies
        .iter()
        .filter(|s| text(s, "input_of") == Some(feature));
    let state = states
        .next()
        .ok_or("its flange input state is missing; it needs this feature's input edge geometry")?;
    if states.next().is_some() {
        return Err("its flange input state is ambiguous".into());
    }
    let members = state
        .get("edges")
        .and_then(Value::as_array)
        .ok_or("its flange input names are missing")?;
    if members.is_empty() {
        return Err("its flange input topology has no edges".into());
    }
    if !edges
        .iter()
        .all(|e| members.iter().any(|m| m.as_str() == Some(e)))
    {
        return Err("its selected flange edge does not belong to its input body".into());
    }
    if state
        .get("edge_geometry")
        .and_then(Value::as_array)
        .is_some_and(Vec::is_empty)
    {
        return Err("its flange input topology has no edge geometry".into());
    }
    // A curved carrier can now have a sample, but that does not prove a straight
    // flange attachment. Preserve the refusal for these newly sampled edges.
    if state
        .get("edge_geometry")
        .and_then(Value::as_array)
        .is_some_and(|rows| {
            rows.iter().any(|row| {
                text(row, "edge").is_some_and(|id| edges.contains(&id))
                    && matches!(text(row, "curve_kind"), Some("ellipse" | "nurbs"))
            })
        })
    {
        return Err("its flange input topology has no edge geometry".into());
    }
    let state_id = state
        .get("id")
        .ok_or("its flange input state is missing; it needs this feature's input edge geometry")?;
    let mut row = serde_json::Map::new();
    row.insert("edges".into(), json!({"kind":"historical","value":{"state":state_id,"edges":edges,"native":"design input edges"}}));
    if let Some(height) = data.get("height") {
        if kind(height) != Some("distance") {
            return Err("a flange height ending at an object is not supported yet".into());
        }
        row.insert(
            "height".into(),
            json!({"kind":"distance","value":binder.number(payload(height))?}),
        );
    }
    if let Some(angle) = data.get("angle") {
        row.insert("angle".into(), json!(binder.number(angle)?));
    }
    if let Some(width) = data.get("width") {
        if kind(width) != Some("full") {
            return Err("a flange spanning only part of its edge is not supported yet".into());
        }
        row.insert("width".into(), json!({"kind":"full_edge"}));
    }
    if let Some(datum) = text(data, "height_datum") {
        row.insert(
            "height_datum".into(),
            json!(match datum {
                "outer_sharp" => "outer_faces",
                "inner_sharp" => "inner_faces",
                _ => return Err("its flange height datum is not supported yet".into()),
            }),
        );
    }
    if let Some(position) = text(data, "position") {
        row.insert(
            "bend_position".into(),
            json!(match position {
                "material_inside" => "inside",
                "material_outside" => "outside",
                _ => return Err("its flange bend position is not supported yet".into()),
            }),
        );
    }
    let bend = data.get("bend").ok_or("its flange bend is missing")?;
    super::ops::refuse_stated(bend, &["radius", "radius_side"], &[])?;
    if let Some(radius) = bend.get("radius") {
        if text(bend, "radius_side") != Some("inside") {
            return Err("its flange inside radius is not stated".into());
        }
        row.insert("bend_radius".into(), json!(binder.number(radius)?));
    } else if sheet.pointer("/native_options/f3d:bend_radius").is_some() {
        // cadmpeg names a radius of the flange's own here when it is 0. The rule's isn't used.
        return Err("its flange has a sharp bend (radius 0); this is not supported yet".into());
    }
    let mut row = Value::Object(row);
    rule(data, &mut row, plan, binder)?;
    Ok(json!({"kind":"sheet_metal_edge_flange","value":row}))
}

// This variant proves geometry and topology unchanged. The bend is provenance,
// not a recipe requiring replay or correspondence with a newly built bend.
fn unchanged_corner(data: &Value) -> Result<Value, String> {
    super::ops::refuse_stated(data, &["bend"], &[])?;
    let bend = text(data, "bend").ok_or("its unchanged corner names no bend")?;
    Ok(json!({"kind":"sheet_metal_corner","value":{"bend":bend,"effect":"unchanged"}}))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod profile_tests {
    use super::super::tests::{feature_id, sketch_id, square_sketch};
    use super::*;

    #[test]
    fn wall_keeps_a_proven_region_and_refuses_unknown_boundaries() {
        let (sketch, entities) = square_sketch(1, 1);
        let edges: Vec<_> = entities.iter().map(|e| json!({"entity":e["id"]})).collect();
        let d = json!({"scopes":[{"definition":"part","roots":["root"]}],
            "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[
                {"kind":"feature","value":feature_id(1)}, {"kind":"feature","value":feature_id(2)}]}}],
            "features":[{"id":feature_id(1),"definition":{"operation":{"kind":"sketch","value":sketch_id(1)}}},
                {"id":feature_id(2),"definition":{"operation":{"kind":"sheet_metal","value":{"kind":{"kind":"wall","value":{"profile":{"picks":{"value":[{"target":{"kind":"sketch_region","value":{"sketch":sketch_id(1),"region":{"outer":edges,"holes":[]}}}}]}}}}}}}}],
            "sketches":[sketch],"sketch_entities":entities});
        let plan = Plan::new(&d).unwrap();
        let sketches = Sketches::new(&d);
        let mut sheet = json!({"native_options":{},"source_settings":{},"kind":{"kind":"wall","value":{
            "thickness":{"kind":"literal","value":1.0},"side":"along",
            "profile":{"at":{"kind":"input"},"picks":{"kind":"named","value":[
                {"target":{"kind":"sketch_region","value":{"sketch":sketch_id(1),"region":{"outer":edges,"holes":[]}}}}]}}}}});
        let binder = Binder::new(&d);
        let (row, dependencies) =
            project(&sheet, &feature_id(2), &plan, &sketches, &binder).unwrap();
        assert_eq!(row["value"]["profile"]["kind"], "sketch_profiles");
        assert_eq!(dependencies, [feature_id(1)]);
        sheet["kind"]["value"]["profile"]["picks"]["value"][0]["target"]["value"]["region"]
            ["outer"][0]["entity"] = json!("missing");
        assert!(project(&sheet, &feature_id(2), &plan, &sketches, &binder).is_err());
        sheet["kind"]["value"]["profile"]["at"]["kind"] = json!("output");
        assert!(project(&sheet, &feature_id(2), &plan, &sketches, &binder).is_err());
    }
}
