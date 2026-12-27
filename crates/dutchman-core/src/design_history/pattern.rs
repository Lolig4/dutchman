//! Patterns and mirrors: the design's repetition of seeds along a layout, written as the
//! model-history pattern row the SolidCraft mapper reads (`seeds` plus a `pattern` layout).
//!
//! A mirror is a pattern whose layout is one reflection. Lengths are millimeters and angles
//! radians. What the design states and the row cannot carry is refused by name, so a pattern
//! never keeps instances the source did not have.

use std::f64::consts::TAU;

use serde_json::{json, Map, Value};

use super::json::{kind, payload, vector, xyz};
use super::ops::{profile, refuse_stated};
use super::parameters::Binder;
use super::sketch::Sketches;
use super::Plan;

type Projection = Result<(Value, Vec<String>), String>;

/// The most instances a layout may ask for, as in the mapper.
const MAX_INSTANCES: u64 = 10_000;
/// How far a derived count may be from a whole number.
const COUNT_TOLERANCE: f64 = 1e-9;

const KEYS: &[&str] = &[
    "seeds",
    "layout",
    "instances",
    "native_options",
    "source_settings",
];

pub(super) fn project(
    operation: &Value,
    feature: &str,
    plan: &Plan,
    sketches: &Sketches<'_>,
    binder: &Binder<'_>,
) -> Projection {
    refuse_stated(operation, KEYS, &[])?;
    let (seeds, dependencies) = seeds(operation.get("seeds"), feature, plan)?;
    let omitted = instances(operation.get("instances"))?;
    let pattern = layout(
        operation.get("layout").ok_or("it states no layout")?,
        omitted,
        feature,
        plan,
        sketches,
        binder,
    )?;
    Ok((
        json!({"kind": "pattern", "value": {"seeds": seeds, "pattern": pattern}}),
        dependencies,
    ))
}

/// The seeds as the row states them, and the feature rows they read.
fn seeds(
    seeds: Option<&Value>,
    feature: &str,
    plan: &Plan,
) -> Result<(Value, Vec<String>), String> {
    let seeds = seeds.ok_or("it states no seeds")?;
    match kind(seeds) {
        Some("features") => {
            let selection = seeds
                .get("features")
                .ok_or("its seed features are missing")?;
            match seeds.get("method").map(kind) {
                None | Some(Some("identical")) => {}
                Some(Some("adjust")) => {
                    return Err("its instances are rebuilt against the model (an adjusting pattern), which is not projected yet".to_owned())
                }
                Some(_) => return Err("its instance method is not projected yet".to_owned()),
            }
            let ids = feature_picks(selection, feature, plan)?;
            let rows = ids
                .iter()
                .map(|id| json!({"kind": "feature", "value": id}))
                .collect::<Vec<_>>();
            Ok((Value::Array(rows), ids))
        }
        // The mapper refuses a face seed or a body seed by its own reason: SolidCraft repeats
        // whole features, and the design names no model body a pick resolves to.
        Some("faces") => Ok((json!([{"kind": "faces"}]), Vec::new())),
        Some("bodies") => {
            let selection = seeds.get("bodies").ok_or("its body selection is missing")?;
            if selection.pointer("/picks/kind").and_then(Value::as_str) == Some("unread") {
                return Ok((
                    json!([{"kind":"bodies","value":{"kind":"unresolved"}}]),
                    Vec::new(),
                ));
            }
            if selection.pointer("/at/kind").and_then(Value::as_str) == Some("pinned") {
                let (value, dependencies) = generated_seeds(selection, feature, plan)?;
                return Ok((json!([{"kind":"bodies","value":value}]), dependencies));
            }
            let bodies = super::body::selection(Some(selection))?;
            let input_pick = selection
                .pointer("/picks/value")
                .and_then(Value::as_array)
                .is_some_and(|picks| {
                    picks.iter().all(|pick| {
                        pick.pointer("/target/kind").and_then(Value::as_str)
                            == Some("feature_result")
                    })
                });
            let historical = plan
                .input_topologies
                .iter()
                .filter(|_| input_pick)
                .find(|state| {
                    state.get("input_of").and_then(Value::as_str) == Some(feature)
                        && bodies.iter().all(|id| {
                            state
                                .get("bodies")
                                .and_then(Value::as_array)
                                .is_some_and(|held| held.iter().any(|v| v.as_str() == Some(id)))
                        })
                });
            let value = if let Some(state) = historical {
                json!({"kind":"historical","value":{"state":state.get("id"),"bodies":bodies}})
            } else {
                json!({"kind":"bodies","value":bodies})
            };
            Ok((json!([{"kind":"bodies","value":value}]), Vec::new()))
        }
        _ => Err("its seeds are malformed".to_owned()),
    }
}

/// A producer's body identities belong to the state immediately after that producer.
pub(super) fn generated_seeds(
    selection: &Value,
    feature: &str,
    plan: &Plan,
) -> Result<(Value, Vec<String>), String> {
    super::json::readable::<cadmpeg_ir::design::selection::OrderedSelection>(selection)
        .map_err(|error| format!("its body selection is not completely readable: {error}"))?;
    let producer = selection
        .pointer("/at/value/value/value")
        .and_then(Value::as_str)
        .filter(|_| {
            selection.pointer("/at/value/kind").and_then(Value::as_str) == Some("after")
                && selection
                    .pointer("/at/value/value/kind")
                    .and_then(Value::as_str)
                    == Some("feature")
        })
        .ok_or("its body selection is not at its input state")?;
    let consumer = plan
        .positions
        .get(feature)
        .ok_or("its feature is not in the timeline")?;
    match plan.positions.get(producer) {
        Some(position) if position < consumer => {}
        Some(_) => {
            return Err(format!(
                "its seed {producer} is not available before this feature"
            ))
        }
        None => return Err(format!("its seed {producer} is not part of the history")),
    }
    super::ops::refuse_stated(selection, &["at", "picks"], &[])?;
    let picks = selection
        .pointer("/picks/value")
        .and_then(Value::as_array)
        .filter(|picks| {
            !picks.is_empty()
                && picks.len() <= 10_000
                && selection.pointer("/picks/kind").and_then(Value::as_str) == Some("named")
        })
        .ok_or("its body picks are empty or exceed the selection limit")?;
    let mut bodies = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for pick in picks {
        super::ops::refuse_stated(pick, &["target", "resolved"], &[])?;
        if !super::body::picks_topology(pick, "body")
            || (pick.pointer("/target/value").and_then(Value::as_str) != Some(producer)
                && pick
                    .pointer("/target/value/value/feature")
                    .and_then(Value::as_str)
                    != Some(producer))
        {
            return Err("its generated body does not name its anchored producer".into());
        }
        let resolved = pick
            .get("resolved")
            .and_then(Value::as_array)
            .ok_or("its body picks are not resolved")?;
        let [body] = resolved.as_slice() else {
            return Err("its selection must resolve to one identity per pick".into());
        };
        let id = payload(body)
            .as_str()
            .filter(|id| !id.is_empty() && kind(body) == Some("body"))
            .ok_or("its body identity is missing")?;
        if !seen.insert(id) {
            return Err("its body selection repeats a body".into());
        }
        bodies.push(json!({"feature":producer,"local_id":id}));
    }
    Ok((
        json!({"kind":"generated","value":{"bodies":bodies}}),
        vec![producer.to_owned()],
    ))
}

fn feature_picks(selection: &Value, feature: &str, plan: &Plan) -> Result<Vec<String>, String> {
    if selection.pointer("/at/kind").and_then(Value::as_str) != Some("input") {
        return Err("its seeds are read in a state other than its input".to_owned());
    }
    if selection.get("native").is_some() {
        return Err("its seeds have a native selection, which is not projected yet".to_owned());
    }
    let picks = selection.get("picks").unwrap_or(&Value::Null);
    if kind(picks) != Some("named") {
        return Err("its seeds are not named picks".to_owned());
    }
    let picks = payload(picks).as_array().map_or(&[][..], Vec::as_slice);
    if picks.is_empty() {
        return Err("it patterns nothing: it names no seed features".to_owned());
    }
    let consumer = plan
        .positions
        .get(feature)
        .ok_or("its feature is not in the timeline")?;
    let mut ids = Vec::with_capacity(picks.len());
    for pick in picks {
        if pick.get("resolved").is_some() {
            return Err("patterns mixing feature and body seeds are not supported yet: SolidCraft requires one seed kind".to_owned());
        }
        let target = pick.get("target").unwrap_or(&Value::Null);
        // What the source itself wrote for the pick stands beside the feature it was read as.
        if kind(target) != Some("feature_result")
            || !pick.as_object().is_some_and(|pick| {
                pick.keys()
                    .all(|key| matches!(key.as_str(), "target" | "native"))
            })
        {
            return Err(
                "its seeds are not whole feature results, which is all that is projected yet"
                    .to_owned(),
            );
        }
        let id = payload(target).as_str().ok_or("its seed is malformed")?;
        match plan.positions.get(id) {
            Some(position) if position < consumer => ids.push(id.to_owned()),
            Some(_) => {
                return Err(format!(
                    "its seed {id} is not available before this feature"
                ))
            }
            None => return Err(format!("its seed {id} is not part of the history")),
        }
    }
    Ok(ids)
}

/// The instances the design skips, which the row lists so the mapper can refuse them.
fn instances(instances: Option<&Value>) -> Result<Vec<Value>, String> {
    let Some(instances) = instances else {
        return Ok(Vec::new());
    };
    match kind(instances) {
        Some("implicit") => {
            let mut skipped = Vec::new();
            for change in payload(instances).as_array().map_or(&[][..], Vec::as_slice) {
                match change.get("change").and_then(kind) {
                    Some("skipped") => {
                        skipped.push(change.get("index").cloned().unwrap_or(Value::Null));
                    }
                    Some("varied") => {
                        return Err(
                            "it varies parameters in some instances, which is not projected yet"
                                .to_owned(),
                        )
                    }
                    _ => return Err("its instance override is malformed".to_owned()),
                }
            }
            Ok(skipped)
        }
        Some("members") => {
            Err("its instances are features of their own, which is not projected yet".to_owned())
        }
        _ => Err("its instances are malformed".to_owned()),
    }
}

fn layout(
    layout: &Value,
    omitted: Vec<Value>,
    feature: &str,
    plan: &Plan,
    sketches: &Sketches<'_>,
    binder: &Binder<'_>,
) -> Result<Value, String> {
    let body = payload(layout);
    // Skipped positions are a feature of grid layouts only.
    let grid = matches!(kind(layout), Some("linear"));
    if !omitted.is_empty() && !grid {
        return Err(
            "it skips instances of a layout that is not a linear one, which is not projected yet"
                .to_owned(),
        );
    }
    match kind(layout) {
        Some("linear") => linear(body, omitted, binder),
        Some("circular") => circular(body, binder),
        Some("path") => path(body, feature, plan, sketches, binder),
        Some("mirror") => mirror(body),
        Some("composite") => {
            let stages = body.as_array().ok_or("its pattern stages are malformed")?;
            let mut rows = Vec::with_capacity(stages.len());
            for stage in stages {
                let pattern = match kind(stage) {
                    Some("linear") => linear(payload(stage), Vec::new(), binder)?,
                    Some("circular") => circular(payload(stage), binder)?,
                    Some("mirror") => mirror(payload(stage))?,
                    Some("scale") => json!({"kind": "scale"}),
                    _ => json!({"kind": "native"}),
                };
                rows.push(json!({"pattern": pattern, "layout_kind": kind(stage)}));
            }
            Ok(json!({"kind": "composite", "stages": rows}))
        }
        // The mapper refuses each by name.
        Some("scale") => Ok(json!({"kind": "scale"})),
        Some(other @ ("points" | "dimensions" | "table" | "follow" | "chain")) => {
            Ok(json!({"kind": other}))
        }
        Some("native") => Ok(json!({"kind": "unresolved", "form": payload(layout)})),
        _ => Err("its layout is malformed".to_owned()),
    }
}

/// A count the design states: a whole number of at least one.
fn count(value: f64) -> Result<u64, String> {
    if !value.is_finite() || value < 1.0 || (value - value.round()).abs() > COUNT_TOLERANCE {
        return Err("its count is not a whole number of at least one".to_owned());
    }
    let count = value.round() as u64;
    if count > MAX_INSTANCES {
        return Err("patterns with more than 10000 instances are not supported yet".to_owned());
    }
    Ok(count)
}

/// How a run places its instances, with the options the row cannot carry refused.
enum Placed {
    /// `count` instances `spacing` apart; `symmetric` when both sides of the seed are used.
    Regular {
        count: u64,
        spacing: f64,
        symmetric: bool,
    },
    /// Explicit offsets from the first instance, from a list of neighbor spacings.
    Offsets(Vec<f64>),
    /// `count` instances over the whole path or turn.
    Fit(u64),
}

fn run(run: &Value, binder: &Binder<'_>, what: &str) -> Result<Placed, String> {
    refuse_stated(run, &["spacing", "sides", "seed", "increments"], &[])?;
    if run
        .get("increments")
        .and_then(Value::as_array)
        .is_some_and(|rows| !rows.is_empty())
    {
        return Err(format!(
            "its {what} run changes seed parameters per instance, which is not projected yet"
        ));
    }
    if run.get("seed").is_some_and(|seed| !seed.is_null()) {
        return Err(format!(
            "its {what} run puts the seed away from the run's first instance, which is not projected yet"
        ));
    }
    let mut symmetric = false;
    match run.get("sides") {
        None => {}
        Some(sides) => match kind(sides) {
            Some("one") => {}
            Some("symmetric") => {
                let sides = payload(sides);
                let total = sides.get("count").and_then(Value::as_str) == Some("total");
                if !total || sides.get("extent").is_some_and(|extent| !extent.is_null()) {
                    return Err(format!("its {what} run is symmetric in a way that is not projected yet: only a total count about the seed is"));
                }
                symmetric = true;
            }
            Some("against") => {
                return Err(format!(
                    "its {what} run goes against its direction, which is not projected yet"
                ))
            }
            Some("reverse") => {
                return Err(format!(
                "its {what} run has a second arm with its own spacing, which is not projected yet"
            ))
            }
            _ => {
                return Err(format!(
                    "its {what} run places its instances in a way that is malformed"
                ))
            }
        },
    }
    let spacing = run.get("spacing").ok_or("its run states no spacing")?;
    let body = payload(spacing);
    let number = |key: &str, what: &str| -> Result<f64, String> {
        binder.number(
            body.get(key)
                .ok_or_else(|| format!("its {what} is not stated"))?,
        )
    };
    let placed = match kind(spacing) {
        Some("pitch") => Placed::Regular {
            count: count(number("count", "count")?)?,
            spacing: number("pitch", "spacing")?,
            symmetric,
        },
        Some("span") => {
            let total = count(number("count", "count")?)?;
            if total < 2 {
                return Err("a run of one instance has no span to divide".to_owned());
            }
            let span = number("span", "span")?;
            // Over a full turn the last instance would fall on the first, so the turn is
            // divided among all of them.
            let turn = what == "angular" && (span.abs() - TAU).abs() <= 1e-9;
            Placed::Regular {
                count: total,
                spacing: span / (total - u64::from(!turn)) as f64,
                symmetric,
            }
        }
        Some("pitch_span") => {
            let pitch = number("pitch", "spacing")?;
            let span = number("span", "span")?;
            if pitch <= 0.0 || !pitch.is_finite() {
                return Err("its spacing is malformed".to_owned());
            }
            Placed::Regular {
                count: count(span / pitch + 1.0)
                    .map_err(|_| "its span is not a whole number of spacings".to_owned())?,
                spacing: pitch,
                symmetric,
            }
        }
        Some("fit") => Placed::Fit(count(number("count", "count")?)?),
        Some("up_to") => {
            return Err("a run filled up to a reference is not projected yet".to_owned())
        }
        Some("list") => {
            let mut offsets = vec![0.0];
            let mut at = 0.0;
            for gap in body.as_array().map_or(&[][..], Vec::as_slice) {
                if gap.is_null() {
                    return Err("one of its neighbor spacings is not stated".to_owned());
                }
                at += binder.number(gap)?;
                offsets.push(at);
            }
            if offsets.len() as u64 > MAX_INSTANCES {
                return Err(
                    "patterns with more than 10000 instances are not supported yet".to_owned(),
                );
            }
            Placed::Offsets(offsets)
        }
        Some("native") => {
            return Err(super::json::kind_reason(
                "its spacing is not established",
                body.as_str(),
            ));
        }
        _ => return Err("its spacing is malformed".to_owned()),
    };
    if symmetric && !matches!(placed, Placed::Regular { .. }) {
        return Err("a symmetric run with this spacing is not projected yet".to_owned());
    }
    Ok(placed)
}

/// The resolved vector of a construction.
fn resolved(construction: Option<&Value>, key: &str, what: &str) -> Result<[f64; 3], String> {
    let found = construction.and_then(|c| c.get("resolved"));
    let found = match key {
        "" => found,
        key => found.and_then(|resolved| resolved.get(key)),
    };
    found
        .and_then(vector)
        .ok_or_else(|| format!("it states no resolved {what}"))
}

/// Resolve only a complete, unmodified direction constraint. Cached results above
/// remain authoritative; no final-body geometry is used to guess historical picks.
fn stated_direction(construction: &Value) -> Option<[f64; 3]> {
    if !construction.get("after")?.as_array()?.is_empty()
        || construction.get("solution").is_some()
        || construction.get("mode").is_some()
    {
        return None;
    }
    let inputs = construction.get("inputs")?.as_array()?;
    let [input] = inputs.as_slice() else {
        return None;
    };
    if input.pointer("/role/subject")?.as_str()? != "whole" || input.get("value").is_some() {
        return None;
    }
    let relation = input.pointer("/role/relation/kind")?.as_str()?;
    let reference = input.get("reference")?;
    let direction = match kind(reference)? {
        "built" => {
            let built = payload(reference);
            let resolved = built.get("resolved")?;
            match (kind(built)?, relation) {
                ("direction", "parallel" | "coincident") => vector(resolved),
                ("axis", "parallel" | "coincident") => vector(resolved.get("direction")?),
                ("plane", "perpendicular") => vector(resolved.get("normal")?),
                ("curve", "parallel" | "coincident") if kind(resolved) == Some("segment") => {
                    difference(resolved.get("start")?, resolved.get("end")?)
                }
                _ => None,
            }
        }
        "picks" => {
            let selection = payload(reference);
            if selection.pointer("/at/kind")?.as_str()? != "input"
                || selection.pointer("/picks/kind")?.as_str()? != "named"
            {
                return None;
            }
            let picks = selection.pointer("/picks/value")?.as_array()?;
            if picks
                .iter()
                .any(|pick| pick.get("context").is_some() || pick.get("domain").is_some())
            {
                return None;
            }
            match picks.as_slice() {
                [first, second] if relation == "coincident" => difference(
                    first.pointer("/witness/point")?,
                    second.pointer("/witness/point")?,
                ),
                [pick] => {
                    let witness = pick.get("witness")?;
                    match relation {
                        "parallel" | "coincident" => witness.get("direction").and_then(vector),
                        "perpendicular" => witness
                            .get("surface")
                            .filter(|surface| kind(surface) == Some("plane"))
                            .and_then(|surface| surface.get("normal"))
                            .and_then(vector),
                        _ => None,
                    }
                }
                _ => None,
            }
        }
        _ => None,
    }?;
    let [x, y, z] = direction;
    let length = x.hypot(y).hypot(z);
    if !length.is_finite() || length <= 1e-12 {
        return None;
    }
    let sign = if input
        .get("reversed")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        -1.0
    } else {
        1.0
    };
    Some([sign * x / length, sign * y / length, sign * z / length])
}

fn difference(start: &Value, end: &Value) -> Option<[f64; 3]> {
    let [a, b, c] = vector(start)?;
    let [x, y, z] = vector(end)?;
    Some([x - a, y - b, z - c])
}

fn linear(layout: &Value, omitted: Vec<Value>, binder: &Binder<'_>) -> Result<Value, String> {
    refuse_stated(layout, &["first", "second", "seed_only"], &[])?;
    if let Some(flag) = layout.get("seed_only").filter(|flag| !flag.is_null()) {
        if super::json::literal(flag).and_then(Value::as_bool) != Some(false) {
            return Err(
                "its second run repeats only the seed, which is not projected yet".to_owned(),
            );
        }
    }
    let first = linear_run(layout.get("first").ok_or("it states no first run")?, binder)?;
    let mut out = match first {
        Run::Regular {
            direction,
            count,
            spacing,
            symmetric,
        } => {
            let mut out = Map::new();
            out.insert("kind".into(), json!("linear"));
            out.insert("direction".into(), xyz(direction));
            out.insert("spacing".into(), json!(spacing));
            out.insert("count".into(), json!(count));
            if symmetric {
                out.insert("symmetric".into(), json!(true));
            }
            out
        }
        Run::Offsets { direction, offsets } => {
            let mut out = Map::new();
            out.insert("kind".into(), json!("linear_offsets"));
            out.insert("direction".into(), xyz(direction));
            out.insert("offsets".into(), json!(offsets));
            out
        }
    };
    if out.get("kind").and_then(Value::as_str) == Some("linear") {
        out.extend(run_parameters(layout.pointer("/first/run")));
    }
    let second = layout.get("second").filter(|second| !second.is_null());
    if let Some(seed_row) = second.filter(|second| undirected_seed_row(second, binder)) {
        if let Some(row) = kept_seed_row(seed_row, &out, binder) {
            out.insert("second".into(), row);
        }
    } else if let Some(source) = second {
        let Run::Regular {
            direction,
            count,
            spacing,
            symmetric,
        } = linear_run(source, binder)?
        else {
            return Err("an irregular second run is not projected yet".to_owned());
        };
        if out.get("kind").and_then(Value::as_str) != Some("linear") {
            return Err("an irregular first run with a second run is not projected yet".to_owned());
        }
        let mut second = Map::new();
        second.insert("direction".into(), xyz(direction));
        second.insert("spacing".into(), json!(spacing));
        second.insert("count".into(), json!(count));
        if symmetric {
            second.insert("symmetric".into(), json!(true));
        }
        second.extend(run_parameters(source.get("run")));
        out.insert("second".into(), Value::Object(second));
    }
    if !omitted.is_empty() {
        out.insert("omitted_instances".into(), Value::Array(omitted));
    }
    Ok(Value::Object(out))
}

enum Run {
    Regular {
        direction: [f64; 3],
        count: u64,
        spacing: f64,
        symmetric: bool,
    },
    Offsets {
        direction: [f64; 3],
        offsets: Vec<f64>,
    },
}

/// Whether `run` has the seed row alone, by a count that no parameter drives, and the source
/// chose no direction for it. It then places nothing, and there is no direction to write.
fn undirected_seed_row(run: &Value, binder: &Binder<'_>) -> bool {
    let unread = run
        .pointer("/direction/inputs")
        .and_then(Value::as_array)
        .is_some_and(|inputs| {
            !inputs.is_empty()
                && inputs.iter().all(|input| {
                    input
                        .pointer("/reference/value/picks")
                        .and_then(kind)
                        .is_some_and(|picks| picks == "unread")
                })
        });
    unread
        && run
            .pointer("/direction/resolved")
            .is_none_or(Value::is_null)
        && run
            .pointer("/run/spacing/value/count")
            .and_then(|count| binder.constant(count))
            == Some(1.0)
}

/// The seed row of [`undirected_seed_row`] with the parameter of its count, where the source
/// keeps the row's extent at zero: however many instances it gets, they lie on the first run's,
/// so any direction across that run states the same. `None` when the extent could move them, or
/// no parameter gives the count.
fn kept_seed_row(run: &Value, first: &Map<String, Value>, binder: &Binder<'_>) -> Option<Value> {
    let spacing = run.pointer("/run/spacing")?;
    let extent = match kind(spacing)? {
        "pitch" => payload(spacing).get("pitch")?,
        "span" => payload(spacing).get("span")?,
        _ => return None,
    };
    if binder.constant(extent)? != 0.0 {
        return None;
    }
    let count = parameter_id(payload(spacing).get("count")?)?;
    let [x, y, z] = vector(first.get("direction")?)?;
    // Across the axis the run leans on least.
    let (ax, ay, az) = (x.abs(), y.abs(), z.abs());
    let across = if ax <= ay && ax <= az {
        [0.0, z, -y]
    } else if ay <= az {
        [-z, 0.0, x]
    } else {
        [y, -x, 0.0]
    };
    Some(json!({"direction": xyz(across), "spacing": 0.0, "count": 1, "count_parameter": count}))
}

/// The parameter a dimension takes its value from.
fn parameter_id(dimension: &Value) -> Option<&str> {
    (kind(dimension) == Some("parameter"))
        .then(|| payload(dimension).as_str())
        .flatten()
}

/// The parameters that give a regular run its count and its spacing (`spacing_parameter`) or
/// the length over all its instances (`span_parameter`), so that the run follows them.
fn run_parameters(run: Option<&Value>) -> Map<String, Value> {
    let mut out = Map::new();
    let Some(spacing) = run.and_then(|run| run.get("spacing")) else {
        return out;
    };
    let extent = match kind(spacing) {
        Some("pitch") => ("pitch", "spacing_parameter"),
        Some("span") => ("span", "span_parameter"),
        _ => return out,
    };
    for (key, name) in [("count", "count_parameter"), extent] {
        let Some(dimension) = payload(spacing).get(key) else {
            continue;
        };
        let negated = kind(dimension) == Some("negated");
        let id = if negated {
            payload(dimension).as_str()
        } else {
            parameter_id(dimension)
        };
        if let Some(id) = id {
            out.insert(name.to_owned(), json!(id));
        }
    }
    out
}

fn linear_run(run_value: &Value, binder: &Binder<'_>) -> Result<Run, String> {
    refuse_stated(run_value, &["direction", "run"], &[])?;
    let direction = resolved(run_value.get("direction"), "", "direction").or_else(|reason| {
        run_value
            .get("direction")
            .and_then(stated_direction)
            .ok_or_else(|| {
                run_value.get("direction").map_or(reason, |c| {
                    format!(
                        "it states no resolved direction: {}",
                        super::plane::unresolved_reason(c)
                    )
                })
            })
    })?;
    let placed = run(
        run_value.get("run").ok_or("it states no run")?,
        binder,
        "linear",
    )?;
    Ok(match placed {
        Placed::Regular {
            count,
            spacing,
            symmetric,
        } => Run::Regular {
            direction,
            count,
            spacing,
            symmetric,
        },
        Placed::Offsets(offsets) => Run::Offsets { direction, offsets },
        Placed::Fit(_) => {
            return Err(
                "a linear run cannot fit its instances over a whole turn or path".to_owned(),
            )
        }
    })
}

fn circular(layout: &Value, binder: &Binder<'_>) -> Result<Value, String> {
    refuse_stated(layout, &["axis", "angular", "radial", "orientation"], &[])?;
    if layout.get("radial").is_some_and(|radial| !radial.is_null()) {
        return Err(
            "its radial run is not projected: SolidCraft circular patterns have none".to_owned(),
        );
    }
    match layout.get("orientation").map(kind) {
        None | Some(Some("follow")) => {}
        Some(Some("fixed")) => {
            return Err(
                "its instances keep the seed's orientation, which a circular pattern does not do"
                    .to_owned(),
            )
        }
        Some(_) => return Err("its instance orientation is not projected yet".to_owned()),
    }
    let axis = layout.get("axis");
    let origin = resolved(axis, "origin", "axis")?;
    let direction = resolved(axis, "direction", "axis")?;
    let placed = run(
        layout.get("angular").ok_or("it states no angular run")?,
        binder,
        "angular",
    )?;
    let mut out = Map::new();
    out.insert("axis_origin".into(), xyz(origin));
    out.insert("axis_dir".into(), xyz(direction));
    match placed {
        Placed::Fit(count) => {
            out.insert("kind".into(), json!("circular"));
            out.insert("angle".into(), json!(TAU));
            out.insert("count".into(), json!(count));
        }
        Placed::Regular {
            count,
            spacing,
            symmetric,
        } => {
            if symmetric {
                return Err("a symmetric angular run is not projected yet".to_owned());
            }
            let angles: Vec<f64> = (0..count).map(|i| spacing * i as f64).collect();
            out.insert("kind".into(), json!("circular_angles"));
            out.insert("angles".into(), json!(angles));
        }
        Placed::Offsets(angles) => {
            out.insert("kind".into(), json!("circular_angles"));
            out.insert("angles".into(), json!(angles));
        }
    }
    Ok(Value::Object(out))
}

fn path(
    layout: &Value,
    feature: &str,
    plan: &Plan,
    sketches: &Sketches<'_>,
    binder: &Binder<'_>,
) -> Result<Value, String> {
    refuse_stated(layout, &["path", "run", "orientation"], &[])?;
    match layout.get("orientation").map(kind) {
        None | Some(Some("fixed")) => {}
        Some(_) => {
            return Err("its instances turn with the path, which is not projected yet".to_owned())
        }
    }
    if layout.pointer("/path/picks/kind").and_then(Value::as_str) == Some("unread") {
        return Err("pattern paths from native are not supported yet: SolidCraft requires curves of an earlier mapped planar sketch".to_owned());
    }
    if layout
        .pointer("/path/picks/value")
        .and_then(Value::as_array)
        .is_some_and(Vec::is_empty)
    {
        return Err("its pattern path is not resolved".to_owned());
    }
    let (sketch, _) = profile(layout.get("path"), feature, plan, sketches)
        .map_err(|reason| reason.replace("profile", "path"))?;
    let selected = sketches.selected(layout.get("path").unwrap_or(&Value::Null), sketch);
    let selected = if kind(&selected) == Some("sketch_entities") {
        json!({"kind":"sketch_curves","value":{"sketch":sketch,"curves":selected.pointer("/value/entities")}})
    } else {
        selected
    };
    let placed = run(layout.get("run").ok_or("it states no run")?, binder, "path")?;
    let (count, spacing) = match placed {
        Placed::Regular {
            count,
            spacing,
            symmetric: false,
        } => (count, spacing),
        Placed::Regular { .. } => {
            return Err("a symmetric path run is not projected yet".to_owned())
        }
        Placed::Fit(_) => {
            return Err("a run fitted over the whole path is not projected yet".to_owned())
        }
        Placed::Offsets(_) => {
            return Err("a path run of listed spacings is not projected yet".to_owned())
        }
    };
    Ok(json!({"kind": "curve_driven", "path": selected,
        "spacing": spacing, "count": count}))
}

fn mirror(layout: &Value) -> Result<Value, String> {
    refuse_stated(layout, &["plane", "stitch_tolerance"], &[])?;
    let plane = layout.get("plane");
    let origin = resolved(plane, "origin", "mirror plane")?;
    let normal = resolved(plane, "normal", "mirror plane")?;
    Ok(json!({"kind": "mirror", "plane_origin": xyz(origin), "plane_normal": xyz(normal)}))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use serde_json::{json, Value};

    use super::super::tests::{
        blind, design_only, extrude, feature, feature_id, new_body, sketch_id, square_sketch,
    };
    use super::super::CODE_FEATURE;
    use crate::Report;

    fn lit(value: f64) -> Value {
        json!({"kind": "literal", "value": value})
    }

    fn whole(count: f64) -> Value {
        json!({"kind": "literal", "value": count as u32})
    }

    fn xyz(v: [f64; 3]) -> Value {
        json!({"x": v[0], "y": v[1], "z": v[2]})
    }

    fn construction(resolved: Value) -> Value {
        json!({"inputs": [], "after": [], "resolved_in": {}, "resolved": resolved})
    }

    fn direction(v: [f64; 3]) -> Value {
        construction(xyz(v))
    }

    fn run(spacing: Value) -> Value {
        json!({"spacing": spacing, "increments": []})
    }

    fn pitch(count: f64, pitch: f64) -> Value {
        json!({"kind": "pitch", "value": {"count": whole(count), "pitch": lit(pitch)}})
    }

    fn linear_run(v: [f64; 3], spacing: Value) -> Value {
        json!({"direction": direction(v), "run": run(spacing)})
    }

    fn picks(seeds: &[u32]) -> Value {
        let picks: Vec<Value> = seeds
            .iter()
            .map(|n| json!({"target": {"kind": "feature_result", "value": feature_id(*n)}}))
            .collect();
        json!({"at": {"kind": "input"}, "picks": {"kind": "named", "value": picks}})
    }

    fn pattern(seeds: Value, layout: Value) -> Value {
        json!({"kind": "pattern", "value": {"seeds": seeds, "layout": layout,
            "instances": {"kind": "implicit", "value": []},
            "native_options": {}, "source_settings": {}}})
    }

    fn of_features(seeds: &[u32]) -> Value {
        json!({"kind": "features", "features": picks(seeds)})
    }

    /// A block (feature 1, sketches 1 and 2) and a pattern (feature 2) of `operation`.
    fn history(operation: Value) -> (Vec<Value>, Value) {
        let mut report = Report::default();
        let ir = design_only(
            vec![
                feature(1, "Block", extrude(1, Some(blind(5.0)), new_body())),
                feature(2, "Pattern", operation),
            ],
            vec![square_sketch(1, 1), square_sketch(2, 1)],
            None,
        );
        let _ = super::super::project(&ir, &mut report);
        let wire = crate::ir_wire::to_value(&ir).unwrap();
        let mut rows = wire["model"]["features"].as_array().unwrap().clone();
        rows.sort_by_key(|row| row["ordinal"].as_u64().unwrap());
        let detail = report
            .losses()
            .iter()
            .find(|loss| loss.code.as_deref() == Some(CODE_FEATURE))
            .map_or(Value::Null, |loss| json!(loss.detail));
        (rows, detail)
    }

    /// The pattern row's operation value, or the refusal detail.
    fn project(layout: Value) -> Result<Value, String> {
        project_seeds(of_features(&[1]), layout)
    }

    fn project_seeds(seeds: Value, layout: Value) -> Result<Value, String> {
        let (rows, detail) = history(pattern(seeds, layout));
        let last = rows.last().unwrap();
        match last["definition"]["value"]["kind"].as_str().unwrap() {
            "pattern" => Ok(last["definition"]["value"]["value"].clone()),
            _ => Err(detail.as_str().unwrap().to_owned()),
        }
    }

    fn constructed_run(reference: Value, relation: &str) -> Value {
        json!({"direction": {"inputs": [{"role": {"subject": "whole",
            "relation": {"kind": relation}}, "reference": reference}],
            "after": [], "resolved_in": {}}, "run": run(pitch(3.0, 12.0))})
    }

    fn built(kind: &str, value: Value) -> Value {
        let mut value = construction(value);
        value["kind"] = json!(kind);
        json!({"kind": "built", "value": value})
    }

    fn witnessed(witnesses: Vec<Value>) -> Value {
        let picks: Vec<Value> = witnesses
            .into_iter()
            .map(|mut witness| {
                witness["curves"] = json!([]);
                json!({"target": {"kind": "native"}, "witness": witness})
            })
            .collect();
        json!({"kind": "picks", "value": {"at": {"kind": "input"},
            "picks": {"kind": "named", "value": picks}}})
    }

    fn check_direction(reference: Value, relation: &str) {
        let first = constructed_run(reference, relation);
        let result = project(json!({"kind": "linear", "value": {"first": first}})).unwrap();
        assert_eq!(result["pattern"]["direction"], xyz([0.0, 1.0, 0.0]));
    }

    #[test]
    fn direction_from_edge_witness() {
        check_direction(
            witnessed(vec![json!({"direction": xyz([0.0, 1.0, 0.0])})]),
            "parallel",
        );
    }

    #[test]
    fn direction_from_axis() {
        check_direction(
            built(
                "axis",
                json!({"origin": xyz([0.0; 3]),
            "direction": xyz([0.0, 1.0, 0.0])}),
            ),
            "parallel",
        );
    }

    #[test]
    fn direction_from_face_normal() {
        check_direction(
            witnessed(vec![json!({"surface": {"kind": "plane",
            "origin": xyz([0.0; 3]), "normal": xyz([0.0, 1.0, 0.0]),
            "u_axis": xyz([1.0, 0.0, 0.0])}})]),
            "perpendicular",
        );
    }

    #[test]
    fn direction_from_two_points() {
        check_direction(
            witnessed(vec![
                json!({"point": xyz([2.0, 3.0, 4.0])}),
                json!({"point": xyz([2.0, 8.0, 4.0])}),
            ]),
            "coincident",
        );
    }

    #[test]
    fn direction_from_stated_sketch_line_segment() {
        check_direction(
            built(
                "curve",
                json!({"kind": "segment",
            "start": xyz([2.0, 3.0, 4.0]), "end": xyz([2.0, 8.0, 4.0])}),
            ),
            "parallel",
        );
    }

    #[test]
    fn stated_direction_preserves_reversal_and_cached_results() {
        let mut first = constructed_run(
            built(
                "axis",
                json!({"origin": xyz([0.0; 3]),
            "direction": xyz([0.0, 1.0, 0.0])}),
            ),
            "parallel",
        );
        first["direction"]["inputs"][0]["reversed"] = json!(true);
        let result = project(json!({"kind": "linear", "value": {"first": first.clone()}})).unwrap();
        assert_eq!(result["pattern"]["direction"], xyz([0.0, -1.0, 0.0]));
        first["direction"]["resolved"] = xyz([1.0, 0.0, 0.0]);
        let result = project(json!({"kind": "linear", "value": {"first": first}})).unwrap();
        assert_eq!(result["pattern"]["direction"], xyz([1.0, 0.0, 0.0]));
    }

    #[test]
    fn incomplete_direction_keeps_named_refusal() {
        use super::stated_direction;
        let mut first = constructed_run(
            built(
                "axis",
                json!({"origin": xyz([0.0; 3]),
            "direction": xyz([0.0, 1.0, 0.0])}),
            ),
            "parallel",
        );
        first["direction"]["after"] = json!([{"kind": "reverse"}]);
        assert!(stated_direction(&first["direction"]).is_none());
        first["direction"]["after"] = json!([]);
        first["direction"]["inputs"][0]["reference"] = witnessed(vec![]);
        let reason = project(json!({"kind": "linear", "value": {"first": first}})).unwrap_err();
        assert!(
            reason.contains("it states no resolved direction"),
            "{reason}"
        );
    }

    #[test]
    fn a_two_direction_linear_pattern_becomes_a_linear_row_over_its_seed_feature() {
        let layout = json!({"kind": "linear", "value": {
            "first": linear_run([1.0, 0.0, 0.0], pitch(3.0, 20.0)),
            "second": linear_run([0.0, 1.0, 0.0], pitch(2.0, 15.0))}});
        let (rows, _) = history(pattern(of_features(&[1]), layout));
        let row = rows.last().unwrap();
        assert_eq!(row["dependencies"], json!([feature_id(1)]));
        let value = &row["definition"]["value"]["value"];
        assert_eq!(
            value["seeds"],
            json!([{"kind": "feature", "value": feature_id(1)}])
        );
        assert_eq!(value["pattern"]["kind"], "linear");
        assert_eq!(value["pattern"]["count"], 3);
        assert_eq!(value["pattern"]["spacing"], 20.0);
        assert_eq!(value["pattern"]["direction"], xyz([1.0, 0.0, 0.0]));
        assert_eq!(value["pattern"]["second"]["count"], 2);
        assert_eq!(value["pattern"]["second"]["spacing"], 15.0);
    }

    #[test]
    fn a_second_run_of_one_row_without_a_chosen_direction_places_nothing() {
        let project_with = |count: f64| {
            let mut second = linear_run([0.0, 1.0, 0.0], pitch(count, 15.0));
            second["direction"] = json!({"inputs": [{"reference": {"kind": "picks", "value":
                {"at": {"kind": "input"}, "picks": {"kind": "unread"}}}}],
                "after": [], "resolved_in": {}});
            project(json!({"kind": "linear", "value": {
                "first": linear_run([1.0, 0.0, 0.0], pitch(3.0, 20.0)), "second": second}}))
        };
        let row = project_with(1.0).unwrap();
        assert_eq!(row["pattern"]["count"], 3);
        assert!(row["pattern"].get("second").is_none());
        assert!(project_with(2.0).unwrap_err().contains("direction"));
    }

    #[test]
    fn a_seed_row_keeps_the_parameter_of_its_count_while_its_extent_is_zero() {
        let parameter = |id: &str, value: f64| {
            let (kind, value) = if matches!(id, "rows" | "columns") {
                (
                    json!({"kind": "integer"}),
                    json!({"kind": "integer", "value": value as i64}),
                )
            } else {
                (
                    json!({"kind": "quantity",
                        "value": {"length": 1, "mass": 0, "angle": 0, "time": 0}}),
                    json!({"kind": "number", "value": value}),
                )
            };
            json!({"id": id, "name": id, "kind": kind, "value": value,
                "definition": {"kind": "expression", "value": {"kind": "neutral",
                    "value": {"text": "n", "refs": [], "measures": []}}}})
        };
        let by = |id: &str| json!({"kind": "parameter", "value": id});
        let row = |form: &str, key: &str, extent: f64| {
            let design = json!({"parameters": [parameter("rows", 1.0), parameter("reach", extent),
                parameter("columns", 3.0), parameter("step", 20.0)]});
            let spacing = |count: &str, given: &str| {
                let mut value = json!({"count": by(count)});
                value[key] = by(given);
                json!({"kind": form, "value": value})
            };
            let mut first = linear_run([1.0, 0.0, 0.0], json!({}));
            first["run"]["spacing"] = spacing("columns", "step");
            let mut second = linear_run([0.0, 1.0, 0.0], json!({}));
            second["run"]["spacing"] = spacing("rows", "reach");
            second["direction"] = json!({"inputs": [{"reference": {"kind": "picks", "value":
                {"at": {"kind": "input"}, "picks": {"kind": "unread"}}}}],
                "after": [], "resolved_in": {}});
            super::linear(
                &json!({"first": first, "second": second}),
                Vec::new(),
                &super::Binder::new(&design),
            )
            .unwrap()
        };
        for (form, key, name) in [
            ("pitch", "pitch", "spacing_parameter"),
            ("span", "span", "span_parameter"),
        ] {
            let kept = row(form, key, 0.0);
            assert_eq!(kept["count_parameter"], "columns");
            assert_eq!(kept[name], "step");
            assert_eq!(kept["second"]["count"], 1);
            assert_eq!(kept["second"]["count_parameter"], "rows");
            let [x, y, z] = super::vector(&kept["second"]["direction"]).unwrap();
            assert!(x == 0.0 && y.hypot(z) > 0.5, "not across the first run");
            // Its copies would go somewhere, and the source does not say where.
            assert!(row(form, key, 7.0).get("second").is_none());
        }
    }

    #[test]
    fn spans_and_listed_spacings_become_pitches_and_offsets() {
        let span = json!({"kind": "span", "value": {"count": whole(5.0), "span": lit(40.0)}});
        let layout =
            json!({"kind": "linear", "value": {"first": linear_run([0.0, 0.0, 1.0], span)}});
        let value = project(layout).unwrap();
        assert_eq!(value["pattern"]["count"], 5);
        assert_eq!(value["pattern"]["spacing"], 10.0);
        let pitch_span =
            json!({"kind": "pitch_span", "value": {"pitch": lit(5.0), "span": lit(20.0)}});
        let layout =
            json!({"kind": "linear", "value": {"first": linear_run([1.0, 0.0, 0.0], pitch_span)}});
        assert_eq!(project(layout).unwrap()["pattern"]["count"], 5);
        let list = json!({"kind": "list", "value": [lit(4.0), lit(4.0), lit(6.0)]});
        let layout =
            json!({"kind": "linear", "value": {"first": linear_run([1.0, 0.0, 0.0], list)}});
        let value = project(layout).unwrap();
        assert_eq!(value["pattern"]["kind"], "linear_offsets");
        assert_eq!(value["pattern"]["offsets"], json!([0.0, 4.0, 8.0, 14.0]));
        let bad = json!({"kind": "pitch_span", "value": {"pitch": lit(6.0), "span": lit(20.0)}});
        let layout =
            json!({"kind": "linear", "value": {"first": linear_run([1.0, 0.0, 0.0], bad)}});
        assert!(project(layout)
            .unwrap_err()
            .contains("whole number of spacings"));
    }

    #[test]
    fn a_symmetric_total_run_is_center_aligned_and_other_sides_are_refused() {
        let mut first = linear_run([1.0, 0.0, 0.0], pitch(5.0, 10.0));
        first["run"]["sides"] = json!({"kind": "symmetric", "value": {"count": "total"}});
        let layout = json!({"kind": "linear", "value": {"first": first}});
        assert_eq!(project(layout).unwrap()["pattern"]["symmetric"], true);
        for (sides, reason) in [
            (
                json!({"kind": "symmetric", "value": {"count": "per_side"}}),
                "symmetric",
            ),
            (json!({"kind": "against"}), "against"),
            (
                json!({"kind": "reverse", "value": pitch(2.0, 1.0)}),
                "second arm",
            ),
        ] {
            let mut first = linear_run([1.0, 0.0, 0.0], pitch(5.0, 10.0));
            first["run"]["sides"] = sides;
            let layout = json!({"kind": "linear", "value": {"first": first}});
            assert!(project(layout).unwrap_err().contains(reason));
        }
    }

    #[test]
    fn circular_runs_state_their_angles_or_a_full_turn() {
        let axis =
            construction(json!({"origin": xyz([0.0; 3]), "direction": xyz([0.0, 0.0, 1.0])}));
        let circular = |spacing: Value| json!({"kind": "circular", "value": {"axis": axis, "angular": run(spacing)}});
        let value = project(circular(pitch(4.0, 1.5))).unwrap();
        assert_eq!(value["pattern"]["kind"], "circular_angles");
        assert_eq!(value["pattern"]["angles"], json!([0.0, 1.5, 3.0, 4.5]));
        assert_eq!(value["pattern"]["axis_dir"], xyz([0.0, 0.0, 1.0]));
        let span = json!({"kind": "span", "value": {"count": whole(3.0), "span": lit(1.0)}});
        let value = project(circular(span)).unwrap();
        assert_eq!(value["pattern"]["angles"], json!([0.0, 0.5, 1.0]));
        // Around a full turn no instance falls on another.
        let turn = lit(std::f64::consts::TAU);
        let span = json!({"kind": "span", "value": {"count": whole(4.0), "span": turn}});
        let value = project(circular(span)).unwrap();
        let quarter = std::f64::consts::FRAC_PI_2;
        assert_eq!(
            value["pattern"]["angles"],
            json!([0.0, quarter, 2.0 * quarter, 3.0 * quarter])
        );
        let back = lit(-std::f64::consts::TAU);
        let span = json!({"kind": "span", "value": {"count": whole(4.0), "span": back}});
        let value = project(circular(span)).unwrap();
        assert_eq!(
            value["pattern"]["angles"],
            json!([0.0, -quarter, -2.0 * quarter, -3.0 * quarter])
        );
        let fit = json!({"kind": "fit", "value": {"count": whole(6.0)}});
        let value = project(circular(fit)).unwrap();
        assert_eq!(value["pattern"]["kind"], "circular");
        assert_eq!(value["pattern"]["count"], 6);
        assert_eq!(value["pattern"]["angle"], std::f64::consts::TAU);
        let mut radial = circular(pitch(4.0, 1.5));
        radial["value"]["radial"] = run(pitch(2.0, 5.0));
        assert!(project(radial).unwrap_err().contains("radial"));
        let mut fixed = circular(pitch(4.0, 1.5));
        fixed["value"]["orientation"] = json!({"kind": "fixed"});
        assert!(project(fixed).unwrap_err().contains("orientation"));
    }

    #[test]
    fn a_mirror_states_its_plane_and_a_composite_keeps_its_stages() {
        let plane = construction(
            json!({"origin": xyz([1.0, 2.0, 3.0]), "normal": xyz([1.0, 0.0, 0.0]), "x_axis": xyz([0.0, 1.0, 0.0])}),
        );
        let layout = json!({"kind": "mirror", "value": {"plane": plane}});
        let value = project(layout).unwrap();
        assert_eq!(
            value["pattern"],
            json!({"kind": "mirror", "plane_origin": xyz([1.0, 2.0, 3.0]), "plane_normal": xyz([1.0, 0.0, 0.0])})
        );
        let stages = json!({"kind": "composite", "value": [
            {"kind": "linear", "value": {"first": linear_run([1.0, 0.0, 0.0], pitch(2.0, 5.0))}},
            {"kind": "mirror", "value": {"plane": plane}},
            {"kind": "scale", "value": {"center": {"kind": "centroid"}}}]});
        let value = project(stages).unwrap();
        let kinds: Vec<&str> = value["pattern"]["stages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|stage| stage["pattern"]["kind"].as_str().unwrap())
            .collect();
        assert_eq!(kinds, ["linear", "mirror", "scale"]);
    }

    #[test]
    fn a_path_pattern_names_its_whole_sketch() {
        let path = json!({"at": {"kind": "input"}, "picks": {"kind": "named",
            "value": [{"target": {"kind": "sketch", "value": sketch_id(2)}}]}});
        let layout = json!({"kind": "path", "value": {"path": path, "run": run(pitch(4.0, 12.0))}});
        let value = project(layout).unwrap();
        assert_eq!(
            value["pattern"],
            json!({"kind": "curve_driven", "path": {"kind": "sketch", "value": sketch_id(2)},
                "spacing": 12.0, "count": 4})
        );
        let follow = json!({"kind": "path", "value": {"path": path, "run": run(pitch(4.0, 12.0)),
            "orientation": {"kind": "follow"}}});
        assert!(project(follow).unwrap_err().contains("turn with the path"));
    }

    #[test]
    fn skipped_instances_and_unprojected_layouts_reach_the_mapper_by_name() {
        let layout = json!({"kind": "linear", "value": {
            "first": linear_run([1.0, 0.0, 0.0], pitch(3.0, 20.0))}});
        let mut operation = pattern(of_features(&[1]), layout);
        operation["value"]["instances"] =
            json!({"kind": "implicit", "value": [{"index": [1], "change": {"kind": "skipped"}}]});
        let (rows, _) = history(operation);
        let omitted =
            &rows.last().unwrap()["definition"]["value"]["value"]["pattern"]["omitted_instances"];
        assert_eq!(omitted.as_array().unwrap().len(), 1);
        assert_eq!(
            project(json!({"kind": "scale", "value": {"center": {"kind": "centroid"}}})).unwrap()
                ["pattern"]["kind"],
            "scale"
        );
    }

    #[test]
    fn seeds_the_mapper_cannot_repeat_are_stated_for_it_to_refuse() {
        let layout = json!({"kind": "linear", "value": {
            "first": linear_run([1.0, 0.0, 0.0], pitch(3.0, 20.0))}});
        let bodies =
            json!({"kind": "bodies", "bodies": {"at":{"kind":"input"},"picks":{"kind":"unread"}}});
        let value = project_seeds(bodies, layout.clone()).unwrap();
        assert_eq!(value["seeds"][0]["value"], json!({"kind": "unresolved"}));
        let adjust = json!({"kind": "features", "features": picks(&[1]),
            "method": {"kind": "adjust", "value": {}}});
        assert!(project_seeds(adjust, layout.clone())
            .unwrap_err()
            .contains("adjusting"));
        let identical = json!({"kind": "features", "features": picks(&[1]),
            "method": {"kind": "identical"}});
        assert!(project_seeds(identical, layout.clone()).is_ok());
        let ahead = json!({"kind": "features", "features": picks(&[2])});
        assert!(project_seeds(ahead, layout.clone())
            .unwrap_err()
            .contains("not available"));
        let unknown = json!({"kind": "features", "features": picks(&[9])});
        assert!(project_seeds(unknown, layout)
            .unwrap_err()
            .contains("not part of the history"));
    }
}

#[cfg(test)]
mod resolved_body_tests {
    use super::*;

    #[test]
    fn body_seeds_keep_resolved_bodies() {
        let design = json!({"scopes":[{"definition":"part","roots":["root"]}],
            "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]});
        let plan = Plan::new(&design).unwrap();
        let operand = json!({"kind":"bodies","bodies":{"at":{"kind":"input"},
            "picks":{"kind":"named","value":[{"target":{"kind":"feature_result","value":"test:design:feature#1"},
                "resolved":[{"kind":"body","value":"test:model:body#1"}]}]}}});
        let (rows, dependencies) = seeds(Some(&operand), "consumer", &plan).unwrap();
        assert_eq!(rows[0]["value"]["value"], json!(["test:model:body#1"]));
        assert!(dependencies.is_empty());
    }
}

#[cfg(test)]
mod seed_regressions {
    use super::*;

    #[test]
    fn unread_body_seeds_reach_the_mappers_specific_refusal() {
        let design = json!({"scopes":[{"definition":"part","roots":["root"]}],
            "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]});
        let plan = Plan::new(&design).unwrap();
        let selection =
            json!({"kind":"bodies","bodies":{"at":{"kind":"input"},"picks":{"kind":"unread"}}});
        let (rows, dependencies) = seeds(Some(&selection), "consumer", &plan).unwrap();
        assert_eq!(
            rows,
            json!([{"kind":"bodies","value":{"kind":"unresolved"}}])
        );
        assert!(dependencies.is_empty());
    }
}

#[cfg(test)]
mod generated_seed_tests {
    use super::*;

    #[test]
    fn generated_body_seeds_keep_the_producer_state_and_dependency() {
        let design = json!({"scopes":[{"definition":"part","roots":["root"]}],
            "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]});
        let mut plan = Plan::new(&design).unwrap();
        plan.positions.insert("test:design:feature#maker".into(), 0);
        plan.positions.insert("pattern".into(), 1);
        let mut selection = json!({"at":{"kind":"pinned","value":{"kind":"after","value":{"kind":"feature","value":"test:design:feature#maker"}}},
            "picks":{"kind":"named","value":[{"target":{"kind":"feature_result","value":"test:design:feature#maker"},
                "resolved":[{"kind":"body","value":"test:geometry:body#cube"}]}]}});
        let operand = json!({"kind":"bodies","bodies":selection});
        let (rows, dependencies) = seeds(Some(&operand), "pattern", &plan).unwrap();
        assert_eq!(
            rows,
            json!([{"kind":"bodies","value":{"kind":"generated","value":{
            "bodies":[{"feature":"test:design:feature#maker","local_id":"test:geometry:body#cube"}]}}}])
        );
        assert_eq!(dependencies, vec!["test:design:feature#maker"]);
        selection["picks"]["value"][0]["target"] = json!({"kind":"entity","value":{
            "kind":"generated","value":{"kind":"body","feature":"test:design:feature#maker","index":0}
        }});
        assert_eq!(
            generated_seeds(&selection, "pattern", &plan).unwrap().0,
            rows[0]["value"]
        );
        selection["picks"]["value"][0]["target"] =
            json!({"kind":"feature_result","value":"test:design:feature#maker"});
        plan.positions.insert("test:design:feature#maker".into(), 2);
        assert_eq!(
            generated_seeds(&selection, "pattern", &plan).unwrap_err(),
            "its seed test:design:feature#maker is not available before this feature"
        );
        plan.positions.insert("test:design:feature#maker".into(), 0);
        selection["picks"]["value"][0]["target"]["value"] = json!("test:design:feature#other");
        assert_eq!(
            generated_seeds(&selection, "pattern", &plan).unwrap_err(),
            "its generated body does not name its anchored producer"
        );
    }
}

#[cfg(test)]
mod native_reason_tests {
    use super::*;

    #[test]
    fn native_spacing_still_stops() {
        let design = json!({});
        let binder = Binder::new(&design);
        for label in ["synthetic_spacing", "bad/label"] {
            let value = json!({"spacing":{"kind":"native","value":label}});
            let reason = run(&value, &binder, "linear").err().unwrap();
            assert_eq!(
                reason,
                super::super::json::kind_reason("its spacing is not established", Some(label))
            );
        }
    }
}
