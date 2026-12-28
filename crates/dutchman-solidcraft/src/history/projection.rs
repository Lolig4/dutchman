//! Sketch curves the source projected from a face of the model, written as SolidCraft's own
//! projection of that face, which follows it when the design changes.
//!
//! The source records one face projection per face, with the sketch entities it made. The curves
//! stay the ones written from the source's own geometry, with their constraints. Added are
//! links, as construction curves of their own: SolidCraft's projections of whole faces, on a
//! replay. The points of the drawn reference curves are tied to the points of those curves, so
//! the drawn curves follow the faces.
//!
//! The faces are those parallel to the sketch plane, the nearest first, until their edges run
//! along all of every projected curve; one curve may take edges of several of them. No side is
//! left to follow only its neighbors: that would skew the outline where an edit moves or cuts
//! one of them. A corner is tied only where SolidCraft can find the linked curves ending there
//! again after an edit: it names the edge exactly, or states the faces across it. Nothing is
//! linked unless the sketch then solves, is as free as with the curves fixed, and every step
//! that uses it gives the same bodies.
//!
//! Outlines with projected circles, and faces of whose edges SolidCraft names none, since it joins
//! edges of one line or circle into one curve, are not linked. That would take a projection of
//! each edge by itself, and SolidCraft fails a sketch, with all that is built from it, once one
//! edge projected into it is gone: an edit that removes one small edge would cost the whole
//! outline.
//!
//! The source also projects faces that stand on the sketch plane. All of such a face falls on one
//! line, where SolidCraft's projection of it keeps no corner. If nothing in the sketch refers to
//! its curves they stay fixed. Else their ends are tied to projections of the corners of the one
//! face that has corners at all of them ([`edgewise`]).
//!
//! The source also projects curves of earlier sketches, and says so. Such a curve is linked to the one
//! curve of an earlier sketch that lies exactly over or under it ([`traced`]); where there is none
//! or several, nothing is linked.
//!
//! The source may have two lines where SolidCraft has one edge; the point between them then lies on
//! that edge, free to slide. And it may have the corner where an arc runs smoothly into a line a
//! little off SolidCraft's; it is tied to that where neither curve leaves its place by it.
//!
//! The source's solver never moves a projected curve. So where one can't be linked it is written
//! fixed, on the same proof; a link must then leave the sketch exactly as free as fixing does.

use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::TAU;

use cadmpeg_ir::CadIr;
use serde_json::{json, Value};

pub(super) mod loosen;
pub(super) mod outline;
pub(super) mod support;

use super::crosslink::Unlinked;
use super::History;

/// How close (mm) an edge must run to a projected curve.
const NEAR: f64 = 1e-5;

/// Sine of the angle within which a face's normal is along the sketch's.
const PARALLEL: f64 = 1e-6;

/// Relative volume difference of a step's bodies that counts as unchanged.
const SAME_VOLUME: f64 = 1e-6;

/// A written sketch that holds curves the source projected.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Pending {
    /// The written sketch feature.
    pub sketch: u64,
    /// Its projected curves, by their written ids, one group per projected face.
    pub faces: Vec<Vec<String>>,
    /// Projected source entities that became no single curve.
    pub missing: usize,
    /// Every written curve that projected entities became.
    pub curves: Vec<String>,
    /// Every written point that projected entities became.
    pub points: Vec<String>,
    /// The curves and points written fixed for want of a link.
    pub held: Vec<String>,
    /// The written curves of the projection of the face the source says the sketch lies on.
    pub support: Vec<String>,
    /// The written curves the source says were projected from curves of other sketches.
    pub traced: Vec<String>,
}

/// The sketch entities of one projection onto a sketch plane, by their ids.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Projection {
    pub entities: BTreeSet<String>,
    /// Whether it is of the face the sketch lies on.
    pub of_support: bool,
    /// Whether it is of a curve of another sketch.
    pub of_sketch: bool,
}

const SINGLE_EDGES: &str =
    "SolidCraft would refuse the sketch once one of its projected edges is gone";

pub(super) const NOWHERE: &str =
    "no faces parallel to it have edges along all of its projected curves";

/// Each projection onto a sketch plane (Fusion's
/// derivation records, one per projected face). A source that only includes or intersects
/// geometry is not one.
pub(crate) fn projections(ir: &CadIr) -> Vec<Projection> {
    let Some(space) = ir.native.namespace_any("f3d") else {
        return Vec::new();
    };
    let rows: Vec<Value> = space
        .arenas()
        .iter()
        .filter(|(name, _)| name.as_str() == "sketch_derivations")
        .flat_map(|(_, records)| records.iter())
        .filter_map(|record| serde_json::to_value(record).ok())
        .collect();
    let entities: BTreeMap<&str, &str> = ir
        .design
        .sketch_entities
        .iter()
        .filter_map(|e| Some((e.native_ref.as_ref()?.as_str(), e.id.as_str())))
        .collect();
    grouped(&rows, &entities)
}

/// The entities of each projecting record of `rows`; `entities` names them by native record.
fn grouped(rows: &[Value], entities: &BTreeMap<&str, &str>) -> Vec<Projection> {
    rows.iter()
        .filter(|row| {
            row.get("projected").and_then(Value::as_bool) == Some(true)
                && matches!(row.get("kind").and_then(Value::as_u64), Some(1 | 3))
        })
        .filter_map(|row| {
            let refs = row.get("result_refs")?.as_array()?;
            Some(Projection {
                entities: refs
                    .iter()
                    .filter_map(|r| entities.get(r.as_str()?).map(|id| (*id).to_owned()))
                    .collect(),
                of_support: row.get("projects_support").and_then(Value::as_bool) == Some(true),
                of_sketch: row.pointer("/provenance/reason").and_then(Value::as_str)
                    == Some("sketch_entity"),
            })
        })
        .collect()
}

/// The commands that show the sketch `id` and the faces and edges of the bodies after it.
pub(crate) type Runner<'a> =
    dyn FnMut(&History, &[u64], &[Value]) -> Result<Vec<Value>, String> + 'a;

/// A pending sketch on its way to being linked.
struct Job {
    /// The sketch's place among the history's features.
    at: usize,
    pending: Pending,
    /// The sketch and the features that use it.
    steps: Vec<u64>,
    /// The sketch as drawn, and with its projected geometry fixed.
    drawn: Value,
    fixed: Value,
    /// The sketch and its consumers as drawn, and how free the fixed sketch is.
    before: Observed,
    held_dof: Option<u64>,
    /// The constraints its link added.
    ties: Ties,
    /// Why it is not linked.
    why: Option<String>,
}

/// Links the projected curves of every pending sketch that can be linked without changing any
/// step, and says which sketches stay fixed. `run` runs a script on the history up to the last
/// of the given features.
///
/// All sketches are tried together, in one replay each as drawn, fixed and linked. Those that
/// fail are tried again one by one, on top of the ones kept.
pub(crate) fn link(history: &mut History, run: &mut Runner<'_>) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for pending in std::mem::take(&mut history.projections) {
        let feature = history
            .features
            .iter()
            .enumerate()
            .find(|(_, f)| f.get("id").and_then(Value::as_u64) == Some(pending.sketch));
        if let Some((at, feature)) = feature {
            let steps = std::iter::once(pending.sketch)
                .chain(consumers(history, pending.sketch))
                .collect::<Vec<u64>>();
            found.push((at, feature.clone(), pending, steps));
        }
    }
    let mut kept = Vec::new();
    let all: Vec<&[u64]> = found
        .iter()
        .map(|(_, _, _, steps)| steps.as_slice())
        .collect();
    let drawn = observe_all(history, &all, run);
    let mut jobs = Vec::new();
    for ((at, drawn_feature, pending, steps), before) in found.into_iter().zip(drawn) {
        // One sketch's trouble must not take the others with it.
        match before.or_else(|_| observe(history, &steps, run)) {
            Ok(before) => jobs.push(Job {
                at,
                pending,
                steps,
                fixed: drawn_feature.clone(),
                drawn: drawn_feature,
                before,
                held_dof: None,
                ties: Ties::default(),
                why: None,
            }),
            Err(why) => kept.push((at, why)),
        }
    }
    let again = hold_all(history, &mut jobs, run);
    let mut again_linked = link_all(history, &mut jobs, &again, run);
    again_linked.extend(again);
    again_linked.sort_unstable();
    for &k in &again_linked {
        if let Some(job) = jobs.get_mut(k) {
            keep_sketch(history, job, run);
        }
    }
    if !again_linked.is_empty() {
        confirm(history, &mut jobs, run);
    }
    for job in jobs {
        let Some(why) = job.why else {
            continue;
        };
        // Another part's steps may build the source.
        if why.contains(NOWHERE) {
            let name = history
                .features
                .get(job.at)
                .and_then(|f| f.get("name")?.as_str());
            history.unlinked.push(Unlinked {
                name: name.unwrap_or_default().to_owned(),
                pending: job.pending,
                why,
            });
        } else {
            kept.push((job.at, why));
        }
    }
    kept.sort_by_key(|(at, _)| *at);
    kept.into_iter()
        .map(|(at, why)| {
            let name = history
                .features
                .get(at)
                .and_then(|f| f.get("name")?.as_str());
            (name.unwrap_or_default().to_owned(), why)
        })
        .collect()
}

fn put(history: &mut History, at: usize, feature: &Value) {
    if let Some(place) = history.features.get_mut(at) {
        *place = feature.clone();
    }
}

fn stays_free(why: &str) -> String {
    format!("its reference curves stay free to move: {why}")
}

fn stays_fixed(why: &str) -> String {
    format!("its reference curves are written fixed: {why}")
}

/// Fixes every sketch's projected geometry and keeps that where it changes nothing; gives the
/// sketches to try one by one.
fn hold_all(history: &mut History, jobs: &mut [Job], run: &mut Runner<'_>) -> Vec<usize> {
    for job in jobs.iter_mut() {
        match history.features.get_mut(job.at) {
            Some(feature) => {
                if let Err(why) = hold(feature, &mut job.pending) {
                    job.why = Some(why);
                    put(history, job.at, &job.drawn);
                }
            }
            None => job.why = Some("the written sketch is malformed".to_owned()),
        }
    }
    let tried: Vec<usize> = (0..jobs.len())
        .filter(|&k| jobs.get(k).is_some_and(|job| job.why.is_none()))
        .collect();
    let steps: Vec<&[u64]> = tried
        .iter()
        .filter_map(|&k| jobs.get(k).map(|job| job.steps.as_slice()))
        .collect();
    let seen = observe_all(history, &steps, run);
    let mut again = Vec::new();
    for (k, held) in tried.into_iter().zip(seen) {
        let Some(job) = jobs.get_mut(k) else {
            continue;
        };
        match held.and_then(|held| unchanged(&job.before, &held).map(|()| held)) {
            Ok(held) => {
                job.held_dof = held.dof;
                if let Some(feature) = history.features.get(job.at) {
                    job.fixed = feature.clone();
                }
            }
            Err(_) => {
                put(history, job.at, &job.drawn);
                again.push(k);
            }
        }
    }
    again
}

/// Links every held sketch and keeps the links that prove out together; gives the sketches
/// to try one by one. Those without a link stay fixed.
fn link_all(
    history: &mut History,
    jobs: &mut [Job],
    skip: &[usize],
    run: &mut Runner<'_>,
) -> Vec<usize> {
    let tried: Vec<usize> = (0..jobs.len())
        .filter(|&k| !skip.contains(&k) && jobs.get(k).is_some_and(|job| job.why.is_none()))
        .collect();
    // Every link is made on the sketches as drawn.
    for &k in &tried {
        if let Some(job) = jobs.get(k) {
            put(history, job.at, &job.drawn);
        }
    }
    let mut made = Vec::new();
    for &k in &tried {
        let Some(job) = jobs.get_mut(k) else {
            continue;
        };
        let linked = make_link(history, job.at, &job.pending, run);
        match linked {
            Ok(ties) => {
                job.ties = ties;
                made.push((k, history.features.get(job.at).cloned()));
            }
            Err(why) => job.why = Some(stays_fixed(&why)),
        }
        put(history, job.at, &job.drawn);
    }
    for &k in &tried {
        if let Some(job) = jobs.get(k) {
            put(history, job.at, &job.fixed);
        }
    }
    for (k, linked) in &made {
        if let (Some(job), Some(linked)) = (jobs.get(*k), linked) {
            put(history, job.at, linked);
        }
    }
    let steps: Vec<&[u64]> = made
        .iter()
        .filter_map(|(k, _)| jobs.get(*k).map(|job| job.steps.as_slice()))
        .collect();
    let seen = observe_all(history, &steps, run);
    let mut again = Vec::new();
    for (&(k, _), after) in made.iter().zip(seen) {
        let Some(job) = jobs.get(k) else {
            continue;
        };
        if after.and_then(|after| proves(job, after)).is_err() {
            put(history, job.at, &job.fixed);
            again.push(k);
        }
    }
    again
}

/// Whether the linked sketch of `job`, seen as `after`, leaves every step as it was and is as
/// free as the fixed one.
fn proves(job: &Job, mut after: Observed) -> Result<(), String> {
    after.constraints = after.constraints.saturating_sub(job.ties.count);
    unchanged(&job.before, &after)?;
    if after.dof == job.held_dof.map(|dof| dof + job.ties.sliding) {
        Ok(())
    } else {
        Err("the link holds other things than the reference curves".to_owned())
    }
}

/// Holds and links one sketch, on top of what the history holds now.
fn keep_sketch(history: &mut History, job: &mut Job, run: &mut Runner<'_>) {
    put(history, job.at, &job.drawn);
    let held = history
        .features
        .get_mut(job.at)
        .ok_or_else(|| "the written sketch is malformed".to_owned())
        .and_then(|feature| hold(feature, &mut job.pending))
        .and_then(|()| observe(history, &job.steps, run))
        .and_then(|held| unchanged(&job.before, &held).map(|()| held));
    match held {
        Ok(held) => {
            job.held_dof = held.dof;
            if let Some(feature) = history.features.get(job.at) {
                job.fixed = feature.clone();
            }
        }
        Err(why) => {
            put(history, job.at, &job.drawn);
            job.why = Some(stays_free(&why));
            return;
        }
    }
    put(history, job.at, &job.drawn);
    if let Err(why) = link_sketch(history, job, run) {
        put(history, job.at, &job.fixed);
        job.why = Some(stays_fixed(&why));
    }
}

/// After sketches were tried one by one, sees the links kept before them once more, and takes
/// back any that no longer prove out.
fn confirm(history: &mut History, jobs: &mut [Job], run: &mut Runner<'_>) {
    let linked: Vec<usize> = (0..jobs.len())
        .filter(|&k| jobs.get(k).is_some_and(|job| job.why.is_none()))
        .collect();
    let steps: Vec<&[u64]> = linked
        .iter()
        .filter_map(|&k| jobs.get(k).map(|job| job.steps.as_slice()))
        .collect();
    let seen = observe_all(history, &steps, run);
    for (k, after) in linked.into_iter().zip(seen) {
        let Some(job) = jobs.get_mut(k) else {
            continue;
        };
        if let Err(why) = after.and_then(|after| proves(job, after)) {
            put(history, job.at, &job.fixed);
            job.why = Some(stays_fixed(&why));
        }
    }
}

/// The features that take their profile or path from the sketch.
fn consumers(history: &History, sketch: u64) -> Vec<u64> {
    fn uses(value: &Value, sketch: u64) -> bool {
        match value {
            Value::Object(fields) => fields.iter().any(|(key, value)| {
                (matches!(key.as_str(), "sketch" | "path_sketch") && value.as_u64() == Some(sketch))
                    || uses(value, sketch)
            }),
            Value::Array(rows) => rows.iter().any(|row| uses(row, sketch)),
            _ => false,
        }
    }
    history
        .features
        .iter()
        .filter(|f| f.get("id").and_then(Value::as_u64) != Some(sketch))
        .filter(|f| uses(f, sketch))
        .filter_map(|f| f.get("id").and_then(Value::as_u64))
        .collect()
}

/// Fixes the curves and points that projected entities became.
fn hold(feature: &mut Value, pending: &mut Pending) -> Result<(), String> {
    const BAD: &str = "the written sketch is malformed";
    let sketch = feature.get_mut("sketch").ok_or(BAD)?;
    let named = |row: &Value, names: &[String]| {
        let id = row.get("id").and_then(Value::as_str);
        id.is_some_and(|id| names.iter().any(|name| name == id))
    };
    let mut ends = BTreeSet::new();
    for row in sketch
        .get_mut("curves")
        .and_then(Value::as_array_mut)
        .ok_or(BAD)?
    {
        if named(row, &pending.curves) {
            newly_fixed(row, &mut pending.held);
            ends.extend(["a", "b", "c"].iter().filter_map(|k| row.get(*k)?.as_u64()));
            let row = row.as_object_mut().ok_or(BAD)?;
            row.insert("fixed".to_owned(), json!(true));
        }
    }
    for (index, row) in sketch
        .get_mut("points")
        .and_then(Value::as_array_mut)
        .ok_or(BAD)?
        .iter_mut()
        .enumerate()
    {
        if ends.contains(&(index as u64)) || named(row, &pending.points) {
            newly_fixed(row, &mut pending.held);
            let row = row.as_object_mut().ok_or(BAD)?;
            row.insert("fixed".to_owned(), json!(true));
        }
    }
    Ok(())
}

fn newly_fixed(row: &Value, held: &mut Vec<String>) {
    let id = row.get("id").and_then(Value::as_str);
    if let (Some(id), None | Some(false)) = (id, row.get("fixed").and_then(Value::as_bool)) {
        if !held.iter().any(|h| h == id) {
            held.push(id.to_owned());
        }
    }
}

/// Frees what was written fixed in the pending sketches, to try their links again.
pub(super) fn release(history: &mut History) {
    for pending in &mut history.projections {
        let held = std::mem::take(&mut pending.held);
        let sketch = history
            .features
            .iter_mut()
            .find(|f| f.get("id").and_then(Value::as_u64) == Some(pending.sketch))
            .and_then(|f| f.get_mut("sketch"));
        let Some(sketch) = sketch else {
            continue;
        };
        for key in ["curves", "points"] {
            let rows = sketch.get_mut(key).and_then(Value::as_array_mut);
            for row in rows.into_iter().flatten() {
                let id = row.get("id").and_then(Value::as_str);
                if id.is_some_and(|id| held.iter().any(|h| h == id)) {
                    if let Some(row) = row.as_object_mut() {
                        row.insert("fixed".to_owned(), json!(false));
                    }
                }
            }
        }
    }
}

/// Links one sketch and keeps the link if it proves out.
fn link_sketch(history: &mut History, job: &mut Job, run: &mut Runner<'_>) -> Result<(), String> {
    job.ties = make_link(history, job.at, &job.pending, run)?;
    observe(history, &job.steps, run).and_then(|after| proves(job, after))
}

/// Whether the pending sketches of `history` have the faces their curves were projected from, or
/// why one has not.
pub(super) fn sourced(history: &History, run: &mut Runner<'_>) -> Result<(), String> {
    for pending in &history.projections {
        let drawn = history
            .features
            .iter()
            .find(|f| f.get("id").and_then(Value::as_u64) == Some(pending.sketch))
            .ok_or("it is not in the design")?;
        let (survey, faces, _) = sources(history, pending, drawn, run)?;
        covering(&survey, &faces)?;
    }
    Ok(())
}

/// What the sketch `drawn` shows, the faces parallel to it along its projected curves, and what
/// was projected from upright ones.
fn sources(
    history: &History,
    pending: &Pending,
    drawn: &Value,
    run: &mut Runner<'_>,
) -> Result<(Survey, Vec<Face>, Edgewise), String> {
    let mut rows = drawn
        .pointer("/sketch/curves")
        .and_then(Value::as_array)
        .into_iter()
        .flatten();
    let has_circle = rows.any(|row| {
        row.get("type").and_then(Value::as_str) == Some("circle")
            && row
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| pending.curves.iter().any(|curve| curve == id))
    });
    if has_circle {
        return Err(SINGLE_EDGES.to_owned());
    }
    let mut survey = survey(history, pending, run)?;
    trace(history, pending, &mut survey, run)?;
    if survey.curves.is_empty() && !survey.traced.is_empty() {
        return Ok((survey, Vec::new(), Edgewise::default()));
    }
    let mut faces = faces_along(&survey, &pending.faces)?;
    let mut beside = Edgewise::default();
    let mut upright = Ok(());
    if covering(&survey, &faces).is_err_and(|why| why.contains(NOWHERE)) {
        match edgewise(&mut survey, &faces, pending, drawn) {
            Ok(found) => beside = found,
            Err(why) => upright = Err(why),
        }
        if !beside.curves.is_empty() {
            faces = if survey.curves.is_empty() {
                Vec::new()
            } else {
                faces_along(&survey, &pending.faces)?
            };
        }
    }
    if !survey.curves.is_empty()
        && covering(&survey, &faces).is_err_and(|why| why.contains(NOWHERE))
    {
        let along = |i: usize| {
            let spans = faces.iter().flat_map(|face| &face.spans);
            spans.filter(|s| s.0 == i).map(|s| s.1).collect()
        };
        let loose = survey
            .curves
            .iter()
            .enumerate()
            .filter(|(i, curve)| !whole(curve, along(*i)))
            .map(|(_, curve)| curve.id.clone())
            .collect();
        survey.loose = loose;
        faces = faces_along(&survey, &pending.faces)?;
        if covering(&survey, &faces).is_err() {
            upright?;
        }
    }
    Ok((survey, faces, beside))
}

/// Takes the curves projected from other sketches out of `shown.curves` and finds their sources.
fn trace(
    history: &History,
    pending: &Pending,
    shown: &mut Survey,
    run: &mut Runner<'_>,
) -> Result<(), String> {
    if pending.traced.is_empty() {
        return Ok(());
    }
    let earlier: Vec<u64> = history
        .features
        .iter()
        .take_while(|f| f.get("id").and_then(Value::as_u64) != Some(pending.sketch))
        .filter(|f| f.get("type").and_then(Value::as_str) == Some("sketch"))
        .filter(|f| f.get("suppressed").and_then(Value::as_bool) != Some(true))
        .filter_map(|f| f.get("id").and_then(Value::as_u64))
        .collect();
    let script: Vec<Value> = std::iter::once(roll(pending.sketch))
        .chain(earlier.iter().map(|&id| inspect_sketch(id)))
        .collect();
    let seen = run(history, &[pending.sketch], &script)?;
    let sketches: Vec<(u64, &Value)> = earlier.into_iter().zip(seen.iter().skip(1)).collect();
    let (own, rest) = std::mem::take(&mut shown.curves)
        .into_iter()
        .partition(|curve: &Curve| pending.traced.contains(&curve.id));
    shown.curves = rest;
    let own: Vec<Curve> = own;
    for drawn in own {
        let source = traced(&shown.sketch, &drawn, &sketches)?;
        shown.traced.push(Traced { drawn, source });
    }
    Ok(())
}

/// The one curve of `sketches` that, projected onto the plane of `sketch`, is the curve `drawn`: its
/// sketch and its id. A curve that is itself a link counts only where no other one fits.
fn traced(
    sketch: &Value,
    drawn: &Curve,
    sketches: &[(u64, &Value)],
) -> Result<(u64, String), String> {
    let frame = Frame::of(sketch)?;
    let onto = |p: Point| {
        let off = dot(minus(p, drawn.ends[0]), frame.normal);
        moved(p, -off, frame.normal)
    };
    let mut found: Vec<(bool, u64, String)> = Vec::new();
    for &(id, other) in sketches {
        let at = positions(other);
        let Ok(plane) = Frame::of(other) else {
            continue;
        };
        for row in other
            .get("curves")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(source) = curve(row, &at, Some(plane)) else {
                continue;
            };
            let ends = source.ends.map(onto);
            let round = source.round.and_then(|round| {
                let (sin, cos) = (round.from + round.sweep / 2.0).sin_cos();
                let mid = moved(round.center, round.radius * cos, plane.x);
                let mid = moved(mid, round.radius * sin, plane.y);
                frame.round_through(ends, onto(mid), Some(round.radius * round.sweep))
            });
            if source.round.is_some() != round.is_some() {
                continue;
            }
            let projected = Curve {
                id: String::new(),
                ends,
                points: Vec::new(),
                round,
            };
            let fits = span(drawn, &projected).is_some_and(|along| whole(drawn, vec![along]));
            if fits {
                let linked = row.get("link").is_some_and(|link| !link.is_null());
                found.push((linked, id, source.id));
            }
        }
    }
    let own = found.iter().filter(|(linked, ..)| !linked).count();
    if own > 0 {
        found.retain(|(linked, ..)| !linked);
    }
    match found.as_slice() {
        [(_, id, name)] => Ok((*id, name.clone())),
        [] => Err(format!(
            "no curve of an earlier sketch lies along its projected curve {}",
            drawn.id
        )),
        _ => Err(format!(
            "several curves of earlier sketches lie along its projected curve {}",
            drawn.id
        )),
    }
}

impl Survey {
    /// The stretch of the projected curve `curve` that `edge` runs along.
    ///
    /// The source can split an edge SolidCraft has in one piece, and it can put the corner where
    /// an arc runs smoothly into a line a little further along, since both are next to each
    /// other there. So an edge may reach past the ends of a loose curve.
    fn span(&self, curve: &Curve, edge: &Curve) -> Option<[f64; 2]> {
        let exact = span(curve, edge);
        if exact.is_some() || !self.loose.contains(&curve.id) {
            return exact;
        }
        let length = curve.length();
        let (low, high) = match (&curve.round, &edge.round) {
            (None, None) if length > NEAR && edge.length() > NEAR => {
                let toward = minus(curve.ends[1], curve.ends[0]).map(|v| v / length);
                let along = edge.ends.map(|end| dot(minus(end, curve.ends[0]), toward));
                let (low, high) = (along[0].min(along[1]), along[0].max(along[1]));
                (low.max(0.0), high.min(length))
            }
            (Some(own), Some(other))
                if distance(own.center, other.center) <= NEAR
                    && (own.radius - other.radius).abs() <= NEAR =>
            {
                let mut low = (other.from - own.from).rem_euclid(TAU);
                // It starts before the curve does.
                if low + other.sweep > TAU {
                    low -= TAU;
                }
                let high = low + other.sweep;
                (low.max(0.0) * own.radius, (high * own.radius).min(length))
            }
            _ => return None,
        };
        let beside = |s: f64| self.at(curve, s).is_some_and(|p| off(edge, p) <= NEAR);
        (high - low > NEAR && beside(low) && beside(high)).then_some([low, high])
    }

    /// The place `along` the curve from its start.
    fn at(&self, curve: &Curve, along: f64) -> Option<Point> {
        let Some(round) = curve.round else {
            let part = along / curve.length();
            return Some(moved(
                curve.ends[0],
                part,
                minus(curve.ends[1], curve.ends[0]),
            ));
        };
        let frame = Frame::of(&self.sketch).ok()?;
        let (sin, cos) = (round.from + along / round.radius).sin_cos();
        let out = moved(round.center, round.radius * cos, frame.x);
        Some(moved(out, round.radius * sin, frame.y))
    }

    /// Whether `spans` take all of `curve`. Next to a loose curve's end, where it runs smoothly
    /// into the next curve, they may leave a part that is along that curve just as well.
    fn whole(&self, curve: &Curve, spans: Vec<[f64; 2]>) -> bool {
        if whole(curve, spans.clone()) {
            return true;
        }
        if !self.loose.contains(&curve.id) || spans.is_empty() {
            return false;
        }
        let low = spans.iter().map(|s| s[0]).fold(f64::INFINITY, f64::min);
        let high = spans.iter().map(|s| s[1]).fold(0.0, f64::max);
        let length = curve.length();
        covered(spans) >= high - low - NEAR
            && (low <= NEAR || self.is_smooth(curve, 0, self.at(curve, low)))
            && (high >= length - NEAR || self.is_smooth(curve, 1, self.at(curve, high)))
    }

    /// Whether `curve` runs smoothly into another one at its end `end`, so that `reach`, a place
    /// on `curve`, is along the other one too.
    fn is_smooth(&self, curve: &Curve, end: usize, reach: Option<Point>) -> bool {
        let (Some(name), Some(reach)) = (curve.points.get(end), reach) else {
            return false;
        };
        self.curves.iter().any(|other| {
            other.id != curve.id
                && other.points.iter().take(2).any(|p| p == name)
                && (other.round.is_some() || curve.round.is_some())
                && off(other, reach) <= NEAR
        })
    }
}

/// How far `p` is from the line or circle that `curve` is a part of.
fn off(curve: &Curve, p: Point) -> f64 {
    match &curve.round {
        Some(round) => (distance(round.center, p) - round.radius).abs(),
        None => {
            let toward = minus(curve.ends[1], curve.ends[0]);
            distance(cross(minus(p, curve.ends[0]), toward), [0.0; 3])
                / distance(toward, [0.0; 3]).max(NEAR)
        }
    }
}

/// Writes the links of the sketch at `at`, whole faces, and gives the number of ties.
fn make_link(
    history: &mut History,
    at: usize,
    pending: &Pending,
    run: &mut Runner<'_>,
) -> Result<Ties, String> {
    let drawn = history.features.get(at).cloned().ok_or(OTHER)?;
    let (survey, mut faces, beside) = sources(history, pending, &drawn, run)?;
    // The sides SolidCraft could not find again on the faces tried so far.
    let mut unfound = BTreeSet::new();
    for _ in 0..TRIES {
        let chosen =
            covering(&survey, &faces).map_err(|why| unnamed_sides(&unfound).unwrap_or(why))?;
        let picked: Vec<Picked> = chosen
            .iter()
            .filter_map(|k| faces.get(*k))
            .map(|face| Picked {
                body: face.body.clone(),
                at: face.point.clone(),
            })
            .collect();
        let lost = match link_faces(history, at, &survey, &beside, &picked, run)? {
            Linked::All(ties) => return Ok(ties),
            Linked::Lost(lost) => lost,
        };
        put(history, at, &drawn);
        // Take those stretches from their faces and see whether other faces have them.
        let mut less = false;
        for (k, edge) in lost {
            let Some(face) = chosen.get(k).and_then(|&k| faces.get_mut(k)) else {
                continue;
            };
            face.spans.retain(|&(i, stretch)| {
                let Some(curve) = survey.curves.get(i) else {
                    return false;
                };
                let same = survey.span(curve, &edge).is_some_and(|s| {
                    (s[0] - stretch[0]).abs() <= NEAR && (s[1] - stretch[1]).abs() <= NEAR
                });
                if same {
                    unfound.insert(curve.id.clone());
                    less = true;
                }
                !same
            });
        }
        if !less {
            break;
        }
    }
    Err(unnamed_sides(&unfound).unwrap_or_else(|| UNNAMED.to_owned()))
}

/// How often other faces are tried for sides SolidCraft cannot find again.
const TRIES: usize = 4;

fn unnamed_sides(sides: &BTreeSet<String>) -> Option<String> {
    let sides: Vec<&str> = sides.iter().map(String::as_str).collect();
    (!sides.is_empty()).then(|| format!("{UNNAMED} (along {})", sides.join(", ")))
}

/// The constraints a link added, and how many of the points tied can still slide along a line
/// both their curves lie on.
#[derive(Clone, Copy, Default)]
struct Ties {
    count: usize,
    sliding: u64,
}

enum Linked {
    All(Ties),
    /// Not every side is along a curve SolidCraft can find again: those it can't, each with its
    /// face's place among the linked ones.
    Lost(Vec<(usize, Curve)>),
}

/// A face to project.
struct Picked {
    body: String,
    /// A point on it.
    at: Value,
}

/// A sketch as SolidCraft shows it, and the bodies it can project from.
struct Survey {
    id: u64,
    /// The projected curves as drawn, and the points projected by themselves.
    curves: Vec<Curve>,
    points: Vec<String>,
    /// The projected curves of other sketches, which are not among `curves`.
    traced: Vec<Traced>,
    /// The curves that no edges run along exactly, corner to corner ([`Survey::span`]).
    loose: BTreeSet<String>,
    sketch: Value,
    bodies: Vec<String>,
    topology: Vec<Value>,
}

/// A drawn curve projected from the curve `source` of another sketch, by sketch and id.
struct Traced {
    drawn: Curve,
    source: (u64, String),
}

fn survey(history: &History, pending: &Pending, run: &mut Runner<'_>) -> Result<Survey, String> {
    if pending.missing > 0 || pending.faces.is_empty() {
        return Err("not all of its projected curves are written as curves".to_owned());
    }
    let mut survey = surveys(history, &[pending.sketch], run)?
        .pop()
        .ok_or("SolidCraft gave no sketch")?;
    survey.curves = written_curves(&survey.sketch, &pending.curves)?;
    survey.points.clone_from(&pending.points);
    Ok(survey)
}

/// The sketches `ids` and the bodies before each, with no projected curves yet.
fn surveys(history: &History, ids: &[u64], run: &mut Runner<'_>) -> Result<Vec<Survey>, String> {
    let script: Vec<Value> = ids
        .iter()
        .flat_map(|&id| [roll(id), inspect_sketch(id), inspect(false)])
        .collect();
    let shown = run(history, ids, &script)?;
    let mut out = Vec::new();
    let mut script = Vec::new();
    for (&id, shown) in ids.iter().zip(shown.chunks(3)) {
        let bodies: Vec<String> = shown
            .get(2)
            .and_then(|v| v.get("bodies"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|b| b.get("name")?.as_str().map(str::to_owned))
            .collect();
        script.push(roll(id));
        for body in &bodies {
            script.push(json!({"command": "model.edges", "params": {"body": body}}));
            script.push(json!({"command": "model.faces", "params": {"body": body}}));
        }
        out.push(Survey {
            id,
            curves: Vec::new(),
            points: Vec::new(),
            traced: Vec::new(),
            loose: BTreeSet::new(),
            sketch: shown.get(1).ok_or("SolidCraft gave no sketch")?.clone(),
            bodies,
            topology: Vec::new(),
        });
    }
    let mut topology = run(history, ids, &script)?.into_iter();
    for survey in &mut out {
        survey.topology = topology
            .by_ref()
            .take(2 * survey.bodies.len() + 1)
            .collect();
    }
    Ok(out)
}

/// SolidCraft's projection onto the sketch of the faces `picked`, one link each.
///
/// The corners `corners` follow the faces, and the sketch curves `traced` those.
fn project(
    history: &History,
    id: u64,
    picked: &[Picked],
    corners: &[Corner],
    traced: &[Traced],
    run: &mut Runner<'_>,
) -> Result<Option<Value>, String> {
    let mut script = vec![roll(id)];
    let project = |refs: Vec<Value>| {
        json!({"command": "sketch.project", "params": {
            "sketch": id,
            "construction": true,
            "refs": refs,
        }})
    };
    for pick in picked {
        script.push(project(vec![json!({"body": pick.body, "face": pick.at})]));
    }
    for corner in corners {
        let source = json!({"body": corner.body, "vertex": corner.at});
        script.push(project(vec![source]));
    }
    for Traced { source, .. } in traced {
        script.push(project(vec![
            json!({"sketch": source.0, "curve": source.1}),
        ]));
    }
    script.push(inspect_sketch(id));
    let mut projected = run(history, &[id], &script)?;
    let complete = projected.len() == script.len();
    Ok(projected.pop().filter(|_| complete))
}

const UNNAMED: &str = "SolidCraft cannot find every edge at its corners again after an edit";
const OTHER: &str = "SolidCraft's projection has other curves";

/// Links each face as a whole and ties the drawn curves to it; gives the number of ties.
fn link_faces(
    history: &mut History,
    at: usize,
    shown: &Survey,
    beside: &Edgewise,
    picked: &[Picked],
    run: &mut Runner<'_>,
) -> Result<Linked, String> {
    let projected = project(
        history,
        shown.id,
        picked,
        &beside.corners,
        &shown.traced,
        run,
    )?
    .ok_or(OTHER)?;
    let made = |k: usize| projected.get("links").and_then(|links| links.get(k));
    let is_nameless = |made: &Value| {
        ["curve_edges", "curve_sides"].iter().all(|key| {
            made.get(*key)
                .and_then(Value::as_array)
                .is_none_or(Vec::is_empty)
        })
    };
    if (0..picked.len()).any(|k| made(k).is_some_and(is_nameless)) {
        return Err(SINGLE_EDGES.to_owned());
    }
    let feature = history.features.get_mut(at).ok_or(OTHER)?;
    let mut ends = Vec::new();
    let (mut held, mut lost) = (Vec::new(), Vec::new());
    for (k, pick) in picked.iter().enumerate() {
        let made = made(k).ok_or("SolidCraft did not link the face")?;
        let name = made
            .get("face_name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .ok_or(UNNAMED)?;
        let link = json!({
            "kind": "project",
            "source": {"at": pick.at, "body": pick.body, "type": "face"},
            "face_name": name,
        });
        let (points, curves) = add_link(feature, link, made, &projected)?;
        ends.extend(points);
        for (curve, place, found) in curves {
            if found {
                held.push((place, curve));
            } else {
                lost.push((k, curve));
            }
        }
    }
    let along = |curve: &Curve| {
        held.iter()
            .flat_map(|(_, h)| shown.span(curve, h))
            .collect()
    };
    if !shown.curves.iter().all(|c| shown.whole(c, along(c))) {
        return Ok(Linked::Lost(lost));
    }
    for (k, Traced { source, .. }) in shown.traced.iter().enumerate() {
        let made = made(picked.len() + beside.corners.len() + k)
            .ok_or("SolidCraft did not link the curve of another sketch")?;
        let link = json!({
            "kind": "project",
            "source": {"type": "sketch_curve", "sketch": source.0, "curve": source.1},
        });
        let (points, _) = add_link(feature, link, made, &projected)?;
        // The curve has an id of its own, so its ends need no name to be found again.
        ends.extend(points.into_iter().map(|end| End { held: true, ..end }));
    }
    let mut ties = tie_ends(feature, shown, beside, &ends, &held)?;
    for (k, corner) in beside.corners.iter().enumerate() {
        let made = projected
            .get("links")
            .and_then(|links| links.get(picked.len() + k))
            .ok_or("SolidCraft did not link the corner of a face")?;
        let name = made
            .get("vertex_name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .ok_or("SolidCraft cannot find a corner of a face again after an edit")?;
        let place = projected
            .get("points")
            .and_then(Value::as_array)
            .and_then(|rows| rows.iter().find(|row| row.get("link") == made.get("id")))
            .and_then(|row| places(&projected).get(row.get("id")?.as_str()?).copied())
            .ok_or(OTHER)?;
        let point = add_point(feature.get_mut("sketch").ok_or(OTHER)?, place)?;
        let link = json!({
            "kind": "project",
            "source": {"at": corner.at, "body": corner.body, "type": "vertex"},
            "vertex_name": name,
        });
        attach(feature, link, &[], &[point])?;
        for drawn in &corner.points {
            tie(feature, drawn, point)?;
            ties.count += 1;
        }
    }
    let mut unused = beside.unused.clone();
    hold(feature, &mut unused)?;
    Ok(Linked::All(ties))
}

/// A point of a written link: its place among the sketch's points, where it is on the plane,
/// and whether every linked curve on it can be found again.
struct End {
    point: usize,
    at: [f64; 2],
    world: Point,
    held: bool,
}

/// What [`add_link`] wrote: its points, and its curves with their written ids and whether each can
/// be found again.
type Added = (Vec<End>, Vec<(Curve, String, bool)>);

/// Writes `link` with the curves and points SolidCraft's `made` link has in `projected`, as
/// construction curves.
fn add_link(
    feature: &mut Value,
    mut link: Value,
    made: &Value,
    projected: &Value,
) -> Result<Added, String> {
    const BAD: &str = "the written sketch is malformed";
    let id = made.get("id").ok_or(OTHER)?;
    let world = positions(projected);
    let frame = Frame::of(projected).ok();
    let flat = places(projected);
    let rows: Vec<&Value> = projected
        .get("curves")
        .and_then(Value::as_array)
        .ok_or(OTHER)?
        .iter()
        .filter(|row| row.get("link") == Some(id))
        .collect();
    if rows.is_empty() {
        return Err(OTHER.to_owned());
    }
    let mut found = Vec::new();
    let listed = |key: &str, k: usize| made.get(key).and_then(|list| list.get(k));
    let (mut names, mut sides) = (Vec::new(), Vec::new());
    let mut points: BTreeMap<&str, End> = BTreeMap::new();
    let mut written = Vec::new();
    let sketch = feature.get_mut("sketch").ok_or(BAD)?;
    for (k, row) in rows.iter().enumerate() {
        let name = listed("curve_edges", k).and_then(Value::as_str);
        let across = listed("curve_sides", k)
            .cloned()
            .unwrap_or_else(|| json!([]));
        let held =
            name.is_some_and(|n| !n.is_empty()) || across.as_array().is_some_and(|a| !a.is_empty());
        names.push(name.unwrap_or_default().to_owned());
        sides.push(across);
        let kind = row.get("type").and_then(Value::as_str).ok_or(OTHER)?;
        if !matches!(kind, "line" | "arc" | "circle") {
            return Err("a face beside it has edges that can't be written".to_owned());
        }
        let mut ends = Vec::new();
        for (field, key) in [("a", "start"), ("b", "end"), ("c", "center")] {
            let Some(old) = row.get(key).and_then(Value::as_str) else {
                continue;
            };
            let at = *flat.get(old).ok_or(OTHER)?;
            if !points.contains_key(old) {
                let point = add_point(sketch, at)?;
                let world = *world.get(old).ok_or(OTHER)?;
                points.insert(
                    old,
                    End {
                        point,
                        at,
                        world,
                        held,
                    },
                );
            }
            let end = points.get_mut(old).ok_or(BAD)?;
            end.held &= held;
            ends.push((field, end.point));
        }
        let radius = row.get("radius").filter(|_| kind == "circle");
        let id = add_curve(sketch, kind, &ends, radius)?;
        found.extend(curve(row, &world, frame).map(|c| (c, id.clone(), held)));
        written.push(id);
    }
    let fields = link.as_object_mut().ok_or(BAD)?;
    if fields.get("source").and_then(|source| source.get("type")) != Some(&json!("sketch_curve")) {
        fields.insert("curve_edges".to_owned(), json!(names));
    }
    if sides
        .iter()
        .any(|s| s.as_array().is_some_and(|a| !a.is_empty()))
    {
        fields.insert("curve_sides".to_owned(), json!(sides));
    }
    attach(feature, link, &written, &[])?;
    Ok((points.into_values().collect(), found))
}

/// Ties every point of the projected curves to a linked point at its place.
fn tie_ends(
    feature: &mut Value,
    shown: &Survey,
    beside: &Edgewise,
    ends: &[End],
    held: &[(String, Curve)],
) -> Result<Ties, String> {
    const LOOSE: &str = "not all of its ends are on linked curves";
    let names: BTreeSet<&str> = shown
        .curves
        .iter()
        .chain(shown.traced.iter().map(|traced| &traced.drawn))
        .flat_map(|curve| curve.points.iter())
        .chain(shown.points.iter().filter(|p| !beside.points.contains(*p)))
        .map(String::as_str)
        .collect();
    let places = places(&shown.sketch);
    let mut sliding = 0;
    for name in &names {
        let here = *places.get(name).ok_or(LOOSE)?;
        let mut there = ends
            .iter()
            .filter(|end| (end.at[0] - here[0]).hypot(end.at[1] - here[1]) <= NEAR)
            .peekable();
        if there.peek().is_none() {
            let meeting: Vec<&Curve> = shown
                .curves
                .iter()
                .filter(|curve| curve.points.iter().take(2).any(|p| p == name))
                .collect();
            if let Some(on) = smooth_corner(shown, &meeting, name, ends) {
                tie(feature, name, on)?;
            } else {
                let on = passing(shown, &meeting, held).ok_or(LOOSE)?;
                // It can't be told where along that line an edit moves the point to. That is no
                // matter to these curves, but to all else.
                let own: BTreeSet<&str> = meeting.iter().map(|c| c.id.as_str()).collect();
                if stands_on(feature, name, &own) {
                    return Err(LOOSE.to_owned());
                }
                slide(feature, name, on)?;
                sliding += 1;
            }
            continue;
        }
        let on = there.find(|end| end.held).ok_or(UNNAMED)?.point;
        tie(feature, name, on)?;
    }
    Ok(Ties {
        count: names.len(),
        sliding,
    })
}

/// The linked corner for the point `name`, where an arc runs smoothly into a line or another arc
/// and the source has the corner a little further along: the nearest one on both.
fn smooth_corner(shown: &Survey, meeting: &[&Curve], name: &str, ends: &[End]) -> Option<usize> {
    let [a, b] = meeting else {
        return None;
    };
    if a.round.is_none() && b.round.is_none() {
        return None;
    }
    let here = *positions(&shown.sketch).get(name)?;
    ends.iter()
        .filter(|end| end.held && off(a, end.world) <= NEAR && off(b, end.world) <= NEAR)
        .min_by(|a, b| distance(a.world, here).total_cmp(&distance(b.world, here)))
        // Not where they meet elsewhere.
        .filter(|end| {
            let half = halfway(end.world, here);
            off(a, half) <= NEAR && off(b, half) <= NEAR
        })
        .map(|end| end.point)
}

/// The linked line that both lines of `meeting` run along, where the source has two lines and
/// SolidCraft one.
fn passing<'a>(shown: &Survey, meeting: &[&Curve], held: &'a [(String, Curve)]) -> Option<&'a str> {
    let [a, b] = meeting else {
        return None;
    };
    if a.round.is_some() || b.round.is_some() {
        return None;
    }
    held.iter()
        .find(|(_, on)| [a, b].iter().all(|c| shown.span(c, on).is_some()))
        .map(|(id, _)| id.as_str())
}

/// Whether anything but the curves `own` depends on the point `name`.
fn stands_on(feature: &Value, name: &str, own: &BTreeSet<&str>) -> bool {
    let rows = |key: &str| {
        feature
            .get("sketch")
            .and_then(|sketch| sketch.get(key)?.as_array())
            .map_or(&[][..], Vec::as_slice)
    };
    let place = rows("points")
        .iter()
        .position(|row| row.get("id").and_then(Value::as_str) == Some(name));
    let Some(place) = place.map(|place| place as u64) else {
        return true;
    };
    let at = |row: &Value, keys: &[&str]| {
        keys.iter()
            .any(|key| row.get(*key).and_then(Value::as_u64) == Some(place))
    };
    let is_own = |row: &Value| {
        row.get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| own.contains(id))
    };
    rows("constraints").iter().any(|row| at(row, &["p", "q"]))
        || rows("curves")
            .iter()
            .any(|row| !is_own(row) && at(row, &["a", "b", "c"]))
}

/// Constrains the sketch point `name` to lie on the curve `on`.
fn slide(feature: &mut Value, name: &str, on: &str) -> Result<(), String> {
    let place = |key: &str, name: &str| {
        feature
            .pointer(key)?
            .as_array()?
            .iter()
            .position(|row| row.get("id").and_then(Value::as_str) == Some(name))
    };
    let (Some(point), Some(curve)) = (place("/sketch/points", name), place("/sketch/curves", on))
    else {
        return Err("the written sketch is malformed".to_owned());
    };
    constrain(
        feature,
        json!({"type": "point_on_curve", "p": point, "c": curve}),
    )
}

/// A flat face parallel to the sketch plane or inclined to it, and the stretches of the projected curves its
/// edges run along.
struct Face {
    body: String,
    point: Value,
    /// Its distance from the sketch plane.
    off: f64,
    /// Whether it faces the way the sketch does.
    same_way: bool,
    /// Whether it isn't parallel to the sketch plane.
    is_inclined: bool,
    spans: Vec<(usize, [f64; 2])>,
}

fn dot(a: Point, b: Point) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// `p` moved by `by` times `along`.
fn moved(p: Point, by: f64, along: Point) -> Point {
    [
        p[0] + by * along[0],
        p[1] + by * along[1],
        p[2] + by * along[2],
    ]
}

fn halfway(a: Point, b: Point) -> Point {
    moved(a, 0.5, minus(b, a))
}

fn minus(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// The stretch of `curve` that `edge` runs along, by the distance from its start.
fn span(curve: &Curve, edge: &Curve) -> Option<[f64; 2]> {
    match (&curve.round, &edge.round) {
        (Some(curve), Some(edge)) => round_span(curve, edge),
        (None, None) => straight_span(curve, edge),
        _ => None,
    }
}

fn round_span(curve: &Round, edge: &Round) -> Option<[f64; 2]> {
    let radius = curve.radius;
    if distance(curve.center, edge.center) > NEAR || (radius - edge.radius).abs() > NEAR {
        return None;
    }
    let near = NEAR / radius.max(NEAR);
    let mut low = (edge.from - curve.from).rem_euclid(TAU);
    if low > TAU - near {
        low = 0.0;
    }
    let high = low + edge.sweep;
    (high <= curve.sweep + near).then_some([low * radius, high * radius])
}

fn straight_span(curve: &Curve, edge: &Curve) -> Option<[f64; 2]> {
    let length = curve.length();
    if length <= NEAR {
        return None;
    }
    let toward = minus(curve.ends[1], curve.ends[0]).map(|v| v / length);
    let mut along = [0.0; 2];
    for (place, end) in along.iter_mut().zip(edge.ends) {
        let from = minus(end, curve.ends[0]);
        *place = dot(from, toward);
        if dot(from, from) - *place * *place > NEAR * NEAR {
            return None;
        }
    }
    let [low, high] = [along[0].min(along[1]), along[0].max(along[1])];
    (high - low > NEAR && low >= -NEAR && high <= length + NEAR).then_some([low, high])
}

/// The length of `curve` that the stretches `spans` take together.
fn covered(mut spans: Vec<[f64; 2]>) -> f64 {
    spans.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let (mut total, mut end) = (0.0, f64::NEG_INFINITY);
    for [low, high] in spans {
        total += (high - low.max(end)).max(0.0);
        end = end.max(high);
    }
    total
}

/// Whether `spans` take all of `curve`.
fn whole(curve: &Curve, spans: Vec<[f64; 2]>) -> bool {
    covered(spans) >= curve.length() - NEAR
}

/// The directions of the axes of a sketch plane, and of its normal.
#[derive(Clone, Copy)]
struct Frame {
    x: Point,
    y: Point,
    normal: Point,
}

impl Frame {
    fn of(sketch: &Value) -> Result<Self, String> {
        let plane = sketch.get("world_plane");
        let axis = |key: &str| point(plane.and_then(|p| p.get(key)));
        match (axis("x_dir"), axis("y_dir")) {
            (Some(x), Some(y)) => Ok(Self {
                x,
                y,
                normal: cross(x, y),
            }),
            _ => Err("SolidCraft gave no sketch plane".to_owned()),
        }
    }

    /// The angle of `p` around `center`.
    fn angle(&self, center: Point, p: Point) -> f64 {
        let to = minus(p, center);
        dot(to, self.y).atan2(dot(to, self.x))
    }

    /// The arc counter-clockwise around `center` from `start` to `end`.
    fn arc(&self, center: Point, start: Point, end: Point) -> Round {
        let from = self.angle(center, start);
        Round {
            center,
            radius: distance(center, start),
            from,
            sweep: (self.angle(center, end) - from).rem_euclid(TAU),
        }
    }

    /// The arc between `ends` through `mid`, or the circle where the ends meet and `mid` is
    /// across from them; `None` for one that is not as long as `length`.
    fn round_through(&self, ends: [Point; 2], mid: Point, length: Option<f64>) -> Option<Round> {
        let [a, b] = ends;
        let round = if distance(a, b) <= NEAR {
            let center = halfway(a, mid);
            Round {
                center,
                radius: distance(center, a),
                from: 0.0,
                sweep: TAU,
            }
        } else {
            let center = around(a, mid, b)?;
            let forth = self.arc(center, a, b);
            if self.arc(center, a, mid).sweep < forth.sweep {
                forth
            } else {
                self.arc(center, b, a)
            }
        };
        let own = round.radius * round.sweep;
        length
            .is_none_or(|length| (length - own).abs() <= NEAR * length.max(1.0))
            .then_some(round)
    }
}

/// The centre of the circle through three points.
fn around(a: Point, b: Point, c: Point) -> Option<Point> {
    let (u, v) = (minus(b, a), minus(c, a));
    let w = cross(u, v);
    let size = 2.0 * dot(w, w);
    if size <= f64::MIN_POSITIVE {
        return None;
    }
    let (one, two) = (cross(v, w), cross(w, u));
    let (uu, vv) = (dot(u, u), dot(v, v));
    Some(moved(moved(a, uu / size, one), vv / size, two))
}

/// The flat faces parallel to the sketch plane that have edges along the projected curves, and
/// the inclined ones whose whole outline is what the source projected from one face (one of
/// `groups`).
fn faces_along(shown: &Survey, groups: &[Vec<String>]) -> Result<Vec<Face>, String> {
    let frame = Frame::of(&shown.sketch)?;
    let normal = frame.normal;
    let Some(origin) = shown.curves.first().map(|c| c.ends[0]) else {
        return Err("it has no projected curves".to_owned());
    };
    let height = |p: Point| dot(minus(p, origin), normal);
    let onto = |p: Point| {
        let h = height(p);
        moved(p, -h, normal)
    };
    let groups: Vec<BTreeSet<usize>> = groups
        .iter()
        .filter_map(|group| {
            let place = |id: &String| shown.curves.iter().position(|curve| curve.id == *id);
            group.iter().map(place).collect()
        })
        .collect();
    let mut out = Vec::new();
    for (k, body) in shown.bodies.iter().enumerate() {
        let edges = shown
            .topology
            .get(2 * k + 1)
            .and_then(|r| r.get("edges")?.as_array())
            .ok_or("SolidCraft gave no edges")?;
        let faces = shown
            .topology
            .get(2 * k + 2)
            .and_then(|r| r.get("faces")?.as_array())
            .ok_or("SolidCraft gave no faces")?;
        let known: BTreeSet<&str> = faces
            .iter()
            .filter_map(|face| face.get("name")?.as_str())
            .collect();
        // The edges that lie along a projected curve, under the faces they bound.
        let mut beside: BTreeMap<&str, Vec<(usize, [f64; 2])>> = BTreeMap::new();
        // The curves each edge of a face lies along.
        let mut outlines: BTreeMap<&str, Vec<BTreeSet<usize>>> = BTreeMap::new();
        for edge in edges {
            let Some(name) = edge.get("name").and_then(Value::as_str) else {
                continue;
            };
            let sides = faces_beside(name, &known);
            for side in &sides {
                outlines.entry(side).or_default().push(BTreeSet::new());
            }
            let (Some(start), Some(end), Some(mid)) = (
                point(edge.get("start")),
                point(edge.get("end")),
                point(edge.get("mid")),
            ) else {
                continue;
            };
            let half = halfway(start, end);
            let straight = distance(mid, half) <= NEAR;
            let projected = if straight {
                Curve {
                    id: String::new(),
                    ends: [onto(start), onto(end)],
                    points: Vec::new(),
                    round: None,
                }
            } else {
                let ends = [onto(start), onto(end)];
                let length = edge.get("length").and_then(Value::as_f64);
                let Some(round) = frame.round_through(ends, onto(mid), length) else {
                    continue;
                };
                Curve {
                    id: String::new(),
                    ends,
                    points: Vec::new(),
                    round: Some(round),
                }
            };
            for (i, curve) in shown.curves.iter().enumerate() {
                if let Some(stretch) = shown.span(curve, &projected) {
                    for &face in &sides {
                        beside.entry(face).or_default().push((i, stretch));
                        if let Some(along) =
                            outlines.get_mut(face).and_then(|edges| edges.last_mut())
                        {
                            along.insert(i);
                        }
                    }
                }
            }
        }
        for face in faces {
            let name = face.get("name").and_then(Value::as_str);
            let spans = name.and_then(|name| beside.get(name));
            let facing = point(face.get("plane_normal"));
            let is_inclined =
                facing.is_some_and(|n| distance(cross(n, normal), [0.0; 3]) > PARALLEL);
            let is_outline = |group: &BTreeSet<usize>| {
                let edges = name.and_then(|name| outlines.get(name));
                let along = |i: usize| {
                    let spans = spans.into_iter().flatten();
                    spans.filter(|s| s.0 == i).map(|s| s.1).collect()
                };
                edges.is_some_and(|edges| edges.iter().all(|edge| !edge.is_disjoint(group)))
                    && group.iter().all(|&i| {
                        let curve = shown.curves.get(i);
                        curve.is_some_and(|curve| shown.whole(curve, along(i)))
                    })
            };
            let facing = facing.filter(|n| {
                !is_inclined || dot(*n, normal).abs() > PARALLEL && groups.iter().any(is_outline)
            });
            let (Some(spans), Some(point_on), Some(facing)) = (spans, face.get("point"), facing)
            else {
                continue;
            };
            let Some(at) = point(Some(point_on)) else {
                continue;
            };
            out.push(Face {
                body: body.clone(),
                point: point_on.clone(),
                off: height(at).abs(),
                same_way: dot(facing, normal) > 0.0,
                is_inclined,
                spans: spans.clone(),
            });
        }
    }
    Ok(out)
}

/// Projected faces that stand on the sketch plane, and what became of their curves.
#[derive(Default)]
struct Edgewise {
    /// Their curves and points.
    curves: BTreeSet<String>,
    points: BTreeSet<String>,
    /// The corners the points that matter are tied to.
    corners: Vec<Corner>,
    /// The curves and points nothing refers to. They stay fixed.
    unused: Pending,
}

/// A corner of a face, and the drawn points above or below it.
struct Corner {
    body: String,
    at: Point,
    points: Vec<String>,
}

/// Takes the faces that stand on the sketch plane out of `shown`: the projected groups of lines
/// that all lie on one line and are not all along edges of `faces`.
///
/// Curves of such a group that hang together are left fixed where nothing in the sketch `drawn`
/// refers to them. Of the others every point needs a corner of the face.
fn edgewise(
    shown: &mut Survey,
    faces: &[Face],
    pending: &Pending,
    drawn: &Value,
) -> Result<Edgewise, String> {
    let is_along = |i: usize, curve: &Curve| {
        let spans = faces.iter().flat_map(|face| &face.spans);
        shown.whole(curve, spans.filter(|s| s.0 == i).map(|s| s.1).collect())
    };
    let uncovered: BTreeSet<&str> = shown
        .curves
        .iter()
        .enumerate()
        .filter(|&(i, curve)| !is_along(i, curve))
        .map(|(_, curve)| curve.id.as_str())
        .collect();
    let mut out = Edgewise::default();
    let mut needed = Vec::new();
    for group in &pending.faces {
        let curves: Vec<&Curve> = shown
            .curves
            .iter()
            .filter(|curve| group.contains(&curve.id))
            .collect();
        if !curves.iter().any(|c| uncovered.contains(c.id.as_str())) || !on_one_line(&curves) {
            continue;
        }
        out.curves.extend(curves.iter().map(|c| c.id.clone()));
        for part in connected(&curves) {
            let points: BTreeSet<&str> = part
                .iter()
                .flat_map(|curve| curve.points.iter().map(String::as_str))
                .collect();
            let names: BTreeSet<&str> = part.iter().map(|curve| curve.id.as_str()).collect();
            if referred(drawn, &names, &points) {
                needed.push(corners(shown, &part)?);
            } else {
                out.unused
                    .curves
                    .extend(names.into_iter().map(str::to_owned));
            }
            out.points.extend(points.into_iter().map(str::to_owned));
        }
    }
    out.corners = needed.into_iter().flatten().collect();
    // A point projected by itself among them is one of the face's upright edges.
    let line: Vec<&Curve> = shown
        .curves
        .iter()
        .filter(|curve| out.curves.contains(&curve.id))
        .collect();
    let at = positions(&shown.sketch);
    let lone: Vec<String> = shown
        .points
        .iter()
        .filter(|name| !out.points.contains(*name))
        .filter(|name| {
            at.get(name.as_str())
                .is_some_and(|&here| line.iter().any(|curve| meets(curve, here)))
        })
        .filter(|name| !referred(drawn, &BTreeSet::new(), &BTreeSet::from([name.as_str()])))
        .cloned()
        .collect();
    out.points.extend(lone.iter().cloned());
    out.unused.points = lone;
    shown.curves.retain(|curve| !out.curves.contains(&curve.id));
    Ok(out)
}

/// Whether `here` is on the line `curve`.
fn meets(curve: &Curve, here: Point) -> bool {
    let to = |end: Point| distance(end, here);
    to(curve.ends[0]) + to(curve.ends[1]) <= curve.length() + NEAR
}

/// Whether `curves` are lines, of any length, all on one straight line.
fn on_one_line(curves: &[&Curve]) -> bool {
    let Some(longest) = curves
        .iter()
        .max_by(|a, b| a.length().total_cmp(&b.length()))
        .filter(|curve| curve.round.is_none() && curve.length() > NEAR)
    else {
        return false;
    };
    let from = longest.ends[0];
    let toward = minus(longest.ends[1], from).map(|v| v / longest.length());
    curves.iter().all(|curve| {
        curve.round.is_none()
            && curve
                .ends
                .iter()
                .all(|&end| distance(cross(minus(end, from), toward), [0.0; 3]) <= NEAR)
    })
}

/// `curves` by which of them share points, also over others.
fn connected<'a>(curves: &[&'a Curve]) -> Vec<Vec<&'a Curve>> {
    let mut parts: Vec<Vec<&Curve>> = Vec::new();
    for &curve in curves {
        let touches = |part: &Vec<&Curve>| {
            part.iter()
                .any(|other| other.points.iter().any(|p| curve.points.contains(p)))
        };
        let (joined, mut apart): (Vec<_>, Vec<_>) = parts.into_iter().partition(touches);
        let mut part: Vec<&Curve> = joined.into_iter().flatten().collect();
        part.push(curve);
        apart.push(part);
        parts = apart;
    }
    parts
}

/// Whether anything in the written sketch depends on the curves `curves` or the points `points`:
/// a constraint, another curve on one of the points, or a region, which only curves that are no
/// construction bound.
fn referred(drawn: &Value, curves: &BTreeSet<&str>, points: &BTreeSet<&str>) -> bool {
    let rows = |key: &str| {
        drawn
            .get("sketch")
            .and_then(|sketch| sketch.get(key)?.as_array())
            .map_or(&[][..], Vec::as_slice)
    };
    let places = |key: &str, names: &BTreeSet<&str>| -> BTreeSet<u64> {
        (0..)
            .zip(rows(key))
            .filter(|(_, row)| {
                row.get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| names.contains(id))
            })
            .map(|(place, _)| place)
            .collect()
    };
    let (own, ends) = (places("curves", curves), places("points", points));
    let uses = |row: &Value, keys: &[&str], places: &BTreeSet<u64>| {
        keys.iter().any(|key| {
            row.get(*key)
                .and_then(Value::as_u64)
                .is_some_and(|place| places.contains(&place))
        })
    };
    let bound = rows("constraints")
        .iter()
        .any(|row| uses(row, &["a", "b", "c", "l"], &own) || uses(row, &["p", "q"], &ends));
    let shared = (0..).zip(rows("curves")).any(|(place, row)| {
        if own.contains(&place) {
            row.get("construction").and_then(Value::as_bool) != Some(true)
        } else {
            uses(row, &["a", "b", "c"], &ends)
        }
    });
    bound || shared
}

/// The corners, above or below every end of `part`, of the one upright face that has edges along
/// all of its lines.
fn corners(shown: &Survey, part: &[&Curve]) -> Result<Vec<Corner>, String> {
    const NONE: &str = "no upright face has corners at all ends of its projected curves";
    let normal = Frame::of(&shown.sketch)?.normal;
    let places = positions(&shown.sketch);
    let mut ends: BTreeMap<&str, Point> = BTreeMap::new();
    for name in part.iter().flat_map(|curve| &curve.points) {
        ends.insert(name, *places.get(name.as_str()).ok_or(NONE)?);
    }
    let origin = *ends.values().next().ok_or(NONE)?;
    let height = |p: Point| dot(minus(p, origin), normal);
    let onto = |p: Point| {
        let h = height(p);
        moved(p, -h, normal)
    };
    let mut found: Option<Vec<Corner>> = None;
    for (k, body) in shown.bodies.iter().enumerate() {
        let list = |place: usize, key: &str| -> &[Value] {
            shown
                .topology
                .get(2 * k + place)
                .and_then(|r| r.get(key)?.as_array())
                .map_or(&[], Vec::as_slice)
        };
        let known: BTreeSet<&str> = list(2, "faces")
            .iter()
            .filter_map(|face| face.get("name")?.as_str())
            .collect();
        for face in list(2, "faces") {
            let (Some(name), Some(across)) = (
                face.get("name").and_then(Value::as_str),
                point(face.get("plane_normal")),
            ) else {
                continue;
            };
            if dot(across, normal).abs() > PARALLEL {
                continue;
            }
            // Its straight edges, with their names, which say how plain a corner is named.
            let edges: Vec<(&str, [Point; 2])> = list(1, "edges")
                .iter()
                .filter_map(|edge| {
                    let own = edge.get("name")?.as_str()?;
                    let (a, b) = (point(edge.get("start"))?, point(edge.get("end"))?);
                    let half = halfway(a, b);
                    let straight = distance(point(edge.get("mid"))?, half) <= NEAR;
                    (straight && faces_beside(own, &known).contains(&name)).then_some((own, [a, b]))
                })
                .collect();
            if let Some(corners) = corners_of(&edges, body, part, &ends, onto) {
                if found.replace(corners).is_some() {
                    return Err(
                        "several upright faces could be the source of its projected curves"
                            .to_owned(),
                    );
                }
            }
        }
    }
    // Another part's steps may build it.
    found.ok_or_else(|| format!("{NOWHERE}, and {NONE}"))
}

/// The corners of the face with the edges `edges` at all of `ends`, where its edges are along all
/// of `part`. Where the face has several corners above each other, they have to be the ends of
/// one upright edge, or of several in a row; the one with the shortest names is taken.
fn corners_of(
    edges: &[(&str, [Point; 2])],
    body: &str,
    part: &[&Curve],
    ends: &BTreeMap<&str, Point>,
    onto: impl Fn(Point) -> Point,
) -> Option<Vec<Corner>> {
    let traces: Vec<Curve> = edges
        .iter()
        .map(|(_, [a, b])| Curve {
            id: String::new(),
            ends: [onto(*a), onto(*b)],
            points: Vec::new(),
            round: None,
        })
        .collect();
    let along = |curve: &&Curve| {
        let spans = traces.iter().flat_map(|trace| span(curve, trace));
        curve.length() <= NEAR || whole(curve, spans.collect())
    };
    if !part.iter().all(along) {
        return None;
    }
    let mut out: Vec<Corner> = Vec::new();
    for (name, here) in ends {
        let mut stack: Vec<(Point, usize)> = Vec::new();
        let mut upright = Vec::new();
        for (own, [a, b]) in edges {
            let there = [a, b].map(|p| distance(onto(*p), *here) <= NEAR);
            if there == [true, true] {
                upright.push([*a, *b]);
            }
            for (p, there) in [a, b].into_iter().zip(there) {
                if !there {
                    continue;
                }
                match stack.iter_mut().find(|(q, _)| distance(*q, *p) <= NEAR) {
                    Some((_, length)) => *length += own.len(),
                    None => stack.push((*p, own.len())),
                }
            }
        }
        // All corners there are joined by upright edges.
        let mut joined: Vec<Point> = stack.first().map(|s| vec![s.0])?;
        while let Some(next) = upright.iter().find_map(|[a, b]| {
            let has = |p: &Point| joined.iter().any(|q| distance(*q, *p) <= NEAR);
            match (has(a), has(b)) {
                (true, false) => Some(*b),
                (false, true) => Some(*a),
                _ => None,
            }
        }) {
            joined.push(next);
        }
        if joined.len() != stack.len() {
            return None;
        }
        let (at, _) = stack.into_iter().min_by(|a, b| {
            a.1.cmp(&b.1).then_with(|| {
                a.0.iter()
                    .partial_cmp(b.0.iter())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
        })?;
        match out.iter_mut().find(|c| distance(c.at, at) <= NEAR) {
            Some(corner) => corner.points.push((*name).to_owned()),
            None => out.push(Corner {
                body: body.to_owned(),
                at,
                points: vec![(*name).to_owned()],
            }),
        }
    }
    Some(out)
}

/// The faces to link: the parallel ones first, the nearest to the sketch plane before the
/// others, among equals the one that adds most, until every projected curve has edges along all of it.
fn covering(shown: &Survey, faces: &[Face]) -> Result<Vec<usize>, String> {
    let mut left: Vec<usize> = (0..faces.len()).collect();
    let mut taken: Vec<Vec<[f64; 2]>> = vec![Vec::new(); shown.curves.len()];
    let mut out = Vec::new();
    let gain = |face: &Face, taken: &[Vec<[f64; 2]>]| -> f64 {
        taken
            .iter()
            .enumerate()
            .map(|(i, held)| {
                let added = face.spans.iter().filter(|s| s.0 == i).map(|s| s.1);
                covered(held.iter().copied().chain(added).collect()) - covered(held.clone())
            })
            .sum()
    };
    let same = |a: &Face, b: &Face| {
        let has = |of: &Face, s: &(usize, [f64; 2])| {
            of.spans.iter().any(|o| {
                o.0 == s.0 && (o.1[0] - s.1[0]).abs() <= NEAR && (o.1[1] - s.1[1]).abs() <= NEAR
            })
        };
        a.spans.iter().all(|s| has(b, s)) && b.spans.iter().all(|s| has(a, s))
    };
    loop {
        let best = left
            .iter()
            .enumerate()
            .filter_map(|(place, &k)| Some((place, k, faces.get(k)?)))
            .filter(|(_, _, face)| gain(face, &taken) > NEAR)
            .min_by(|(_, _, a), (_, _, b)| {
                let off = if (a.off - b.off).abs() <= NEAR {
                    std::cmp::Ordering::Equal
                } else {
                    a.off.total_cmp(&b.off)
                };
                let off = a.is_inclined.cmp(&b.is_inclined).then(off);
                off.then_with(|| gain(b, &taken).total_cmp(&gain(a, &taken)))
            });
        let Some((place, k, face)) = best else {
            break;
        };
        left.remove(place);
        if left
            .iter()
            .filter_map(|&other| faces.get(other))
            .any(|other| {
                // How far away an inclined face is says nothing about which one was meant.
                let as_near = (other.off - face.off).abs() <= NEAR || face.is_inclined;
                other.is_inclined == face.is_inclined && as_near && same(other, face)
            })
        {
            return Err("several faces could be the source of its projected curves".to_owned());
        }
        for (i, stretch) in &face.spans {
            if let Some(held) = taken.get_mut(*i) {
                held.push(*stretch);
            }
        }
        out.push(k);
    }
    let missing: Vec<&str> = shown
        .curves
        .iter()
        .zip(taken)
        .filter(|(curve, spans)| !shown.whole(curve, spans.clone()))
        .map(|(curve, _)| curve.id.as_str())
        .collect();
    if missing.is_empty() {
        Ok(out)
    } else {
        Err(format!("{NOWHERE} (not along {})", missing.join(", ")))
    }
}

/// The position on its plane of every point of an inspected sketch, by id.
fn places(sketch: &Value) -> BTreeMap<&str, [f64; 2]> {
    let pair = |p: &Value| {
        let at = p.get("at")?.as_array()?;
        Some([at.first()?.as_f64()?, at.get(1)?.as_f64()?])
    };
    sketch
        .get("points")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|p| Some((p.get("id")?.as_str()?, pair(p)?)))
        .collect()
}

/// The highest number of the ids of `rows` that start with `prefix`.
fn highest(rows: &[Value], prefix: char) -> u64 {
    rows.iter()
        .filter_map(|row| row.get("id")?.as_str()?.strip_prefix(prefix)?.parse().ok())
        .max()
        .unwrap_or(0)
}

/// Adds a point to the sketch; gives its place among the points.
fn add_point(sketch: &mut Value, at: [f64; 2]) -> Result<usize, String> {
    const BAD: &str = "the written sketch is malformed";
    let points = sketch
        .get_mut("points")
        .and_then(Value::as_array_mut)
        .ok_or(BAD)?;
    let id = format!("p{}", highest(points, 'p') + 1);
    points.push(json!({"id": id, "pos": at, "fixed": false}));
    Ok(points.len() - 1)
}

/// Adds a construction curve of type `kind` on the points `ends` (field and place); gives its id.
fn add_curve(
    sketch: &mut Value,
    kind: &str,
    ends: &[(&str, usize)],
    radius: Option<&Value>,
) -> Result<String, String> {
    let curves = sketch
        .get_mut("curves")
        .and_then(Value::as_array_mut)
        .ok_or("the written sketch is malformed")?;
    let prefix = match kind {
        "arc" => 'a',
        "circle" => 'c',
        _ => 'l',
    };
    let id = format!("{prefix}{}", highest(curves, prefix) + 1);
    let mut row = json!({"id": id, "type": kind, "construction": true});
    for &(field, point) in ends {
        row[field] = json!(point);
    }
    if let Some(radius) = radius {
        row["r"] = radius.clone();
    }
    curves.push(row);
    Ok(id)
}

/// Constrains the sketch point `name` to lie on the point at place `on`.
fn tie(feature: &mut Value, name: &str, on: usize) -> Result<(), String> {
    const BAD: &str = "the written sketch is malformed";
    let sketch = feature.get("sketch").ok_or(BAD)?;
    let point = sketch
        .get("points")
        .and_then(Value::as_array)
        .and_then(|rows| {
            rows.iter()
                .position(|row| row.get("id").and_then(Value::as_str) == Some(name))
        })
        .ok_or(BAD)?;
    let held = sketch
        .get("points")
        .and_then(|rows| rows.get(point)?.get("fixed"));
    if held.and_then(Value::as_bool) == Some(true) {
        return Err("a point of its projected curves is fixed already".to_owned());
    }
    constrain(feature, json!({"type": "coincident", "p": point, "q": on}))
}

/// Adds `constraint` to the sketch under a new id.
fn constrain(feature: &mut Value, mut constraint: Value) -> Result<(), String> {
    const BAD: &str = "the written sketch is malformed";
    let sketch = feature.get_mut("sketch").ok_or(BAD)?;
    let constraints = sketch
        .get_mut("constraints")
        .and_then(Value::as_array_mut)
        .ok_or(BAD)?;
    let number = highest(constraints, 'k') + 1;
    constraint["id"] = json!(format!("k{number}"));
    constraints.push(constraint);
    let counters = sketch
        .get_mut("counters")
        .and_then(Value::as_object_mut)
        .ok_or(BAD)?;
    counters.insert("k".to_owned(), json!(number));
    Ok(())
}

fn roll(id: u64) -> Value {
    crate::replay::roll_commands(id)[0].clone()
}

fn inspect(measure: bool) -> Value {
    json!({"command": "document.inspect", "params": {"measure": measure}})
}

fn inspect_sketch(id: u64) -> Value {
    json!({"command": "sketch.inspect", "params": {"sketch": id}})
}

/// The sketch's state and each consumer's bodies.
struct Observed {
    status: String,
    dof: Option<u64>,
    constraints: usize,
    bodies: Vec<Vec<(String, Option<u64>, f64)>>,
}

/// The commands that show a sketch and its consumers' bodies.
fn look(steps: &[u64]) -> Vec<Value> {
    let Some((&sketch, consumers)) = steps.split_first() else {
        return Vec::new();
    };
    let mut script = vec![roll(sketch), inspect_sketch(sketch)];
    for &step in consumers {
        script.push(roll(step));
        script.push(inspect(true));
    }
    script
}

/// Each sketch of `all` and its consumers, seen in one replay.
fn observe_all(
    history: &History,
    all: &[&[u64]],
    run: &mut Runner<'_>,
) -> Vec<Result<Observed, String>> {
    if all.is_empty() {
        return Vec::new();
    }
    let script: Vec<Value> = all.iter().flat_map(|steps| look(steps)).collect();
    let results = run(history, &all.concat(), &script);
    let mut rest = results.as_deref().unwrap_or_default();
    all.iter()
        .map(|steps| {
            let (own, after) = rest.split_at(look(steps).len().min(rest.len()));
            rest = after;
            match &results {
                Ok(_) => observed(steps, own),
                Err(why) => Err(why.clone()),
            }
        })
        .collect()
}

fn observe(history: &History, steps: &[u64], run: &mut Runner<'_>) -> Result<Observed, String> {
    observed(steps, &run(history, steps, &look(steps))?)
}

/// What the results of [`look`] show.
fn observed(steps: &[u64], results: &[Value]) -> Result<Observed, String> {
    let consumers = steps.len().checked_sub(1).ok_or("it has no sketch")?;
    let shown = results.get(1).ok_or("SolidCraft gave no sketch")?;
    let bodies = (0..consumers)
        .map(|k| {
            let rolled = results.get(2 * k + 2);
            if let Some(failing) = rolled.and_then(|r| r.get("failing")?.as_array()) {
                if !failing.is_empty() {
                    return Err("a step fails".to_owned());
                }
            }
            let rows = results
                .get(2 * k + 3)
                .and_then(|r| r.get("bodies")?.as_array())
                .ok_or("SolidCraft gave no bodies")?;
            Ok(rows
                .iter()
                .map(|b| {
                    (
                        b.get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        b.get("faces").and_then(Value::as_u64),
                        b.get("volume_mm3").and_then(Value::as_f64).unwrap_or(0.0),
                    )
                })
                .collect())
        })
        .collect::<Result<_, String>>()?;
    Ok(Observed {
        status: shown
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        dof: shown.get("dof").and_then(Value::as_u64),
        constraints: shown
            .get("constraints")
            .and_then(Value::as_array)
            .map_or(0, Vec::len),
        bodies,
    })
}

fn unchanged(before: &Observed, after: &Observed) -> Result<(), String> {
    if after.status != "solved" {
        return Err("the sketch does not solve with the link".to_owned());
    }
    // The link fixes the points it projects, so fewer may be free; more would be a lost hold.
    if after.dof > before.dof || after.constraints != before.constraints {
        return Err(format!(
            "the sketch is held differently with the link (dof {:?} to {:?}, {} to {} constraints)",
            before.dof, after.dof, before.constraints, after.constraints
        ));
    }
    let same = before.bodies.len() == after.bodies.len()
        && before.bodies.iter().zip(&after.bodies).all(|(a, b)| {
            a.len() == b.len()
                && a.iter().zip(b).all(|(a, b)| {
                    a.0 == b.0
                        && a.1 == b.1
                        && (a.2 - b.2).abs() <= SAME_VOLUME * a.2.abs().max(1.0)
                })
        });
    if same {
        Ok(())
    } else {
        Err("a step gives other bodies with the link".to_owned())
    }
}

type Point = [f64; 3];

/// A written curve: its id, the world points at its ends and its sketch points there.
struct Curve {
    id: String,
    ends: [Point; 2],
    /// Its end points, and the centre of an arc.
    points: Vec<String>,
    /// How an arc or a circle goes around.
    round: Option<Round>,
}

/// An arc on the sketch plane, counter-clockwise by `sweep` from the angle `from`, or a circle.
#[derive(Clone, Copy, Debug)]
struct Round {
    center: Point,
    radius: f64,
    from: f64,
    sweep: f64,
}

impl Curve {
    fn length(&self) -> f64 {
        self.round.map_or_else(
            || distance(self.ends[0], self.ends[1]),
            |round| round.radius * round.sweep,
        )
    }
}

fn point(value: Option<&Value>) -> Option<Point> {
    let rows = value?.as_array()?;
    Some([
        rows.first()?.as_f64()?,
        rows.get(1)?.as_f64()?,
        rows.get(2)?.as_f64()?,
    ])
}

/// The world position of every point of an inspected sketch, by id.
fn positions(sketch: &Value) -> BTreeMap<&str, Point> {
    sketch
        .get("points")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|p| Some((p.get("id")?.as_str()?, point(p.get("world"))?)))
        .collect()
}

fn curve(row: &Value, at: &BTreeMap<&str, Point>, frame: Option<Frame>) -> Option<Curve> {
    let name = |key: &str| row.get(key).and_then(Value::as_str);
    let end = |key: &str| name(key).and_then(|id| at.get(id));
    let kind = row.get("type")?.as_str()?;
    let (from, to, round) = match kind {
        "line" => ("start", "end", None),
        "arc" => {
            let round = frame?.arc(*end("center")?, *end("start")?, *end("end")?);
            ("start", "end", Some(round))
        }
        _ => return None,
    };
    Some(Curve {
        id: row.get("id")?.as_str()?.to_owned(),
        ends: [*end(from)?, *end(to)?],
        points: ["start", "end", "center"]
            .into_iter()
            .filter_map(|key| name(key).map(str::to_owned))
            .collect(),
        round,
    })
}

fn written_curves(sketch: &Value, ids: &[String]) -> Result<Vec<Curve>, String> {
    let at = positions(sketch);
    let frame = Frame::of(sketch).ok();
    let rows = sketch
        .get("curves")
        .and_then(Value::as_array)
        .ok_or("SolidCraft gave no curves")?;
    ids.iter()
        .map(|id| {
            rows.iter()
                .find(|row| row.get("id").and_then(Value::as_str) == Some(id))
                .and_then(|row| curve(row, &at, frame))
                .ok_or_else(|| "only projected lines and arcs can be linked".to_owned())
        })
        .collect()
}

fn distance(a: Point, b: Point) -> f64 {
    a.iter()
        .zip(b)
        .map(|(a, b)| (a - b) * (a - b))
        .sum::<f64>()
        .sqrt()
}

fn cross(a: Point, b: Point) -> Point {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// The faces of a body, `known`, an edge named `name` separates. Where two faces meet in several
/// edges, SolidCraft numbers those behind the second face's name.
fn faces_beside<'a>(name: &'a str, known: &BTreeSet<&str>) -> Vec<&'a str> {
    let mut faces = faces_of(name);
    if let Some(last) = faces.last_mut().filter(|last| !known.contains(**last)) {
        let whole = last.rsplit_once('~').filter(|(face, number)| {
            known.contains(face) && number.chars().all(|c| c.is_ascii_digit())
        });
        if let Some((face, _)) = whole {
            *last = face;
        }
    }
    faces
}

/// The two faces an edge name separates: its parts at the top level.
fn faces_of(name: &str) -> Vec<&str> {
    let mut depth = 0usize;
    let mut parts = Vec::new();
    let mut from = 0;
    for (i, c) in name.char_indices() {
        match c {
            '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1),
            '|' if depth == 0 => {
                parts.push(&name[from..i]);
                from = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&name[from..]);
    parts
}

/// Makes the curves `curves` (and their points) and the points at `points` those of `link`.
fn attach(
    feature: &mut Value,
    mut link: Value,
    curves: &[String],
    points: &[usize],
) -> Result<(), String> {
    const BAD: &str = "the written sketch is malformed";
    let sketch = feature.get_mut("sketch").ok_or(BAD)?;
    let links = sketch
        .get("links")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let id = format!("j{}", links + 1);
    let mut ends: BTreeSet<u64> = points.iter().map(|&point| point as u64).collect();
    for row in sketch
        .get_mut("curves")
        .and_then(Value::as_array_mut)
        .ok_or(BAD)?
    {
        let own = row.get("id").and_then(Value::as_str);
        if own.is_some_and(|own| curves.iter().any(|c| c == own)) {
            ends.extend(["a", "b", "c"].iter().filter_map(|k| row.get(*k)?.as_u64()));
            row.as_object_mut()
                .ok_or(BAD)?
                .insert("link".to_owned(), json!(id));
        }
    }
    let mut highest_of: BTreeMap<String, u64> = BTreeMap::new();
    let mut note = |row: &Value| {
        let name = row.get("id").and_then(Value::as_str).unwrap_or_default();
        let digits = name.trim_start_matches(|c: char| !c.is_ascii_digit());
        if let Ok(n) = digits.parse::<u64>() {
            let prefix = name[..name.len() - digits.len()].to_owned();
            let held = highest_of.entry(prefix).or_default();
            *held = (*held).max(n);
        }
    };
    for row in sketch.get("curves").and_then(Value::as_array).ok_or(BAD)? {
        note(row);
    }
    for (index, row) in sketch
        .get_mut("points")
        .and_then(Value::as_array_mut)
        .ok_or(BAD)?
        .iter_mut()
        .enumerate()
    {
        note(row);
        if ends.contains(&(index as u64)) {
            let row = row.as_object_mut().ok_or(BAD)?;
            row.insert("link".to_owned(), json!(id));
            row.insert("fixed".to_owned(), json!(true));
        }
    }
    link.as_object_mut()
        .ok_or(BAD)?
        .insert("id".to_owned(), json!(id));
    let sketch = sketch.as_object_mut().ok_or(BAD)?;
    sketch
        .entry("links")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or(BAD)?
        .push(link);
    let counters = sketch
        .entry("counters")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or(BAD)?;
    highest_of.insert("j".to_owned(), links as u64 + 1);
    for (prefix, n) in highest_of {
        let held = counters.get(&prefix).and_then(Value::as_u64).unwrap_or(0);
        counters.insert(prefix, json!(held.max(n)));
    }
    Ok(())
}

/// A persistent face or edge name with every feature it mentions numbered `offset` higher.
pub(crate) fn shift_name(name: &str, offset: u64) -> String {
    let mut out = String::with_capacity(name.len());
    let mut rest = name;
    let mut boundary = true;
    while let Some(c) = rest.chars().next() {
        let digits = if boundary && c == 'F' {
            let after = &rest[1..];
            after.len() - after.trim_start_matches(|c: char| c.is_ascii_digit()).len()
        } else {
            0
        };
        let id = rest.get(1..=digits).and_then(|d| d.parse::<u64>().ok());
        match id {
            Some(id) if matches!(rest[digits + 1..].chars().next(), Some(':' | '.')) => {
                out.push('F');
                out.push_str(&id.saturating_add(offset).to_string());
                rest = &rest[digits + 1..];
                boundary = false;
            }
            _ => {
                out.push(c);
                rest = &rest[c.len_utf8()..];
                boundary = matches!(c, '|' | '[' | ',' | '@' | '(');
            }
        }
    }
    out
}

#[cfg(test)]
#[path = "projection_tests.rs"]
mod tests;
