//! Holes and cosmetic threads: the design layer's `hole` and `thread` operations as the
//! `hole` and `cosmetic_thread` rows the history mappers read.
//!
//! A hole's positions are picked sketch points (a whole sketch, or sketch entities of one
//! sketch) or placed points with a stated drilling direction. The start face is carried when
//! the design resolves it to faces of the final geometry, or when the design's own input
//! topology holds it. Whatever the design leaves unstated is left out of the row, so the
//! mapper refuses it with its own reason; whatever the row cannot state is refused here.

use serde_json::{json, Map, Value};

use super::json::{kind, literal, payload, vector, xyz};
use super::ops::{carrier, refuse_stated};
use super::parameters::Binder;
use super::sketch::Sketches;
use super::Plan;

type Projection = Result<(Value, Vec<String>), String>;

/// The operand keys of a hole that the projection reads or ignores by design.
const HOLE_KEYS: &[&str] = &[
    "positions",
    "targets",
    "start",
    "direction",
    "shape",
    "extent",
    "standard",
    "thread",
    "native_options",
    "source_settings",
];

/// The operand keys of a thread that the projection reads or ignores by design. The thread's
/// start edge is not carried by the row, as on the model rows.
const THREAD_KEYS: &[&str] = &["face", "start", "spec", "native_options", "source_settings"];

/// A hole of the design as a `hole` row, with the feature rows it reads.
pub(super) fn project(
    operation: &Value,
    feature: &str,
    plan: &Plan,
    sketches: &Sketches<'_>,
    binder: &Binder<'_>,
) -> Projection {
    refuse_stated(operation, HOLE_KEYS, &[("series", "a series of stages")])?;
    // Recover an explicitly unread target only with unique input-body or
    // rebuilt entry-face proof, never by selecting every input body.
    let design_body = design_target_body(operation, feature, plan)?;
    let infer_body = unread_target_body(operation.get("targets"), feature, plan)?;
    let infer_target = !infer_body
        && operation.pointer("/targets/kind").and_then(Value::as_str) == Some("selected")
        && operation
            .pointer("/targets/picks/kind")
            .and_then(Value::as_str)
            == Some("unread")
        && operation
            .pointer("/targets/at/kind")
            .and_then(Value::as_str)
            == Some("input")
        && operation.pointer("/positions/kind").and_then(Value::as_str) == Some("placed")
        && operation.pointer("/shape/kind").and_then(Value::as_str) == Some("bore")
        && operation.pointer("/extent/kind").and_then(Value::as_str) == Some("through_all")
        && operation.get("start").is_none_or(Value::is_null);
    if let Some(targets) = operation.get("targets").filter(|targets| {
        !design_body && !infer_target && !infer_body && super::ops::stated(targets)
    }) {
        if unread_input(targets)
            && !plan
                .input_topologies
                .iter()
                .any(|state| state.get("input_of").and_then(Value::as_str) == Some(feature))
            && super::ops::other_components_may_build(plan)
        {
            return Err(super::ops::OTHER_COMPONENTS.into());
        }
        super::ops::all_input_bodies(targets, feature, plan)?;
    }
    let mut row = Map::new();
    if design_body {
        row.insert("prove_design_entry".to_owned(), json!(true));
    }
    if infer_body {
        row.insert("infer_target_body".to_owned(), json!(true));
    }
    if infer_target {
        row.insert("infer_target_face".to_owned(), json!(true));
    }
    let mut dependencies = Vec::new();
    let direction = direction(operation.get("direction"))?;
    let positions = operation.get("positions").ok_or("it states no positions")?;
    match kind(positions) {
        Some("points") => {
            let carrier = points(payload(positions), feature, plan, sketches, &mut row)?;
            dependencies.push(carrier);
            if let Some(direction) = direction {
                row.insert("direction".to_owned(), xyz(direction));
            }
        }
        Some("placed") => {
            let placements = payload(positions)
                .as_array()
                .filter(|list| !list.is_empty() && list.len() <= 4096)
                .ok_or("its placed positions are empty or exceed the location limit")?;
            let mut rows = Vec::new();
            for placement in placements {
                let sketch_inputs = placement
                    .get("inputs")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|input| input.pointer("/reference/value/picks/value"))
                    .filter_map(Value::as_array)
                    .flatten()
                    .any(|pick| {
                        matches!(
                            pick.pointer("/target/kind").and_then(Value::as_str),
                            Some(
                                "sketch"
                                    | "sketch_entity"
                                    | "spatial_sketch"
                                    | "spatial_sketch_entity"
                            )
                        )
                    });
                if sketch_inputs {
                    return Err("its placements are not its sketch locations: placed positions also constrained to sketch picks are not supported yet".into());
                }
                if let Some(axis) = placement_axis(placement)? {
                    if let Some(position) = placement.get("resolved").and_then(vector) {
                        rows.push(json!({"kind":"directed", "position":xyz(position), "direction":axis.1}));
                    } else {
                        rows.push(json!({"kind":"axis", "origin": axis.0, "axis": axis.1}));
                    }
                    continue;
                }
                let direction = direction.ok_or("its drilling direction is not stated")?;
                let position = placement
                    .get("resolved")
                    .and_then(vector)
                    .ok_or("a placed position is not resolved")?;
                rows.push(json!({"kind": "directed", "position": xyz(position),
                    "direction": xyz(direction)}));
            }
            row.insert("placements".to_owned(), json!(rows));
        }
        _ => return Err("its positions are malformed".to_owned()),
    }
    if let Some(start) = operation
        .get("start")
        .filter(|start| !restates_sketch_plane(start, positions, feature))
    {
        row.insert("face".to_owned(), start_face(start, feature, plan)?);
    }

    let shape = operation.get("shape").ok_or("it states no shape")?;
    match kind(shape) {
        Some("bore") => {}
        Some("revolved") => {
            return Err("a hole with a sketched profile is not projected yet".to_owned())
        }
        Some("slot") => return Err("a slot hole is not projected yet".to_owned()),
        _ => return Err("its shape is malformed".to_owned()),
    }
    let bore = refuse_bore(shape)?;
    let diameter = bore
        .get("diameter")
        .map(|diameter| binder.number(diameter))
        .transpose()?;
    let drill = drill_point(bore.get("bottom"), binder)?;
    let (extent, face) = extent(operation.get("extent"), binder)?;
    let trimmed = matches!(drill, Drill::Trimmed);
    if trimmed && face.is_none() {
        return Err(
            "a bottom trimmed by a face needs an extent that ends at a face, which is not stated"
                .to_owned(),
        );
    }
    let form = form(bore, &drill, binder)?;
    let mut value = Map::new();
    value.insert("kind".to_owned(), form);
    if let Some(specification) = specification(operation, binder)? {
        value.insert("specification".to_owned(), specification);
    }
    let mut shape_row = Map::new();
    shape_row.insert(
        "construction".to_owned(),
        json!({"kind": "form", "value": value}),
    );
    if let Some(diameter) = diameter {
        shape_row.insert("diameter".to_owned(), json!(diameter));
    }
    if bore.get("far_chamfer").is_some() {
        shape_row.insert("exit_kind".to_owned(), json!({"kind": "chamfer"}));
    }
    row.insert("shape".to_owned(), Value::Object(shape_row));
    if let Some(extent) = extent {
        row.insert("extent".to_owned(), extent);
    }
    match drill {
        Drill::Flat | Drill::Trimmed => {
            row.insert("bottom".to_owned(), json!({"kind": "flat"}));
        }
        Drill::Point { angle, to_tip } => {
            let mut bottom = Map::new();
            bottom.insert("kind".to_owned(), json!("angled"));
            if let Some(angle) = angle {
                bottom.insert("included_angle".to_owned(), json!(angle));
            }
            match to_tip {
                Some(to_tip) => {
                    bottom.insert("depth_to_tip".to_owned(), json!(to_tip));
                }
                None if !matches!(
                    row.get("extent").and_then(kind),
                    Some("through_all") | None
                ) =>
                {
                    return Err(
                        "its drill point does not state whether the depth runs to its tip or its shoulder"
                            .to_owned(),
                    )
                }
                None => {}
            }
            row.insert("bottom".to_owned(), Value::Object(bottom));
        }
        Drill::None => {}
    }
    if let Some(taper) = bore.get("taper") {
        row.insert("taper_angle".to_owned(), json!(binder.number(taper)?));
    }
    Ok((json!({"kind": "hole", "value": row}), dependencies))
}

/// A position constrained to an axis leaves the entry intersection to the hole mapper.
/// Do not turn the axis origin into a resolved drilling point.
fn placement_axis(placement: &Value) -> Result<Option<(Value, Value)>, String> {
    let Some(inputs) = placement.get("inputs").and_then(Value::as_array) else {
        return Ok(None);
    };
    let [input] = inputs.as_slice() else {
        return Ok(None);
    };
    if input.pointer("/role/subject").and_then(Value::as_str) != Some("whole")
        || input.pointer("/role/relation/kind").and_then(Value::as_str) != Some("coincident")
        || input.pointer("/reference/kind").and_then(Value::as_str) != Some("built")
        || input
            .pointer("/reference/value/kind")
            .and_then(Value::as_str)
            != Some("axis")
    {
        return Ok(None);
    }
    if placement.get("solution").is_some()
        || placement.get("mode").is_some()
        || placement
            .get("after")
            .and_then(Value::as_array)
            .is_none_or(|v| !v.is_empty())
        || input.get("value").is_some()
        || input.get("reversed").is_some()
    {
        return Err(
            "its axis position states additional constraints, which are not projected yet"
                .to_owned(),
        );
    }
    let axis = input
        .pointer("/reference/value")
        .ok_or("its placement axis is missing")?;
    if axis
        .get("inputs")
        .and_then(Value::as_array)
        .is_none_or(|v| !v.is_empty())
        || axis
            .get("after")
            .and_then(Value::as_array)
            .is_none_or(|v| !v.is_empty())
        || axis.get("solution").is_some()
        || axis.get("mode").is_some()
    {
        return Err(
            "its placement axis has additional constraints, which are not projected yet".to_owned(),
        );
    }
    let resolved = axis
        .get("resolved")
        .ok_or("its placement axis is not resolved")?;
    let origin = resolved
        .get("origin")
        .and_then(vector)
        .ok_or("its placement axis origin is not resolved")?;
    let direction = resolved
        .get("direction")
        .and_then(vector)
        .ok_or("its placement axis direction is not resolved")?;
    Ok(Some((xyz(origin), xyz(direction))))
}

/// A thread on a cylindrical face as a `cosmetic_thread` row.
pub(super) fn thread(operation: &Value, _feature: &str) -> Projection {
    refuse_stated(operation, THREAD_KEYS, &[])?;
    let selection = operation.get("face").ok_or("it states no face")?;
    let mut row = Map::new();
    row.insert("face".to_owned(), thread_face(selection)?);
    let spec = operation.get("spec").ok_or("it states no thread")?;
    refuse_stated(
        spec,
        &[
            "standard",
            "major_diameter",
            "minor_diameter",
            "pitch_diameter",
            "pitch",
            "hand",
            "length",
            "modeled",
        ],
        &[],
    )?;
    let standard = spec.get("standard");
    let name = standard.and_then(|standard| standard.get("standard"));
    let size = match standard.and_then(|standard| standard.get("size")) {
        Some(size) => Some(
            literal(size)
                .and_then(Value::as_str)
                .ok_or("its thread size is bound to a parameter, which is not projected yet")?,
        ),
        None => None,
    };
    match (name.and_then(Value::as_str), size) {
        (Some(name), Some(size)) => {
            row.insert(
                "standard".to_owned(),
                json!({"standard": name, "size": size}),
            );
            row.insert("designation".to_owned(), json!(size));
        }
        (Some(name), None) => {
            row.insert("standard".to_owned(), json!(name));
        }
        (None, _) => {}
    }
    if let Some(pitch) = spec.get("pitch") {
        row.insert("pitch".to_owned(), json!(plain_number(pitch)?));
    }
    if size.is_none() {
        if let Some(major) = spec.get("major_diameter") {
            row.insert("diameter".to_owned(), json!(plain_number(major)?));
        }
    }
    if let Some(modeled) = spec.get("modeled") {
        let state = literal(modeled)
            .and_then(Value::as_bool)
            .ok_or("its modeled state is bound to a parameter, which is not projected yet")?;
        row.insert("modeled".to_owned(), json!(state));
    }
    if let Some(length) = spec.get("length") {
        let extent = match kind(length) {
            Some("full") => json!({"kind": "through"}),
            Some("blind") => json!({"kind": "blind", "length": plain_number(payload(length))?}),
            Some("standard") => {
                return Err(
                    "a thread length from the standard's tapped-hole rule is not projected yet"
                        .to_owned(),
                )
            }
            Some("to_element") => {
                return Err("a thread that runs to an element is not projected yet".to_owned())
            }
            _ => return Err("its thread length is not established".to_owned()),
        };
        row.insert("extent".to_owned(), extent);
    }
    Ok((json!({"kind": "cosmetic_thread", "value": row}), Vec::new()))
}

/// The number of a literal dimension. A thread's dimensions are never bound to a parameter
/// the row could name, so a binding is refused.
fn plain_number(dimension: &Value) -> Result<f64, String> {
    super::json::number(dimension)
}

/// The cylindrical face a thread names: the faces the pick resolved to, or the selection
/// itself, which the mapper reads for a pick that carries a witness.
fn thread_face(selection: &Value) -> Result<Value, String> {
    if selection.pointer("/at/kind").and_then(Value::as_str) != Some("input") {
        return Err("its face is read in a state other than its input".to_owned());
    }
    if selection.get("native").is_some() {
        return Err("its face has a native selection, which is not projected yet".to_owned());
    }
    if let Some(faces) = resolved_faces(selection) {
        return Ok(json!({"kind": "faces", "value": faces}));
    }
    if selection.pointer("/picks/kind").and_then(Value::as_str) != Some("named") {
        return Err("its face is not a named pick".to_owned());
    }
    Ok(selection.clone())
}

/// The ids of the faces every pick of a named selection resolved to, when each pick resolved
/// to exactly one face.
fn resolved_faces(selection: &Value) -> Option<Vec<String>> {
    if selection.pointer("/picks/kind").and_then(Value::as_str) != Some("named") {
        return None;
    }
    let picks = selection
        .pointer("/picks/value")?
        .as_array()
        .filter(|picks| !picks.is_empty() && picks.len() <= 256)?;
    let mut faces = Vec::new();
    for pick in picks {
        let [face] = pick.get("resolved")?.as_array()?.as_slice() else {
            return None;
        };
        if kind(face) != Some("face") {
            return None;
        }
        faces.push(payload(face).as_str()?.to_owned());
    }
    Some(faces)
}

/// The drilling direction the design resolved, `None` when it states none.
fn direction(construction: Option<&Value>) -> Result<Option<[f64; 3]>, String> {
    let Some(construction) = construction else {
        return Ok(None);
    };
    construction
        .get("resolved")
        .and_then(vector)
        .map(Some)
        .ok_or_else(|| "its drilling direction is not resolved".to_owned())
}

/// The sketch locations of picked points: a whole sketch, or entities of one sketch. Returns
/// the feature row that carries the sketch.
fn points(
    positions: &Value,
    feature: &str,
    plan: &Plan,
    sketches: &Sketches<'_>,
    row: &mut Map<String, Value>,
) -> Result<String, String> {
    let selection = positions.get("points").ok_or("it states no points")?;
    if selection.pointer("/at/kind").and_then(Value::as_str) != Some("input") {
        return Err("its points are read in a state other than its input".to_owned());
    }
    if selection.get("native").is_some() {
        return Err("its points have a native selection, which is not projected yet".to_owned());
    }
    if selection.pointer("/picks/kind").and_then(Value::as_str) != Some("named") {
        return Err("its points are not a named pick".to_owned());
    }
    let picks = selection
        .pointer("/picks/value")
        .and_then(Value::as_array)
        .filter(|picks| !picks.is_empty() && picks.len() <= 4096)
        .ok_or("its points are empty or exceed the location limit")?;
    let mut sketch = None;
    let mut entities = Vec::new();
    let mut whole = false;
    for pick in picks {
        if !pick.as_object().is_some_and(|pick| pick.len() == 1) {
            return Err(
                "a point pick states more than its target, which is not projected yet".to_owned(),
            );
        }
        let target = pick.get("target").unwrap_or(&Value::Null);
        let id = payload(target)
            .as_str()
            .ok_or("a point pick is malformed")?;
        let owner = match kind(target) {
            Some("sketch") => {
                whole = true;
                id
            }
            Some("sketch_entity") => {
                entities.push(id.to_owned());
                sketches
                    .sketch_of(id)
                    .ok_or_else(|| format!("its point {id} is not an entity of a stated sketch"))?
            }
            _ => return Err("a hole placed without resolved points is not mapped yet".to_owned()),
        };
        if sketch.is_some_and(|first| first != owner) {
            return Err(
                "its points lie in several sketches, which is not projected yet".to_owned(),
            );
        }
        sketch = Some(owner);
    }
    let sketch = sketch.ok_or("its points are empty")?;
    if whole && (!entities.is_empty() || picks.len() != 1) {
        return Err("a whole sketch beside other picks is not projected yet".to_owned());
    }
    let carrier = carrier(sketch, feature, plan, sketches)?.to_owned();
    sketches
        .build(sketch)
        .map_err(|reason| format!("its sketch {sketch} is not projected: {reason}"))?;
    if whole {
        row.insert(
            "profile".to_owned(),
            json!({"kind": "sketch", "value": sketch}),
        );
        let filter = centers(positions.get("centers"))?
            .ok_or("it does not state which geometry of its sketch gives its positions")?;
        row.insert("profile_filter".to_owned(), json!(filter));
    } else {
        row.insert(
            "profile".to_owned(),
            json!({"kind": "sketch_entities", "value": {"sketch": sketch, "entities": entities}}),
        );
        row.insert("profile_filter".to_owned(), json!("all"));
    }
    Ok(carrier)
}

/// The filter name of the sketch geometry that gives positions.
fn centers(centers: Option<&Value>) -> Result<Option<&'static str>, String> {
    let Some(list) = centers.and_then(Value::as_array) else {
        return Ok(None);
    };
    let (mut points, mut circles, mut arcs) = (false, false, false);
    for source in list {
        match source.as_str() {
            Some("points") => points = true,
            Some("circles") => circles = true,
            Some("arcs") => arcs = true,
            _ => return Err("its position sources are malformed".to_owned()),
        }
    }
    Ok(match (points, circles, arcs) {
        (true, false, false) => Some("points"),
        (false, true, false) => Some("circles"),
        (true, true, false) => Some("points_and_circles"),
        (false, false, true) => Some("arcs"),
        (true, false, true) => Some("points_and_arcs"),
        (false, true, true) => Some("circles_and_arcs"),
        (true, true, true) => Some("all"),
        (false, false, false) => None,
    })
}

/// The face a hole starts on: faces of the final geometry the pick resolved to, else faces of
/// the feature's own input topology.
fn start_face(selection: &Value, feature: &str, plan: &Plan) -> Result<Value, String> {
    if selection.pointer("/at/kind").and_then(Value::as_str) != Some("input") {
        return Err("its start face is read in a state other than its input".to_owned());
    }
    if selection.get("native").is_some() {
        return Err("its start face has a native selection, which is not projected yet".to_owned());
    }
    if plan.input_topologies.len() > 10_000 {
        return Err("its input topology exceeds the face resolution limit".to_owned());
    }
    // A datum is a start plane, not a bounded entry face. Preserve its identity
    // so the writer intersects directed placements with the earlier plane.
    if let Some([pick]) = selection
        .pointer("/picks/value")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
    {
        if let Some(target) = pick
            .get("target")
            .filter(|target| kind(target) == Some("datum"))
        {
            if pick
                .as_object()
                .is_some_and(|fields| fields.keys().all(|key| key == "target"))
                && selection.get("native").is_none()
            {
                return Ok(target.clone());
            }
        }
    }
    if let Some(faces) = resolved_faces(selection) {
        let states: Vec<_> = plan
            .input_topologies
            .iter()
            .filter(|state| state.get("input_of").and_then(Value::as_str) == Some(feature))
            .take(2)
            .collect();
        if states.len() > 1 {
            return Err("its historical input topology is ambiguous".to_owned());
        }
        if let Some(state) = states.first() {
            let members = state
                .get("faces")
                .and_then(Value::as_array)
                .filter(|members| members.len() <= 10_000)
                .ok_or("its input faces are missing or exceed the face limit")?;
            if faces
                .iter()
                .all(|face| members.iter().any(|member| member.as_str() == Some(face)))
            {
                return Ok(json!({"kind":"historical","value":{
                    "state":state.get("id").ok_or("its input topology has no id")?,
                    "faces":faces,"native":"design input faces"}}));
            }
        }
        return Ok(json!({"kind": "faces", "value": faces}));
    }
    if selection.pointer("/picks/kind").and_then(Value::as_str) != Some("named") {
        return Err(
            match selection.pointer("/picks/kind").and_then(Value::as_str) {
                Some("unread") => "its start face picks were not read",
                Some("rule") => "its start face selection rule has no resolved faces",
                _ => "its start face has no named picks",
            }
            .to_owned(),
        );
    }
    let picks = selection
        .pointer("/picks/value")
        .and_then(Value::as_array)
        .filter(|picks| !picks.is_empty() && picks.len() <= 256)
        .ok_or("its start face is empty or exceeds the face limit")?;
    let mut faces = Vec::new();
    for pick in picks {
        let target = pick.get("target").unwrap_or(&Value::Null);
        check_start_pick(pick, target)?;
        faces.push(payload(target).as_str().ok_or("its face name is missing")?);
    }
    if plan.input_topologies.len() > 10_000 {
        return Err("its input topology exceeds the face resolution limit".to_owned());
    }
    let mut states = plan
        .input_topologies
        .iter()
        .filter(|state| state.get("input_of").and_then(Value::as_str) == Some(feature));
    let state = states
        .next()
        .ok_or("its resolved historical input topology is missing")?;
    if states.next().is_some() {
        return Err("its historical input topology is ambiguous".to_owned());
    }
    let members = state
        .get("faces")
        .and_then(Value::as_array)
        .filter(|members| members.len() <= 10_000)
        .ok_or("its input faces are missing")?;
    if !faces
        .iter()
        .all(|face| members.iter().any(|member| member.as_str() == Some(face)))
    {
        return Err("its start face is not in its historical input topology".to_owned());
    }
    Ok(json!({"kind": "historical", "value": {
        "state": state.get("id").ok_or("its input topology has no id")?,
        "faces": faces, "native": "design input faces"}}))
}

/// Whether a SolidWorks hole's start only names what its own location sketch lies on. The
/// reader takes the start from that sketch's plane, so where a pick found no face, or names the
/// plane's datum, it says no more than the sketch the hole is drilled from already does.
fn restates_sketch_plane(start: &Value, positions: &Value, feature: &str) -> bool {
    if !feature.starts_with("sldprt:")
        || kind(positions) != Some("points")
        || start.pointer("/at/kind").and_then(Value::as_str) != Some("input")
        || start.get("native").is_some()
        || start.pointer("/picks/kind").and_then(Value::as_str) != Some("named")
    {
        return false;
    }
    let Some([pick]) = start
        .pointer("/picks/value")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
    else {
        return false;
    };
    let target = pick.get("target").unwrap_or(&Value::Null);
    ["context", "domain", "witness", "resolved"]
        .iter()
        .all(|field| pick.get(*field).is_none())
        && match kind(target) {
            Some("datum" | "principal" | "entity" | "native") => true,
            Some("face") => pick.get("native").is_some(),
            _ => false,
        }
}

/// Refuse selection metadata before treating a name as a whole historical face.
fn check_start_pick(pick: &Value, target: &Value) -> Result<(), String> {
    for (field, reason) in [
        (
            "context",
            "its start face pick has another context; not supported yet",
        ),
        (
            "native",
            "its start face pick has a native name without resolved faces",
        ),
        (
            "domain",
            "its start face pick is trimmed or split without resolved faces",
        ),
        (
            "witness",
            "its start face pick has a witness without resolved faces",
        ),
        (
            "resolved",
            "its start face pick does not resolve exclusively to faces",
        ),
    ] {
        if pick.get(field).is_some() {
            return Err(reason.to_owned());
        }
    }
    if kind(target) != Some("face") {
        return Err(match kind(target) {
            Some("native") => "its start face is a native pick without resolved faces",
            Some("datum") => "its start face pick names a datum, not a resolved face",
            Some("feature_result") => {
                "its start face pick names a feature result without resolved faces"
            }
            _ => "its start face pick does not name a face",
        }
        .to_owned());
    }
    if !pick.as_object().is_some_and(|p| p.len() == 1) {
        return Err("its start face pick has unread fields; not supported yet".into());
    }
    Ok(())
}

#[cfg(test)]
mod start_pick_tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;

    #[test]
    fn only_an_unmatched_solidworks_start_restates_the_sketch_plane() {
        let points = json!({"kind":"points","value":{}});
        let start =
            |pick: Value| json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[pick]}});
        let named = json!({"target":{"kind":"entity","value":"synthetic"},"native":"synthetic"});
        let hole = "sldprt:design:feature#hole";
        assert!(restates_sketch_plane(&start(named.clone()), &points, hole));
        let datum = json!({"target":{"kind":"datum","value":"synthetic"}});
        assert!(restates_sketch_plane(&start(datum), &points, hole));
        // A face the pick found, another format, and placed positions keep the stated start.
        let mut found = named.clone();
        found["resolved"] = json!([{"kind":"face","value":"synthetic:face"}]);
        assert!(!restates_sketch_plane(&start(found), &points, hole));
        let face = json!({"target":{"kind":"face","value":"synthetic:face"}});
        assert!(!restates_sketch_plane(&start(face), &points, hole));
        let other = "inventor:design:feature#hole";
        assert!(!restates_sketch_plane(
            &start(named.clone()),
            &points,
            other
        ));
        let placed = json!({"kind":"placed","value":[]});
        assert!(!restates_sketch_plane(&start(named), &placed, hole));
    }

    #[test]
    fn start_pick_refusals_name_the_stated_obstacle() {
        for (field, expected) in [
            ("context", "context"),
            ("native", "native name"),
            ("domain", "trimmed or split"),
            ("witness", "witness"),
            ("resolved", "exclusively"),
            ("unknown", "unread fields"),
        ] {
            let mut pick = json!({"target":{"kind":"face","value":"synthetic:face"}});
            pick[field] = json!({});
            assert!(check_start_pick(&pick, &pick["target"])
                .unwrap_err()
                .contains(expected));
        }
        for target in ["native", "datum", "feature_result", "sketch"] {
            let pick = json!({"target":{"kind":target}});
            assert!(check_start_pick(&pick, &pick["target"]).is_err());
        }
        let pick = json!({"target":{"kind":"face","value":"synthetic:face"}});
        assert!(check_start_pick(&pick, &pick["target"]).is_ok());
    }
}

/// The bore of a hole shape, refusing the operands the row cannot state.
fn refuse_bore(shape: &Value) -> Result<&Value, String> {
    refuse_stated(
        shape,
        &[
            "kind",
            "diameter",
            "head",
            "taper",
            "bottom",
            "near_chamfer",
            "neck_chamfer",
            "far_chamfer",
        ],
        &[("neck_chamfer", "a chamfer between its head and its bore")],
    )?;
    Ok(shape)
}

/// What a hole's bottom states.
enum Drill {
    /// The design states no bottom.
    None,
    Flat,
    /// A bottom the face that bounds the extent forms.
    Trimmed,
    Point {
        angle: Option<f64>,
        to_tip: Option<bool>,
    },
}

fn drill_point(bottom: Option<&Value>, binder: &Binder<'_>) -> Result<Drill, String> {
    let Some(bottom) = bottom else {
        return Ok(Drill::None);
    };
    match kind(bottom) {
        Some("flat") => Ok(Drill::Flat),
        Some("trimmed") => Ok(Drill::Trimmed),
        Some("drill_point") => {
            let body = payload(bottom);
            let angle = body
                .get("angle")
                .map(|angle| binder.number(angle))
                .transpose()?;
            let to_tip = match body.get("depth_to").and_then(Value::as_str) {
                Some("tip") => Some(true),
                Some("shoulder") => Some(false),
                Some(_) => return Err("where its depth runs to is malformed".to_owned()),
                None => None,
            };
            Ok(Drill::Point { angle, to_tip })
        }
        Some("native") => Err(super::json::kind_reason(
            "a native bottom is not projected yet",
            payload(bottom).as_str(),
        )),
        _ => Err("its bottom is malformed".to_owned()),
    }
}

fn dimension(body: &Value, key: &str, binder: &Binder<'_>) -> Result<Option<f64>, String> {
    body.get(key).map(|value| binder.number(value)).transpose()
}

/// The entry form of a hole: its kind and the dimensions of its recess.
fn form(bore: &Value, drill: &Drill, binder: &Binder<'_>) -> Result<Value, String> {
    let near = bore.get("near_chamfer");
    let head = bore.get("head");
    let head_kind = head.and_then(kind).unwrap_or("plain");
    let body = head.map_or(&Value::Null, payload);
    let cone = |body: &Value, name: &str| -> Result<Value, String> {
        let diameter = dimension(body, "diameter", binder)?;
        let angle = dimension(body, "angle", binder)?;
        match (diameter, angle) {
            (Some(diameter), Some(angle)) => {
                Ok(json!({"kind": name, "diameter": diameter, "angle": angle}))
            }
            _ => Ok(json!({"kind": "partial_countersink"})),
        }
    };
    if near.is_some() && head_kind != "plain" {
        return Err("a chamfer above a recess is not projected yet".to_owned());
    }
    match head_kind {
        "plain" => {
            if let Some(near) = near {
                return cone(near, "chamfer");
            }
            match drill {
                Drill::Point { angle, .. } => {
                    let mut form = json!({"kind": "simple_drilled"});
                    if let (Some(angle), Some(fields)) = (angle, form.as_object_mut()) {
                        fields.insert("drill_point_angle".to_owned(), json!(angle));
                    }
                    Ok(form)
                }
                _ => Ok(json!({"kind": "simple"})),
            }
        }
        "counterbore" => {
            let diameter = dimension(body, "diameter", binder)?;
            let depth = dimension(body, "depth", binder)?;
            match (diameter, depth) {
                (Some(diameter), Some(depth)) => {
                    Ok(json!({"kind": "counterbore", "diameter": diameter, "depth": depth}))
                }
                _ => Ok(json!({"kind": "partial_counterbore"})),
            }
        }
        "countersink" => cone(body, "countersink"),
        "counterdrill" => Ok(json!({"kind": "counterdrill"})),
        "spotface" => Err("a spotface is not projected yet".to_owned()),
        "native" => Ok(json!({"kind": "unresolved", "form": body.as_str().unwrap_or("native")})),
        _ => Err("its head is malformed".to_owned()),
    }
}

/// The extent of a hole, and the face a hole ending at a face names.
fn extent(
    limit: Option<&Value>,
    binder: &Binder<'_>,
) -> Result<(Option<Value>, Option<Value>), String> {
    let Some(limit) = limit else {
        return Ok((None, None));
    };
    let ends = |name: &str| (Some(json!({"kind": name})), None);
    match kind(limit) {
        Some("through_all") => Ok(ends("through_all")),
        Some("amount") => {
            let length = binder.number(payload(limit))?;
            // A length the row cannot drill is left for the mapper to refuse with its own reason.
            Ok((Some(json!({"kind": "blind", "length": length})), None))
        }
        Some("at_origin") => Err("its extent has no length".to_owned()),
        Some("next") => Ok(ends("to_first")),
        Some("last") => Ok(ends("to_last")),
        Some("to_point") => Ok(ends("to_vertex")),
        Some("to_plane") => Ok(ends("to_shape")),
        Some("to_geometry") => {
            let body = payload(limit);
            let selection = body.get("target").unwrap_or(&Value::Null);
            if body.get("extend").is_some() || body.get("far").is_some() {
                return Ok(ends("to_shape"));
            }
            let face = match resolved_faces(selection).filter(|faces| faces.len() == 1) {
                Some(faces) => {
                    json!({"kind":"resolved","value":{"faces":faces,"native":"design limit face"}})
                }
                None => json!({"kind":"native","value":"design limit face"}),
            };
            let mut end = json!({"kind":"to_face","face":face});
            if let Some(offset) = body.get("offset") {
                if kind(offset) != Some("translated") {
                    return Err("its face offset is not supported yet".into());
                }
                let offset = json!(binder.number(payload(offset))?);
                if let Some(object) = end.as_object_mut() {
                    object.insert("offset".into(), offset);
                }
            }
            Ok((Some(end), Some(face)))
        }
        Some("native") if payload(limit).as_str() == Some("through_next") => {
            Ok(ends("through_next"))
        }
        Some("native" | "unread") => Ok(ends("unresolved")),
        _ => Err("its extent is malformed".to_owned()),
    }
}

/// The thread a hole carries, as the row's specification. A tapped hole's designation is the
/// hole's standard unless the thread states its own.
fn specification(operation: &Value, binder: &Binder<'_>) -> Result<Option<Value>, String> {
    let Some(thread) = operation.get("thread") else {
        return Ok(None);
    };
    refuse_stated(
        thread,
        &[
            "standard",
            "major_diameter",
            "minor_diameter",
            "pitch_diameter",
            "pitch",
            "hand",
            "length",
            "modeled",
        ],
        &[],
    )?;
    if thread.get("standard").is_none() && thread.get("major_diameter").is_some() {
        return Err("a hole with native thread geometry is not mapped yet".into());
    }
    let standard = thread.get("standard").or_else(|| operation.get("standard"));
    let mut spec = Map::new();
    spec.insert("kind".to_owned(), json!("threaded"));
    if let Some(name) = standard
        .and_then(|standard| standard.get("standard"))
        .and_then(Value::as_str)
    {
        spec.insert("standard".to_owned(), json!(name));
    }

    if let Some(size) = standard.and_then(|standard| standard.get("size")) {
        let size = literal(size)
            .and_then(Value::as_str)
            .ok_or("its thread size is bound to a parameter, which is not projected yet")?;
        spec.insert("designation".to_owned(), json!(size));
    }
    if let Some(class) = standard
        .and_then(|standard| standard.get("class"))
        .and_then(Value::as_str)
    {
        spec.insert("class".to_owned(), json!(class));
    }
    if let Some(pitch) = dimension(thread, "pitch", binder)? {
        spec.insert("pitch".to_owned(), json!(pitch));
    }
    if let Some(hand) = thread.get("hand").and_then(Value::as_str) {
        spec.insert("hand".to_owned(), json!(hand));
    }
    if let Some(modeled) = thread.get("modeled") {
        let state = literal(modeled)
            .and_then(Value::as_bool)
            .ok_or("its modeled state is bound to a parameter, which is not projected yet")?;
        spec.insert("modeled".to_owned(), json!(state));
    }
    if let Some(length) = thread.get("length") {
        let depth = match kind(length) {
            Some("full") => Some(json!({"kind": "hole_depth"})),
            Some("blind") => {
                Some(json!({"kind": "blind", "depth": binder.number(payload(length))?}))
            }
            Some("standard") => Some(json!({"kind": "tapped_standard"})),
            Some("to_element") => {
                return Err("a thread that runs to an element is not projected yet".to_owned())
            }
            _ => return Err("its thread length is not established".to_owned()),
        };
        if let Some(depth) = depth {
            spec.insert("depth".to_owned(), depth);
        }
    }
    Ok(Some(Value::Object(spec)))
}

#[cfg(test)]
mod tests;

/// An unread body operand may use only the one body before the hole. A stored input state
/// decides; without one, the timeline must prove it.
fn unread_target_body(targets: Option<&Value>, feature: &str, plan: &Plan) -> Result<bool, String> {
    let Some(targets) = targets else {
        return Ok(false);
    };
    if !unread_input(targets) {
        return Ok(false);
    }
    let mut states = plan
        .input_topologies
        .iter()
        .filter(|s| s.get("input_of").and_then(Value::as_str) == Some(feature));
    let Some(state) = states.next() else {
        return Ok(super::ops::sole_body_without_state(feature, plan));
    };
    if states.next().is_some() {
        return Err(
            "its target body is not stated in the file; its input body state is ambiguous".into(),
        );
    }
    match state.get("bodies").and_then(Value::as_array).map(Vec::as_slice) {
        Some([body]) if body.is_string() => Ok(true),
        _ => Err("its target body is not stated in the file; exactly one body must exist before the hole".into()),
    }
}

/// Whether the hole picks bodies before it that the source doesn't state.
fn unread_input(targets: &Value) -> bool {
    kind(targets) == Some("selected")
        && targets.get("at").and_then(kind) == Some("input")
        && targets.get("picks").and_then(kind) == Some("unread")
}

/// Whether the hole takes its body from the timeline, which the report has to say.
pub(super) fn takes_timeline_body(operation: &Value, feature: &str, plan: &Plan) -> bool {
    operation
        .pointer("/value/targets")
        .is_some_and(unread_input)
        && super::ops::sole_body_without_state(feature, plan)
}

#[cfg(test)]
mod native_reason_tests {
    use super::*;

    #[test]
    fn native_kinds_still_stop() {
        let design = json!({});
        let binder = Binder::new(&design);
        for label in ["synthetic_bottom", "bad/label"] {
            let bottom = json!({"kind":"native","value":label});
            let reason = drill_point(Some(&bottom), &binder).err().unwrap();
            assert_eq!(
                reason,
                super::super::json::kind_reason(
                    "a native bottom is not projected yet",
                    Some(label)
                )
            );
        }
    }
}

/// A native body pick within the sole earlier body producer needs no cached evaluation.
/// The writer still has to prove a bounded cap and its inward direction.
fn design_target_body(operation: &Value, feature: &str, plan: &Plan) -> Result<bool, String> {
    if kind(operation.get("positions").unwrap_or(&Value::Null)) != Some("points")
        || operation.pointer("/extent/kind").and_then(Value::as_str) != Some("through_all")
        || operation.pointer("/shape/kind").and_then(Value::as_str) != Some("bore")
        || operation.get("start").is_some_and(|v| !v.is_null())
        || operation.get("direction").is_some_and(|v| !v.is_null())
        || plan
            .input_topologies
            .iter()
            .any(|s| s.get("input_of").and_then(Value::as_str) == Some(feature))
    {
        return Ok(false);
    }
    let Some(targets) = operation.get("targets") else {
        return Ok(false);
    };
    if kind(targets) != Some("selected")
        || targets.get("at") != Some(&json!({"kind":"input"}))
        || targets.pointer("/picks/kind").and_then(Value::as_str) != Some("named")
    {
        return Ok(false);
    }
    let Some([pick]) = targets
        .pointer("/picks/value")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
    else {
        return Ok(false);
    };
    if pick.pointer("/target/kind").and_then(Value::as_str) != Some("native")
        || pick
            .pointer("/target/value/within/kind")
            .and_then(Value::as_str)
            != Some("feature")
        || pick.get("native").is_none()
        || ["context", "domain", "witness", "resolved"]
            .iter()
            .any(|k| pick.get(*k).is_some())
    {
        return Ok(false);
    }
    super::ops::refuse_stated(targets, &["kind", "at", "picks"], &[])?;
    super::ops::refuse_stated(pick, &["target", "native"], &[])?;
    let producer = pick
        .pointer("/target/value/within/value")
        .and_then(Value::as_str)
        .ok_or("its target producer is missing")?;
    let before = plan
        .positions
        .get(feature)
        .ok_or("its timeline position is missing")?;
    let bodies: Vec<_> = plan
        .features
        .iter()
        .filter(|(id, row)| {
            plan.positions.get(*id).is_some_and(|p| p < before)
                && plan.owners.get(*id) == plan.owners.get(feature)
                && !matches!(
                    row.pointer("/definition/operation/kind")
                        .and_then(Value::as_str),
                    Some("sketch" | "datum")
                )
        })
        .collect();
    if bodies.len() != 1 {
        return Err("its target body is ambiguous before the hole".into());
    }
    let (id, row) = bodies.first().ok_or("its target body is missing")?;
    if id.as_str() != producer
        || row
            .pointer("/definition/operation/kind")
            .and_then(Value::as_str)
            != Some("extrude")
        || row
            .pointer("/definition/operation/value/output/boolean/kind")
            .and_then(Value::as_str)
            != Some("new_body")
    {
        return Err("its target is not the unique earlier extrusion body".into());
    }
    Ok(true)
}
