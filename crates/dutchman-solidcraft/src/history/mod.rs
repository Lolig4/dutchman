//! The model's feature history, as SolidCraft parametric features.
//!
//! Mapping stops body-building history at its first blocker, retaining independent sketches.
//! The writer keeps this editable prefix hidden beside an import of the final B-rep.
//!
//! The mapping reads the model in CADIR's documented JSON form (`docs/cad-ir.md` in cadmpeg),
//! the stable contract cadmpeg publishes, rather than its Rust accessors. It knows the wire
//! versions in [`IR_VERSIONS`] and refuses others rather than misread them.

pub(crate) mod as_written;
pub(crate) mod base;
mod blend;
mod blocks;
pub(crate) mod bridge;
mod cap;
mod chain;
mod constraints;
mod corner_join;
mod crossing;
pub(crate) mod crosslink;
mod curved_face;
mod datum;
pub(crate) mod delete_face;
mod delete_rule;
mod dof;
mod draft;
mod edge_path;
mod extrude;
mod face_profile;
pub(crate) mod faces;
pub(crate) mod fillet_sides;
pub(crate) mod foreign_copy;
mod helix;
mod helpers;
mod hole;
pub(crate) mod infer;
mod loft;
pub(crate) mod lost_bodies;
mod modify;
mod move_body;
mod move_face;
pub(crate) mod moved;
mod new_piece;
pub(crate) use new_piece::Emptied;
pub(crate) mod params;
mod pattern;
mod primitive;
mod profile;
mod profile_group;
mod projection;
mod recorded;
mod recovered_pool;
pub(crate) mod recovered_profile;
mod reference;
mod refusal;
mod region_points;
mod revolve;
mod sheet;
mod shell;
mod sketch;
mod solved;
mod source_region;
mod spatial;
pub(crate) mod stored_states;
mod sweep;
mod thin;
mod thread;
mod wire;

pub(crate) use blend::arrangements;
pub(crate) use extrude::{rebuild_outside, OUTSIDE_BOUNDS, OUTSIDE_TARGETS};
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use dutchman_core::{FeatureOutcome, FeatureStatus, Model, Report, Severity};
use serde_json::{json, Value};

/// Accepted document versions. In-memory models use cadmpeg's current v11 serializer;
/// topology homes and enum payloads are read in that serializer's wire layout.
const IR_VERSIONS: [&str; 6] = ["6", "7", "8", "9", "10", "11"];

/// The reason of a feature that is not mapped because an earlier one blocks the history.
pub(crate) const AFTER_BLOCKER: &str =
    "after the first blocking feature; kept in the imported final shape";

/// Where a history cut short on request stops, read as "history stopped at ...".
const CUT_STOP: &str = "the feature where its history was cut on request";
/// What `History::measured` holds for a face or body edit that the source recorded bodies
/// around: its replay has to give the body recorded after it.
pub(crate) const EDIT_KIND: &str = "edit of a recorded body";

/// What `History::measured` holds for an extrude of a cylinder wall: its flat region is no face
/// of the body, so only the body recorded after it can confirm it.
pub(crate) const WALL_KIND: &str = "flat region of a cylinder wall";

/// The label of a removal written for a cut that left nothing of a body.
pub(crate) const REMOVAL_KIND: &str = "removal of the body a cut empties";

/// The parameters the parts of an assembly have written, by their file and source id: the row
/// before any renaming, and the name it stands under.
pub(crate) type WrittenParams = BTreeMap<(String, String), (Value, String)>;

/// A replayable history: SolidCraft parameters and features in timeline order.
#[derive(Clone, Debug, Default)]
pub(crate) struct History {
    /// Imported names that previously came from STEP rather than CADIR. They
    /// must not reserve slots in the existing explicit-name allocator.
    pub(crate) default_bodies: BTreeMap<String, String>,
    /// Why the editable timeline stops before the source ends.
    pub(crate) stop: Option<String>,
    /// The names SolidCraft gives the bodies the retained features make, once a replay of
    /// them has shown it; `None` when no replay did. A partial history takes them away again
    /// before the imported final shape, which needs every name.
    pub(crate) replayed_bodies: Option<Vec<String>>,
    /// The name of the first source feature the editable timeline does not hold.
    pub(crate) rest_from: Option<String>,
    /// The source row that emitted each feature, including auxiliary features.
    pub(crate) sources: BTreeMap<u64, usize>,
    /// The source feature each feature was written for, by written id.
    pub(crate) source_ids: BTreeMap<u64, String>,
    /// Delete Face steps written together: the source row their features stand under, and the
    /// first row of the group, which a history cut there cuts from.
    pub(crate) grouped: BTreeMap<usize, usize>,
    /// For an extrude written for a Delete Face: that step with the source's own pick.
    pub(crate) as_picked: BTreeMap<u64, Value>,
    /// The source rows whose fillet was written as two, one per side of its edges.
    pub(crate) split_fillets: std::collections::BTreeSet<usize>,
    /// Native sketch identities for emitted sketches, including independent references.
    pub(crate) sketch_sources: BTreeMap<u64, String>,
    /// The centers of the bodies the source stores in the state right after a feature, by the
    /// id of the feature it became. Absent when the source doesn't say, which is not "none".
    pub(crate) stored_bodies: BTreeMap<u64, Vec<crate::verify::StoredBody>>,
    /// The bodies a Fusion design stores right after a feature whose own proof needs its result,
    /// by the id of the feature it became.
    pub(crate) stored_results: BTreeMap<u64, Vec<crate::verify::StoredBody>>,
    /// The bodies a Fusion design stores after a source row, for the step-by-step check. Filled
    /// by [`stored_states::measure`] once a history is about to be kept in part.
    pub(crate) stored_states:
        BTreeMap<usize, dutchman_core::design_history::states::measures::StoredStep>,
    /// The source rows with a stored body only SolidCraft could measure, imported alone: the
    /// same tool then stands on both sides of the comparison.
    pub(crate) measured_alone: BTreeSet<usize>,
    /// Of each source row, the bodies its feature made or changed and their number of faces when
    /// those of one surface count once ([`recovered_profile::merged_faces`]).
    pub(crate) shown_faces: BTreeMap<usize, Vec<(String, Option<u64>)>>,
    /// The features whose changed bodies all have a recorded volume.
    pub(crate) changed_volumes: BTreeSet<u64>,
    pub(crate) params: Vec<Value>,
    /// The name each source parameter of `params` was given, by the parameter's source id.
    /// Two histories that carry the same source parameter (a sketch a component uses from
    /// another) hold it under the same id.
    pub(crate) param_ids: BTreeMap<String, String>,
    pub(crate) features: Vec<Value>,
    /// The looks of the bodies the history makes, by body name.
    pub(crate) looks: BTreeMap<String, Value>,
    /// Looks of faces of those bodies that differ from their body's, as SolidCraft face looks
    /// (a point on the face, in the frame the body is built in: the design's, or its
    /// component's inside an assembly, which SolidCraft applies to every occurrence).
    pub(crate) face_looks: Vec<Value>,
    /// The sheet rules its sheet-metal features use, as SolidCraft stores them.
    pub(crate) sheet_rules: Vec<Value>,
    /// The id the next feature after the history takes.
    pub(crate) next_id: u64,
    /// New pattern instance sets must fall back if an attempted replay cannot finish.
    pub(crate) pattern_replay_required: bool,
    /// Newly mapped topological picks cannot replace the original after an inconclusive check.
    pub(crate) topological_replay_required: bool,
    pub(crate) native_loft_replay_required: bool,
    /// Source features that became SolidCraft features or needed none.
    pub(crate) mapped: usize,
    /// Of those, the ones that needed no feature: a component insert, a joint, a default plane.
    pub(crate) not_needed: usize,
    /// Of those, the ones kept that re-apply to a base body already holding their result.
    pub(crate) reapplied: usize,
    /// Source features whose recorded result was imported, not rebuilt.
    pub(crate) imported: usize,
    /// The imports that bridge a step: unlike other imports, later checkpoints do not take
    /// their bodies as source evidence.
    pub(crate) bridged: BTreeSet<u64>,
    /// Active source features.
    pub(crate) total: usize,
    /// Features whose input edges or faces wait for SolidCraft's replay before them
    /// ([`prove_blends`]); until then each has no body.
    pub(crate) blends: Vec<blend::Pending>,
    /// Sketches with curves the source projected, waiting to be linked ([`link_projections`]).
    pub(crate) projections: Vec<projection::Pending>,
    /// Those of them with no source among their own part's bodies ([`crosslink`]).
    pub(crate) unlinked: Vec<crosslink::Unlinked>,
    /// Sketches with holds for the freedom their source leaves ([`dof`]), and the ids of those.
    pub(crate) holds: Vec<(u64, Vec<String>)>,
    /// Ids of sketch features whose source sketch is hidden in the source.
    pub(crate) hidden: Vec<u64>,
    /// Ids of sketch features whose source sketch the source states visible.
    pub(crate) shown: Vec<u64>,
    /// Whether the source program hides a sketch a later feature builds on, unless the user
    /// shows it (SolidWorks, Inventor, Solid Edge, FreeCAD, Alibre and Creo do).
    pub(crate) hides_absorbed: bool,
    /// Names of the bodies the history builds that the source hides (a Fusion body with its
    /// eye off). Imported bodies stay hidden through their STEP's INVISIBILITY; a body the
    /// history rebuilds has no STEP of its own, so the writer lists it in
    /// `visibility.hidden_bodies` instead.
    pub(crate) hidden_bodies: Vec<String>,
    /// Ids of features whose source profile is the whole of a sketch with more than one
    /// profile. Which of them it takes isn't stated, so each is kept only when SolidCraft's
    /// check confirms the replay ([`History::first_unconfirmed`]).
    pub(crate) unconfirmed: BTreeSet<u64>,
    /// What Dutchman inferred for each feature by measuring every candidate ([`infer`]).
    /// A final shape that differs from the source suspects these features as it suspects
    /// unconfirmed profiles, so the timeline keeps no more than it would without them.
    pub(crate) measured: BTreeMap<u64, &'static str>,
    /// The body each removal written for an emptying cut has to take away.
    pub(crate) removals: BTreeMap<u64, new_piece::Emptied>,
    /// Extrudes whose selection names curves their sketch no longer has, each with the number
    /// of bodies the source records it as making. Such a feature stays only when all of those
    /// bodies, with their volumes and face counts, are rebuilt.
    pub(crate) stale: BTreeMap<u64, usize>,
    /// Whether the recorded volumes and face counts have been walked over to the end.
    pub(crate) measures_walked: bool,
    /// The source row the mapping stopped at because SolidCraft refused the step in every way
    /// it can be read.
    pub(crate) refused_row: Option<usize>,
    /// The kept features whose rebuilt bodies agreed with a recorded volume or face count,
    /// each with the face boundaries between coplanar faces its bodies do without.
    pub(crate) compared: BTreeMap<u64, u64>,
    /// The removals the replay showed taking away the recorded body and nothing else. The
    /// bodies left have no new measures, so this is their comparison.
    pub(crate) confirmed_removals: BTreeSet<u64>,
    /// What each source row can do to the body's extent, by row, to tell whether the features
    /// after a stop can still make a retained prefix bigger ([`History::unreachable_prefix`]).
    pub(crate) growth: Vec<Growth>,
    /// The source's rollback position: how many of `features` lie before the rollback bar.
    /// The features after it are real history that stays unsuppressed and live, just past
    /// the bar, so the document's timeline marker is written there and the body the source
    /// stores is the body at the marker. `None` when the source rolls back nothing.
    pub(crate) marker: Option<usize>,
    /// The source bodies it holds under names of their own: (CADIR body id, name).
    pub(crate) named_bodies: Vec<(String, String)>,
    /// The step that takes away the bodies the source moves into other components ([`moved`]).
    pub(crate) taken_out: Option<u64>,
    /// Those bodies: (CADIR body id, name it has here).
    pub(crate) elsewhere: Vec<(String, String)>,
}

/// What a source feature can do to the extent of the bodies before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Growth {
    /// It changes no geometry (a sketch, a datum plane, a suppressed feature).
    Inert,
    /// It only removes material: a cut, an intersection.
    Removes,
    /// A fillet or chamfer: it rounds or fills edges, and stays inside the box of the body
    /// it rounds. Its volume change is not bounded here.
    Rounds,
    /// It may build material beyond the earlier bodies, or this is not known.
    Builds,
}

/// Suppresses every feature of `features` that builds or changes a body, leaving sketches,
/// datums and the like live. The features still rebuild when the user unsuppresses them;
/// until then a hidden editable-history copy produces no body of its own, so an export or
/// a measure of the design sees each part once, as the visible original.
pub(crate) fn suppress_bodies(features: &mut [Value]) {
    for feature in features {
        let kind = feature.get("type").and_then(Value::as_str).unwrap_or("");
        let leaves_bodies = kind.starts_with("datum")
            || matches!(
                kind,
                "sketch"
                    | "spatial_sketch"
                    | "tree_node"
                    | "reference_image"
                    | "cosmetic_thread"
                    | "plane"
                    | "axis"
                    | "point"
            )
            || kind.ends_with("_plane")
            || kind.ends_with("_axis");
        if !leaves_bodies {
            if let Some(fields) = feature.as_object_mut() {
                fields.insert("suppressed".to_owned(), Value::Bool(true));
            }
        }
    }
}

/// What `feature` can do to the extent of the bodies before it.
fn growth_of(feature: &Value) -> Growth {
    if feature.get("suppressed").and_then(Value::as_bool) == Some(true)
        || unchanged_geometry(feature)
    {
        return Growth::Inert;
    }
    let kind = kind(feature);
    if kind.starts_with("datum")
        || matches!(
            kind.as_str(),
            "sketch" | "spatial_sketch" | "tree_node" | "reference_image" | "cosmetic_thread"
        )
    {
        return Growth::Inert;
    }
    match kind.as_str() {
        "fillet" | "chamfer" => Growth::Rounds,
        "extrude" | "revolve"
            if matches!(
                operation(feature).get("op").and_then(Value::as_str),
                Some("cut" | "intersect")
            ) =>
        {
            Growth::Removes
        }
        _ => Growth::Builds,
    }
}

/// The bodies the source stores right after `feature`, to compare its replay with. A base
/// feature written with its body as the design ends doesn't hold that state (later features
/// changed the body), so there is nothing at that point to compare it with.
fn compared_state(
    outcome: &FeatureOutcome,
    feature: &Value,
) -> Option<Vec<crate::verify::StoredBody>> {
    if outcome.final_body {
        return None;
    }
    stored_body_centers(feature)
}

/// Measure a complete single polyhedral body from the captured output, rather
/// than reading the final body's geometry or legacy checkpoint properties.
fn captured_centers(feature: &Value, ctx: &Context) -> Option<Vec<crate::verify::StoredBody>> {
    use cadmpeg_ir::design::refs::{Evaluated, Member, Position};
    let ir = &ctx.source?.ir;
    let id = feature.get("id")?.as_str()?;
    if ir.design.evaluations.len() > 100_000 {
        return None;
    }
    let mut candidates = ir.design.evaluations.iter().filter(|evaluation| {
        evaluation.content.is_some()
            && matches!(&evaluation.of,
            Evaluated::State(Position::After(Member::Feature(feature))) if feature.as_str() == id)
    });
    let evaluation = candidates.next()?;
    if candidates.next().is_some() {
        return None;
    }
    // A source-reference-only cache may bind final geometry to an earlier body
    // identity. It is useful for selection, but is not a neutral checkpoint proof.
    if evaluation.native_ref.is_some() {
        return None;
    }
    let content = evaluation.content.as_ref()?;
    if !matches!(
        &content.base,
        cadmpeg_ir::design::evaluation::StateBase::Empty
    ) || !content.delta.poses.is_empty()
        || !content.delta.instance_bodies.is_empty()
    {
        return None;
    }
    if !matches!(
        &evaluation.status,
        cadmpeg_ir::design::evaluation::EvaluationStatus::Current
    ) {
        return None;
    }
    let state = ctx.states()?.resolved_state(evaluation)?;
    let topology = state.records();
    if [
        topology.points.len(),
        topology.vertices.len(),
        topology.edges.len(),
        topology.coedges.len(),
        topology.loops.len(),
        topology.faces.len(),
        topology.shells.len(),
        topology.regions.len(),
        topology.bodies.len(),
        topology.curves.len(),
        topology.surfaces.len(),
    ]
    .into_iter()
    .any(|size| size > 4096)
    {
        return None;
    }
    let records = serde_json::to_value(state.records()).ok()?;
    checkpoint_centers(&records)
}

fn checkpoint_centers(records: &Value) -> Option<Vec<crate::verify::StoredBody>> {
    let rows = |arena: &str| records.get(arena)?.as_array();
    if records
        .as_object()?
        .values()
        .filter_map(Value::as_array)
        .any(|rows| rows.len() > 4096)
        || rows("bodies")?.len() != 1
        || rows("bodies")?.first()?.get("kind")?.as_str()? != "solid"
        || rows("shells")?.iter().any(|shell| {
            shell
                .get("members")
                .and_then(Value::as_array)
                .is_none_or(|members| !members.is_empty())
        })
        || rows("faces")?.is_empty()
        || rows("edges")?.is_empty()
        || rows("points")?.is_empty()
        || rows("surfaces")?.iter().any(|surface| {
            surface.pointer("/geometry/kind").and_then(Value::as_str) != Some("solved")
                || surface
                    .pointer("/geometry/value/kind")
                    .and_then(Value::as_str)
                    != Some("plane")
        })
        || rows("curves")?.iter().any(|curve| {
            curve.pointer("/geometry/kind").and_then(Value::as_str) != Some("solved")
                || curve
                    .pointer("/geometry/value/kind")
                    .and_then(Value::as_str)
                    != Some("line")
        })
    {
        return None;
    }
    // A partial/open cache is not a complete box. Require closed edge incidence
    // and every positional record to be attached to this body's topology.
    for (arena, path, target) in [
        ("regions", "/body", "bodies"),
        ("shells", "/region", "regions"),
        ("faces", "/shell", "shells"),
        ("loops", "/face", "faces"),
        ("coedges", "/owner_loop", "loops"),
        ("coedges", "/edge", "edges"),
        ("edges", "/ends/start", "vertices"),
        ("edges", "/ends/end", "vertices"),
        ("vertices", "/point", "points"),
        ("faces", "/surface", "surfaces"),
        ("edges", "/carrier/curve", "curves"),
    ] {
        let known: BTreeSet<_> = rows(target)?
            .iter()
            .filter_map(|record| record.get("id").and_then(Value::as_str))
            .collect();
        for row in rows(arena)? {
            if !known.contains(row.pointer(path)?.as_str()?) {
                return None;
            }
        }
    }
    let mut incidence = BTreeMap::<&str, usize>::new();
    for coedge in rows("coedges")? {
        let count = incidence.entry(coedge.get("edge")?.as_str()?).or_default();
        *count = count.checked_add(1)?;
    }
    for edge in rows("edges")? {
        if incidence.get(edge.get("id")?.as_str()?).copied() != Some(2) {
            return None;
        }
    }
    let vertices: BTreeSet<_> = rows("edges")?
        .iter()
        .flat_map(|edge| {
            [
                edge.pointer("/ends/start").and_then(Value::as_str),
                edge.pointer("/ends/end").and_then(Value::as_str),
            ]
        })
        .flatten()
        .collect();
    let points: BTreeSet<_> = rows("vertices")?
        .iter()
        .filter(|vertex| {
            vertex
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| vertices.contains(id))
        })
        .filter_map(|vertex| vertex.get("point").and_then(Value::as_str))
        .collect();
    for point in rows("points")? {
        if !points.contains(point.get("id")?.as_str()?) {
            return None;
        }
    }
    let edges: BTreeMap<_, _> = rows("edges")?
        .iter()
        .filter_map(|edge| Some((edge.get("id")?.as_str()?, edge)))
        .collect();
    let coedges: BTreeMap<_, _> = rows("coedges")?
        .iter()
        .filter_map(|coedge| Some((coedge.get("id")?.as_str()?, coedge)))
        .collect();
    for face in rows("faces")? {
        let id = face.get("id")?.as_str()?;
        let owned: BTreeSet<_> = rows("loops")?
            .iter()
            .filter(|ring| ring.get("face").and_then(Value::as_str) == Some(id))
            .filter_map(|ring| ring.get("id").and_then(Value::as_str))
            .collect();
        let loops = face.get("loops")?;
        let named: BTreeSet<_> = match loops.get("kind")?.as_str()? {
            "unspecified" => loops
                .get("loops")?
                .as_array()?
                .iter()
                .map(Value::as_str)
                .collect::<Option<_>>()?,
            "classified" => std::iter::once(loops.get("outer")?)
                .chain(loops.get("inner")?.as_array()?)
                .map(Value::as_str)
                .collect::<Option<_>>()?,
            _ => return None,
        };
        if owned.is_empty() || owned != named {
            return None;
        }
    }
    for ring in rows("loops")? {
        let id = ring.get("id")?.as_str()?;
        if ring.pointer("/boundary/kind")?.as_str()? != "ring" {
            return None;
        }
        let boundary = ring.pointer("/boundary/coedges")?.as_array()?;
        if boundary.len() < 3
            || rows("coedges")?
                .iter()
                .filter(|coedge| coedge.get("owner_loop").and_then(Value::as_str) == Some(id))
                .count()
                != boundary.len()
        {
            return None;
        }
        let mut ends = Vec::new();
        let mut seen = BTreeSet::new();
        for member in boundary {
            let coedge = coedges.get(member.as_str()?)?;
            if coedge.get("owner_loop")?.as_str()? != id {
                return None;
            }
            let edge_id = coedge.get("edge")?.as_str()?;
            if !seen.insert(edge_id) {
                return None;
            }
            let edge = edges.get(edge_id)?;
            ends.push((
                edge.pointer("/ends/start")?.as_str()?,
                edge.pointer("/ends/end")?.as_str()?,
            ));
        }
        let (start, end) = ends.first().copied()?;
        let closes = |start, mut at| {
            for (a, b) in ends.iter().skip(1) {
                if at == *a {
                    at = *b;
                } else if at == *b {
                    at = *a;
                } else {
                    return false;
                }
            }
            at == start
        };
        if !closes(start, end) && !closes(end, start) {
            return None;
        }
    }
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    for point in rows("points")? {
        for (index, key) in ["x", "y", "z"].iter().enumerate() {
            let value = point.get("position")?.get(key)?.as_f64()?;
            if !value.is_finite() {
                return None;
            }
            let lo = min.get_mut(index)?;
            *lo = lo.min(value);
            let hi = max.get_mut(index)?;
            *hi = hi.max(value);
        }
    }
    let center = [
        min.first()? * 0.5 + max.first()? * 0.5,
        min.get(1)? * 0.5 + max.get(1)? * 0.5,
        min.get(2)? * 0.5 + max.get(2)? * 0.5,
    ];
    Some(vec![crate::verify::StoredBody {
        complete: false,
        merged: None,
        volume_bound: 0.0,
        lengths: Some([
            max.first()? - min.first()?,
            max.get(1)? - min.get(1)?,
            max.get(2)? - min.get(2)?,
        ]),
        center,
        exact: true,
        volume: None,
        faces: None,
    }])
}

/// Whether `feature`'s profile is a whole sketch that has more than one profile. cadmpeg
/// doesn't say which of them such a reference takes: a cut that took them all can remove
/// the body Fusion keeps.
fn whole_of_several(feature: &Value, ctx: &Context) -> bool {
    let Some(profile) = operation(feature).get("profile") else {
        return false;
    };
    let profile = profile::planar(profile);
    profile.get("kind").and_then(Value::as_str) == Some("sketch")
        && profile
            .get("value")
            .and_then(Value::as_str)
            .is_some_and(|sketch| profile::profile_count(ctx, sketch) > 1)
}

/// The bodies the source stores in the state right after `feature`: the centers of their
/// boxes, from `id:x,y,z;id:x,y,z` in its `body_centers`, each exact when its id is in
/// `body_centers_exact`. `None` when it has none, which is unknown, when an entry can't be
/// read, or when `body_centers_incomplete` names any body whose center rests on incomplete
/// edge evidence, even if that body has a center entry.
fn stored_body_centers(feature: &Value) -> Option<Vec<crate::verify::StoredBody>> {
    let property = |name: &str| {
        feature
            .pointer(&format!("/source_properties/{name}"))
            .and_then(Value::as_str)
    };
    if property("body_centers_incomplete")
        .is_some_and(|ids| ids.split(';').any(|id| !id.trim().is_empty()))
    {
        return None;
    }
    let exact: std::collections::BTreeSet<&str> = property("body_centers_exact")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .collect();
    let centers = property("body_centers")?
        .split(';')
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            let (id, point) = entry.rsplit_once(':')?;
            let point: Vec<f64> = point
                .split(',')
                .map(|value| value.trim().parse::<f64>().ok().filter(|v| v.is_finite()))
                .collect::<Option<_>>()?;
            Some(crate::verify::StoredBody {
                lengths: None,
                center: <[f64; 3]>::try_from(point).ok()?,
                exact: exact.contains(id.trim()),
                volume: None,
                volume_bound: 0.0,
                faces: None,
                merged: None,
                complete: false,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    (!centers.is_empty()).then_some(centers)
}

/// The volumes of the bodies the source recorded right after `feature`, for a profile that was
/// recovered from them and has to rebuild them.
fn stored_body_volumes(feature: &Value, ctx: &Context, centers: &mut [crate::verify::StoredBody]) {
    let property = feature
        .pointer("/source_properties/body_centers")
        .and_then(Value::as_str);
    let (Some(id), Some(ids)) = (feature.get("id").and_then(Value::as_str), property) else {
        return;
    };
    let produced: Vec<&Value> = ctx
        .arena("history_bodies")
        .iter()
        .filter(|body| body.get("produced_by").and_then(Value::as_str) == Some(id))
        .collect();
    // A feature that works on several bodies pairs its recorded bodies with the stored ones
    // by slot.
    let edit = edits_a_recorded_body(operation_kind(feature));
    let several = ids.split(';').filter(|entry| !entry.is_empty()).count() > 1;
    if produced.len() > 1 || edit || several {
        for (entry, center) in ids
            .split(';')
            .filter(|entry| !entry.is_empty())
            .zip(centers.iter_mut())
        {
            let measures = entry
                .rsplit_once(':')
                .and_then(|(key, _)| recovered_pool::measures(ctx, id, key));
            if let Some((volume, faces, merged)) = measures {
                center.merged = merged;
                center.volume = volume.map(|found| found.volume);
                center.volume_bound = volume.map_or(0.0, |found| found.bound);
                center.faces = faces;
            }
        }
        return;
    }
    // A recovered profile comes from the feature's one recorded body; with one stored body
    // beside it, the two are the same.
    if let ([body], 1, [center]) = (
        produced.as_slice(),
        ids.split(';').filter(|entry| !entry.is_empty()).count(),
        centers,
    ) {
        let volume = recovered_profile::volume(body);
        center.volume = volume.map(|found| found.volume);
        center.volume_bound = volume.map_or(0.0, |found| found.bound);
        center.merged = recovered_profile::merged_faces(body);
        center.faces = body
            .pointer("/topology/faces")
            .and_then(Value::as_array)
            .and_then(|faces| u64::try_from(faces.len()).ok());
    }
}

/// The recorded result bodies of an inferred feature, set on the stored bodies by slot: each
/// slot with a recorded result carries its volume and face count. A slot without one (its
/// result body was not decoded) keeps its recorded center in the comparison: the body is
/// still there after the feature. Bodies a combine consumed are trimmed before this.
pub(super) fn attach_recorded_result(
    feature: &Value,
    ctx: &Context,
    centers: &mut [crate::verify::StoredBody],
) {
    let Some(id) = feature.get("id").and_then(Value::as_str) else {
        return;
    };
    let keys = listed_slots(feature);
    if keys.len() != centers.len() {
        return;
    }
    for (key, center) in keys.iter().zip(centers) {
        if let Some((volume, faces, merged)) = recovered_pool::measures(ctx, id, key) {
            center.merged = merged;
            center.volume = volume.map(|found| found.volume);
            center.volume_bound = volume.map_or(0.0, |found| found.bound);
            center.faces = faces;
        }
    }
}

/// Gives each body `stored` after `feature` whose own volume cannot be read from the record the
/// one SolidCraft measures of it, so that the step is held to it like any other. The measured
/// body is the only one that lies where the record has it, and the record has no other body
/// there: one that could not be measured must not get its neighbour's volume. True when one was
/// given.
fn measure_unread(
    feature: &Value,
    stored: &mut [crate::verify::StoredBody],
    check: &mut infer::Check<'_>,
) -> bool {
    let unread = |body: &crate::verify::StoredBody| body.volume.is_none() && body.faces.is_some();
    let id = feature.get("id").and_then(Value::as_str);
    let Some(id) = id.filter(|_| stored.iter().any(unread)) else {
        return false;
    };
    let mut measured = check.recorded_bodies(id);
    measured.retain(|placed| stored.iter().filter(|body| placed.lies_at(body)).count() == 1);
    let mut given = false;
    for body in stored.iter_mut().filter(|body| unread(body)) {
        let mut there = measured.iter().filter(|placed| placed.lies_at(body));
        if let (Some(placed), None) = (there.next(), there.next()) {
            body.volume = placed.volume;
            body.volume_bound = 0.0;
            given |= placed.volume.is_some();
        }
    }
    given
}

/// Pair measures only with the stored B-rep at this feature, never final geometry.
fn stored_body_faces(feature: &Value, ctx: &Context, centers: &mut [crate::verify::StoredBody]) {
    use cadmpeg_ir::design::refs::{Evaluated, Member, Position};
    let (Some(source), Some(id)) = (ctx.source, feature.get("id").and_then(Value::as_str)) else {
        return;
    };
    let limits = cadmpeg_core::decode::ResourceLimits::default();
    let ir = &source.ir;
    if u64::try_from(ir.design.evaluations.len()).map_or(true, |n| n > limits.max_entities) {
        return;
    }
    let mut matches = ir.design.evaluations.iter().filter(|evaluation| {
        evaluation.content.is_some()
            && matches!(&evaluation.of, Evaluated::State(Position::After(Member::Feature(feature))) if feature.as_str() == id)
    });
    let Some(evaluation) = matches.next() else {
        return;
    };
    if matches.next().is_some() {
        return;
    }
    let Some(records) = ctx
        .states()
        .and_then(|states| states.records(evaluation.id.as_str()))
    else {
        return;
    };
    if [
        records.bodies.len(),
        records.regions.len(),
        records.shells.len(),
        records.faces.len(),
    ]
    .into_iter()
    .any(|n| u64::try_from(n).map_or(true, |n| n > limits.max_entities))
    {
        return;
    }
    // A complete captured single-body checkpoint has no legacy center string.
    // Its one body supplies the identity corresponding to the one proven center.
    let captured_entry = match (records.bodies.as_slice(), centers.len()) {
        ([body], 1) => Some(format!("{}:", body.id.as_str())),
        _ => None,
    };
    let Some(entries) = feature
        .pointer("/source_properties/body_centers")
        .and_then(Value::as_str)
        .or(captured_entry.as_deref())
    else {
        return;
    };
    for (entry, center) in entries
        .split(';')
        .filter(|entry| !entry.is_empty())
        .zip(centers)
    {
        let Some((body, _)) = entry.rsplit_once(':') else {
            continue;
        };
        let body = body.trim();
        if records
            .bodies
            .iter()
            .filter(|row| row.id.as_str() == body)
            .count()
            != 1
        {
            continue;
        }
        let regions: std::collections::BTreeSet<_> = records
            .regions
            .iter()
            .filter(|row| row.body.as_str() == body)
            .map(|row| &row.id)
            .collect();
        let shells: std::collections::BTreeSet<_> = records
            .shells
            .iter()
            .filter(|row| regions.contains(&row.region))
            .map(|row| &row.id)
            .collect();
        center.faces = u64::try_from(
            records
                .faces
                .iter()
                .filter(|row| shells.contains(&row.shell))
                .count(),
        )
        .ok();
    }
}

impl History {
    /// The timeline marker to write: the rollback position when features of the history lie
    /// past it, `None` when the marker would sit at the end.
    pub(crate) fn timeline_marker(&self) -> Option<usize> {
        self.marker.filter(|marker| *marker < self.features.len())
    }

    /// The features the source's current body is built from: those before the rollback bar.
    pub(crate) fn live_features(&self) -> &[Value] {
        let end = self.timeline_marker().unwrap_or(self.features.len());
        self.features.get(..end).unwrap_or(&self.features)
    }

    /// What the source features after this history's last body-building feature can do to its
    /// extent, when none of them can build beyond it: `Some(true)` when they only remove
    /// material, `Some(false)` when some round edges. `None` when a later feature may build,
    /// when nothing builds a body in this history, or when no feature follows.
    pub(crate) fn unreachable_prefix(&self) -> Option<bool> {
        let last = self
            .live_features()
            .iter()
            .filter(|feature| feature.get("type").and_then(Value::as_str) != Some("sketch"))
            .filter_map(|feature| self.sources.get(&feature.get("id")?.as_u64()?))
            .max()
            .copied()?;
        let after = self.growth.get(last.checked_add(1)?..)?;
        if after.contains(&Growth::Builds) || after.iter().all(|g| *g == Growth::Inert) {
            return None;
        }
        Some(!after.contains(&Growth::Rounds))
    }

    /// What the features written for source row `row` do to the bodies before them, in a word for
    /// a message, when they join, cut or intersect.
    pub(crate) fn boolean_of(&self, row: usize) -> Option<&'static str> {
        self.features.iter().rev().find_map(|feature| {
            let id = feature.get("id").and_then(Value::as_u64)?;
            if self.sources.get(&id) != Some(&row) {
                return None;
            }
            match (
                feature.get("type").and_then(Value::as_str)?,
                feature.get("operation").and_then(Value::as_str),
            ) {
                ("sketch", _) => None,
                ("hole", _) => Some("hole"),
                (_, Some("join")) => Some("join"),
                (_, Some("cut")) => Some("cut"),
                (_, Some("intersect")) => Some("intersection"),
                _ => None,
            }
        })
    }

    /// The features whose profile was recovered from the recorded bodies, in order: each id
    /// with its source row and what the source stores after it.
    pub(crate) fn recovered(&self) -> Vec<Recovered> {
        self.features
            .iter()
            .filter(|feature| feature.get("type").and_then(Value::as_str) != Some("sketch"))
            .filter_map(|feature| feature.get("id").and_then(Value::as_u64))
            .filter_map(|id| {
                let made = self.stale.get(&id).copied();
                let (edit, wall) = match self.measured.get(&id) {
                    Some(&recovered_profile::KIND) => (false, false),
                    Some(&EDIT_KIND) => (true, false),
                    Some(&WALL_KIND) => (false, true),
                    Some(&REMOVAL_KIND) => (false, false),
                    _ if made.is_some() => (false, false),
                    _ => return None,
                };
                // A selection that lost curves needs every body the feature made measured.
                let needed = made.unwrap_or(1).max(1);
                let removed = self.removals.get(&id).copied();
                let stored = self.stored_bodies.get(&id).filter(|stored| {
                    // A removal is proven by the replay around it; the bodies it leaves need
                    // no record of their own.
                    if removed.is_some() {
                        return !stored.is_empty();
                    }
                    let measured = stored
                        .iter()
                        .filter(|body| body.volume.is_some() && body.faces.is_some());
                    // A recovered profile is held to every body whose faces are recorded.
                    let unread = self.measured.get(&id) == Some(&recovered_profile::KIND)
                        && stored
                            .iter()
                            .any(|body| body.volume.is_none() && body.faces.is_some());
                    made != Some(0) && !unread && measured.count() >= needed
                });
                // An edit with no recorded bodies around it has nothing to be checked against
                // and stays as it is; a recovered profile without them is refused.
                if edit && stored.is_none() {
                    return None;
                }
                Some(Recovered {
                    id,
                    source: *self.sources.get(&id)?,
                    stored: stored.cloned(),
                    edit,
                    wall,
                    removed,
                    stale: made.is_some()
                        && self.measured.get(&id) != Some(&recovered_profile::KIND),
                })
            })
            .collect()
    }

    /// Where the source stores the bodies at the point this history ends, when its last
    /// feature that isn't a sketch says. An earlier feature's count can't speak for a later one.
    pub(crate) fn stored_bodies_at_end(&self) -> Option<&[crate::verify::StoredBody]> {
        let last = self
            .live_features()
            .iter()
            .rev()
            .find(|feature| feature.get("type").and_then(Value::as_str) != Some("sketch"))?;
        self.stored_bodies
            .get(&last.get("id").and_then(Value::as_u64)?)
            .map(Vec::as_slice)
    }

    /// Whether the source recorded the volume of every body feature `id` changes. A face count
    /// alone does not tell an extrude of one length from another.
    fn records_changed_volumes(&self, id: u64) -> bool {
        self.changed_volumes.contains(&id) && self.stored_bodies.contains_key(&id)
    }

    /// Whether the source recorded a readable volume or face count after feature `id`.
    pub(crate) fn records_measures_after(&self, id: u64) -> bool {
        self.stored_bodies.get(&id).is_some_and(|stored| {
            stored
                .iter()
                .any(|body| body.volume.is_some() || body.faces.is_some())
        })
    }

    pub(crate) fn records_measures(&self) -> bool {
        self.stored_bodies
            .keys()
            .any(|id| self.records_measures_after(*id))
    }

    /// How many kept source features that build or change bodies were not compared by volume
    /// or face count: none recorded, or no replay measured them.
    pub(crate) fn uncompared(&self) -> usize {
        let built: Vec<u64> = self
            .features
            .iter()
            .filter(|feature| feature.get("type").and_then(Value::as_str) != Some("sketch"))
            .filter_map(|feature| feature.get("id").and_then(Value::as_u64))
            .collect();
        built
            .iter()
            .enumerate()
            .filter(|(at, id)| {
                // A helper ahead of the last feature of its source row is part of that one.
                let row = self.sources.get(id);
                let helper = row.is_some()
                    && built
                        .get(at + 1)
                        .is_some_and(|next| self.sources.get(next) == row);
                !helper && !self.compared.contains_key(id) && !self.confirmed_removals.contains(id)
            })
            .count()
    }

    /// The source row of the first kept feature whose selection needs confirmation,
    /// and why it cannot stay unconfirmed. The bodies after the rows in `confirmed` were
    /// themselves found to match the source's.
    pub(crate) fn first_unconfirmed(&self, confirmed: &BTreeSet<usize>) -> Option<(usize, String)> {
        self.features.iter().find_map(|feature| {
            let id = feature.get("id").and_then(Value::as_u64)?;
            if self
                .sources
                .get(&id)
                .is_some_and(|row| confirmed.contains(row))
            {
                return None;
            }
            let name = feature.get("name").and_then(Value::as_str).unwrap_or("?");
            let why = if self.unconfirmed.contains(&id) {
                format!(
                    "feature \"{name}\": its profile is the whole of a sketch with several \
                     profiles, and SolidCraft's check could not confirm which it takes"
                )
            } else {
                let kind = self
                    .measured
                    .get(&id)
                    .filter(|kind| ![EDIT_KIND, REMOVAL_KIND].contains(kind))?;
                format!(
                    "feature \"{name}\": its {kind} was inferred by measurement, and \
                     the complete replay does not match the source"
                )
            };
            Some((*self.sources.get(&id)?, why))
        })
    }

    /// Source features that became SolidCraft features, but those that only re-apply to a base
    /// body already holding their result.
    pub(crate) fn rebuilt(&self) -> usize {
        self.mapped
            .saturating_sub(self.not_needed)
            .saturating_sub(self.reapplied)
            .saturating_sub(self.imported)
    }

    /// The counts a summary states: rebuilt features, and imported ones apart from them.
    pub(crate) fn counted(&self) -> String {
        let imported = match self.imported {
            0 => String::new(),
            n => format!(", {n} imported"),
        };
        format!(
            "{} of {} features rebuilt{imported}",
            self.rebuilt(),
            self.needing()
        )
    }

    /// Source features that need one: all active ones but those that need no feature.
    pub(crate) fn needing(&self) -> usize {
        self.total.saturating_sub(self.not_needed)
    }
}

/// Whether an operation of this kind changes one body in place, so the source's recorded body
/// after it is what its replay has to give.
fn edits_a_recorded_body(kind: Option<&str>) -> bool {
    matches!(
        kind,
        Some("delete_face" | "move_face" | "move_body" | "fillet" | "split_body")
    )
}

/// A feature checked against the bodies the source recorded after it.
pub(crate) struct Recovered {
    pub(crate) id: u64,
    pub(crate) source: usize,
    pub(crate) stored: Option<Vec<crate::verify::StoredBody>>,
    /// A face or body edit, not a profile recovered from them.
    pub(crate) edit: bool,
    /// An extrude of a cylinder wall: refused when nothing recorded can confirm it.
    pub(crate) wall: bool,
    /// An extrude mapped from a selection that names curves its sketch no longer has.
    pub(crate) stale: bool,
    /// The body a removal has to take away, leaving every other one as it was.
    pub(crate) removed: Option<new_piece::Emptied>,
}

/// Looks and explicit names for bodies carried by an Import, independent of feature history.
pub(crate) fn imported(
    model: &Model,
    step: &str,
    report: &mut Report,
    name_all: bool,
) -> Result<History, dutchman_core::Error> {
    // A STEP input goes to SolidCraft as its own text, whose names and looks the model's
    // appearance bindings do not describe.
    if model.source_step.is_some() {
        return Ok(History::default());
    }
    imported_restated(model, step, report, name_all)
}

/// Like [`imported`], for a part whose `step` was restated from its geometry (an assembly
/// part, whatever text it was read from): the model's own bindings and colors describe it.
pub(crate) fn imported_restated(
    model: &Model,
    step: &str,
    report: &mut Report,
    name_all: bool,
) -> Result<History, dutchman_core::Error> {
    if !name_all
        && model.ir.model.appearance_bindings.is_empty()
        && !model
            .ir
            .geometry
            .bodies
            .iter()
            .any(|body| body.visible == Some(false))
    {
        return Ok(History::default());
    }
    let wire = dutchman_core::ir_wire::to_value(&model.ir)
        .map_err(|err| dutchman_core::Error::Encode(format!("cannot map appearances: {err}")))?;
    let mut ctx = Context::new(wire.get("model").unwrap_or(&Value::Null))
        .with_geometry(wire.get("geometry").unwrap_or(&Value::Null));
    ctx.set_source(model);
    let ids: Vec<_> = model
        .ir
        .geometry
        .bodies
        .iter()
        .map(|body| body.id.as_str())
        .collect();
    let names = faces::import_names(&mut ctx, &ids, Some(step));
    let face_looks = faces::looks(&mut ctx, report);
    let hidden_bodies = hidden_bodies(&ctx);
    Ok(History {
        features: if names.is_empty() {
            Vec::new()
        } else {
            vec![serde_json::json!({"body_names": names})]
        },
        looks: ctx.looks,
        face_looks,
        hidden_bodies,
        default_bodies: ctx.default_bodies,
        ..History::default()
    })
}

/// What one source feature becomes.
enum Mapped {
    /// SolidCraft needs no feature for it (a principal datum plane).
    Nothing,
    /// This SolidCraft feature.
    Feature(Value),
    /// Written with an earlier feature (an attached plate's bend).
    Consumed,
}

impl History {
    /// Names inferred from a STEP default select looks, but must not override
    /// the import's existing naming behavior or its automatic body numbering.
    pub(crate) fn preserve_import_names(&mut self) {
        for feature in &mut self.features {
            if feature
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|kind| kind != "import")
            {
                continue;
            }
            let defaults = feature
                .get("body_names")
                .and_then(Value::as_array)
                .is_some_and(|names| {
                    !names.is_empty()
                        && names.iter().all(|name| {
                            name.as_str()
                                .is_some_and(|name| self.default_bodies.contains_key(name))
                        })
                });
            if defaults {
                if let Some(fields) = feature.as_object_mut() {
                    fields.remove("body_names");
                }
            }
        }
    }

    /// Keep a multi-root original distinct from the editable prefix's body names.
    pub(crate) fn namespace_import_bodies(&mut self, document: &str) {
        let rename = |name: &str| format!("{document} ({name})");
        for feature in &mut self.features {
            if let Some(names) = feature.get_mut("body_names").and_then(Value::as_array_mut) {
                for name in names {
                    if let Some(old) = name.as_str() {
                        *name = Value::String(rename(old));
                    }
                }
            }
        }
        self.looks = std::mem::take(&mut self.looks)
            .into_iter()
            .map(|(name, look)| (rename(&name), look))
            .collect();
        for name in &mut self.hidden_bodies {
            *name = rename(name);
        }
        for face in &mut self.face_looks {
            if let Some(name) = face.get_mut("body") {
                if let Some(old) = name.as_str() {
                    *name = Value::String(rename(old));
                }
            }
        }
        // The new names are explicit; they must not be removed as STEP defaults.
        self.default_bodies.clear();
    }

    pub(crate) fn import_body_names(&self) -> Option<&Value> {
        self.features.first()?.get("body_names").filter(|names| {
            names.as_array().is_some_and(|names| {
                names.iter().all(|name| {
                    name.as_str()
                        .is_some_and(|name| !self.default_bodies.contains_key(name))
                })
            })
        })
    }

    /// Moves the history into component `component` of a design whose features so far end
    /// before id `offset + 1`: every id and sketch reference shifts by `offset`, and each
    /// parameter whose name is in `taken` is renamed (prefixed with `prefix`) everywhere it is
    /// used. The names it ends up with are added to `taken`.
    pub(crate) fn relocate(
        &mut self,
        offset: u64,
        component: u64,
        prefix: &str,
        taken: &mut std::collections::BTreeSet<String>,
    ) {
        self.relocate_with(offset, component, prefix, taken, &BTreeMap::new());
    }

    /// [`Self::relocate`] for one of several parts of the design `file`. A parameter another of
    /// them wrote already, such as a dimension of a sketch both use, is not written again: what
    /// uses it here follows the one that stands. `written` holds those parameters.
    pub(crate) fn relocate_part(
        &mut self,
        offset: u64,
        component: u64,
        prefix: &str,
        taken: &mut BTreeSet<String>,
        file: Option<&str>,
        written: &mut WrittenParams,
    ) {
        let Some(file) = file else {
            return self.relocate(offset, component, prefix, taken);
        };
        let own: BTreeMap<String, Value> = self
            .params
            .iter()
            .filter_map(|row| Some((row.get("name")?.as_str()?.to_owned(), row.clone())))
            .collect();
        let mut shared = BTreeMap::new();
        for (id, name) in &self.param_ids {
            let known = written.get(&(file.to_owned(), id.clone()));
            if let Some((_, stands)) = known.filter(|(row, _)| own.get(name) == Some(row)) {
                shared.insert(name.clone(), stands.clone());
            }
        }
        // One that names a parameter written again here has another meaning.
        loop {
            let again: BTreeMap<String, String> = own
                .keys()
                .filter(|name| !shared.contains_key(*name))
                .map(|name| (name.clone(), String::new()))
                .collect();
            let before = shared.len();
            shared.retain(|name, _| {
                let expr = own.get(name).and_then(|row| row.get("expr")?.as_str());
                expr.is_none_or(|expr| params::rename_in(expr, &again) == expr)
            });
            if shared.len() == before {
                break;
            }
        }
        let renamed = self.relocate_with(offset, component, prefix, taken, &shared);
        for (id, name) in &self.param_ids {
            if let Some(row) = own.get(name) {
                let stands = renamed.get(name).unwrap_or(name).clone();
                written
                    .entry((file.to_owned(), id.clone()))
                    .or_insert_with(|| (row.clone(), stands));
            }
        }
    }

    /// Relocates, with the parameters of `shared` left out and their uses given the name there.
    /// The new names of the parameters that did not keep theirs.
    fn relocate_with(
        &mut self,
        offset: u64,
        component: u64,
        prefix: &str,
        taken: &mut BTreeSet<String>,
        shared: &BTreeMap<String, String>,
    ) -> BTreeMap<String, String> {
        for sketch in &mut self.unlinked {
            sketch.pending.sketch = sketch.pending.sketch.saturating_add(offset);
        }
        self.params.retain(|row| {
            let name = row.get("name").and_then(Value::as_str);
            !name.is_some_and(|name| shared.contains_key(name))
        });
        self.sketch_sources = std::mem::take(&mut self.sketch_sources)
            .into_iter()
            .filter_map(|(id, source)| Some((id.checked_add(offset)?, source)))
            .collect();
        self.source_ids = std::mem::take(&mut self.source_ids)
            .into_iter()
            .filter_map(|(id, source)| Some((id.checked_add(offset)?, source)))
            .collect();
        let mut renamed = shared.clone();
        for param in &self.params {
            let Some(name) = param.get("name").and_then(Value::as_str) else {
                continue;
            };
            let mut new = name.to_owned();
            let mut n = 1;
            while taken.contains(&new) {
                new = if n == 1 {
                    format!("{prefix}_{name}")
                } else {
                    format!("{prefix}_{name}_{n}")
                };
                n += 1;
            }
            taken.insert(new.clone());
            if new != name {
                renamed.insert(name.to_owned(), new);
            }
        }
        for param in &mut self.params {
            if let Some(fields) = param.as_object_mut() {
                if let Some(name) = fields.get("name").and_then(Value::as_str) {
                    let name = renamed
                        .get(name)
                        .cloned()
                        .unwrap_or_else(|| name.to_owned());
                    fields.insert("name".to_owned(), Value::String(name));
                }
                if let Some(expr) = fields.get("expr").and_then(Value::as_str) {
                    let expr = params::rename_in(expr, &renamed);
                    fields.insert("expr".to_owned(), Value::String(expr));
                }
            }
        }
        for feature in &mut self.features {
            let Some(fields) = feature.as_object_mut() else {
                continue;
            };
            if let Some(id) = fields.get("id").and_then(Value::as_u64) {
                fields.insert("id".to_owned(), Value::from(id.saturating_add(offset)));
            }
            for (key, value) in fields.iter_mut() {
                follow(key, value, offset, false);
            }
            fields.insert("component".to_owned(), Value::from(component));
            // Feature distances and angles that name a parameter follow its renaming.
            for (parent, key) in [
                ("extent", "distance"),
                ("extent", "distance2"),
                ("", "angle"),
                ("pattern", "count1"),
                ("pattern", "spacing1"),
                ("pattern", "count2"),
                ("pattern", "spacing2"),
            ] {
                let slot = if parent.is_empty() {
                    fields.get_mut(key)
                } else {
                    fields.get_mut(parent).and_then(|v| v.get_mut(key))
                };
                if let Some(slot) = slot {
                    if let Some(expr) = slot.as_str() {
                        *slot = Value::String(params::rename_in(expr, &renamed));
                    }
                }
            }
            for expression in fields
                .get_mut("sketch")
                .and_then(|sketch| sketch.get_mut("patterns"))
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
                .filter_map(|pattern| pattern.get_mut("expressions")?.as_object_mut())
                .flat_map(|expressions| expressions.values_mut())
            {
                if let Some(expr) = expression.as_str() {
                    *expression = Value::String(params::rename_in(expr, &renamed));
                }
            }
            for key in ["constraints", "wire_constraints"] {
                if let Some(constraints) = fields
                    .get_mut("sketch")
                    .and_then(|sketch| sketch.get_mut(key))
                    .and_then(Value::as_array_mut)
                {
                    for constraint in constraints {
                        let param = constraint.get("param").and_then(Value::as_str);
                        if let Some(new) = param.and_then(|p| renamed.get(p)).cloned() {
                            if let Some(fields) = constraint.as_object_mut() {
                                fields.insert("param".to_owned(), Value::String(new));
                            }
                        }
                    }
                }
            }
        }
        for id in self.hidden.iter_mut().chain(self.shown.iter_mut()) {
            *id = id.saturating_add(offset);
        }
        self.next_id = self.next_id.saturating_add(offset);
        renamed
    }

    /// The ids of the sketch features some feature of the history is built on.
    fn used_sketches(&self) -> std::collections::BTreeSet<u64> {
        let mut used = std::collections::BTreeSet::new();
        for feature in &self.features {
            for key in ["sketch", "path_sketch"] {
                if let Some(id) = feature.get(key).and_then(Value::as_u64) {
                    used.insert(id);
                }
            }
            for key in ["sections", "rails"] {
                for row in feature
                    .get(key)
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    if let Some(id) = row.get("sketch").and_then(Value::as_u64) {
                        used.insert(id);
                    }
                }
            }
        }
        used
    }

    /// The sketch features no feature of the history is built on, in timeline order: with a
    /// stopped history, those whose feature is part of the imported shape, and the ones kept
    /// for reference only.
    pub(crate) fn folded_sketches(&self) -> Vec<u64> {
        let mut used = self.used_sketches();
        // A hole drills at the points of its sketch and a pattern follows the curves of its
        // path sketch, so those sketches must stay before them.
        used.extend(
            self.features
                .iter()
                .flat_map(|feature| {
                    ["/points/sketch", "/pattern/path_sketch"].map(|row| feature.pointer(row))
                })
                .flatten()
                .filter_map(Value::as_u64),
        );
        self.features
            .iter()
            .filter(|feature| feature.get("type").and_then(Value::as_str) == Some("sketch"))
            .filter_map(|feature| feature.get("id").and_then(Value::as_u64))
            .filter(|id| !used.contains(id))
            .collect()
    }

    /// The sketch features that should start hidden: those the source hides, those no
    /// feature of the history is built on (kept for reference only), and, for a program that
    /// hides absorbed sketches, those a feature is built on. A sketch the source states visible
    /// is never listed.
    pub(crate) fn hidden_sketches(&self) -> Vec<Value> {
        let used = self.used_sketches();
        self.features
            .iter()
            .filter(|feature| feature.get("type").and_then(Value::as_str) == Some("sketch"))
            .filter_map(|feature| feature.get("id").and_then(Value::as_u64))
            .filter(|id| !self.shown.contains(id))
            .filter(|id| !used.contains(id) || self.hidden.contains(id) || self.hides_absorbed)
            .map(Value::from)
            .collect()
    }

    /// The bodies features work on that no feature before them makes, by the feature's place and
    /// the operand's place in it. A piece SolidCraft splits off a body counts as made with it.
    /// `unnamed` leaves out those that may be a body an earlier feature makes without a name.
    fn unmade_bodies(&self, unnamed: bool) -> BTreeMap<(usize, usize), String> {
        let mut made: BTreeSet<&str> = BTreeSet::new();
        let mut open = false;
        let mut found = BTreeMap::new();
        for (at, feature) in self.features.iter().enumerate() {
            let lists = ["bodies", "tools", "targets"]
                .into_iter()
                .filter_map(|key| feature.get(key)?.as_array())
                .flatten();
            let singles = ["target", "body", "path_body"]
                .into_iter()
                .filter_map(|key| feature.get(key));
            let operands = lists.chain(singles).filter_map(Value::as_str);
            for (place, name) in operands.enumerate() {
                let mut body = name;
                let known = loop {
                    if made.contains(body) {
                        break true;
                    }
                    let Some((whole, number)) =
                        body.strip_suffix(')').and_then(|b| b.rsplit_once(" ("))
                    else {
                        break false;
                    };
                    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
                        break false;
                    }
                    body = whole;
                };
                if !known && !(unnamed && open) {
                    found.insert((at, place), name.to_owned());
                }
            }
            match feature.get("body_names").and_then(Value::as_array) {
                Some(names) => made.extend(names.iter().filter_map(Value::as_str)),
                None => {
                    let text = |key: &str| feature.get(key).and_then(Value::as_str);
                    // These change bodies, and make none but pieces of them.
                    open |= !matches!(
                        text("type"),
                        Some("sketch" | "fillet" | "chamfer" | "hole" | "remove")
                    ) && !matches!(text("operation"), Some("join" | "cut" | "intersect"));
                }
            }
        }
        found
    }

    /// The first source feature that would work on a body nothing before it makes once
    /// [`Self::rename_bodies`] has run with these arguments, with the reason it can't be
    /// written: SolidCraft takes such a name without an error, so the step would do nothing or
    /// something else.
    pub(crate) fn lost_body(&self, label: &str, taken: &BodyNames) -> Option<(usize, String)> {
        let mut renamed = self.clone();
        // An import keeps the names its STEP gives it, which the renaming takes out again.
        renamed.rename_bodies(label, &mut taken.clone(), false);
        for (feature, before) in renamed.features.iter_mut().zip(&self.features) {
            if feature.get("body_names").is_none() && before.get("body_names").is_some() {
                let names: Vec<String> = renamed.default_bodies.keys().cloned().collect();
                if let Some(fields) = feature.as_object_mut() {
                    fields.insert("body_names".to_owned(), json!(names));
                }
            }
        }
        let before = self.unmade_bodies(false);
        let certain = renamed.unmade_bodies(true);
        let ((at, _), name) = renamed
            .unmade_bodies(false)
            .into_iter()
            .find(|(place, _)| certain.contains_key(place) || !before.contains_key(place))?;
        let feature = self.features.get(at)?;
        let source = *self.sources.get(&feature.get("id")?.as_u64()?)?;
        let label = feature.get("name").and_then(Value::as_str).unwrap_or("?");
        Some((
            source,
            format!(
                "feature \"{label}\" works on the body \"{name}\", which no earlier feature makes"
            ),
        ))
    }

    /// Keeps CADIR's component disambiguation and STEP's numbered default names
    /// in separate allocation sets, updating features and looks together. Returns whether
    /// automatic cleanup names need another replay after renaming.
    ///
    /// The bodies of a `temporary` history are removed again or never shown: its names are kept
    /// apart from those the design holds, and take none from the bodies named after it.
    pub(crate) fn rename_bodies(
        &mut self,
        label: &str,
        taken: &mut BodyNames,
        temporary: bool,
    ) -> bool {
        let mut apart;
        let taken = if temporary {
            apart = taken.clone();
            &mut apart
        } else {
            taken
        };
        let names: std::collections::BTreeSet<String> = self
            .features
            .iter()
            .filter_map(|feature| feature.get("body_names").and_then(Value::as_array))
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        let mut renamed = BTreeMap::new();
        for name in names
            .iter()
            .filter(|name| !self.default_bodies.contains_key(*name))
        {
            let mut new = name.clone();
            let mut n = 2;
            while taken.explicit.contains(&new) {
                new = if n == 2 {
                    format!("{name} ({label})")
                } else {
                    format!("{name} ({label} {n})")
                };
                n += 1;
            }
            taken.explicit.insert(new.clone());
            if new != *name {
                renamed.insert(name.clone(), new);
            }
        }
        // Default names are allocated in import order, including multi-shape
        // products and repeated product names. They never change the explicit
        // allocator above, which did not previously see these imports.
        let mut seen = BTreeSet::new();
        for name in self
            .features
            .iter()
            .filter_map(|feature| feature.get("body_names").and_then(Value::as_array))
            .flatten()
            .filter_map(Value::as_str)
            .filter(|name| seen.insert(*name))
        {
            if let Some(base) = self.default_bodies.get(name) {
                let mut new = base.clone();
                let mut n = 2;
                while taken.all.contains(&new) {
                    new = format!("{base} ({n})");
                    n += 1;
                }
                taken.all.insert(new.clone());
                if new != name {
                    renamed.insert(name.to_owned(), new);
                }
            } else {
                taken
                    .all
                    .insert(renamed.get(name).map_or(name, String::as_str).to_owned());
            }
        }
        if renamed.is_empty() {
            self.preserve_import_names();
            return false;
        }
        // Automatic names depend on the explicit names already in the replay state.
        // Renaming an explicit body can change an automatic collision suffix, so those
        // cleanup operands must be measured again rather than textually renamed.
        let replay_cleanup = self
            .replayed_bodies
            .as_ref()
            .is_some_and(|bodies| bodies.iter().any(|name| !names.contains(name)));
        // The pieces a split leaves are named by SolidCraft after the body: `Body (1)`, and those
        // of a piece split again `Body (1) (1)`.
        let piece = |name: &str| {
            let mut body = name;
            loop {
                if names.contains(body) {
                    return None;
                }
                let (whole, number) = body.strip_suffix(')')?.rsplit_once(" (")?;
                if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                body = whole;
                if let Some(new) = renamed.get(body) {
                    return Some(format!("{new}{}", name.strip_prefix(body)?));
                }
            }
        };
        let rename = |name: &str| {
            renamed
                .get(name)
                .cloned()
                .or_else(|| piece(name))
                .unwrap_or_else(|| name.to_owned())
        };
        for feature in &mut self.features {
            for key in ["body_names", "bodies", "tools", "targets"] {
                if let Some(names) = feature.get_mut(key).and_then(Value::as_array_mut) {
                    for name in names {
                        if let Some(old) = name.as_str() {
                            *name = Value::String(rename(old));
                        }
                    }
                }
            }
            for key in ["target", "body", "path_body"] {
                if let Some(value) = feature.get_mut(key) {
                    if let Some(old) = value.as_str() {
                        *value = Value::String(rename(old));
                    }
                }
            }
            for link in projections(feature) {
                if let Some(value) = link.pointer_mut("/source/body") {
                    if let Some(old) = value.as_str() {
                        *value = Value::String(rename(old));
                    }
                }
            }
        }
        self.looks = std::mem::take(&mut self.looks)
            .into_iter()
            .map(|(name, look)| (rename(&name), look))
            .collect();
        for name in &mut self.hidden_bodies {
            *name = rename(name);
        }
        for name in self.replayed_bodies.iter_mut().flatten() {
            *name = rename(name);
        }
        for (_, name) in &mut self.elsewhere {
            *name = rename(name);
        }
        for face in &mut self.face_looks {
            if let Some(fields) = face.as_object_mut() {
                if let Some(old) = fields.get("body").and_then(Value::as_str) {
                    let new = rename(old);
                    fields.insert("body".to_owned(), Value::String(new));
                }
            }
        }
        self.default_bodies = std::mem::take(&mut self.default_bodies)
            .into_iter()
            .map(|(name, base)| (rename(&name), base))
            .collect();
        self.preserve_import_names();
        replay_cleanup
    }
}

/// Moves every reference to a feature in `value`, the field `key` of a feature or of anything in
/// one, by `offset`: a sketch by its number wherever a row names one (a profile, a hole's
/// points, a pattern's path, the sections and rails of a loft), and features in the names of
/// edges and faces. All text a projection's link holds is such a name but its body's, so that a
/// link of another kind needs nothing here; `linked` is whether `value` is in one.
fn follow(key: &str, value: &mut Value, offset: u64, linked: bool) {
    let linked = linked || key == "links";
    match value {
        // A path of no sketch has the number 0.
        Value::Number(id) if matches!(key, "sketch" | "path_sketch") => {
            if let Some(id) = id.as_u64().filter(|id| key == "sketch" || *id != 0) {
                *value = Value::from(id.saturating_add(offset));
            }
        }
        Value::String(name)
            if linked && !matches!(key, "body" | "id")
                || matches!(key, "edge_names" | "face_names") =>
        {
            *name = projection::shift_name(name, offset);
        }
        Value::Array(rows) => {
            for row in rows {
                follow(key, row, offset, linked);
            }
        }
        Value::Object(fields) => {
            for (key, value) in fields {
                follow(key, value, offset, linked);
            }
        }
        _ => {}
    }
}

/// The links of a sketch that project a face.
fn projections(feature: &mut Value) -> impl Iterator<Item = &mut Value> {
    feature
        .pointer_mut("/sketch/links")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
        .filter(|link| link.get("kind").and_then(Value::as_str) == Some("project"))
}

/// Explicit CADIR names keep their existing component disambiguation; newly
/// matched default imports use the names previously allocated by SolidCraft.
#[derive(Clone, Default)]
pub(crate) struct BodyNames {
    explicit: BTreeSet<String>,
    all: BTreeSet<String>,
}

impl BodyNames {
    pub(crate) fn add_defaults(&mut self, names: impl IntoIterator<Item = String>) {
        self.all.extend(names);
    }

    /// These names and those `history` gives its bodies, so that every one of its bodies is
    /// named after its component. SolidCraft looks a body up in the whole design: one that an
    /// edit leaves behind, or a piece of it, must not bear the name of another component's.
    pub(crate) fn with_bodies_of(&self, history: &History) -> Self {
        let mut names = self.clone();
        names.explicit.extend(
            history
                .features
                .iter()
                .filter_map(|feature| feature.get("body_names").and_then(Value::as_array))
                .flatten()
                .filter_map(Value::as_str)
                .filter(|name| !history.default_bodies.contains_key(*name))
                .map(str::to_owned),
        );
        names
    }
}

impl FromIterator<String> for BodyNames {
    fn from_iter<T: IntoIterator<Item = String>>(iter: T) -> Self {
        let explicit: BTreeSet<_> = iter.into_iter().collect();
        Self {
            all: explicit.clone(),
            explicit,
        }
    }
}

type RowIndex<'a> = OnceCell<HashMap<&'a str, &'a Value>>;
type ChildIndex<'a> = OnceCell<HashMap<&'a str, Vec<&'a Value>>>;

/// The model and what has been mapped so far.
#[derive(Clone)]
pub(crate) struct Context<'a> {
    /// Source for guarded STEP restatement of stored feature bodies.
    source: Option<&'a Model>,
    source_parameters: std::rc::Rc<OnceCell<Vec<crate::source_params::DesignParameter>>>,
    states: Option<std::rc::Rc<dutchman_core::design_history::states::StateIndex<'a>>>,
    /// The CADIR `model` object.
    model: &'a Value,
    /// Current topology, separate from the model records on CADIR v11.
    geometry: &'a Value,
    /// Typed v11 outputs paired by identity with model-history projections.
    design: &'a Value,
    /// The arenas `model` holds when it is a subset of the whole; reading another is a bug,
    /// which a debug build panics on.
    reading_only: Option<&'static [&'static str]>,
    /// Borrowed rows, indexed once on the first lookup in each arena. Geometry walks
    /// otherwise scan whole arenas for every edge, vertex and point they visit.
    rows: BTreeMap<&'a str, RowIndex<'a>>,
    children: BTreeMap<&'static str, ChildIndex<'a>>,
    target_version: crate::SolidCraftVersion,
    next_id: u64,
    /// SolidCraft parameter names by CADIR parameter id.
    params: BTreeMap<String, String>,
    /// Mapped sketches by CADIR sketch id.
    sketches: BTreeMap<String, sketch::Mapped>,
    /// Where the dimensions of each mapped sketch put its points, by CADIR sketch id.
    coordinates: BTreeMap<String, Vec<[Option<chain::Coordinate>; 2]>>,
    /// Where SolidCraft leaves the curves of the source sketches asked about, by their feature.
    solved: BTreeMap<u64, solved::Solved>,
    /// Mapped 3D sketches by CADIR spatial sketch id.
    spatial: BTreeMap<String, spatial::Mapped>,
    /// SolidCraft looks of the bodies the history makes, by body name.
    looks: BTreeMap<String, Value>,
    /// The timeline name each mapped source feature took, by CADIR feature id.
    feature_names: BTreeMap<String, String>,
    feature_ids: BTreeMap<String, u64>,
    /// Source ids of bends written with their attached plate.
    consumed_bends: std::collections::BTreeSet<String>,
    /// All features making a composite pattern's instance set, including its seeds.
    pattern_features: BTreeMap<String, Vec<String>>,
    /// Source ids of hollow coils, each written as an outer coil and a cut along it.
    hollow_coils: BTreeSet<String>,
    /// The bodies each mapped pattern of a new-body feature makes, by CADIR pattern id.
    pattern_copies: BTreeMap<String, pattern::PatternCopies>,
    pattern_replay_required: bool,
    topological_replay_required: bool,
    native_loft_replay_required: bool,
    /// The source bodies the history makes under their own names: (CADIR body id, name).
    named_bodies: Vec<(String, String)>,
    /// Bodies taken from other components, in the shape the whole design last gave them.
    operand_shapes: infer::OperandShapes,
    /// Ids in `named_bodies` that name, as a second id, a body another id already names: a
    /// captured history body registered beside the final body it becomes. An alias shares
    /// its body's name without making that name ambiguous.
    body_aliases: std::collections::BTreeSet<String>,
    /// Bodies another component's history made and the source records only as bodies of the
    /// history slots here: (history slot, name of the import that brought the body in).
    imported_slots: Vec<(u64, String)>,
    /// Whether an earlier feature made a body the history could not name. Then the one
    /// named body is not necessarily the only body, so a single-body input state cannot be
    /// taken for it.
    unnamed_bodies: bool,
    /// Bodies an earlier feature makes that the final model leaves out, under their names:
    /// ((CADIR producing feature id, feature-local body id), name).
    generated_bodies: Vec<((String, String), String)>,
    /// Trial names that must be discarded unless the complete source body check passes.
    confirming_consumed_bodies: bool,
    default_bodies: BTreeMap<String, String>,
    /// Region of each explicitly named imported shape.
    imported_regions: BTreeMap<String, String>,
    /// Bodies proven to produce no solid/surface shape in the STEP restatement.
    unwritten_bodies: BTreeSet<String>,
    /// Resolved frames of earlier nonbuilding datum planes.
    planes: BTreeMap<String, datum::Frame>,
    /// Whether a feature that builds geometry has been mapped.
    builds: bool,
    /// The sheet thicknesses (mm) its sheet-metal features use, each with its rule's name.
    sheet_rules: Vec<sheet::SheetRule>,
    /// Blends, sweep paths and face profiles waiting for SolidCraft's replay to prove them.
    blends: Vec<blend::Pending>,
    /// The sketch entities of each projection, by id.
    pub(crate) projected: Vec<projection::Projection>,
    pub(crate) projections: Vec<projection::Pending>,
    holds: Vec<(u64, Vec<String>)>,
    /// Terminal proofs acquire real feature/outcome indices only after mapping succeeds.
    terminal_faces: Vec<face_profile::Proof>,
    /// Features the feature being mapped needs before it (a sketch of a face's boundary).
    extra: Vec<Value>,
    /// Whether exactly one feature of the timeline builds geometry, so the final model's
    /// faces at its end are its own.
    sole_builder: bool,
    /// Set by the feature being mapped: its profile region was not proven against the source.
    profile_unverified: bool,
    /// Set by the feature being mapped: its profile region disagrees with the source.
    profile_mismatch: bool,
    /// Set by the feature being mapped: its to-face or to-shape end was refused on one curved
    /// face, so its stored result may stand in for it.
    curved_end: bool,
    /// Set for the feature being mapped: the arrangement of its edge sets, when it is a fillet
    /// written otherwise than the source states ([`blend::arranged`]).
    arrangement: Option<usize>,
    /// Whether SolidCraft refused the step in every way it can be read.
    refused_as_read: bool,
    /// Source ids of later features that re-apply to a base body already holding their result.
    reapplied: BTreeSet<String>,
    /// Set by a base feature being mapped with its body as the design ends.
    final_body: bool,
    /// Set by the feature being mapped: a selection the source does not record was inferred.
    inferred: Option<dutchman_core::Inferred>,
    /// The selection's label when it was chosen by measuring every candidate.
    /// A final shape that differs suspects it first.
    measured: Option<&'static str>,
    /// Set with `measured` by a recovered profile whose plane or side was chosen, not proven.
    assumed: bool,
    /// How many profiles a recovered extrude's recorded bodies fit; set by the recovery.
    recovered_among: usize,
    /// The bodies the join being mapped takes part with, named as SolidCraft's replay names them.
    /// With the slot of the body the join leaves, which is the first of them.
    replayed_targets: Option<(u64, Vec<String>)>,
    /// Set by the recovery when the profile it wrote draws the one it read another way.
    redrawn: Option<recovered_profile::Redrawn>,
    /// The outlines recovered so far for extrudes whose record still names the curves of their
    /// deleted profile, by CADIR feature id.
    recovered_outlines: BTreeMap<String, recovered_profile::Outline>,
    /// Set with `measured` by a removal written for an emptying cut.
    emptied: Option<new_piece::Emptied>,
    /// The Delete Face with the source's own pick, where the feature was written another way.
    as_picked: Option<Value>,
}

impl<'a> Context<'a> {
    fn set_source(&mut self, source: &'a Model) {
        self.source = Some(source);
        self.source_parameters = Default::default();
        self.states = Some(std::rc::Rc::new(
            dutchman_core::design_history::states::StateIndex::new(&source.ir),
        ));
    }

    fn states(&self) -> Option<&dutchman_core::design_history::states::StateIndex<'a>> {
        self.states.as_deref()
    }

    #[cfg(test)]
    fn testing(model: &'a Value) -> Self {
        Self::new(model).with_geometry(model)
    }

    fn new(model: &'a Value) -> Self {
        Context {
            source: None,
            source_parameters: Default::default(),
            states: None,
            model,
            geometry: &Value::Null,
            design: &Value::Null,
            reading_only: None,
            children: [("regions", OnceCell::new()), ("faces", OnceCell::new())]
                .into_iter()
                .collect(),
            rows: model
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(_, rows)| rows.is_array())
                .map(|(name, _)| (name.as_str(), OnceCell::new()))
                .collect(),
            target_version: crate::SolidCraftVersion::default(),
            next_id: 1,
            params: BTreeMap::new(),
            sketches: BTreeMap::new(),
            coordinates: BTreeMap::new(),
            solved: BTreeMap::new(),
            spatial: BTreeMap::new(),
            looks: BTreeMap::new(),
            feature_names: BTreeMap::new(),
            feature_ids: BTreeMap::new(),
            consumed_bends: std::collections::BTreeSet::new(),
            pattern_features: BTreeMap::new(),
            hollow_coils: BTreeSet::new(),
            pattern_copies: BTreeMap::new(),
            pattern_replay_required: false,
            topological_replay_required: false,
            native_loft_replay_required: false,
            named_bodies: Vec::new(),
            operand_shapes: Default::default(),
            body_aliases: std::collections::BTreeSet::new(),
            imported_slots: Vec::new(),
            unnamed_bodies: false,
            generated_bodies: Vec::new(),
            confirming_consumed_bodies: false,
            default_bodies: BTreeMap::new(),
            imported_regions: BTreeMap::new(),
            unwritten_bodies: BTreeSet::new(),
            planes: BTreeMap::new(),
            builds: false,
            sheet_rules: Vec::new(),
            blends: Vec::new(),
            projected: Vec::new(),
            projections: Vec::new(),
            holds: Vec::new(),
            terminal_faces: Vec::new(),
            extra: Vec::new(),
            sole_builder: false,
            profile_unverified: false,
            profile_mismatch: false,
            curved_end: false,
            arrangement: None,
            refused_as_read: false,
            reapplied: BTreeSet::new(),
            final_body: false,
            inferred: None,
            measured: None,
            assumed: false,
            recovered_among: 0,
            replayed_targets: None,
            redrawn: None,
            recovered_outlines: BTreeMap::new(),
            emptied: None,
            as_picked: None,
        }
    }

    /// The timeline name `feature` keeps: its own, numbered when an earlier feature has it,
    /// since SolidCraft refers to features by name.
    fn unique_name<'b>(
        &self,
        feature: &Value,
        preceding: impl Iterator<Item = &'b Value> + Clone,
    ) -> String {
        let base = feature
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("Feature")
            .to_owned();
        let taken = |name: &str| {
            self.feature_names.values().any(|known| known == name)
                || preceding
                    .clone()
                    .any(|feature| feature.get("name").and_then(Value::as_str) == Some(name))
        };
        numbered_name(&base, taken)
    }

    fn with_geometry(mut self, geometry: &'a Value) -> Self {
        self.geometry = geometry;
        self.rows.extend(
            geometry
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(_, rows)| rows.is_array())
                .map(|(name, _)| (name.as_str(), OnceCell::new())),
        );
        self
    }

    /// Unordered topology children, indexed from their authoritative parent pointers.
    fn children(&self, arena: &str, parent: &str, id: &str) -> &[&'a Value] {
        let Some(index) = self.children.get(arena) else {
            return &[];
        };
        let rows = index.get_or_init(|| {
            let mut rows: HashMap<&str, Vec<&Value>> = HashMap::new();
            for row in self.arena(arena) {
                if let Some(parent) = row.get(parent).and_then(Value::as_str) {
                    rows.entry(parent).or_default().push(row);
                }
            }
            rows
        });
        rows.get(id).map_or(&[], Vec::as_slice)
    }

    /// Whether a body name other than `id`'s own names another body: ids that only alias
    /// one body under its name do not.
    fn body_name_shared(&self, id: &str, name: &str) -> bool {
        !self.body_aliases.contains(id)
            && self.named_bodies.iter().any(|(other, known)| {
                other != id && known == name && !self.body_aliases.contains(other)
            })
    }

    /// Whether a body the history makes already has this name.
    fn body_name_taken(&self, name: &str) -> bool {
        self.named_bodies
            .iter()
            .map(|(_, known)| known)
            .chain(self.generated_bodies.iter().map(|(_, known)| known))
            .any(|known| known == name)
    }

    /// A feature's output in current geometry, or its own uniquely bound history state.
    fn output_body(&self, feature: &Value, id: &str) -> Option<Value> {
        if let Some(body) = self.row("bodies", id) {
            return Some(body.clone());
        }
        if !crate::VersionGate::ScopedBodies.supported(self.target_version) {
            return None;
        }
        let producer = feature.get("id")?.as_str()?;
        let made = self.states()?.made_by(producer);
        // Naming a consumed result requires the producer's sole stored body.
        // Matching one identity must not discard competing captured results.
        if made.len() != 1 {
            return None;
        }
        let mut bodies = made
            .iter()
            .filter(|body| body.id == id || body.state_of.as_deref() == Some(id));
        let nest = bodies.next()?;
        if bodies.next().is_some() {
            return None;
        }
        let records = self.states()?.topology(nest)?;
        let body = records
            .bodies
            .iter()
            .find(|body| body.id.as_str() == nest.id)?;
        serde_json::to_value(body).ok()
    }

    /// A row of a CADIR arena by id.
    fn row(&self, arena: &str, id: &str) -> Option<&'a Value> {
        let rows = self.rows.get(arena)?.get_or_init(|| {
            let mut rows = HashMap::new();
            for row in self.arena(arena) {
                if let Some(id) = row.get("id").and_then(Value::as_str) {
                    // Match the original scan's first row when ids repeat.
                    rows.entry(id).or_insert(row);
                }
            }
            rows
        });
        rows.get(id).copied()
    }

    /// The SolidCraft expression of the one parameter `feature` owns for the source kind
    /// `kind` (`AlongDistance`, `AlongAngle`) whose magnitude is `magnitude` (mm or radians):
    /// the parameter's name, inside `abs()` when the source signs it, since the feature
    /// carries its direction separately. `None` when no parameter, or several, match.
    fn owned_parameter(&self, feature: &Value, kind: &str, magnitude: f64) -> Option<String> {
        let owner = feature.get("id").and_then(Value::as_str)?;
        let value = |row: &Value| row.pointer("/value/value").and_then(Value::as_f64);
        let mut found = self.arena("parameters").iter().filter(|row| {
            row.get("owner").and_then(Value::as_str) == Some(owner)
                && row
                    .pointer("/properties/source_kind")
                    .and_then(Value::as_str)
                    == Some(kind)
                && value(row)
                    .is_some_and(|v| (v.abs() - magnitude).abs() <= 1e-6 * magnitude.max(1.0))
        });
        let row = found.next()?;
        if found.next().is_some() {
            return None;
        }
        let name = self.params.get(row.get("id").and_then(Value::as_str)?)?;
        Some(if value(row)? < 0.0 {
            format!("abs({name})")
        } else {
            name.clone()
        })
    }

    /// The SolidCraft name of the parameter the projected feature binds (its source property
    /// `bound_parameter`, the parameters' source names joined by `, `) that holds `magnitude`
    /// (mm or radians) as its own value. The name is inside `abs()` when the source signs it.
    /// `None` when no bound parameter, or several, hold that value.
    fn bound_parameter(&self, feature: &Value, magnitude: f64) -> Option<String> {
        let names = feature
            .pointer("/source_properties/bound_parameter")?
            .as_str()?;
        let mut found = None;
        let model = self.source?;
        let parameters = self
            .source_parameters
            .get_or_init(|| crate::source_params::of(model));
        for name in names.split(", ") {
            for row in parameters {
                if row.name != name {
                    continue;
                }
                let value = match row.value.as_ref()? {
                    crate::source_params::ParameterValue::Length(value)
                    | crate::source_params::ParameterValue::Angle(value) => value.get(),
                    _ => continue,
                };
                if (value.abs() - magnitude).abs() > 1e-6 * magnitude.max(1.0) {
                    continue;
                }
                let name = self.params.get(row.id.as_str())?;
                let expression = if value < 0.0 {
                    format!("abs({name})")
                } else {
                    name.clone()
                };
                if found.replace(expression).is_some() {
                    return None;
                }
            }
        }
        found
    }

    /// Notes that the sketch `copy` holds the curves the written sketch `original` projects,
    /// under the same ids, so that they are linked or fixed there too.
    fn projects_like(&mut self, original: u64, copy: u64) {
        let copies: Vec<projection::Pending> = self
            .projections
            .iter()
            .filter(|pending| pending.sketch == original)
            .map(|pending| projection::Pending {
                sketch: copy,
                ..pending.clone()
            })
            .collect();
        self.projections.extend(copies);
    }

    fn id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    /// The name of the sheet rule of `thickness` mm, made the first time it is asked for.
    fn sheet_rule(&mut self, thickness: f64) -> String {
        self.sheet_rule_of(thickness, None, None)
    }

    /// A source parameter of `name` as a length in mm, when the source gives it one.
    fn source_length(&self, name: &str) -> Option<f64> {
        let model = self.source?;
        for parameter in self
            .source_parameters
            .get_or_init(|| crate::source_params::of(model))
        {
            if parameter.name == name {
                return match parameter.value.as_ref() {
                    Some(crate::source_params::ParameterValue::Length(length)) => {
                        Some(length.get())
                    }
                    _ => None,
                };
            }
        }
        None
    }

    /// The name of the sheet rule of `thickness` mm with the given bend radius and K-factor
    /// (SolidCraft's defaults where `None`), made the first time it is asked for.
    fn sheet_rule_of(
        &mut self,
        thickness: f64,
        radius: Option<f64>,
        k_factor: Option<f64>,
    ) -> String {
        let same = |a: Option<f64>, b: Option<f64>| match (a, b) {
            (None, None) => true,
            (Some(a), Some(b)) => (a - b).abs() < 1e-9,
            _ => false,
        };
        let relief_width = self.source_length("BendReliefWidth");
        let gap = self.source_length("GapSize");
        if let Some(known) = self.sheet_rules.iter().find(|known| {
            (known.thickness - thickness).abs() < 1e-9
                && same(known.radius, radius)
                && same(known.k_factor, k_factor)
                && same(known.relief_width, relief_width)
                && same(known.gap, gap)
        }) {
            return known.name.clone();
        }
        let mut name = format!("Sheet {thickness} mm");
        if let Some(radius) = radius {
            name.push_str(&format!(" R{radius}"));
        }
        if let Some(k_factor) = k_factor {
            name.push_str(&format!(" K{k_factor}"));
        }
        self.sheet_rules.push(sheet::SheetRule {
            thickness,
            radius,
            k_factor,
            relief_width,
            gap,
            tear_corner: false,
            name: name.clone(),
        });
        name
    }

    /// The rows of a CADIR arena.
    fn arena(&self, name: &str) -> &'a [Value] {
        debug_assert!(
            self.reading_only
                .is_none_or(|arenas| arenas.contains(&name)),
            "arena {name:?} is read from a model that holds only {:?}",
            self.reading_only,
        );
        let home = if cadmpeg_ir::document::ArenaName::parse(name)
            .is_some_and(|arena| arena.home() == cadmpeg_ir::document::ArenaHome::Geometry)
        {
            self.geometry
        } else {
            self.model
        };
        home.get(name)
            .and_then(Value::as_array)
            .map_or(&[], Vec::as_slice)
    }
}

/// Links the curves the source projected to the faces they came from where that changes no
/// step ([`projection`]), and says which sketches do not follow their source.
pub(crate) fn link_projections(
    mapping: &mut Mapping,
    mut run: impl FnMut(&History, &[u64], &[Value]) -> Result<Vec<Value>, String>,
) {
    let Ok(history) = &mut mapping.result else {
        return;
    };
    let supports = projection::support::waiting(history);
    for (sketch, why) in projection::link(history, &mut run) {
        mapping.notes.push(
            Severity::Degraded,
            &format!("sketch \"{sketch}\""),
            format!("it doesn't follow the face its curves were projected from, and {why}"),
        );
    }
    for (sketch, why) in projection::support::place(history, &supports, &mut run) {
        mapping.notes.push(
            Severity::Degraded,
            &format!("sketch \"{sketch}\""),
            format!("it doesn't follow the face it lies on: {why}"),
        );
    }
    projection::outline::hold(history, &mut run);
    projection::loosen::loosen(history, &mut run);
}

/// The history as far as it maps, and what became of each feature.
pub(crate) struct Mapping {
    pub(crate) notes: Report,
    /// The replayable history, or why there is none.
    pub(crate) result: Result<History, String>,
    /// Each source feature's status, in timeline order. Every feature is looked at, also after
    /// one that does not map, so a caller can show everything that stands in the way.
    pub(crate) features: Vec<FeatureOutcome>,
    /// Why the check of a mapped step stopped there, by its row in `features`, where that is
    /// known. Only such a step may be bridged.
    pub(crate) causes: BTreeMap<usize, bridge::Cause>,
    /// Mapped, resolved sketches retained even when the history cannot replay.
    pub(crate) references: History,
    keep_sketches: bool,
}

impl Mapping {
    /// No history, and why.
    pub(crate) fn none(why: &str) -> Self {
        Self {
            notes: Report::default(),
            result: Err(why.to_owned()),
            features: Vec::new(),
            causes: BTreeMap::new(),
            references: History::default(),
            keep_sketches: false,
        }
    }
}

/// An empty mapped sketch is a retained placeholder, not evidence of source geometry.
fn empty_sketch_reason(mapped: &Value) -> Option<String> {
    if mapped.get("type").and_then(Value::as_str) != Some("sketch") {
        return None;
    }
    let points_empty = mapped
        .pointer("/sketch/points")
        .and_then(Value::as_array)
        .is_some_and(|points| {
            points
                .iter()
                .all(|point| point.get("id").and_then(Value::as_str) == Some("origin"))
        });
    let curves_empty = mapped
        .pointer("/sketch/curves")
        .and_then(Value::as_array)
        .is_some_and(Vec::is_empty);
    let text_empty = mapped
        .pointer("/sketch/links")
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty);
    // The curves of a 3D sketch are its wires.
    let wires_empty = mapped
        .pointer("/sketch/wires")
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty);
    let empty = points_empty && curves_empty && text_empty && wires_empty;
    empty.then(|| "Empty sketch placeholder: cadmpeg supplied no drawable sketch geometry; the decoded model does not identify whether this sketch was empty in the source or its curves were not read yet".to_owned())
}

/// Helper decisions remain useful even when other features flatten the history.
pub(crate) fn helper_notes(report: &Report) -> Report {
    let mut kept = Report::default();
    for loss in report.losses().iter().filter(|loss| {
        loss.severity == Severity::Info
            && (loss.detail.starts_with("helper not converted:")
                || (loss.subject == "history"
                    && loss.detail.contains(": Empty sketch placeholder:")))
    }) {
        kept.push_at(
            loss.stage,
            loss.severity,
            loss.subject.clone(),
            loss.detail.clone(),
        );
    }
    kept
}

/// Maps the model's history, or says why it cannot be replayed. Losses of a history that is
/// written go to `report`.
pub(crate) fn map(
    model: &Model,
    report: &mut Report,
    target_version: crate::SolidCraftVersion,
) -> Mapping {
    map_with_sketches(model, report, target_version, true)
}

pub(crate) fn map_with_sketches(
    model: &Model,
    report: &mut Report,
    target_version: crate::SolidCraftVersion,
    keep_sketches: bool,
) -> Mapping {
    map_with_profile_check(
        model,
        report,
        target_version,
        keep_sketches,
        &mut infer::Unmeasured,
        None,
    )
}

/// Mapping with a host check for otherwise unresolved sketch-selection candidates.
/// Planning has no check and retains the original profile refusal. `progress` hears of
/// each timeline feature as mapping reaches it.
pub(crate) fn map_with_profile_check(
    model: &Model,
    report: &mut Report,
    target_version: crate::SolidCraftVersion,
    keep_sketches: bool,
    check: &mut infer::Check<'_>,
    progress: Option<&dutchman_core::Progress<'_>>,
) -> Mapping {
    map_with_source_profile_check(
        model,
        report,
        target_version,
        keep_sketches,
        check,
        progress,
        &[],
    )
}

/// Decode losses are read-only evidence, separate from the history losses being written.
pub(crate) fn map_with_source_profile_check(
    model: &Model,
    report: &mut Report,
    target_version: crate::SolidCraftVersion,
    keep_sketches: bool,
    check: &mut infer::Check<'_>,
    progress: Option<&dutchman_core::Progress<'_>>,
    source_losses: &[dutchman_core::Loss],
) -> Mapping {
    map_checked_until(
        model,
        report,
        target_version,
        keep_sketches,
        check,
        progress,
        source_losses,
        None,
    )
}

pub(crate) fn map_until(
    model: &Model,
    report: &mut Report,
    target_version: crate::SolidCraftVersion,
    keep_sketches: bool,
    source_losses: &[dutchman_core::Loss],
    deadline: Option<dutchman_core::time::Instant>,
) -> Mapping {
    map_checked_until(
        model,
        report,
        target_version,
        keep_sketches,
        &mut infer::Unmeasured,
        None,
        source_losses,
        deadline,
    )
}

#[allow(clippy::too_many_arguments)]
fn map_checked_until(
    model: &Model,
    report: &mut Report,
    target_version: crate::SolidCraftVersion,
    keep_sketches: bool,
    check: &mut infer::Check<'_>,
    progress: Option<&dutchman_core::Progress<'_>>,
    source_losses: &[dutchman_core::Loss],
    deadline: Option<dutchman_core::time::Instant>,
) -> Mapping {
    let mut features_out = Vec::new();
    let mut references = History::default();
    let mut notes = Report::default();
    let mut result = map_into(
        model,
        &mut notes,
        &mut features_out,
        &mut references,
        target_version,
        keep_sketches,
        false,
        check,
        progress,
        source_losses,
        deadline,
    );
    // A missing consumed identity may be tried only in an isolated complete replay.
    // Failed, unavailable or partial checks leave the original mapping and its blocker.
    if crate::VersionGate::ScopedBodies.supported(target_version)
        && result.as_ref().is_ok_and(|history| {
            history.stop.as_deref().is_some_and(|why| {
                why.contains("it selects a body that an earlier feature has not named")
            })
        })
    {
        let mut trial_notes = Report::default();
        let mut trial_features = Vec::new();
        let mut trial_references = History::default();
        let trial = map_into(
            model,
            &mut trial_notes,
            &mut trial_features,
            &mut trial_references,
            target_version,
            keep_sketches,
            true,
            check,
            progress,
            source_losses,
            deadline,
        );
        if trial.as_ref().is_ok_and(|history| {
            history.stop.is_none()
                && matches!(
                    check.fit(history, None, true, false),
                    infer::Fit::Matches(_)
                )
        }) {
            result = trial;
            notes = trial_notes;
            features_out = trial_features;
            references = trial_references;
            notes.push(
                Severity::Info,
                "history",
                "The source body check confirmed the consumed tool bodies",
            );
        }
    }
    report.append(notes);
    let refused = result.as_ref().ok().and_then(|history| history.refused_row);
    let mut mapping = Mapping {
        causes: refused
            .map(|row| (row, bridge::Cause::Refused))
            .into_iter()
            .collect(),
        notes: Report::default(),
        result,
        features: features_out,
        references,
        keep_sketches,
    };
    discard_reference_sketches(&mut mapping);
    mapping
}

/// Keep only sketches that the retained body-building history references, transitively.
fn discard_reference_sketches(mapping: &mut Mapping) {
    if mapping.keep_sketches {
        return;
    }
    mapping.references.features.clear();
    let Ok(history) = &mut mapping.result else {
        return;
    };
    let sketches: BTreeMap<u64, &Value> = history
        .features
        .iter()
        .filter(|f| f.get("type").and_then(Value::as_str) == Some("sketch"))
        .filter_map(|f| Some((f.get("id")?.as_u64()?, f)))
        .collect();
    let mut pending: Vec<&Value> = history
        .features
        .iter()
        .filter(|f| f.get("type").and_then(Value::as_str) != Some("sketch"))
        .collect();
    let mut needed = std::collections::BTreeSet::new();
    while let Some(value) = pending.pop() {
        match value {
            Value::Object(fields) => {
                for (key, value) in fields {
                    if matches!(key.as_str(), "sketch" | "path_sketch") {
                        if let Some(id) = value.as_u64() {
                            if needed.insert(id) {
                                if let Some(sketch) = sketches.get(&id) {
                                    pending.push(sketch);
                                }
                            }
                        }
                    }
                    if value.is_object() || value.is_array() {
                        pending.push(value);
                    }
                }
            }
            Value::Array(values) => pending.extend(values),
            _ => {}
        }
    }
    let mut removed = Vec::new();
    let mut retained = Vec::new();
    for (index, feature) in std::mem::take(&mut history.features)
        .into_iter()
        .enumerate()
    {
        let id = feature.get("id").and_then(Value::as_u64);
        if feature.get("type").and_then(Value::as_str) == Some("sketch")
            && id.is_none_or(|id| !needed.contains(&id))
        {
            removed.push(index);
            if let Some(outcome) = id
                .and_then(|id| history.sources.get(&id))
                .and_then(|&row| mapping.features.get_mut(row))
            {
                outcome.status = FeatureStatus::LeftOut;
                outcome.reason = Some("reference sketch left out by choice".to_owned());
            }
        } else {
            retained.push(feature);
        }
    }
    history.features = retained;
    for blend in &mut history.blends {
        blend.feature = blend
            .feature
            .saturating_sub(removed.partition_point(|&index| index < blend.feature));
    }
    history.mapped = mapping
        .features
        .iter()
        .filter(|f| matches!(f.status, FeatureStatus::Mapped | FeatureStatus::NotNeeded))
        .count();
    history.not_needed = mapping
        .features
        .iter()
        .filter(|f| f.status == FeatureStatus::NotNeeded)
        .count();
    history.reapplied = mapping
        .features
        .iter()
        .filter(|f| f.status == FeatureStatus::Mapped && f.reapplied)
        .count();
    history.imported = mapping
        .features
        .iter()
        .filter(|row| row.status == FeatureStatus::Mapped && row.imported)
        .count();
    history.total = mapping
        .features
        .iter()
        .filter(|f| f.status != FeatureStatus::LeftOut)
        .count();
}

/// The reason cadmpeg gave when the design's timeline was in the file but its feature history
/// did not decode, in plain words; `None` when the decoder reported no such failure, so the
/// design really has no timeline.
fn undecoded_history(source_losses: &[dutchman_core::Loss]) -> Option<String> {
    let loss = source_losses.iter().find(|loss| {
        loss.code.as_deref().is_some_and(|code| {
            [
                "/design.intent-undecoded",
                "/feature.timeline-undecoded",
                "/design.primary-record-undecoded",
            ]
            .iter()
            .any(|suffix| code.ends_with(suffix))
        })
    })?;
    // The decoder's text ends with what failed, after the last ": ".
    let cause = loss
        .detail
        .rsplit_once(": ")
        .map_or(loss.detail.as_str(), |(_, cause)| cause)
        .trim()
        .trim_end_matches('.');
    let cause = cause.strip_prefix("F3D ").unwrap_or(cause);
    Some(format!(
        "the design's feature timeline is in the file, but cadmpeg could not decode it ({cause})"
    ))
}

/// Whether a mapped feature cuts from or intersects the bodies before it.
fn cuts_a_body(feature: &Value) -> bool {
    matches!(
        feature.get("operation").and_then(Value::as_str),
        Some("cut" | "intersect")
    ) && feature.get("type").and_then(Value::as_str) != Some("sketch")
}

/// Records what a source sketch row states about its display: hidden, shown, or nothing.
fn note_visibility(history: &mut History, source: &Value, id: u64) {
    match source.get("visible").and_then(Value::as_bool) {
        Some(false) => history.hidden.push(id),
        Some(true) => history.shown.push(id),
        None => {}
    }
}

/// Whether the source program hides a sketch a later feature absorbs, unless the user shows
/// it. Fusion keeps a per-sketch light bulb and Onshape states none, so they take only what the
/// file says.
fn hides_absorbed_sketches(model: &Model) -> bool {
    model
        .ir
        .source
        .as_ref()
        .is_some_and(|source| format_hides_absorbed_sketches(source.format()))
}

/// The registry formats of the programs that hide an absorbed sketch by default.
fn format_hides_absorbed_sketches(format: &str) -> bool {
    matches!(
        format,
        "sldprt" | "inventor" | "solidedge" | "fcstd" | "alibre" | "creo"
    )
}

/// The names of the bodies the history builds whose source body is hidden, once each.
fn hidden_bodies(ctx: &Context) -> Vec<String> {
    let mut names = Vec::new();
    for (id, name) in &ctx.named_bodies {
        let hidden = ctx
            .row("bodies", id)
            .and_then(|row| row.get("visible"))
            .and_then(Value::as_bool)
            == Some(false);
        if hidden && !names.contains(name) {
            names.push(name.clone());
        }
    }
    names
}

/// Why a history held only in a CADIR v11 design layer is not rebuilt.
pub(crate) const DESIGN_ONLY_UNMAPPED: &str = "CADIR v11 design-only history is not mapped: the design layer's history was not projected into model history (the design-history entries of the report say why)";

/// The position, among `features` in timeline order, of the first feature the source's
/// rollback bar leaves out, from the design's ordered timeline container. `None` when no
/// timeline is rolled back, or the bar sits at the end or at a member that is no row of
/// `features`.
fn rollback_position(ctx: &Context, features: &[&Value]) -> Option<usize> {
    let containers = ctx.design.get("containers")?.as_array()?;
    let ordered = |container: &Value| -> Option<Value> {
        (container.get("kind")?.as_str()? == "ordered").then(|| container.get("value").cloned())?
    };
    let ordered: Vec<Value> = containers.iter().filter_map(ordered).collect();
    fn by_id<'a>(ordered: &'a [Value], id: &str) -> Option<&'a Value> {
        ordered
            .iter()
            .find(|container| container.get("id").and_then(Value::as_str) == Some(id))
    }
    // The first feature a member stands for: itself, or the first one inside a container.
    fn first_feature(member: &Value, ordered: &[Value], depth: u8) -> Option<String> {
        let value = member.get("value")?.as_str()?;
        match member.get("kind")?.as_str()? {
            "feature" => Some(value.to_owned()),
            "container" if depth < 16 => by_id(ordered, value)?
                .get("members")?
                .as_array()?
                .iter()
                .find_map(|member| first_feature(member, ordered, depth + 1)),
            _ => None,
        }
    }
    ordered
        .iter()
        .filter(|container| container.get("kind").and_then(Value::as_str) == Some("timeline"))
        .find_map(|container| {
            let rollback = container.get("rollback")?;
            if rollback.get("kind")?.as_str()? != "before" {
                return None;
            }
            let id = first_feature(rollback.get("value")?, &ordered, 0)?;
            features
                .iter()
                .position(|feature| feature.get("id").and_then(Value::as_str) == Some(id.as_str()))
        })
}

#[allow(clippy::too_many_arguments)]
fn map_into(
    model: &Model,
    report: &mut Report,
    out: &mut Vec<FeatureOutcome>,
    references: &mut History,
    target_version: crate::SolidCraftVersion,
    keep_sketches: bool,
    confirming_consumed_bodies: bool,
    check: &mut infer::Check<'_>,
    progress: Option<&dutchman_core::Progress<'_>>,
    source_losses: &[dutchman_core::Loss],
    deadline: Option<dutchman_core::time::Instant>,
) -> Result<History, String> {
    if deadline.is_some_and(|deadline| dutchman_core::time::Instant::now() >= deadline) {
        return Err("planning time budget reached".to_owned());
    }
    #[cfg(not(target_family = "wasm"))]
    crate::answers::tell("before this mapping");
    // The report keeps the source-option diagnostics as well as the projected operands. The
    // projection takes seconds in a large design, so it is made once.
    let (mut document, projected) = dutchman_core::ir_wire::to_value_reporting(&model.ir, report)
        .map_err(|err| format!("cannot read the model: {err}"))?;
    if !projected && crate::states_design_history(model) {
        return Err(DESIGN_ONLY_UNMAPPED.to_owned());
    }
    check_version(&document)?;
    restore_sketch_feature_profiles(&mut document, &model.ir);
    let source_ir = &model.ir;
    if let Some(json) = document.get_mut("model") {
        let states = dutchman_core::design_history::states::StateIndex::new(source_ir);
        let ends = |id: &str| {
            let mut bodies = source_ir.geometry.bodies.iter();
            bodies.any(|body| body.id.as_str() == id)
        };
        recorded::attach(
            json,
            &states,
            &ends,
            &mut |id| check.step(id),
            source_losses,
        );
    }
    if let Some(model) = document.get_mut("model") {
        if check.merges_fillets() {
            crate::fillet_merge::apply(model);
        }
        blocks::expand(model);
        bind_captured_face_outputs(model, source_ir);
        prove_captured_transitions(model, source_ir);
        profile::resolve_sketch_features(model, target_version);
    }
    let wire = document.get("model").unwrap_or(&Value::Null);
    let base_source = captured_base_source(model, wire);
    let (params, param_names) = params::map(model, report);
    references.params = params.clone();
    let param_ids = param_names.clone();
    let mut ctx =
        Context::new(wire).with_geometry(document.get("geometry").unwrap_or(&Value::Null));
    ctx.projected = projection::projections(&model.ir);
    // Base imports use their explicit tool output; face-selection proofs continue
    // to read the original sampled input rows in `wire`.
    ctx.set_source(base_source.as_ref().unwrap_or(model));
    ctx.operand_shapes = check.operand_shapes(model);
    ctx.design = document.get("design").unwrap_or(&Value::Null);
    ctx.target_version = target_version;
    ctx.confirming_consumed_bodies = confirming_consumed_bodies;
    ctx.params = param_names;
    let modern_spatial = target_version >= crate::SolidCraftVersion::V0_44_0;
    let is_sketch = |feature: &Value| {
        kind(feature) == "sketch"
            || (modern_spatial && operation_kind(feature) == Some("spatial_sketch"))
    };
    let mut features: Vec<&Value> = ctx.arena("features").iter().collect();
    let no_timeline = features.is_empty();
    features.sort_by_key(|feature| feature.get("ordinal").and_then(Value::as_u64));
    // Suppressed features count too: a caller can suppress a suffix of the timeline (the
    // FreeCAD partial prefix does) while the final model still holds what that suffix built.
    ctx.sole_builder = features
        .iter()
        .filter(|feature| {
            let kind = kind(feature);
            !(is_sketch(feature)
                || kind.starts_with("datum")
                || matches!(kind.as_str(), "tree_node" | "reference_image")
                || crate::canvas::is_image(feature)
                || is_assembly_feature(feature)
                || helpers::is_helper(feature))
        })
        .count()
        == 1;

    let mut history = History::default();
    let repeated = infer::repeated_features(features.iter().copied());
    let bridges = check.bridges();
    let mut blocked: Option<String> = None;
    // A history cut short on request (`--stop-at-feature`) still carries the finished design's
    // stored shape. No feature it keeps is the source's last, so none is checked against it:
    // the kept prefix stops there, and the rest is that stored shape.
    let cut = source_losses
        .iter()
        .any(|loss| loss.code.as_deref() == Some(dutchman_core::HISTORY_CUT));
    let rollback = rollback_position(&ctx, &features);
    // What the source's body holds is built by the features before the rollback bar; the ones
    // after it are mapped as history but never count as the last builder.
    let live = rollback.unwrap_or(features.len());
    let last_builder = features.iter().take(live).rposition(|feature| {
        let kind = kind(feature);
        feature.get("suppressed").and_then(Value::as_bool) != Some(true)
            && !unchanged_geometry(feature)
            && !(is_sketch(feature)
                || kind.starts_with("datum")
                || matches!(kind.as_str(), "tree_node" | "reference_image")
                || crate::canvas::is_image(feature)
                || is_assembly_feature(feature)
                || helpers::is_helper(feature))
    });
    let last_builder = last_builder.filter(|_| !cut);
    // Sketches the source keeps without a timeline row of their own (cadmpeg gives some only in
    // its sketch arena). One a feature uses is mapped just before that feature; the others are
    // added after the timeline, below.
    let bound: std::collections::BTreeSet<String> = ctx
        .arena("features")
        .iter()
        .filter_map(|feature| {
            operation(feature)
                .pointer("/sketch/sketch")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect();
    // 3D sketches a `spatial_sketch` feature binds. Once a sketch with no stated plane was left
    // out, the others a feature uses are mapped just before it on targets that carry 3D sketches
    // as sketches; every other history keeps its output.
    let bound_spatial: std::collections::BTreeSet<String> = ctx
        .arena("features")
        .iter()
        .filter(|feature| operation_kind(feature) == Some("spatial_sketch"))
        .filter_map(|feature| {
            operation(feature)
                .get("sketch")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect();
    let mut unresolved_sketches = false;
    // What becomes of the design's images (canvases and decals): they build no geometry, so
    // they never stop the history; the writer adds the canvases and reports the rest.
    let images = crate::canvas::plan(model, false);
    let timeline = progress.map(|p| p.features(features.len() as u64));
    let growth: Vec<Growth> = features
        .iter()
        .enumerate()
        .map(|(position, feature)| {
            if position < live {
                growth_of(feature)
            } else {
                // Past the bar: it builds nothing in the body the source stores.
                Growth::Inert
            }
        })
        .collect();
    for (position, feature) in features.into_iter().enumerate() {
        if let Some(timeline) = &timeline {
            timeline.at(position as u64 + 1, name(feature));
        }
        if rollback == Some(position) {
            history.marker = Some(history.features.len());
        }
        if deadline.is_some_and(|deadline| dutchman_core::time::Instant::now() >= deadline) {
            return Err("planning time budget reached".to_owned());
        }
        let blend_diagnostics = blend::diagnostics(feature, &ctx);
        let outcome = |status, reason: Option<String>| FeatureOutcome {
            source_id: feature.get("id").and_then(Value::as_str).map(str::to_owned),
            selected_face_ids: Vec::new(),
            fillet_order_evidence: None,
            blend_diagnostics: blend_diagnostics.clone(),
            output: Default::default(),
            name: name(feature).map(str::to_owned),
            kind: kind(feature),
            status,
            // Every row that did not become a target feature explains why.
            reason: reason
                .filter(|reason| !reason.trim().is_empty())
                .or_else(|| match status {
                    FeatureStatus::Mapped => None,
                    FeatureStatus::NotNeeded => {
                        Some("the target needs no feature for this source row".to_owned())
                    }
                    FeatureStatus::LeftOut => Some("this source feature was left out".to_owned()),
                    FeatureStatus::Blocked => {
                        Some("this source feature is not supported yet".to_owned())
                    }
                }),
            ordinal: feature.get("ordinal").and_then(Value::as_u64),
            variant: variant(feature),
            profile_unverified: false,
            body_unchecked: false,
            reapplied: false,
            imported: false,
            final_body: false,
            inferred: None,
        };
        if source_losses.iter().any(|loss| {
            loss.code.as_deref() == Some("history/omitted-solid")
                && feature.get("id").and_then(Value::as_str) == Some(loss.subject.as_str())
        }) {
            let reason = "it makes a solid that is left out";
            refusal::report(feature, reason, report);
            out.push(outcome(FeatureStatus::Blocked, Some(reason.to_owned())));
            continue;
        }
        if feature.get("suppressed").and_then(Value::as_bool) == Some(true) {
            report.push(
                Severity::Info,
                describe(feature),
                "suppressed in the source; left out",
            );
            out.push(outcome(
                FeatureStatus::LeftOut,
                Some("suppressed in the source".to_owned()),
            ));
            continue;
        }
        if feature
            .pointer("/source_properties/projected_from")
            .and_then(Value::as_str)
            == Some("design")
            && feature
                .pointer("/source_properties/skipped_opaque_fusion")
                .and_then(Value::as_str)
                == Some("true")
            && lost_bodies::unproven(feature).is_none()
        {
            out.push(outcome(
                FeatureStatus::LeftOut,
                Some(
                    "an unidentified Fusion operation that changes no stored body was skipped"
                        .to_owned(),
                ),
            ));
            continue;
        }
        if unchanged_geometry(feature)
            || (kind(feature) == "extrude"
                && recovered_profile::leaves_body_unchanged(feature, operation(feature), &ctx))
        {
            let kept = (kind(feature) == "combine" && blocked.is_none())
                .then(|| modify::combine_without_effect(feature, &mut ctx))
                .flatten();
            if let Some(mut kept) = kept {
                let name = ctx.unique_name(&kept, history.features.iter());
                if let Some(fields) = kept.as_object_mut() {
                    fields.insert("name".to_owned(), Value::String(name));
                }
                report.push(
                    Severity::Info,
                    describe(feature),
                    "changes no geometry in the source; kept suppressed",
                );
                let mut done = outcome(
                    FeatureStatus::Mapped,
                    Some("changes no geometry in the source; kept suppressed".to_owned()),
                );
                done.output.ids = kept.get("id").and_then(Value::as_u64).into_iter().collect();
                history.features.push(kept);
                history.total += 1;
                history.mapped += 1;
                out.push(done);
                continue;
            }
            report.push(
                Severity::Info,
                describe(feature),
                "changes no geometry in the source; left out",
            );
            out.push(outcome(
                FeatureStatus::LeftOut,
                Some("changes no geometry in the source".to_owned()),
            ));
            continue;
        }
        if !keep_sketches && blocked.is_some() && is_sketch(feature) {
            out.push(outcome(
                FeatureStatus::LeftOut,
                Some("reference sketch left out by choice".to_owned()),
            ));
            continue;
        }
        history.total += 1;
        // Weld annotations consume no body state. Report unsupported beads independently
        // of the body-building prefix, even when cadmpeg orders them before that prefix.
        if operation_kind(feature) == Some("native") {
            match operation(feature).get("kind").and_then(Value::as_str) {
                Some("sldprt:Weld Folder" | "sldprt:Weld Sub Folder" | "sldprt:Detail Folder") => {
                    history.mapped += 1;
                    history.not_needed += 1;
                    out.push(outcome(
                        FeatureStatus::NotNeeded,
                        Some("a folder".to_owned()),
                    ));
                    continue;
                }
                Some("sldprt:Weld Bead") => {
                    let reason = "SolidWorks weld beads are not supported yet; later features continue because beads change no body state";
                    refusal::report(feature, reason, report);
                    out.push(outcome(FeatureStatus::Blocked, Some(reason.to_owned())));
                    continue;
                }
                _ => {}
            }
        }
        let structural = matches!(
            operation_kind(feature),
            Some("datum_principal_plane" | "tree_node" | "reference_image")
        ) || crate::canvas::is_image(feature)
            || is_assembly_feature(feature)
            || helpers::is_helper(feature);
        if blocked.is_some() && (!is_sketch(feature) || !keep_sketches) && !structural {
            out.push(outcome(
                FeatureStatus::Blocked,
                Some(AFTER_BLOCKER.to_owned()),
            ));
            continue;
        }
        if crate::canvas::is_image(feature) {
            let id = feature
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            match images.outcome(id) {
                Some(Ok(())) => {
                    history.mapped += 1;
                    history.not_needed += 1;
                    out.push(outcome(
                        FeatureStatus::NotNeeded,
                        Some("written as a SolidCraft canvas".to_owned()),
                    ));
                }
                other => {
                    let reason = match other {
                        Some(Err(reason)) => reason.to_owned(),
                        _ => "its image was not carried over".to_owned(),
                    };
                    out.push(outcome(FeatureStatus::LeftOut, Some(reason)));
                }
            }
            continue;
        }
        let binding = operation(feature);
        let binding = binding.get("sketch").unwrap_or(&Value::Null);
        let missing_plane = binding.get("kind").and_then(Value::as_str) == Some("planar")
            && binding
                .get("sketch")
                .and_then(Value::as_str)
                .and_then(|id| ctx.row("sketches", id))
                .is_some_and(|sketch| {
                    sketch.pointer("/placement/kind").and_then(Value::as_str) == Some("unresolved")
                });
        if kind(feature) == "sketch"
            && (binding.get("kind").and_then(Value::as_str) == Some("unresolved") || missing_plane)
        {
            // The source states no plane or 3D curves for this sketch (a Fusion sketch on a
            // non-planar face reads this way). Later features name the curves they use
            // directly, so they still map; only this sketch is a loss.
            let reason =
                "a sketch whose plane or 3D curves the source does not state is not supported yet";
            report.push_coded(
                Severity::Degraded,
                describe(feature),
                "history/sketch-unresolved",
                format!(
                    "sketch left out: {reason}; later features that use its curves continue with them"
                ),
            );
            out.push(outcome(FeatureStatus::LeftOut, Some(reason.to_owned())));
            unresolved_sketches = true;
            continue;
        }
        map_unbound_sketches(
            feature,
            &bound,
            (modern_spatial && unresolved_sketches).then_some(&bound_spatial),
            &mut ctx,
            report,
            &mut history,
            references,
        );
        let builds = ctx.builds;
        let named_bodies = ctx.named_bodies.len();
        let imported_slots = ctx.imported_slots.len();
        let unnamed_bodies = ctx.unnamed_bodies;
        let before = history.features.len();
        let blends = ctx.blends.len();
        let terminal_faces = ctx.terminal_faces.len();
        ctx.curved_end = false;
        ctx.arrangement = feature
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| check.arrangement(id));
        ctx.refused_as_read = false;
        let bridge = feature
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| bridges.get(id));
        let skipped = feature
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| check.left_out().is_some_and(|left| left.contains(id)));
        let mapped = if skipped {
            Err("left out of the survey: neither the step nor its recorded result fits".to_owned())
        } else if let Some(bridge) = bridge {
            bridge::map(feature, &mut ctx, &history, &params, check)
                .map(Mapped::Feature)
                .map_err(|why| {
                    format!("{}; and its result can't be imported: {why}", bridge.reason)
                })
        } else if let Some(reason) = base::undecoded_wall(feature, source_losses)
            .or_else(|| base::ambiguous_fillet_edge(feature, source_losses))
            .or_else(|| lost_bodies::unproven(feature).filter(|_| shapes_bodies(feature)))
        {
            Err(reason)
        } else {
            infer::name_bodies(feature, &mut ctx, &history, &params, check);
            ctx.replayed_targets = infer::replayed_targets(feature, &ctx, &history, &params, check);
            // An earlier fillet SolidCraft refuses hid the bodies: that one is settled first.
            while let Some(why) = check.refused() {
                if !infer::settle(&why, &ctx, report, &mut history, &params, check) {
                    break;
                }
                infer::name_bodies(feature, &mut ctx, &history, &params, check);
                ctx.replayed_targets =
                    infer::replayed_targets(feature, &ctx, &history, &params, check);
            }
            infer::map(
                feature,
                &mut ctx,
                report,
                &mut history,
                &params,
                last_builder == Some(position),
                check,
            )
            .unwrap_or_else(|| map_feature(feature, &mut ctx, report, &mut history.features))
        };
        let unchains = feature
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| check.unchains(id));
        // A cut or intersection with no body before it: SolidCraft has nothing to cut and
        // refuses the feature when it replays. A hollow coil brings the body it cuts.
        let brings_body = ctx
            .extra
            .iter()
            .any(|extra| extra.get("operation").and_then(Value::as_str) == Some("new_body"));
        let mapped = mapped.and_then(|mapped| match &mapped {
            Mapped::Feature(built) if !builds && !brings_body && cuts_a_body(built) => Err(
                "it cuts or intersects a body, and no earlier feature in the history builds one"
                    .to_owned(),
            ),
            _ => Ok(mapped),
        });
        let mut imported_body = false;
        let mapped = mapped.or_else(|reason| {
            // Measured inference above has already had its chance. Only a source input
            // proven absent, or an end on a curved face SolidCraft can't take here, can
            // replace a refused recipe with its retained result.
            let absent = base::missing_input(feature, &ctx, source_losses);
            let curved = std::mem::take(&mut ctx.curved_end);
            if bridge.is_some() || !absent && !curved {
                return Err(reason);
            }
            ctx.builds = builds;
            ctx.named_bodies.truncate(named_bodies);
            ctx.unnamed_bodies = unnamed_bodies;
            ctx.extra.clear();
            ctx.imported_slots.truncate(imported_slots);
            ctx.blends.truncate(blends);
            ctx.terminal_faces.truncate(terminal_faces);
            history.features.truncate(before);
            let imported = base::fallback(feature, &mut ctx).map_err(|why| {
                if absent {
                    format!(
                        "{reason}; the source states no sketch for its profile (it is absent from this design), and {why}"
                    )
                } else {
                    reason.clone()
                }
            })?;
            ctx.profile_unverified = false;
            ctx.profile_mismatch = false;
            ctx.inferred = None;
            ctx.measured = None;
            let (code, detail) = if absent {
                (
                    "history/body-fallback-imported",
                    format!(
                        "Stored result imported because its required profile or path is absent from this design ({reason}); later features continue on this body"
                    ),
                )
            } else {
                (
                    "history/curved-end-imported",
                    format!(
                        "Stored result imported because its extrude end on a curved face can't be rebuilt ({reason}); later features continue on this body"
                    ),
                )
            };
            report.push_coded(Severity::Degraded, describe(feature), code, detail);
            imported_body = true;
            Ok(Mapped::Feature(imported))
        });
        // A survey goes on with the recorded bodies. What the runs behind this one may still
        // read in another way stays a stop first.
        let surveying = check.left_out().is_some()
            && (bridge.is_some()
                || skipped
                || !mapped.as_ref().is_err_and(|reason| {
                    reason.starts_with(CONTRADICTED)
                        || kind(feature) == "fillet" && !check.merges_fillets()
                }));
        let mut stand_in = None;
        let mapped = match mapped {
            Err(reason)
                if surveying
                    && bridge.is_none()
                    && !skipped
                    && operation_kind(feature) != Some("split_face") =>
            {
                ctx.builds = builds;
                ctx.named_bodies.truncate(named_bodies);
                ctx.unnamed_bodies = unnamed_bodies;
                ctx.extra.clear();
                ctx.imported_slots.truncate(imported_slots);
                ctx.blends.truncate(blends);
                ctx.terminal_faces.truncate(terminal_faces);
                history.features.truncate(before);
                ctx.profile_unverified = false;
                ctx.profile_mismatch = false;
                ctx.inferred = None;
                ctx.measured = None;
                let cause = bridge::Cause::Incomplete;
                match bridge::map(feature, &mut ctx, &history, &params, check) {
                    Ok(row) => {
                        stand_in = Some(bridge::Bridge {
                            at: position,
                            reason: format!("not mapped: {reason}"),
                            cause,
                        });
                        Ok(Mapped::Feature(row))
                    }
                    Err(why) => Err(format!("{reason}; and its result can't be imported: {why}")),
                }
            }
            other => other,
        };
        let bridge = bridge.or(stand_in.as_ref());
        match mapped {
            Ok(Mapped::Nothing) => {
                history.mapped += 1;
                history.not_needed += 1;
                out.push(outcome(FeatureStatus::NotNeeded, None));
            }
            Ok(Mapped::Consumed) => {
                history.mapped += 1;
                history.not_needed += 1;
                out.push(outcome(
                    FeatureStatus::NotNeeded,
                    Some("mapped with its plate".to_owned()),
                ));
            }
            Ok(Mapped::Feature(mut mapped)) => {
                if let Some(fields) = mapped.as_object_mut() {
                    for key in [extrude::BASE_FACE_RESULT, extrude::SHAPE_RESULT] {
                        if fields.contains_key(key) {
                            fields.insert(
                                key.to_owned(),
                                Value::Bool(last_builder == Some(position)),
                            );
                        }
                    }
                }
                history.mapped += 1;
                let mut extras = Vec::new();
                for mut extra in std::mem::take(&mut ctx.extra) {
                    let name = ctx.unique_name(&extra, history.features.iter());
                    if let Some(fields) = extra.as_object_mut() {
                        fields.insert("name".to_owned(), Value::String(name));
                    }
                    history.features.push(extra);
                    extras.push(history.features.len().saturating_sub(1));
                }
                if mapped.get("type").and_then(Value::as_str) == Some("sketch") {
                    references.features.push(mapped.clone());
                    let source =
                        if modern_spatial && operation_kind(feature) == Some("spatial_sketch") {
                            operation(feature)
                                .get("sketch")
                                .and_then(Value::as_str)
                                .and_then(|id| ctx.row("spatial_sketches", id))
                        } else {
                            operation(feature)
                                .pointer("/sketch/sketch")
                                .and_then(Value::as_str)
                                .and_then(|id| ctx.row("sketches", id))
                        };
                    if let (Some(source), Some(output)) =
                        (source, mapped.get("id").and_then(Value::as_u64))
                    {
                        if let Some(source) = source.get("id").and_then(Value::as_str) {
                            references.sketch_sources.insert(output, source.to_owned());
                        }
                    }
                    if let (Some(source), Some(id)) =
                        (source, mapped.get("id").and_then(Value::as_u64))
                    {
                        note_visibility(&mut history, source, id);
                    }
                }
                let name = match mapped.get("name").and_then(Value::as_str) {
                    // An import keeps the label that says what it is.
                    Some(label) if bridge.is_some() => label.to_owned(),
                    _ => ctx.unique_name(&mapped, history.features.iter()),
                };
                if let Some(fields) = mapped.as_object_mut() {
                    fields.insert("name".to_owned(), Value::String(name.clone()));
                }
                // A pattern or mirror can't repeat an import.
                if let (None, Some(id)) = (bridge, feature.get("id").and_then(Value::as_str)) {
                    if let Some(output) = mapped.get("id").and_then(Value::as_u64) {
                        ctx.feature_ids.insert(id.to_owned(), output);
                    }
                    ctx.feature_names.insert(id.to_owned(), name);
                }
                // A step that names its own bodies, as a pattern does, leaves none unnamed.
                if mapped.get("body_names").is_none() {
                    infer::forget_split(feature, &mut ctx);
                }
                let empty_reason = empty_sketch_reason(&mapped).map(|fallback| {
                    let sketch_id = operation(feature)
                        .pointer("/sketch/sketch")
                        .and_then(Value::as_str);
                    source_losses
                        .iter()
                        .find(|loss| sketch_id.is_some_and(|id| loss.subject == id))
                        .map(|loss| format!("Empty sketch placeholder: {}", loss.detail))
                        .unwrap_or(fallback)
                });
                if let Some(reason) = &empty_reason {
                    report.push(
                        Severity::Info,
                        "history",
                        format!(
                            "Sketch {}: {reason}",
                            feature
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or("(unnamed)")
                        ),
                    );
                }
                history.features.push(mapped);
                if feature
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| bridge.is_none() && repeated.contains(id))
                {
                    infer::untarget_repeated(
                        feature,
                        &ctx,
                        &mut history,
                        before,
                        &params,
                        last_builder == Some(position),
                        check,
                    );
                }
                if operation_kind(feature) == Some("delete_face") && bridge.is_none() {
                    infer::put_into_effect(feature, &mut ctx, &mut history, &params, check);
                }
                // A step that changes no shape is kept in the timeline, suppressed.
                let idle = operation_kind(feature) == Some("delete_face")
                    && history.features.last().is_some_and(|written| {
                        written.get("suppressed").and_then(Value::as_bool) == Some(true)
                    });
                if operation_kind(feature) == Some("delete_face")
                    && history.features.last().is_some_and(|written| {
                        written.get("type").and_then(Value::as_str) == Some("extrude")
                    })
                {
                    report.push_coded(
                        Severity::Info,
                        describe(feature),
                        "history/delete-face-as-extrude",
                        "This Delete Face takes away a whole prism but names only part of it: \
                         it is written as an extrude of the prism's end face",
                    );
                }
                let mut kept = if idle {
                    history.not_needed += 1;
                    report.push_coded(
                        Severity::Info,
                        describe(feature),
                        "history/delete-face-without-effect",
                        "The recorded bodies before and after this Delete Face are the same, \
                         surface by surface: it is kept in the timeline, suppressed, without \
                         faces where the source's picks name none. After an edit of an earlier \
                         step it can take faces away in the source, which it does not do here. \
                         Turning it on may be refused, or remove more than the source did",
                    );
                    outcome(
                        FeatureStatus::NotNeeded,
                        Some("it changes no geometry; kept suppressed".to_owned()),
                    )
                } else {
                    outcome(FeatureStatus::Mapped, empty_reason)
                };
                kept.output.ids = history
                    .features
                    .iter()
                    .skip(before)
                    .filter_map(|feature| feature.get("id").and_then(Value::as_u64))
                    .collect();
                kept.profile_unverified = std::mem::take(&mut ctx.profile_unverified);
                kept.final_body = std::mem::take(&mut ctx.final_body);
                kept.inferred = ctx.inferred.take();
                kept.reapplied = feature
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| ctx.reapplied.contains(id));
                if let Some(bridge) = bridge {
                    kept.imported = true;
                    let written = history.features.iter().skip(before);
                    history.bridged.extend(
                        written
                            .filter(|row| row.get("type").and_then(Value::as_str) == Some("import"))
                            .filter_map(|row| row.get("id").and_then(Value::as_u64)),
                    );
                    kept.reason = Some(bridge.said());
                }
                out.push(kept);
                let main = history.features.len().saturating_sub(1);
                for proof in ctx.terminal_faces.drain(terminal_faces..) {
                    ctx.blends.push(blend::Pending {
                        feature: main,
                        outcome: out.len().saturating_sub(1),
                        subject: describe(feature),
                        edges: Vec::new(),
                        named_edges: Vec::new(),
                        carriers: Vec::new(),
                        angle_chamfer: false,
                        curvature: false,
                        square_faces: false,
                        unequal: None,
                        face: Some(proof),
                        extra: None,
                        trimmed: false,
                        path: false,
                        chain: false,
                        radius: None,
                    });
                }

                for pending in ctx.blends.iter_mut().skip(blends) {
                    pending.feature = pending
                        .extra
                        .and_then(|index| extras.get(index).copied())
                        .unwrap_or(main);
                    pending.outcome = out.len().saturating_sub(1);
                    pending.subject = describe(feature);
                }
            }
            // A Split Face only partitions faces; the body's shape is unchanged. When its
            // tool can't be mapped, the step is left out and later features continue on the
            // unpartitioned faces. A later feature that picks one of the partition's faces
            // finds no match in the replay and is refused with its own reason.
            Err(reason) if operation_kind(feature) == Some("split_face") => {
                report.push_coded(
                    Severity::Degraded,
                    describe(feature),
                    "history/split-face-left-out",
                    format!(
                        "Split Face left out: {reason}; later features continue on the unpartitioned faces"
                    ),
                );
                ctx.builds = builds;
                ctx.profile_unverified = false;
                ctx.inferred = None;
                ctx.measured = None;
                ctx.extra.clear();
                ctx.imported_slots.truncate(imported_slots);
                history.features.truncate(before);
                ctx.blends.truncate(blends);
                ctx.terminal_faces.truncate(terminal_faces);
                out.push(outcome(FeatureStatus::LeftOut, Some(reason)));
            }
            Err(reason) => {
                if std::mem::take(&mut ctx.refused_as_read) && blocked.is_none() {
                    history.refused_row = Some(out.len());
                }
                refusal::report(feature, &reason, report);
                ctx.builds = builds;
                ctx.profile_unverified = false;
                ctx.final_body = false;
                ctx.inferred = None;
                ctx.measured = None;
                if std::mem::take(&mut ctx.profile_mismatch) {
                    report.push_coded(
                        Severity::Degraded,
                        describe(feature),
                        "history/profile-region-mismatch",
                        &reason,
                    );
                }
                ctx.extra.clear();
                ctx.imported_slots.truncate(imported_slots);
                history.features.truncate(before);
                ctx.blends.truncate(blends);
                ctx.terminal_faces.truncate(terminal_faces);
                if surveying {
                    out.push(outcome(FeatureStatus::LeftOut, Some(reason)));
                } else {
                    blocked.get_or_insert_with(|| format!("{}: {reason}", describe(feature)));
                    out.push(outcome(FeatureStatus::Blocked, Some(reason)));
                }
            }
        }
        let mut measured = ctx.measured.take();
        let emptied = ctx.emptied.take();
        if let Some(as_picked) = ctx.as_picked.take() {
            let written = history.features.get(before..).and_then(<[Value]>::last);
            if let Some(id) = written.and_then(|last| last.get("id")?.as_u64()) {
                history.as_picked.insert(id, as_picked);
            }
        }
        // A face or body edit that the source recorded bodies around is checked against them
        // one feature at a time, as a recovered profile is.
        if measured.is_none()
            && history.features.len() > before
            && edits_a_recorded_body(operation_kind(feature))
        {
            measured = Some(EDIT_KIND);
        }
        if let Some(source) = feature.get("id").and_then(Value::as_str) {
            let shown: Vec<_> = recovered_pool::bodies(&ctx, source, false)
                .into_iter()
                .filter_map(|body| {
                    let own = body.pointer("/topology/body/id")?.as_str()?.to_owned();
                    Some((own, recovered_profile::merged_faces(body)))
                })
                .collect();
            if !shown.is_empty() {
                history
                    .shown_faces
                    .insert(out.len().saturating_sub(1), shown);
            }
        }
        // The stored state is the one after the whole source feature, so only the last
        // feature emitted for it carries it; helpers that precede it (an import of a body
        // the feature then splits) are not checkpoints.
        let last_emitted = history
            .features
            .iter()
            .skip(before)
            .rev()
            .find_map(|emitted| emitted.get("id").and_then(Value::as_u64));
        for emitted in history.features.iter().skip(before) {
            if let Some(id) = emitted.get("id").and_then(Value::as_u64) {
                // A copy made for the feature to join onto is not the feature's result: the
                // join after it is what the recorded bodies confirm.
                let copy_helper = Some(id) != last_emitted
                    && emitted.get("copy").and_then(Value::as_bool) == Some(true);
                if let Some(kind) = measured.filter(|_| !copy_helper) {
                    history.measured.insert(id, kind);
                }
                if let Some(gone) = emptied.filter(|_| Some(id) == last_emitted) {
                    history.removals.insert(id, gone);
                }
                history.sources.insert(id, out.len().saturating_sub(1));
                if let Some(source) = feature.get("id").and_then(Value::as_str) {
                    history.source_ids.insert(id, source.to_owned());
                }
                // However it was read, a selection that lost curves is only as good as the
                // bodies it rebuilds.
                let stale = Some(id) == last_emitted
                    && !imported_body
                    && operation_kind(feature) == Some("extrude")
                    && infer::names_deleted_curves(feature);
                if stale {
                    let made = feature
                        .get("id")
                        .and_then(Value::as_str)
                        .map_or(0, |id| recovered_pool::bodies(&ctx, id, false).len());
                    history.stale.insert(id, made);
                }
                if Some(id) == last_emitted {
                    if let Some(mut centers) = out
                        .last()
                        .and_then(|outcome| {
                            compared_state(outcome, feature).or_else(|| {
                                (!outcome.final_body)
                                    .then(|| captured_centers(feature, &ctx))
                                    .flatten()
                            })
                        })
                        .or_else(|| stale.then(|| stored_body_centers(feature)).flatten())
                    {
                        stored_body_faces(feature, &ctx, &mut centers);
                        // An import after a step kept without effect brings the source's own faces:
                        // the pieces before it are gone with the body it replaced.
                        let pieces = delete_face::left_apart(bridge::since_import(
                            &history.features,
                            &history.bridged,
                        ));
                        if stale
                            || pieces
                            || matches!(
                                measured,
                                Some(
                                    recovered_profile::KIND | EDIT_KIND | WALL_KIND | REMOVAL_KIND
                                )
                            )
                        {
                            stored_body_volumes(feature, &ctx, &mut centers);
                        }
                        // Every kept feature is held to what the source recorded of its
                        // bodies, however it was read.
                        attach_recorded_result(feature, &ctx, &mut centers);
                        if pieces {
                            delete_face::count_pieces_as_one(feature, &ctx, &mut centers);
                        }
                        if !imported_body && measure_unread(feature, &mut centers, check) {
                            history.measured_alone.insert(out.len().saturating_sub(1));
                        }
                        if changed_volumes_recorded(feature, &ctx, &centers) {
                            history.changed_volumes.insert(id);
                        }
                        if new_piece::gone(feature, &ctx) == Some(true) {
                            for center in &mut centers {
                                center.complete = true;
                            }
                        }
                        history.stored_bodies.insert(id, centers);
                    }
                    // An outside cut and a face proof compare a result before the whole history
                    // is known. Every other step is compared later.
                    let early = emitted.get(extrude::OUTSIDE_RESULT).is_some()
                        || ctx
                            .blends
                            .iter()
                            .skip(blends)
                            .any(|pending| pending.face.is_some());
                    if early && out.last().is_some_and(|outcome| !outcome.final_body) {
                        if let Some(bodies) = feature
                            .get("id")
                            .and_then(Value::as_str)
                            .and_then(|id| check.stored(id))
                        {
                            history.stored_results.insert(id, bodies);
                        }
                    }
                }
                if !imported_body && whole_of_several(feature, &ctx) {
                    history.unconfirmed.insert(id);
                }
            }
        }
        if unchains && last_emitted.is_some_and(|id| unchain_recorded(&mut history, id, before)) {
            report.push(Severity::Degraded, describe(feature), UNCHAINED);
        }
    }
    history.growth = growth;
    history.reapplied = out
        .iter()
        .filter(|f| f.status == FeatureStatus::Mapped && f.reapplied)
        .count();
    history.imported = out
        .iter()
        .filter(|row| row.status == FeatureStatus::Mapped && row.imported)
        .count();
    // Some decoders supply sketches without timeline rows. Their resolved frames are
    // independent of replayed topology; unresolved attachments are refused by sketch::map.
    for sketch in ctx.arena("sketches") {
        if deadline.is_some_and(|deadline| dutchman_core::time::Instant::now() >= deadline) {
            return Err("planning time budget reached".to_owned());
        }
        let Some(id) = sketch.get("id").and_then(Value::as_str) else {
            continue;
        };
        if !keep_sketches || bound.contains(id) || ctx.sketches.contains_key(id) {
            continue;
        }
        let feature = serde_json::json!({"name": sketch.get("name")});
        let definition = serde_json::json!({"sketch": {"kind": "planar", "sketch": id}});
        match sketch::map(&feature, &definition, &mut ctx, report) {
            Ok(mut mapped) => {
                let name = ctx.unique_name(&mapped, history.features.iter());
                if let Some(fields) = mapped.as_object_mut() {
                    fields.insert("name".to_owned(), Value::String(name));
                }
                if let Some(output) = mapped.get("id").and_then(Value::as_u64) {
                    references.sketch_sources.insert(output, id.to_owned());
                }
                references.features.push(mapped.clone());
                if let Some(id) = mapped.get("id").and_then(Value::as_u64) {
                    note_visibility(&mut history, sketch, id);
                }
                history.features.push(mapped);
            }
            Err(why) => report.push(
                Severity::Degraded,
                describe(&feature),
                format!("sketch left out: {why}"),
            ),
        }
    }
    // A sketch the source states no plane for may still keep its curves as a 3D sketch. When
    // one was left out above, keep the 3D sketches nothing used as reference geometry, unless a
    // planar sketch of the same source sketch is already kept.
    if keep_sketches && modern_spatial && unresolved_sketches {
        let planar: std::collections::BTreeSet<&str> = ctx
            .arena("sketches")
            .iter()
            .filter(|sketch| {
                sketch
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| ctx.sketches.contains_key(id))
            })
            .filter_map(|sketch| sketch.get("native_ref").and_then(Value::as_str))
            .collect();
        for sketch in ctx.arena("spatial_sketches") {
            let Some(id) = sketch.get("id").and_then(Value::as_str) else {
                continue;
            };
            let twin = sketch
                .get("native_ref")
                .and_then(Value::as_str)
                .is_some_and(|native| planar.contains(native));
            if twin || bound_spatial.contains(id) || ctx.spatial.contains_key(id) {
                continue;
            }
            let feature = serde_json::json!({"name": sketch.get("name")});
            let definition = serde_json::json!({"sketch": id});
            match spatial::map(&feature, &definition, &mut ctx, report) {
                Ok(mut mapped) => {
                    let name = ctx.unique_name(&mapped, history.features.iter());
                    if let Some(fields) = mapped.as_object_mut() {
                        fields.insert("name".to_owned(), Value::String(name));
                    }
                    references.features.push(mapped.clone());
                    if let Some(id) = mapped.get("id").and_then(Value::as_u64) {
                        note_visibility(&mut history, sketch, id);
                    }
                    history.features.push(mapped);
                }
                Err(why) => report.push(
                    Severity::Degraded,
                    describe(&feature),
                    format!("3D sketch left out: {why}"),
                ),
            }
        }
    }
    params::unsigned_dimensions(references, &ctx);
    references.next_id = ctx.next_id;
    // A sketch-only design has no source bodies to rebuild, even when native
    // timeline operations remain blocked. Other histories still need a body builder.
    let complete_sketches =
        keep_sketches && crate::sketches_only(model) && !history.features.is_empty();
    if !ctx.builds && !complete_sketches {
        return Err(blocked.unwrap_or_else(|| {
            if no_timeline {
                if dutchman_core::design_history::without_design_history(&model.ir) {
                    return "this design was saved without design history; its bodies and sketches came across".to_owned();
                }
                undecoded_history(source_losses)
                    .unwrap_or_else(|| "the design carries no feature history".to_owned())
            } else {
                "no feature in the history builds geometry".to_owned()
            }
        }));
    }
    history.stop = blocked.or_else(|| cut.then(|| CUT_STOP.to_owned()));
    history.params = params;
    history.param_ids = param_ids;
    params::unsigned_dimensions(&mut history, &ctx);
    let mut appearance_report = Report::default();
    history.face_looks = faces::looks(&mut ctx, &mut appearance_report);
    // A partial prefix becomes a hidden editable copy. Its unnamed final
    // bodies are mapped by the visible original's Import instead.
    if history.stop.is_none() {
        report.append(appearance_report);
    }
    history.hidden_bodies = hidden_bodies(&ctx);
    history.hides_absorbed = hides_absorbed_sketches(model);
    history.looks = std::mem::take(&mut ctx.looks);
    history.default_bodies = std::mem::take(&mut ctx.default_bodies);
    history.named_bodies = std::mem::take(&mut ctx.named_bodies);
    history.sheet_rules = ctx
        .sheet_rules
        .iter()
        .map(sheet::SheetRule::value)
        .collect();
    history.sketch_sources = ctx
        .sketches
        .iter()
        .map(|(source, mapped)| (mapped.feature, source.clone()))
        .collect();
    history.next_id = ctx.next_id;
    history.pattern_replay_required = ctx.pattern_replay_required;
    history.topological_replay_required = ctx.topological_replay_required;
    history.native_loft_replay_required = ctx.native_loft_replay_required;
    history.blends = std::mem::take(&mut ctx.blends);
    history.projections = std::mem::take(&mut ctx.projections);
    history.holds = std::mem::take(&mut ctx.holds);
    Ok(history)
}

/// The design's own sketches, each mapped as a SolidCraft sketch, for a design whose sketches
/// no feature history carries (an assembly's): every planar sketch that maps, with the
/// parameters their dimensions use, and how many sketches did not map.
pub(crate) fn sketches(model: &Model, report: &mut Report) -> (History, usize) {
    sketches_where(model, &SketchWire::new(), report, &|_| true)
}

/// [`sketches`] for the sketches whose ids `wanted` accepts; the count left out is of those.
/// `cache` is shared between calls on the same model.
pub(crate) fn sketches_where(
    model: &Model,
    cache: &SketchWire,
    report: &mut Report,
    wanted: &dyn Fn(&str) -> bool,
) -> (History, usize) {
    let mut kept = History::default();
    let count = model
        .ir
        .design
        .sketches
        .iter()
        .filter(|sketch| wanted(sketch.id.as_str()))
        .count();
    if count == 0 {
        return (kept, 0);
    }
    if !model.ir.scope_violations().is_empty() || !IR_VERSIONS.contains(&model.ir.ir_version()) {
        return (kept, count);
    }
    // Reference sketches read only the neutral arenas in `wire::SKETCH_ARENAS`. Keep those
    // expanded once, without expanding native records or the rest of the model.
    let Some(wire) = cache
        .wire
        .get_or_init(|| wire::only_arenas(&model.ir, wire::SKETCH_ARENAS).ok())
        .as_ref()
    else {
        return (kept, count);
    };
    // The design's parameters do not depend on which sketches are wanted: map them once.
    let (params, param_names, param_notes) = cache.params.get_or_init(|| {
        let mut notes = Report::default();
        let (params, names) = params::map(model, &mut notes);
        (params, names, notes)
    });
    let mut ctx = Context::new(wire);
    ctx.source = Some(model);
    ctx.reading_only = Some(wire::SKETCH_ARENAS);
    ctx.params = param_names.clone();
    let mut left_out = 0;
    for sketch in ctx.arena("sketches") {
        if !sketch.get("id").and_then(Value::as_str).is_some_and(wanted) {
            continue;
        }
        let feature = serde_json::json!({ "name": sketch.get("name") });
        let definition = serde_json::json!({
            "sketch": { "kind": "planar", "sketch": sketch.get("id") },
        });
        // A sketch that does not map is counted, and leaves no notes of its own behind.
        let mut notes = Report::default();
        match sketch::map(&feature, &definition, &mut ctx, &mut notes) {
            Ok(mut mapped) => {
                report.append(notes);
                let name = ctx.unique_name(&mapped, kept.features.iter());
                if let Some(fields) = mapped.as_object_mut() {
                    fields.insert("name".to_owned(), Value::String(name));
                }
                kept.features.push(mapped);
            }
            Err(_) => left_out += 1,
        }
    }
    kept.params = params.clone();
    params::unsigned_dimensions(&mut kept, &ctx);
    let used = kept
        .features
        .iter()
        .filter_map(|feature| feature.pointer("/sketch/constraints"))
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(|constraint| constraint.get("param").and_then(Value::as_str))
        .map(str::to_owned)
        .collect();
    kept.params = params::needed(kept.params, used);
    // Only the notes about parameters the sketches keep.
    let names: Vec<&str> = kept
        .params
        .iter()
        .filter_map(|param| param.get("name").and_then(Value::as_str))
        .collect();
    for loss in param_notes.losses() {
        let about = |name: &&str| {
            loss.subject == format!("parameter {name}")
                || loss.detail.starts_with(&format!("renamed to {name}:"))
        };
        if names.iter().any(about) {
            report.push_at(loss.stage, loss.severity, &loss.subject, &loss.detail);
        }
    }
    kept.sketch_sources = ctx
        .sketches
        .iter()
        .map(|(source, mapped)| (mapped.feature, source.clone()))
        .collect();
    kept.next_id = ctx.next_id;
    (kept, left_out)
}

/// The arenas the reference sketches read, in the wire form of the model, and the design's
/// parameters as SolidCraft states them with their notes. Each is built the first time it is
/// asked for, so a conversion that maps several groups of sketches builds them once.
#[derive(Default)]
pub(crate) struct SketchWire {
    wire: OnceCell<Option<Value>>,
    params: OnceCell<(Vec<Value>, BTreeMap<String, String>, Report)>,
}

impl SketchWire {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    fn set(&self, wire: Option<Value>) -> Result<(), Option<Value>> {
        self.wire.set(wire)
    }

    #[cfg(test)]
    fn get(&self) -> Option<&Option<Value>> {
        self.wire.get()
    }
}

/// What SolidCraft rebuilt before each blend, as [`crate::verify::replay_edges`] reports it.
pub(crate) type Replayed = Result<Vec<Result<crate::verify::Replay, String>>, String>;

/// The existing one-source/many-features naming convention, shared by mapping and proving.
fn numbered_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut name = base.to_owned();
    let mut n = 2;
    while taken(&name) {
        name = format!("{base} ({n})");
        n += 1;
    }
    name
}

/// Replace a blend with its independent per-body operations. Keep its original ID last:
/// rollback markers and the source's complete post-feature comparison then include every
/// operation. Added IDs share the source outcome, so replay failures shorten it as a unit.
fn split_blend(
    history: &mut History,
    at: usize,
    source: usize,
    selections: Vec<blend::Selection>,
) -> Result<(), String> {
    let template = history
        .features
        .get(at)
        .cloned()
        .ok_or("the mapped blend is missing")?;
    let base = template
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("Blend");
    let last = selections.len().saturating_sub(1);
    let mut features: Vec<Value> = Vec::new();
    for (index, selection) in selections.into_iter().enumerate() {
        let mut feature = template.clone();
        let name = numbered_name(base, |name| {
            history
                .features
                .iter()
                .enumerate()
                .any(|(i, f)| i != at && f.get("name").and_then(Value::as_str) == Some(name))
                || features
                    .iter()
                    .any(|f| f.get("name").and_then(Value::as_str) == Some(name))
        });
        if let Some(fields) = feature.as_object_mut() {
            fields.insert("body".to_owned(), json!(selection.body));
            fields.insert("edges".to_owned(), json!(selection.points));
            fields.insert("name".to_owned(), json!(name));
            if index != last {
                let id = history.next_id;
                history.next_id = history.next_id.saturating_add(1);
                fields.insert("id".to_owned(), json!(id));
                history.sources.insert(id, source);
            }
        }
        features.push(feature);
    }
    if last > 0 {
        let names: Vec<Value> = features
            .iter()
            .filter_map(|f| f.get("name").cloned())
            .collect();
        for target in history.features.iter_mut().skip(at.saturating_add(1)) {
            if !matches!(
                target.get("type").and_then(Value::as_str),
                Some("pattern" | "mirror")
            ) {
                continue;
            }
            let Some(seeds) = target.get_mut("features").and_then(Value::as_array_mut) else {
                continue;
            };
            let matches = seeds
                .iter()
                .filter(|seed| seed.as_str() == Some(base))
                .count();
            if matches == 0 {
                continue;
            }
            if seeds.len().saturating_add(matches.saturating_mul(last)) > pattern::MAX_SEEDS {
                return Err("patterns with more than 10000 seeds are not supported yet".to_owned());
            }
            *seeds = seeds
                .iter()
                .flat_map(|seed| {
                    if seed.as_str() == Some(base) {
                        names.clone()
                    } else {
                        vec![seed.clone()]
                    }
                })
                .collect();
        }
    }
    history.features.splice(at..at.saturating_add(1), features);
    Ok(())
}

/// Settles which face each of an unequal chamfer's per-body features (`at` and the `added` ones
/// after it) takes first, on SolidCraft's own cut: as written when the replay after it has
/// edges on its body where `cuts` put them, else with `flip`. Bodies are disjoint, so each
/// feature is settled on its own. `Ok(true)` when any had to be flipped.
fn orient_unequal(
    history: &mut History,
    at: usize,
    added: usize,
    cuts: &[blend::Cut],
    replay: &mut impl FnMut(&History, &[u64], bool) -> Replayed,
) -> Result<bool, String> {
    let mut flipped = false;
    for index in at..=at.saturating_add(added) {
        let feature = history
            .features
            .get(index)
            .ok_or("the mapped chamfer is missing")?;
        let id = feature
            .get("id")
            .and_then(Value::as_u64)
            .ok_or("the mapped chamfer is missing")?;
        let body = feature
            .get("body")
            .and_then(Value::as_str)
            .ok_or("the mapped chamfer names no body")?
            .to_owned();
        let mut failed = None;
        let mut settled = false;
        for flip in [false, true] {
            if flip {
                if let Some(fields) = history
                    .features
                    .get_mut(index)
                    .and_then(Value::as_object_mut)
                {
                    // A two-offset fillet keeps its face order in its style.
                    match fields.get_mut("style").and_then(Value::as_object_mut) {
                        Some(style) => style.insert("flip".to_owned(), Value::Bool(true)),
                        None => fields.insert("flip".to_owned(), Value::Bool(true)),
                    };
                }
            }
            match replay(history, &[id], false)?.first() {
                Some(Ok(after)) if blend::cut_as(cuts, &body, &after.bodies) => {
                    flipped |= flip;
                    settled = true;
                    break;
                }
                Some(Err(why)) => failed = Some(why.clone()),
                _ => {}
            }
        }
        if !settled {
            return Err(match failed {
                Some(why) => format!("SolidCraft cannot cut it either way round: {why}"),
                None => {
                    "SolidCraft cuts it on other faces than the source either way round".to_owned()
                }
            });
        }
    }
    Ok(flipped)
}

/// What proving a pending feature settled.
enum Proven {
    /// The blend is proven and emitted, with `added` additional per-body operations; `flipped`
    /// when an unequal chamfer had to take SolidCraft's other face first.
    Bodies {
        added: usize,
        flipped: bool,
    },
    /// A sweep path bound to the unique earlier body carrying all its edges.
    Path,
    /// A face profile's sketch rewritten on the other side of its plane, if it had to be.
    Sketch(Option<Value>),
    /// A hole axis signed to enter the proven face.
    Hole(sketch::V3),
    InferredHole(String),
}

/// Writes the extrude at `at`, which takes the face's regions of the outline sketched in `sketch`, on
/// `projected`, SolidCraft's own projection of the face, where the replay rebuilds the same
/// bodies from both, or only from the projection. Whether it did.
fn project_face(
    history: &mut History,
    at: usize,
    sketch: u64,
    projected: &Value,
    replay: &mut impl FnMut(&History, &[u64], bool) -> Replayed,
) -> bool {
    let uses = |feature: &Value| feature.get("sketch").and_then(Value::as_u64) == Some(sketch);
    let Some(extrude) = history.features.get(at).filter(|feature| {
        uses(feature)
            && feature.get("type").and_then(Value::as_str) == Some("extrude")
            // A face with holes is stated by its regions, one without by all of the sketch.
            && matches!(
                feature.pointer("/profiles/type").and_then(Value::as_str),
                Some("all" | "whole_boundaries")
            )
    }) else {
        return false;
    };
    let Some(extrude_id) = extrude.get("id").and_then(Value::as_u64) else {
        return false;
    };
    if history
        .features
        .iter()
        .filter(|feature| uses(feature))
        .count()
        != 1
    {
        return false;
    }
    let drawn = history.features.clone();
    let is = |feature: &Value, id: u64| feature.get("id").and_then(Value::as_u64) == Some(id);
    let mut sketched = None;
    let mut extruded = None;
    for feature in &mut history.features {
        if is(feature, sketch) {
            sketched = Some(feature);
        } else if is(feature, extrude_id) {
            extruded = Some(feature);
        }
    }
    let (Some(sketched), Some(extruded)) = (sketched, extruded) else {
        return false;
    };
    link_face(sketched, extruded, projected);
    let linked = std::mem::replace(&mut history.features, drawn);
    let after = replay(history, &[extrude_id], true);
    let drawn = std::mem::replace(&mut history.features, linked);
    let same = match (after, replay(history, &[extrude_id], true)) {
        (Ok(a), Ok(b)) => match (a.first(), b.first()) {
            (Some(Ok(a)), Some(Ok(b))) => same_shapes(a, b),
            // The outline drawn does not replay: the projection is all there is to check.
            (Some(Err(_)), Some(Ok(_))) => true,
            _ => false,
        },
        _ => false,
    };
    if !same {
        history.features = drawn;
    }
    same
}

/// Writes `projected`, SolidCraft's projection of a face, as `sketch`, and lets `extrude` run
/// along it.
fn link_face(sketch: &mut Value, extrude: &mut Value, projected: &Value) {
    let links: Vec<Value> = projected
        .pointer("/sketch/links")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|link| link.get("id"))
        .cloned()
        .collect();
    if let Some(fields) = sketch.as_object_mut() {
        for key in ["plane", "sketch"] {
            if let Some(value) = projected.get(key) {
                fields.insert(key.to_owned(), value.clone());
            }
        }
    }
    if let Some(fields) = extrude.as_object_mut() {
        fields.insert(
            "profiles".to_owned(),
            json!({"type": "linked_faces", "links": links}),
        );
    }
}

/// Whether two replays hold bodies of the same faces, by their areas and the planes they lie in.
fn same_shapes(a: &crate::verify::Replay, b: &crate::verify::Replay) -> bool {
    let measured = |replay: &crate::verify::Replay| -> Vec<(f64, f64)> {
        replay
            .faces
            .iter()
            .flatten()
            .map(|face| {
                let offset = face
                    .normal
                    .map_or(0.0, |normal| sketch::dot(normal, face.point));
                (face.area, offset)
            })
            .collect()
    };
    let (first, mut second) = (measured(a), measured(b));
    // Faces of equal areas differ in the last digits, so each is looked up, not paired by order.
    a.bodies.len() == b.bodies.len()
        && !first.is_empty()
        && first.len() == second.len()
        && first.iter().all(|a| {
            let twin = second.iter().position(|b| {
                (a.0 - b.0).abs() <= crate::tolerances::FACE_AREA_STRAIGHT * a.0.max(1.0)
                    && (a.1 - b.1).abs() <= crate::tolerances::FACE_PLANE_MM
            });
            twin.map(|twin| second.swap_remove(twin)).is_some()
        })
}

/// `replay` of the history at `steps` for proving `blends`, with SolidCraft's faces when one of
/// them needs or may use them. When faces only may help ([`blend::Pending::may_use_faces`]) and
/// the replay with them fails, it is replayed without, so blends their edges prove still map.
fn replay_for(
    replay: &mut impl FnMut(&History, &[u64], bool) -> Replayed,
    history: &History,
    steps: &[u64],
    blends: &[blend::Pending],
) -> Replayed {
    let needed = blends.iter().any(|pending| {
        pending.face.as_ref().is_some_and(|f| !f.inferred_body) || pending.needs_faces()
    });
    let optional = !needed && blends.iter().any(blend::Pending::may_use_faces);
    let replayed = replay(history, steps, needed || optional);
    if optional && replayed.is_err() {
        return replay(history, steps, false);
    }
    replayed
}

/// Replays the one state `replayed` holds at `step`, after the feature `marker`, again where the
/// proof of `pending` reads the names SolidCraft gives faces and edges there.
fn read_anew(
    replayed: &mut Replayed,
    step: usize,
    marker: u64,
    pending: &blend::Pending,
    history: &History,
    replay: &mut impl FnMut(&History, &[u64], bool) -> Replayed,
) {
    if pending.face.is_none() && !pending.needs_faces() && !pending.may_use_faces() {
        return;
    }
    let Some(state) = replayed
        .as_mut()
        .ok()
        .and_then(|states| states.get_mut(step))
    else {
        return;
    };
    let anew = replay_for(replay, history, &[marker], std::slice::from_ref(pending));
    *state = anew.and_then(|states| {
        states
            .into_iter()
            .next()
            .unwrap_or_else(|| Err("SolidCraft's replay of it is missing".to_owned()))
    });
}

/// Proves the input edges of every blend of a history that maps, on the bodies `replay`
/// gives for the history before each blend (`replay(history, after)` with the ids of the
/// features each blend follows), and names its body. A blend that cannot be proven blocks
/// the history with the reason; without a replay (`replay` returning `Err`) none can be.
pub(crate) fn prove_blends(
    mapping: &mut Mapping,
    mut replay: impl FnMut(&History, &[u64], bool) -> Replayed,
    mut measure: impl FnMut(&History, std::time::Duration) -> infer::Fit,
    mut result: impl FnMut(&mut History, u64, bool, bool) -> Result<infer::Fit, String>,
) {
    let Ok(history) = &mut mapping.result else {
        return;
    };
    if history.blends.is_empty() {
        return;
    }
    let after: Vec<Option<u64>> = history
        .blends
        .iter()
        .map(|pending| {
            pending
                .feature
                .checked_sub(1)
                .and_then(|before| history.features.get(before))
                .and_then(|feature| feature.get("id"))
                .and_then(Value::as_u64)
        })
        .collect();
    let steps: Vec<u64> = after.iter().flatten().copied().collect();
    let mut replayed = if steps.is_empty() {
        Ok(Vec::new())
    } else {
        replay_for(&mut replay, history, &steps, &history.blends)
    };
    let mut blends = std::mem::take(&mut history.blends);
    for pending in &mut blends {
        let id = history.features.get(pending.feature);
        let id = id.and_then(|step| step.get("id")?.as_u64());
        let stored = id.and_then(|id| history.stored_bodies.get(&id));
        if !stored.is_some_and(|bodies| bodies.iter().any(|body| body.volume.is_some())) {
            pending.unconfirmed();
        }
    }
    let mut step = 0usize;
    let mut renamed = false;
    let mut first = None;
    let mut inserted = 0usize;
    let mut base_face_results: Vec<(usize, String, Option<u64>)> = Vec::new();
    for (index, (pending, marker)) in blends.iter().zip(&after).enumerate() {
        let outside = history
            .features
            .get(pending.feature.saturating_add(inserted))
            .is_some_and(|feature| feature.get(extrude::OUTSIDE_RESULT).is_some());
        if let (true, false, Some(marker)) = (renamed, outside, marker) {
            read_anew(&mut replayed, step, *marker, pending, history, &mut replay);
        }
        // A fillet refused before this step: no later one could be proven behind it.
        while let Some(source) = replayed
            .as_ref()
            .ok()
            .and_then(|states| states.get(step)?.as_ref().err())
            .and_then(|why| unchain_refused(history, why, &mut result))
        {
            if let Some(fillet) = blends.iter().find(|fillet| fillet.outcome == source) {
                mapping
                    .notes
                    .push(Severity::Degraded, &fillet.subject, UNCHAINED);
            }
            let remaining: Vec<u64> = after.iter().skip(index).flatten().copied().collect();
            let later = blends.get(index..).unwrap_or_default();
            replayed = replay_for(&mut replay, history, &remaining, later);
            step = 0;
        }
        // Whether SolidCraft refused another feature of the same source step before this one.
        let mut refused = false;
        // The proven face as SolidCraft's own projection, to be tried in place of its outline.
        let mut projected = None;
        let proven = if outside {
            if marker.is_some() {
                step = step.saturating_add(1);
            }
            Ok(Proven::Sketch(None))
        } else {
            match (marker, &replayed) {
                (None, _) => Err(if pending.path {
                    "no feature before it builds a body carrying its path".to_owned()
                } else {
                    "no feature before it builds a body to blend".to_owned()
                }),
                (Some(_), Err(why)) => Err(if !pending.path && !pending.edges.is_empty() {
                    format!("its stored input edges cannot be matched to the rebuilt body because SolidCraft replay is unavailable: {why}")
                } else {
                    format!("its input edges are found only on SolidCraft's replay of the history before it, and there is none: {why}")
                }),
                (Some(_), Ok(bodies)) => {
                    let at = bodies.get(step);
                    step = step.saturating_add(1);
                    match at {
                    Some(Ok(before)) => match &pending.face {
                        None => blend::prove(pending, &before.bodies, &before.faces).and_then(
                            |selections| {
                                let selections = blend::inner_first(pending, selections, &before.bodies, &before.faces);
                                if pending.path {
                                    let [selection] = selections.as_slice() else {
                                        return Err("its input edge path crosses several rebuilt bodies, which is not supported yet".to_owned());
                                    };
                                    let fields = history.features
                                        .get_mut(pending.feature.saturating_add(inserted))
                                        .and_then(Value::as_object_mut)
                                        .ok_or("the mapped sweep is missing")?;
                                    fields.insert("path_body".to_owned(), json!(selection.body));
                                    fields.insert("path_edges".to_owned(), json!(selection.points));
                                    return Ok(Proven::Path);
                                }
                                let cuts = pending
                                    .unequal
                                    .as_ref()
                                    .map(|unequal| {
                                        blend::cuts(
                                            unequal,
                                            &pending.edges,
                                            &before.bodies,
                                            &before.faces,
                                        )
                                    })
                                    .transpose()?;
                                let added = selections.len().saturating_sub(1);
                                let at = pending.feature.saturating_add(inserted);
                                split_blend(history, at, pending.outcome, selections)?;
                                let flipped = match cuts {
                                    Some(cuts) => {
                                        orient_unequal(history, at, added, &cuts, &mut replay)?
                                    }
                                    None => false,
                                };
                                Ok(Proven::Bodies { added, flipped })
                            },
                        ),
                        Some(face) if face.inferred_target => {
                            face_profile::infer_hole_target(face, before).map(Proven::InferredHole)
                        }
                        Some(face) => face_profile::prove_for_outcome(
                            face,
                            before,
                            mapping.features.get_mut(pending.outcome),
                        )
                        .and_then(|mirrored| {
                            projected = face_profile::linked(face, before, mirrored);
                            if let Some(direction) = face.entry_direction(mirrored)? {
                                Ok(Proven::Hole(direction))
                            } else if mirrored && face.transform_refusal.is_none() {
                                face.sketch(true)
                                    .map(|(sketch, _)| Proven::Sketch(Some(sketch)))
                            } else {
                                Ok(Proven::Sketch(None))
                            }
                        }),
                    },
                    Some(Err(why)) => {
                        refused = refused_source(history, why) == Some(pending.outcome);
                        Err(format!(
                            "SolidCraft cannot replay the history before it: {why}"
                        ))
                    }
                    None => {
                        Err("SolidCraft's replay of the history before it is missing".to_owned())
                    }
                }
                }
            }
        };
        let proven = proven.map_err(|reason| {
            pending
                .face
                .as_ref()
                .and_then(|face| face.transform_refusal)
                .map_or(reason, str::to_owned)
        });
        // A last blend whose edges the proof cannot pin down: measure the nearby rebuilt edges.
        let proven = match proven {
            Err(reason) if pending.face.is_none() && reason.starts_with(blend::UNPROVEN) => {
                let at = pending.feature.saturating_add(inserted);
                let bodies = replayed
                    .as_ref()
                    .ok()
                    .and_then(|steps| steps.get(step.saturating_sub(1)))
                    .and_then(|replay| replay.as_ref().ok())
                    .map(|replay| &replay.bodies);
                match bodies.and_then(|bodies| {
                    infer::edges(history, at, pending.outcome, pending, bodies, &mut measure)
                }) {
                    Some(Ok((selections, inferred))) => {
                        let added = selections.len().saturating_sub(1);
                        split_blend(history, at, pending.outcome, selections).map(|()| {
                            for id in history
                                .features
                                .iter()
                                .skip(at)
                                .take(added.saturating_add(1))
                                .filter_map(|feature| feature.get("id").and_then(Value::as_u64))
                            {
                                history.measured.insert(id, "profile region");
                            }
                            if let Some(outcome) = mapping.features.get_mut(pending.outcome) {
                                outcome.inferred = Some(inferred);
                            }
                            Proven::Bodies {
                                added,
                                flipped: false,
                            }
                        })
                    }
                    Some(Err(why)) => Err(format!("{reason}; {why}")),
                    None => Err(reason),
                }
            }
            proven => proven,
        };
        if let Some(unequal) = pending.unequal.as_ref().filter(|u| u.fillet) {
            if let Some(outcome) = mapping.features.get_mut(pending.outcome) {
                outcome.fillet_order_evidence = Some(
                    if proven.is_ok() {
                        unequal.evidence
                    } else {
                        "none"
                    }
                    .to_owned(),
                );
            }
        }
        let admitted = proven.is_ok();
        match proven {
            Ok(proven @ (Proven::Bodies { .. } | Proven::Path)) => {
                let (added, changed) = match proven {
                    Proven::Bodies { added, flipped } => (added, flipped),
                    _ => (0, true),
                };
                inserted = inserted.saturating_add(added);
                if (added > 0 || changed) && index.saturating_add(1) < blends.len() {
                    // Later blends must see all per-body operations, including earlier
                    // radius groups, as written. Their original last IDs remain rollback markers.
                    let remaining: Vec<u64> = after
                        .iter()
                        .skip(index.saturating_add(1))
                        .flatten()
                        .copied()
                        .collect();
                    let later = blends.get(index.saturating_add(1)..).unwrap_or_default();
                    replayed = replay_for(&mut replay, history, &remaining, later);
                    step = 0;
                }
            }
            // The face's sketch on the other side, which runs along the face's outward normal.
            Ok(Proven::Sketch(mirrored)) => {
                let id = pending.face.as_ref().map(|face| face.sketch);
                // A face linked already was measured on the side it is on.
                let linked = history
                    .features
                    .get(pending.feature.saturating_add(inserted))
                    .and_then(|feature| feature.pointer("/profiles/type"))
                    .and_then(Value::as_str)
                    == Some("linked_faces");
                let mirrored = mirrored.filter(|_| !linked);
                let target = history
                    .features
                    .iter_mut()
                    .find(|feature| feature.get("id").and_then(Value::as_u64) == id);
                if let (Some(mirrored), Some(target)) = (mirrored, target) {
                    for key in ["plane", "sketch"] {
                        if let (Some(value), Some(fields)) =
                            (mirrored.get(key), target.as_object_mut())
                        {
                            fields.insert(key.to_owned(), value.clone());
                        }
                    }
                    // A one-sided partial revolve was signed for the assumed side.
                    if let Some(fields) = history
                        .features
                        .get_mut(pending.feature.saturating_add(inserted))
                        .and_then(Value::as_object_mut)
                        .filter(|fields| fields.contains_key(revolve::FACE_SIDE))
                    {
                        if let Some(angle) = fields.get("angle").and_then(Value::as_str) {
                            let flipped = revolve::negated(angle);
                            fields.insert("angle".to_owned(), json!(flipped));
                        }
                    }
                    if index.saturating_add(1) < blends.len() {
                        // The extrude now runs the other way, so later proofs need a replay
                        // of the history as it will be written, not the one before the flip.
                        let remaining: Vec<u64> = after
                            .iter()
                            .skip(index.saturating_add(1))
                            .flatten()
                            .copied()
                            .collect();
                        let later = blends.get(index.saturating_add(1)..).unwrap_or_default();
                        replayed = replay_for(&mut replay, history, &remaining, later);
                        step = 0;
                    }
                }
                let at = pending.feature.saturating_add(inserted);
                if let (Some(projected), Some(id)) = (projected.take(), id) {
                    // SolidCraft names faces by the curves that swept them. The bodies are the
                    // same, so only a proof that reads names needs the state before it anew.
                    renamed |= project_face(history, at, id, &projected, &mut replay);
                }
            }
            Ok(Proven::InferredHole(body)) => {
                let target = history
                    .features
                    .get_mut(pending.feature.saturating_add(inserted))
                    .and_then(Value::as_object_mut);
                if let Some(fields) = target {
                    fields.insert("body".to_owned(), json!(body));
                }
                if index.saturating_add(1) < blends.len() {
                    let remaining: Vec<u64> = after
                        .iter()
                        .skip(index.saturating_add(1))
                        .flatten()
                        .copied()
                        .collect();
                    let later = blends.get(index.saturating_add(1)..).unwrap_or_default();
                    replayed = replay_for(&mut replay, history, &remaining, later);
                    step = 0;
                }
                let note = if pending.face.as_ref().is_some_and(|f| f.inferred_body) {
                    "its target body is not stated in the file; Dutchman used the only body at this point"
                } else {
                    "its target face is not stated in the file; Dutchman used the one face at the hole positions"
                };
                mapping.notes.push(Severity::Info, &pending.subject, note);
            }
            Ok(Proven::Hole(direction)) => {
                let target = history
                    .features
                    .get_mut(pending.feature.saturating_add(inserted));
                let value = serde_json::json!(direction);
                if let Some(fields) = target.and_then(Value::as_object_mut) {
                    let changed = fields.get("direction") != Some(&value);
                    fields.insert("direction".to_owned(), value);
                    if changed && index.saturating_add(1) < blends.len() {
                        let remaining: Vec<u64> = after
                            .iter()
                            .skip(index.saturating_add(1))
                            .flatten()
                            .copied()
                            .collect();
                        let later = blends.get(index.saturating_add(1)..).unwrap_or_default();
                        replayed = replay_for(&mut replay, history, &remaining, later);
                        step = 0;
                    }
                }
            }
            Err(reason) => {
                if let Some(outcome) = mapping.features.get_mut(pending.outcome) {
                    outcome.status = FeatureStatus::Blocked;
                    outcome.reason = Some(reason.clone());
                }
                if refused && first.is_none() {
                    mapping
                        .causes
                        .insert(pending.outcome, bridge::Cause::Refused);
                }
                first.get_or_insert_with(|| {
                    (pending.outcome, format!("{}: {reason}", pending.subject))
                });
            }
        }
        let at = pending.feature.saturating_add(inserted);
        if let Some(fields) = history.features.get_mut(at).and_then(Value::as_object_mut) {
            fields.remove(revolve::FACE_SIDE);
            fields.remove(extrude::OUTSIDE_RESULT);
        }
        let shape_result = history
            .features
            .get_mut(at)
            .and_then(Value::as_object_mut)
            .and_then(|fields| fields.remove(extrude::SHAPE_RESULT))
            .and_then(|v| v.as_bool());
        if admitted {
            if let Some(final_state) = shape_result {
                let id = history
                    .features
                    .get(at)
                    .and_then(|f| f.get("id"))
                    .and_then(Value::as_u64);
                let final_result = final_state && history.stop.is_none();
                let fit = id
                    .map(|id| result(history, id, final_result, outside))
                    .unwrap_or_else(|| Err("the mapped cut has no feature identifier".to_owned()));
                let why = if outside {
                    match fit {
                        Ok(infer::Fit::Matches(_)) => None,
                        Ok(infer::Fit::Exhausted(why)) => Some(why),
                        Ok(infer::Fit::Differs(why)) | Err(why) => Some(format!(
                            "an outside cut is not proved against the recorded result or final solid; not supported yet: {why}"
                        )),
                        Ok(infer::Fit::Unknown) => Some("an outside cut is not proved against the recorded result or final solid; not supported yet: result verification is unavailable".to_owned()),
                    }
                } else {
                    match fit {
                    Ok(infer::Fit::Matches(_)) => None,
                    Ok(infer::Fit::Exhausted(why)) => Some(why),
                    Ok(infer::Fit::Differs(why)) => Some(format!("its reduced to-shape sweep differs from the source result: {why}")),
                    Ok(infer::Fit::Unknown) | Err(_) => Some("its reduced to-shape sweep needs a verified source checkpoint or final body".to_owned()),
                }
                };
                if let Some(why) = why {
                    if let Some(outcome) = mapping.features.get_mut(pending.outcome) {
                        outcome.status = FeatureStatus::Blocked;
                        outcome.reason = Some(why.clone());
                    }
                    first.get_or_insert((pending.outcome, why));
                }
            }
        }
        if let Some(fields) = history.features.get_mut(at).and_then(Value::as_object_mut) {
            fields.remove(extrude::OUTSIDE_BOUNDS);
            fields.remove(extrude::OUTSIDE_TARGETS);
        }
        let result_proof = history
            .features
            .get_mut(at)
            .and_then(Value::as_object_mut)
            .and_then(|fields| fields.remove(extrude::BASE_FACE_RESULT))
            .and_then(|value| value.as_bool());
        if admitted && result_proof.is_some() {
            let id = history
                .features
                .get(at)
                .and_then(|feature| feature.get("id"))
                .and_then(Value::as_u64);
            base_face_results.push((pending.outcome, pending.subject.clone(), id));
        }
    }
    if !base_face_results.is_empty() {
        // Matching the selected face on the imported base proves its boundary and
        // outward side, but not that the base and the feature share the source's
        // result frame. Never guess a translation or choose the opposite end face.
        // Run this check only after every pending face profile and blend in the
        // timeline has been proven, so later sketches are oriented and later blends
        // carry their bodies and edges before comparing the full replay with the
        // source's final body.
        let final_state = history.stop.is_none() && first.is_none();
        let fit = if final_state {
            measure(history, infer::MEASURE_BUDGET)
        } else {
            infer::Fit::Unknown
        };
        let proved: Vec<u64> = base_face_results
            .iter()
            .filter_map(|(_, _, id)| *id)
            .collect();
        if leaves_open(&fit, history, &proved) {
            hold_to_recorded_bodies(history, &mut base_face_results);
        }
        let refusal = match fit {
            infer::Fit::Matches(measure)
                if measure.deviation.is_some_and(|deviation| deviation.within()) =>
            {
                None
            }
            infer::Fit::Matches(measure) if measure.deviation.is_some() => {
                measure.deviation.map(|deviation| {
                    format!(
                        "a face extrude on an imported base is not supported yet without a matching source result check: surfaces differ by {:.6} mm",
                        deviation.max
                    )
                })
            }
            infer::Fit::Exhausted(why) => Some(why),
            infer::Fit::Differs(why) => Some(format!(
                "a face extrude on an imported base is not supported yet without a matching source result check: {why}"
            )),
            infer::Fit::Unknown | infer::Fit::Matches(_) => Some(
                "a face extrude on an imported base is not supported yet without a matching source result check".to_owned(),
            ),
        };
        if let Some(reason) = refusal {
            for (outcome_index, subject, _) in base_face_results {
                if let Some(outcome) = mapping.features.get_mut(outcome_index) {
                    outcome.status = FeatureStatus::Blocked;
                    outcome.reason = Some(reason.clone());
                }
                if first.as_ref().is_none_or(|(at, _)| outcome_index < *at) {
                    first = Some((outcome_index, format!("{subject}: {reason}")));
                }
            }
        }
    }
    if let Some((source, reason)) = first {
        shorten(mapping, source, reason);
    }
}

/// Whether the volume of each body `feature` changes is known as the source recorded it: read
/// from the record, or measured of the recorded body, which `stored` then holds.
fn changed_volumes_recorded(
    feature: &Value,
    ctx: &Context,
    stored: &[crate::verify::StoredBody],
) -> bool {
    let Some(id) = feature.get("id").and_then(Value::as_str) else {
        return false;
    };
    let keys = Some(listed_slots(feature))
        .filter(|keys| keys.len() == stored.len())
        .unwrap_or_default();
    feature
        .pointer("/source_properties/affected_bodies")
        .and_then(Value::as_str)
        .is_some_and(|slots| {
            slots.split(',').all(|slot| {
                recovered_pool::measures(ctx, id, slot).is_some_and(|measures| measures.0.is_some())
                    || keys
                        .iter()
                        .position(|key| *key == slot.trim())
                        .and_then(|at| stored.get(at))
                        .is_some_and(|body| body.volume.is_some())
            })
        })
}

/// The slots of the bodies the source lists after `feature`, in its order.
fn listed_slots(feature: &Value) -> Vec<&str> {
    feature
        .pointer("/source_properties/body_centers")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .split(';')
        .filter(|entry| !entry.is_empty())
        .filter_map(|entry| entry.rsplit_once(':').map(|(key, _)| key.trim()))
        .collect()
}

/// Whether `fit`, of the whole history with the source's final body, leaves open whether the
/// steps `proved` are right: no surface was compared, or the bodies differ, which any other step
/// can be the cause of. Not where SolidCraft refused one of them.
fn leaves_open(fit: &infer::Fit, history: &History, proved: &[u64]) -> bool {
    match fit {
        infer::Fit::Unknown => true,
        infer::Fit::Matches(measure) => measure.deviation.is_none(),
        infer::Fit::Differs(why) => !history.features.iter().any(|step| {
            let id = step.get("id").and_then(Value::as_u64);
            id.is_some_and(|id| proved.contains(&id)) && infer::step_refused(step, why)
        }),
        infer::Fit::Exhausted(_) => false,
    }
}

/// A history that ends early, or that of a component, has no final body to compare. A face extrude the source recorded
/// the volume of its changed bodies after is held to the recorded bodies instead, as a recovered profile is: the complete replay
/// must rebuild them, or the history stops at it. `results` keeps those with no such record.
fn hold_to_recorded_bodies(history: &mut History, results: &mut Vec<(usize, String, Option<u64>)>) {
    results.retain(|(_, _, id)| {
        let Some(id) = id.filter(|id| history.records_changed_volumes(*id)) else {
            return true;
        };
        history
            .measured
            .entry(id)
            .or_insert(recovered_profile::KIND);
        false
    });
}

/// Maps, just before `feature`, each sketch it uses that the source keeps without a timeline
/// row (`bound` holds those that have one) and that is not mapped yet, so the feature finds it.
/// A sketch that does not map is left for the feature to refuse with its own reason.
/// `bound_spatial` holds the 3D sketches a timeline row binds, and is `None` when the other 3D
/// sketches are not mapped this way (before 0.44, or when no sketch with an unstated plane was
/// left out).
fn map_unbound_sketches(
    feature: &Value,
    bound: &std::collections::BTreeSet<String>,
    bound_spatial: Option<&std::collections::BTreeSet<String>>,
    ctx: &mut Context,
    report: &mut Report,
    history: &mut History,
    references: &mut History,
) {
    let mut used = Vec::new();
    collect_strings(operation(feature), &mut used);
    for id in used {
        let planar = !bound.contains(&id) && !ctx.sketches.contains_key(&id);
        let (sketch, mapped) = match ctx.row("sketches", &id) {
            Some(sketch) if planar => {
                let source = serde_json::json!({"name": sketch.get("name")});
                let definition = serde_json::json!({"sketch": {"kind": "planar", "sketch": id}});
                (sketch, sketch::map(&source, &definition, ctx, report))
            }
            Some(_) => continue,
            None => {
                let Some(sketch) = ctx.row("spatial_sketches", &id) else {
                    continue;
                };
                if bound_spatial.is_none_or(|bound| bound.contains(&id))
                    || ctx.spatial.contains_key(&id)
                {
                    continue;
                }
                let source = serde_json::json!({"name": sketch.get("name")});
                let definition = serde_json::json!({"sketch": id});
                (sketch, spatial::map(&source, &definition, ctx, report))
            }
        };
        let Ok(mut mapped) = mapped else {
            continue;
        };
        let name = ctx.unique_name(&mapped, history.features.iter());
        if let Some(fields) = mapped.as_object_mut() {
            fields.insert("name".to_owned(), Value::String(name));
        }
        if let Some(id) = mapped.get("id").and_then(Value::as_u64) {
            note_visibility(history, sketch, id);
        }
        references.features.push(mapped.clone());
        history.features.push(mapped);
    }
}

/// Every string in `value`, depth first.
fn collect_strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) => out.push(text.clone()),
        Value::Array(items) => items.iter().for_each(|item| collect_strings(item, out)),
        Value::Object(fields) => fields.values().for_each(|item| collect_strings(item, out)),
        _ => {}
    }
}

/// The source rows whose bodies a check confirmed against the source's, each on its own: a check
/// of one step adds only that step.
pub(crate) type Confirmed = BTreeSet<usize>;

/// Marks each kept source row that builds or edits a body and isn't `confirmed` as unchecked,
/// and counts them. Sketches make no body, and an import is the source's own geometry.
pub(crate) fn mark_unchecked(mapping: &mut Mapping, confirmed: &Confirmed) -> usize {
    let Ok(history) = &mapping.result else {
        return 0;
    };
    let rows: BTreeSet<usize> = history
        .features
        .iter()
        .filter(|feature| {
            !matches!(
                feature.get("type").and_then(Value::as_str),
                Some("sketch" | "import")
            )
        })
        .filter_map(|feature| history.sources.get(&feature.get("id")?.as_u64()?).copied())
        .collect();
    let mut count = 0;
    for (index, feature) in mapping.features.iter_mut().enumerate() {
        feature.body_unchecked = feature.status == FeatureStatus::Mapped
            && !feature.reapplied
            && !feature.imported
            && rows.contains(&index)
            && !confirmed.contains(&index);
        count += usize::from(feature.body_unchecked);
    }
    count
}
/// How the reason starts for a stop at a feature the source's recorded bodies contradict.
pub(crate) const CONTRADICTED: &str = "body differs from the source after this feature: ";

/// Keeps the prefix before a failed source feature, plus independently placed sketches.
const UNCHAINED: &str = "written without the tangent chain the source states, since with it the step is \
    refused or gives another body: later edits don't round edges that become tangent to the picked ones";

/// Switches the chain off on the fillets of the step ending at `id`, the features from `from`
/// on, when the record gives a volume or face count of its bodies: without one nothing would
/// confirm the result, and the step stays as written.
pub(crate) fn unchain_recorded(history: &mut History, id: u64, from: usize) -> bool {
    history.records_measures_after(id) && unchain(history.features.iter_mut().skip(from))
}

/// The source feature of the fillet that SolidCraft refused with `why`.
fn refused_source(history: &History, why: &str) -> Option<usize> {
    let text = |feature: &Value, key: &str| Some(feature.get(key)?.as_str()?.to_owned());
    let refused = history.features.iter().find(|feature| {
        text(feature, "type").as_deref() == Some("fillet")
            && text(feature, "name")
                .is_some_and(|name| why.starts_with(&format!("feature \"{name}\" failed")))
    })?;
    let id = refused.get("id").and_then(Value::as_u64)?;
    history.sources.get(&id).copied()
}

/// Writes the fillet that SolidCraft refused with `why` without its tangent chain, where the
/// recorded body confirms the step so, as `result` tells. Its source feature then. The chain
/// stays on otherwise.
fn unchain_refused(
    history: &mut History,
    why: &str,
    result: &mut impl FnMut(&mut History, u64, bool, bool) -> Result<infer::Fit, String>,
) -> Option<usize> {
    let id = |feature: &Value| feature.get("id").and_then(Value::as_u64);
    let source = refused_source(history, why)?;
    // One source fillet may be several features; the record is of the body after the last.
    let of_source = |history: &History, feature: &Value| {
        id(feature).and_then(|id| history.sources.get(&id)) == Some(&source)
    };
    let first = history
        .features
        .iter()
        .position(|feature| of_source(history, feature))?;
    let last = history
        .features
        .iter()
        .rposition(|feature| of_source(history, feature))?;
    let end = id(history.features.get(last)?)?;
    let count = last.checked_sub(first)?.checked_add(1)?;
    let chained = history.features.clone();
    if history.records_measures_after(end)
        && unchain(history.features.iter_mut().skip(first).take(count))
        && matches!(
            result(history, end, false, false),
            Ok(infer::Fit::Matches(_))
        )
    {
        return Some(source);
    }
    history.features = chained;
    None
}

/// Switches the tangent chain off on each fillet among `features`. True when one had it on.
pub(crate) fn unchain<'a>(features: impl Iterator<Item = &'a mut Value>) -> bool {
    let mut changed = false;
    for feature in features {
        if feature.get("type").and_then(Value::as_str) != Some("fillet")
            || feature.get("tangent_chain") == Some(&Value::Bool(false))
        {
            continue;
        }
        if let Some(fields) = feature.as_object_mut() {
            fields.insert("tangent_chain".to_owned(), Value::Bool(false));
            changed = true;
        }
    }
    changed
}

pub(crate) fn shorten_for(
    mapping: &mut Mapping,
    source: usize,
    reason: String,
    cause: bridge::Cause,
) {
    let row = mapping
        .result
        .as_ref()
        .ok()
        .and_then(|history| history.grouped.get(&source).copied())
        .unwrap_or(source);
    mapping.causes.insert(row, cause);
    shorten(mapping, source, reason);
}

pub(crate) fn shorten(mapping: &mut Mapping, source: usize, reason: String) {
    // Steps written as one stay or go together.
    let source = mapping
        .result
        .as_ref()
        .ok()
        .and_then(|history| history.grouped.get(&source).copied())
        .unwrap_or(source);
    let first_blocker = mapping
        .features
        .iter()
        .position(|f| f.status == FeatureStatus::Blocked);
    let Ok(history) = &mut mapping.result else {
        return;
    };
    history.put_back();
    history.features.retain(|feature| {
        feature.get("type").and_then(Value::as_str) == Some("sketch")
            || feature
                .get("id")
                .and_then(Value::as_u64)
                .and_then(|id| history.sources.get(&id))
                .is_some_and(|row| *row < source)
    });
    // Only the 0.44 writer emits wire_constraints. Keep its independent/repaired spatial
    // sketches as reference rows, just like planar sketches, when body history stops.
    let spatial: BTreeSet<usize> = history
        .features
        .iter()
        .filter(|feature| feature.pointer("/sketch/wire_constraints").is_some())
        .filter_map(|feature| {
            feature
                .get("id")
                .and_then(Value::as_u64)
                .and_then(|id| history.sources.get(&id))
                .copied()
        })
        .collect();
    for (index, feature) in mapping.features.iter_mut().enumerate().skip(source) {
        let sketch = feature.kind == "sketch"
            || (feature.kind == "spatial_sketch" && spatial.contains(&index));
        if feature.status == FeatureStatus::Mapped && !sketch {
            feature.status = FeatureStatus::Blocked;
            feature.reason = Some(reason.clone());
        }
    }
    history.mapped = mapping
        .features
        .iter()
        .filter(|feature| {
            matches!(
                feature.status,
                FeatureStatus::Mapped | FeatureStatus::NotNeeded
            )
        })
        .count();
    history.not_needed = mapping
        .features
        .iter()
        .filter(|feature| feature.status == FeatureStatus::NotNeeded)
        .count();
    history.reapplied = mapping
        .features
        .iter()
        .filter(|feature| feature.status == FeatureStatus::Mapped && feature.reapplied)
        .count();
    history.imported = mapping
        .features
        .iter()
        .filter(|row| row.status == FeatureStatus::Mapped && row.imported)
        .count();
    if first_blocker.is_none_or(|first| source <= first) {
        // Where the bodies differ, the reason alone does not say after which step.
        let name = mapping
            .features
            .get(source)
            .and_then(|feature| feature.name.as_deref())
            .filter(|_| reason.starts_with(CONTRADICTED));
        history.stop = Some(match name {
            Some(name) => format!("{name}: {reason}"),
            None => reason.clone(),
        });
    }
    history.blends.clear();
    if history
        .features
        .iter()
        .all(|f| f.get("type").and_then(Value::as_str) == Some("sketch"))
    {
        mapping.result = Err(reason);
    }
    discard_reference_sketches(mapping);
}

/// Refuses a CADIR wire version the mapping does not know.
fn check_version(document: &Value) -> Result<(), String> {
    let version = document
        .get("ir_version")
        .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned))
        .unwrap_or_default();
    if IR_VERSIONS.contains(&version.as_str()) {
        Ok(())
    } else {
        Err(format!(
            "unsupported CADIR version {version:?} (Dutchman reads {})",
            IR_VERSIONS.join(", ")
        ))
    }
}

/// A whole planar sketch and its producing feature result are equivalent picks.
/// Normalize that equivalence only for the core projection, then retain the
/// feature reference for the existing version, activity, curve and cap proofs.
fn restore_sketch_feature_profiles(document: &mut Value, ir: &cadmpeg_ir::CadIr) {
    if ir.design.features.len() > 4096
        || ir.design.sketch_entities.len() > 4096
        || ir.design.evaluations.len() > 4096
    {
        return;
    }
    let Some(features) = document
        .pointer("/design/features")
        .and_then(Value::as_array)
    else {
        return;
    };
    let producers: BTreeMap<_, _> = features
        .iter()
        .filter(|feature| {
            feature
                .pointer("/definition/operation/kind")
                .and_then(Value::as_str)
                == Some("sketch")
        })
        .filter_map(|feature| {
            Some((
                feature.get("id")?.as_str()?,
                feature.pointer("/definition/operation/value")?.as_str()?,
            ))
        })
        .collect();
    let mut references = Vec::new();
    for feature in features {
        let family = match feature
            .pointer("/definition/operation/kind")
            .and_then(Value::as_str)
        {
            Some("extrude") => "extrude",
            Some("revolve") => "revolve",
            _ => continue,
        };
        let Some(selection) = feature.pointer("/definition/operation/value/profile") else {
            continue;
        };
        if selection.as_object().is_none_or(|fields| fields.len() != 2)
            || selection.pointer("/at/kind").and_then(Value::as_str) != Some("input")
            || selection.pointer("/picks/kind").and_then(Value::as_str) != Some("named")
        {
            continue;
        }
        let Some(picks) = selection.pointer("/picks/value").and_then(Value::as_array) else {
            continue;
        };
        if picks.is_empty()
            || picks.len() > 2
            || picks
                .iter()
                .any(|pick| pick.as_object().is_none_or(|fields| fields.len() != 1))
        {
            continue;
        }
        let result: Vec<_> = picks
            .iter()
            .filter(|pick| {
                pick.pointer("/target/kind").and_then(Value::as_str) == Some("feature_result")
            })
            .filter_map(|pick| pick.pointer("/target/value").and_then(Value::as_str))
            .collect();
        let [producer] = result.as_slice() else {
            continue;
        };
        let Some(sketch) = producers.get(producer).copied() else {
            continue;
        };
        if !picks.iter().all(
            |pick| match pick.pointer("/target/kind").and_then(Value::as_str) {
                Some("feature_result") => {
                    pick.pointer("/target/value").and_then(Value::as_str) == Some(*producer)
                }
                Some("sketch") => {
                    pick.pointer("/target/value").and_then(Value::as_str) == Some(sketch)
                }
                _ => false,
            },
        ) {
            continue;
        }
        if let Some(id) = feature.get("id").and_then(Value::as_str) {
            references.push((
                id.to_owned(),
                (*producer).to_owned(),
                sketch.to_owned(),
                family,
            ));
        }
    }
    if references.is_empty() {
        return;
    }
    // Keep this compatibility proof bounded before cloning a decoded document.
    if [
        ir.geometry.points.len(),
        ir.geometry.vertices.len(),
        ir.geometry.edges.len(),
        ir.geometry.coedges.len(),
        ir.geometry.loops.len(),
        ir.geometry.faces.len(),
        ir.geometry.shells.len(),
        ir.geometry.regions.len(),
        ir.geometry.bodies.len(),
        ir.geometry.curves.len(),
        ir.geometry.surfaces.len(),
    ]
    .into_iter()
    .any(|size| size > 4096)
    {
        return;
    }
    let mut normalized = ir.clone();
    for feature in &mut normalized.design.features {
        let Ok(mut value) = serde_json::to_value(&*feature) else {
            return;
        };
        let Some(id) = value.get("id").and_then(Value::as_str) else {
            continue;
        };
        let Some((_, _, sketch, _)) = references.iter().find(|reference| reference.0 == id) else {
            continue;
        };
        let Some(selection) = value.pointer_mut("/definition/operation/value/profile") else {
            continue;
        };
        if let Some(fields) = selection.as_object_mut() {
            fields.insert(
                "picks".to_owned(),
                json!({"kind":"named","value":[{"target":{"kind":"sketch","value":sketch}}]}),
            );
        }
        let Ok(replacement) = serde_json::from_value(value) else {
            return;
        };
        *feature = replacement;
    }
    let Some((projection, _)) =
        dutchman_core::design_history::project(&normalized, &mut Report::default())
    else {
        return;
    };
    let Some(projected) = projection.get("features").and_then(Value::as_array) else {
        return;
    };
    let Some(rows) = document
        .pointer_mut("/model/features")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for (id, producer, _, family) in references {
        let Some(replacement) = projected.iter().find(|row| {
            row.get("id").and_then(Value::as_str) == Some(id.as_str())
                && operation_kind(row) == Some(family)
        }) else {
            continue;
        };
        let Some(row) = rows
            .iter_mut()
            .find(|row| row.get("id").and_then(Value::as_str) == Some(id.as_str()))
        else {
            continue;
        };
        *row = replacement.clone();
        let (path, reference) = if family == "extrude" {
            (
                "/definition/value/value/profile",
                json!({"kind":"planar","value":{"kind":"feature","value":producer}}),
            )
        } else {
            (
                "/definition/value/value/construction/value/profile",
                json!({"kind":"feature","value":producer}),
            )
        };
        if let Some(profile) = row.pointer_mut(path) {
            *profile = reference;
        }
        if let Some(properties) = row
            .get_mut("source_properties")
            .and_then(Value::as_object_mut)
        {
            properties.insert("profile_from_sketch_feature".to_owned(), json!(true));
        }
    }
}

/// Run the existing cap proof for a complete feature-bound line ring, without
/// changing the sketch's loop table or its existing whole-sketch selector.
fn feature_profile_cap(feature: &Value, ctx: &Context) -> Result<bool, String> {
    if !ctx.sole_builder {
        return Ok(false);
    }
    let definition = operation(feature);
    if definition.get("solid").and_then(Value::as_bool) == Some(false)
        || definition.as_object().is_none_or(|fields| {
            fields.keys().any(|key| {
                ![
                    "profile",
                    "direction",
                    "start",
                    "extent",
                    "op",
                    "solid",
                    "feature_input",
                ]
                .contains(&key.as_str())
            })
        })
    {
        return Ok(false);
    }
    let operation = definition.get("op").and_then(Value::as_str);
    if !(operation == Some("new_body") || operation == Some("join") && !ctx.builds) {
        return Ok(false);
    }
    let Some(reference) = definition.get("profile").map(profile::planar) else {
        return Ok(false);
    };
    let selected;
    let reference = match reference.get("kind").and_then(Value::as_str) {
        Some("sketch")
            if feature
                .pointer("/source_properties/profile_from_sketch_feature")
                .and_then(Value::as_bool)
                == Some(true) =>
        {
            reference
        }
        Some("sketch_regions") => {
            let Some(regions) = reference
                .pointer("/value/regions")
                .and_then(Value::as_array)
                .filter(|regions| !regions.is_empty() && regions.len() <= 4096)
            else {
                return Ok(false);
            };
            let indices: Option<Vec<_>> = regions
                .iter()
                .map(|region| {
                    // Whole loop picks use the same nesting/area proof as selected profiles.
                    // Trimmed boundaries and explicit hole arrangements need their own proof.
                    if region.get("kind")?.as_str()? != "loops"
                        || !region.get("holes")?.as_array()?.is_empty()
                    {
                        return None;
                    }
                    region.get("outer")?.as_u64()
                })
                .collect();
            let Some(indices) = indices else {
                return Ok(false);
            };
            selected = json!({"kind":"sketch_profiles","value":{
                "sketch":reference.pointer("/value/sketch"),"profiles":indices}});
            &selected
        }
        _ => return Ok(false),
    };
    let Some(id) = reference
        .get("value")
        .and_then(Value::as_str)
        .or_else(|| reference.pointer("/value/sketch").and_then(Value::as_str))
    else {
        return Ok(false);
    };
    let Some(mut row) = ctx.row("sketches", id).cloned() else {
        return Ok(false);
    };
    let profiles = if reference.get("kind").and_then(Value::as_str) == Some("sketch_profiles") {
        let Some(profiles) = row
            .get("profiles")
            .and_then(Value::as_array)
            .filter(|profiles| profiles.len() <= 4096)
        else {
            return Ok(false);
        };
        json!(profiles)
    } else {
        if !row
            .get("profiles")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
        {
            return Ok(false);
        }
        let Some(profiles) = whole_linear_profile(id, ctx.arena("sketch_entities")) else {
            return Ok(false);
        };
        profiles
    };
    let Some(mapped) = ctx.sketches.get(id) else {
        return Ok(false);
    };
    let end = (|| {
        let side = definition.pointer("/extent/side")?;
        if definition.pointer("/extent/kind")?.as_str()? != "one_sided"
            || side.pointer("/termination/kind")?.as_str()? != "blind"
            || side
                .get("draft")
                .is_some_and(|draft| sketch::number(Some(draft)) != Some(0.0))
            || definition
                .get("extent")?
                .as_object()?
                .keys()
                .any(|key| !["kind", "side"].contains(&key.as_str()))
        {
            return None;
        }
        let length = sketch::number(side.pointer("/termination/length"))?;
        if !length.is_finite() || length <= 0.0 {
            return None;
        }
        let start = match definition.pointer("/start/kind")?.as_str()? {
            "profile_plane" => 0.0,
            "offset_profile_plane" => sketch::number(definition.pointer("/start/offset"))?,
            _ => return None,
        };
        let travel = match definition.pointer("/direction/kind")?.as_str()? {
            "profile_normal" => 1.0,
            "reversed_profile_normal" => -1.0,
            "explicit" => {
                let vector = sketch::unit(sketch::v3(definition.pointer("/direction/vector"))?)?;
                let cosine = sketch::dot(vector, mapped.normal);
                if cosine >= 1.0 - 1e-9 {
                    1.0
                } else if cosine <= -1.0 + 1e-9 {
                    -1.0
                } else {
                    return None;
                }
            }
            _ => return None,
        };
        let height = start + travel * length;
        if !height.is_finite() {
            return None;
        }
        Some(cap::End {
            origin: mapped.origin,
            normal: mapped.normal,
            x: mapped.x_dir,
            y: mapped.y_dir,
            height,
            travel,
        })
    })();
    let Some(end) = end else { return Ok(false) };
    if let Some(fields) = row.as_object_mut() {
        fields.insert("profiles".to_owned(), profiles);
    }
    let model = json!({"sketches":[row],"sketch_entities":ctx.arena("sketch_entities")});
    let proof = Context::new(&model).with_geometry(ctx.geometry);
    cap::check(Some(reference), &proof, &end)
}

fn whole_linear_profile(sketch: &str, entities: &[Value]) -> Option<Value> {
    let mut edges = BTreeMap::new();
    for entity in entities.iter().filter(|entity| {
        entity.get("sketch").and_then(Value::as_str) == Some(sketch)
            && entity.get("construction").and_then(Value::as_bool) != Some(true)
    }) {
        match entity.pointer("/geometry/kind")?.as_str()? {
            "point" | "reference_line" => continue,
            "line" => {}
            _ => return None,
        }
        if entity.get("construction").and_then(Value::as_bool) != Some(false) {
            return None;
        }
        let (start, end) = (
            entity.pointer("/geometry/start")?,
            entity.pointer("/geometry/end")?,
        );
        for point in [start, end] {
            for key in ["u", "v"] {
                if !point.get(key)?.as_f64()?.is_finite() {
                    return None;
                }
            }
        }
        if start == end {
            return None;
        }
        edges.insert(entity.get("id")?.as_str()?, (start, end));
    }
    if edges.len() < 3 || edges.len() > 4096 {
        return None;
    }
    let (id, (start, mut at)) = edges.pop_first()?;
    let mut ring = vec![json!({"entity":id,"reversed":false})];
    while at != start {
        let mut candidates = edges
            .iter()
            .filter(|(_, (a, b))| *a == at || *b == at)
            .map(|(id, _)| *id);
        let id = candidates.next()?;
        if candidates.next().is_some() {
            return None;
        }
        let (a, b) = edges.remove(id)?;
        let reversed = b == at;
        at = if reversed { a } else { b };
        ring.push(json!({"entity":id,"reversed":reversed}));
    }
    edges.is_empty().then(|| json!([ring]))
}

/// Compare captured input and output topology before allowing the existing
/// unchanged-transition omission. A missing, ambiguous, posed or inherited cache
/// proves nothing; legacy properties are not used as evidence.
fn prove_captured_transitions(model: &mut Value, ir: &cadmpeg_ir::CadIr) {
    use cadmpeg_ir::design::container::Container;
    use cadmpeg_ir::design::evaluation::{EvaluationStatus, StateBase};
    use cadmpeg_ir::design::refs::{Evaluated, Member, Position};
    if ir.design.evaluations.len() > 4096 || ir.design.containers.len() > 4096 {
        return;
    }
    let Some(features) = model.get_mut("features").and_then(Value::as_array_mut) else {
        return;
    };
    if features.len() > 4096 {
        return;
    }
    let limits = cadmpeg_core::decode::ResourceLimits::default();
    let mut resolver = ir.evaluation_resolver();
    for feature in features {
        let Some(id) = feature.get("id").and_then(Value::as_str) else {
            continue;
        };
        // An unsupported profile projects as a native row. Read only the typed
        // operation family and Boolean here so that a proved unchanged cut can
        // still be omitted; all cache and shape checks below remain required.
        let source_cut = ir
            .design
            .features
            .iter()
            .find(|source| source.id.as_str() == id)
            .and_then(|source| serde_json::to_value(&source.definition.operation).ok())
            .is_some_and(|operation| {
                operation.get("kind").and_then(Value::as_str) == Some("extrude")
                    && operation
                        .pointer("/value/output/boolean/kind")
                        .and_then(Value::as_str)
                        == Some("apply")
                    && operation
                        .pointer("/value/output/boolean/op/kind")
                        .and_then(Value::as_str)
                        == Some("cut")
            });
        if !source_cut {
            continue;
        }
        let mut tools = ir.design.evaluations.iter().filter(|evaluation| {
            serde_json::to_value(&evaluation.of)
                .is_ok_and(|of| of == json!({"kind":"tool","value":id}))
        });
        let Some(output) = tools.next() else { continue };
        if tools.next().is_some() {
            continue;
        }
        let mut scopes = ir
            .design
            .scopes
            .iter()
            .filter(|scope| scope.definition == output.scope);
        let Some(scope) = scopes.next() else { continue };
        if scopes.next().is_some() || scope.active_configuration != output.configuration {
            continue;
        }
        let mut positions = Vec::new();
        for container in &ir.design.containers {
            let Container::Ordered { members, .. } = container else {
                continue;
            };
            if members.len() > 4096 {
                continue;
            }
            for (index, member) in members.iter().enumerate() {
                if matches!(member, Member::Feature(feature) if feature.as_str() == id) {
                    let position = index
                        .checked_sub(1)
                        .and_then(|at| members.get(at))
                        .cloned()
                        .map(Position::After)
                        .unwrap_or_else(|| Position::Start(container.id().clone()));
                    positions.push(position);
                }
            }
        }
        let [before] = positions.as_slice() else {
            continue;
        };
        let mut inputs = ir.design.evaluations.iter().filter(|evaluation| {
            evaluation.scope == output.scope
                && evaluation.configuration == output.configuration
                && evaluation.of == Evaluated::State(before.clone())
        });
        let Some(input) = inputs.next() else { continue };
        if inputs.next().is_some() {
            continue;
        }
        let complete = [input, output].into_iter().all(|evaluation| {
            matches!(&evaluation.status, EvaluationStatus::Current)
                && evaluation.content.as_ref().is_some_and(|content| {
                    matches!(&content.base, StateBase::Empty)
                        && content.delta.poses.is_empty()
                        && content.delta.instance_bodies.is_empty()
                        && content.delta.removed.is_empty()
                        && bounded_checkpoint(&content.delta.records)
                })
        });
        if !complete {
            continue;
        }
        let (Ok(input), Ok(output)) = (
            resolver.resolve(&input.id, &limits),
            resolver.resolve(&output.id, &limits),
        ) else {
            continue;
        };
        let (Ok(input), Ok(output)) = (
            serde_json::to_value(input.records()),
            serde_json::to_value(output.records()),
        ) else {
            continue;
        };
        if input == output && checkpoint_centers(&input).is_some() {
            if let Some(properties) = feature
                .get_mut("source_properties")
                .and_then(Value::as_object_mut)
            {
                properties.insert("transition_geometry".to_owned(), json!("unchanged"));
            }
        }
    }
}

fn bounded_checkpoint(topology: &cadmpeg_ir::document::Topology) -> bool {
    [
        topology.points.len(),
        topology.vertices.len(),
        topology.edges.len(),
        topology.coedges.len(),
        topology.loops.len(),
        topology.faces.len(),
        topology.shells.len(),
        topology.regions.len(),
        topology.bodies.len(),
        topology.curves.len(),
        topology.surfaces.len(),
    ]
    .into_iter()
    .all(|size| size <= 4096)
}

/// Keep a base's captured tool output distinct from a sampled input cache at
/// the same position. Only exact final topology and a single output body prove
/// that a later face sweep is being applied to a base already stored as it ends.
fn captured_base_source(source: &Model, model: &Value) -> Option<Model> {
    use cadmpeg_ir::design::refs::{Evaluated, Member, Position};
    if source.assembly.is_some() {
        return None;
    }
    let ir = &source.ir;
    let mut out = BTreeMap::<String, cadmpeg_ir::design::evaluation::Evaluation>::new();
    if ir.design.evaluations.len() > 4096 || ir.geometry.bodies.len() != 1 {
        return None;
    }
    if [
        ir.geometry.points.len(),
        ir.geometry.vertices.len(),
        ir.geometry.edges.len(),
        ir.geometry.coedges.len(),
        ir.geometry.loops.len(),
        ir.geometry.faces.len(),
        ir.geometry.shells.len(),
        ir.geometry.regions.len(),
        ir.geometry.curves.len(),
        ir.geometry.surfaces.len(),
    ]
    .into_iter()
    .any(|size| size > 4096)
    {
        return None;
    }
    let body = ir.geometry.bodies.first()?;
    let Ok(final_geometry) = serde_json::to_value(&ir.geometry) else {
        return None;
    };
    let features = model.get("features").and_then(Value::as_array)?;
    if features.len() > 4096 {
        return None;
    }
    let limits = cadmpeg_core::decode::ResourceLimits::default();
    let mut resolver = ir.evaluation_resolver();
    for base in features.iter().filter(|base| {
        operation_kind(base) == Some("base_feature")
            && base.get("suppressed").and_then(Value::as_bool) != Some(true)
    }) {
        let (Some(id), Some(ordinal)) = (
            base.get("id").and_then(Value::as_str),
            base.get("ordinal").and_then(Value::as_u64),
        ) else {
            continue;
        };
        if features.iter().any(|earlier| {
            earlier
                .get("ordinal")
                .and_then(Value::as_u64)
                .is_some_and(|at| at < ordinal)
                && !matches!(growth_of(earlier), Growth::Inert)
        }) {
            continue;
        }
        let mut caches = ir.design.evaluations.iter().filter(|evaluation| {
            serde_json::to_value(&evaluation.of)
                .is_ok_and(|of| of == json!({"kind":"tool","value":id}))
        });
        let Some(cache) = caches.next() else { continue };
        if caches.next().is_some()
            || !matches!(
                &cache.status,
                cadmpeg_ir::design::evaluation::EvaluationStatus::Current
            )
        {
            continue;
        }
        let mut scopes = ir
            .design
            .scopes
            .iter()
            .filter(|scope| scope.definition == cache.scope);
        let Some(scope) = scopes.next() else { continue };
        if scopes.next().is_some() || scope.active_configuration != cache.configuration {
            continue;
        }
        let Some(content) = cache.content.as_ref() else {
            continue;
        };
        if !matches!(
            &content.base,
            cadmpeg_ir::design::evaluation::StateBase::Empty
        ) || !content.delta.poses.is_empty()
            || !content.delta.instance_bodies.is_empty()
        {
            continue;
        }
        let records = &content.delta.records;
        if !content.delta.removed.is_empty()
            || [
                records.points.len(),
                records.vertices.len(),
                records.edges.len(),
                records.coedges.len(),
                records.loops.len(),
                records.faces.len(),
                records.shells.len(),
                records.regions.len(),
                records.bodies.len(),
                records.curves.len(),
                records.surfaces.len(),
            ] != [
                ir.geometry.points.len(),
                ir.geometry.vertices.len(),
                ir.geometry.edges.len(),
                ir.geometry.coedges.len(),
                ir.geometry.loops.len(),
                ir.geometry.faces.len(),
                ir.geometry.shells.len(),
                ir.geometry.regions.len(),
                ir.geometry.bodies.len(),
                ir.geometry.curves.len(),
                ir.geometry.surfaces.len(),
            ]
        {
            continue;
        }
        let Ok(state) = resolver.resolve(&cache.id, &limits) else {
            continue;
        };
        if !serde_json::to_value(state.records()).is_ok_and(|records| records == final_geometry) {
            continue;
        }
        for feature in features.iter().filter(|feature| {
            feature
                .get("ordinal")
                .and_then(Value::as_u64)
                .is_some_and(|at| at > ordinal)
        }) {
            let definition = operation(feature);
            let face = definition
                .get("profile")
                .map(profile::planar)
                .and_then(|profile| profile.get("kind"))
                .and_then(Value::as_str);
            if !matches!(face, Some("historical" | "historical_faces"))
                || !matches!(
                    definition.get("op").and_then(Value::as_str),
                    Some("join" | "cut" | "intersect")
                )
            {
                continue;
            }
            if feature
                .get("outputs")
                .and_then(Value::as_array)
                .is_some_and(|outputs| {
                    outputs.len() == 1
                        && outputs.first().and_then(Value::as_str) == Some(body.id.as_str())
                })
                && feature.get("id").and_then(Value::as_str).is_some()
            {
                out.insert(id.to_owned(), cache.clone());
            }
        }
    }
    if out.is_empty() {
        return None;
    }
    let mut resolved = source.clone();
    let mut changed = false;
    for evaluation in &mut resolved.ir.design.evaluations {
        let Evaluated::State(Position::After(Member::Feature(feature))) = &evaluation.of else {
            continue;
        };
        let Some(cache) = out.get(feature.as_str()) else {
            continue;
        };
        if evaluation.scope == cache.scope && evaluation.configuration == cache.configuration {
            evaluation.content.clone_from(&cache.content);
            evaluation.status.clone_from(&cache.status);
            evaluation.native_ref.clone_from(&cache.native_ref);
            changed = true;
        }
    }
    changed.then_some(resolved)
}

/// A face sweep can modify a body without introducing a new identity. Preserve
/// its single captured output binding so base imports can detect reapplication.
fn bind_captured_face_outputs(model: &mut Value, ir: &cadmpeg_ir::CadIr) {
    use cadmpeg_ir::design::refs::{Evaluated, Member, Position};
    let limits = cadmpeg_core::decode::ResourceLimits::default();
    let mut resolver = ir.evaluation_resolver();
    if ir.design.evaluations.len() > 100_000 {
        return;
    }
    let Some(features) = model.get_mut("features").and_then(Value::as_array_mut) else {
        return;
    };
    for feature in features {
        let definition = operation(feature);
        if !matches!(
            definition.get("op").and_then(Value::as_str),
            Some("join" | "cut" | "intersect")
        ) {
            continue;
        }
        let Some(profile) = definition.get("profile").map(profile::planar) else {
            continue;
        };
        if !matches!(
            profile.get("kind").and_then(Value::as_str),
            Some("historical" | "historical_faces")
        ) {
            continue;
        }
        let Some(id) = feature.get("id").and_then(Value::as_str) else {
            continue;
        };
        let mut candidates = ir.design.evaluations.iter().filter(|evaluation|
            evaluation.content.is_some() && matches!(&evaluation.of,
                Evaluated::State(Position::After(Member::Feature(feature))) if feature.as_str() == id));
        let Some(evaluation) = candidates.next() else {
            continue;
        };
        if candidates.next().is_some()
            || !matches!(
                &evaluation.status,
                cadmpeg_ir::design::evaluation::EvaluationStatus::Current
            )
        {
            continue;
        }
        let Ok(state) = resolver.resolve(&evaluation.id, &limits) else {
            continue;
        };
        if let [body] = state.records().bodies.as_slice() {
            if feature
                .get("outputs")
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty)
            {
                if let Some(row) = feature.as_object_mut() {
                    row.insert("outputs".to_owned(), json!([body.id.as_str()]));
                }
            }
        }
    }
}

/// Only body-building features can be omitted for an unchanged stored transition.
fn unchanged_geometry(feature: &Value) -> bool {
    if feature
        .pointer("/source_properties/transition_geometry")
        .and_then(Value::as_str)
        != Some("unchanged")
    {
        return false;
    }
    shapes_bodies(feature)
}

/// Whether `feature` is a step that works on the shape of bodies: no sketch, datum or placement.
fn shapes_bodies(feature: &Value) -> bool {
    let definition = operation(feature);
    let kind = kind(feature);
    !(matches!(
        kind.as_str(),
        "sketch"
            | "spatial_sketch"
            | "tree_node"
            | "insert_component"
            | "component_transfer"
            | "assembly_joint"
            | "reference_image"
            | "cosmetic_thread"
    ) || kind.starts_with("datum")
        || helpers::is_helper(feature)
        || (kind == "base_feature" && base::holds_none(definition)))
}

/// One source feature as a SolidCraft feature, or why it cannot be.
/// CADIR supplies placed tessellations, rather than a separate mesh transform.
fn map_mesh(feature: &Value, definition: &Value, ctx: &mut Context) -> Result<Value, String> {
    let selection = definition.get("tessellations").unwrap_or(&Value::Null);
    if selection.get("kind").and_then(Value::as_str) != Some("tessellations") {
        return Err(
            "mesh import needs resolved tessellations; this selection is not supported yet"
                .to_owned(),
        );
    }
    let ids = selection
        .get("value")
        .and_then(Value::as_array)
        .ok_or("mesh import needs resolved tessellation IDs")?;
    let source = ctx
        .source
        .ok_or("mesh import needs decoded mesh geometry")?;
    let bodies = crate::mesh::bodies(source, ctx.target_version);
    let mut meshes = Vec::new();
    for id in ids {
        let body = bodies.iter().find(|body| Some(body.source_id.as_str()) == id.as_str())
            .ok_or("mesh import's tessellation is not available as a decoded mesh body; replay is not supported yet")?;
        meshes.push(json!({"name": body.name, "positions": body.positions,
            "triangles": body.triangles, "corner_normals": body.corner_normals,
            "color": body.color}));
    }
    if meshes.is_empty() {
        return Err("mesh import has no decoded mesh bodies to insert".to_owned());
    }
    let id = ctx.id();
    ctx.builds = true;
    Ok(
        json!({"id": id, "name": name(feature).unwrap_or("Base Mesh Feature"),
        "type": "mesh_import", "suppressed": false, "file": "mesh",
        "meshes": meshes}),
    )
}

fn map_feature(
    feature: &Value,
    ctx: &mut Context,
    report: &mut Report,
    preceding: &mut Vec<Value>,
) -> Result<Mapped, String> {
    if operation(feature)
        .get("unread_sheet_options")
        .and_then(Value::as_bool)
        == Some(true)
    {
        ctx.topological_replay_required = true;
    }
    if let Some(reference) = operation(feature).get("profile").map(profile::planar) {
        if reference.get("kind").and_then(Value::as_str) == Some("sketch_regions") {
            let value = reference.get("value").unwrap_or(&Value::Null);
            if let Some(sketch) = value.get("sketch").and_then(Value::as_str) {
                let missing = value
                    .get("regions")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .any(|region| {
                        region.get("kind").and_then(Value::as_str) == Some("loops")
                            && region
                                .get("outer")
                                .and_then(Value::as_u64)
                                .and_then(|index| usize::try_from(index).ok())
                                .and_then(|index| {
                                    ctx.row("sketches", sketch)?
                                        .get("profiles")?
                                        .get(index)?
                                        .as_array()
                                })
                                .is_some_and(Vec::is_empty)
                    });
                if missing {
                    return Err("it selects a sketch profile that does not exist".to_owned());
                }
            }
        }
    }
    // The design projection calls captured face selections `historical`. Keep
    // the face-specific mapper arm, including its input membership and replay proofs.
    let mut normalized = feature.clone();
    for path in [
        "/definition/value/value/profile",
        "/definition/value/value/construction/value/profile",
    ] {
        if let Some(reference) = normalized.pointer_mut(path) {
            let reference = if reference.get("kind").and_then(Value::as_str) == Some("planar") {
                reference.get_mut("value")
            } else {
                Some(reference)
            };
            if let Some(reference) = reference {
                if reference.get("kind").and_then(Value::as_str) == Some("historical")
                    && reference.pointer("/value/faces").is_some()
                {
                    if let Some(fields) = reference.as_object_mut() {
                        fields.insert("kind".into(), json!("historical_faces"));
                    }
                }
            }
        }
    }
    let feature = &normalized;
    let definition = operation(feature);
    if matches!(
        operation_kind(feature),
        Some("datum_principal_plane" | "datum_plane" | "datum_offset_plane")
    ) {
        datum::map(feature, ctx)?;
        if feature
            .pointer("/source_properties/linked_plane")
            .and_then(Value::as_str)
            == Some("true")
            && datum::carried_by_sketches(feature, ctx)
        {
            report.push(
                Severity::Info,
                describe(feature),
                "helper not converted: its source plane is carried by the sketches that use it",
            );
        }
        return Ok(Mapped::Nothing);
    }
    // Coordinate frames build no geometry, but history consumers still need the
    // same resolved-placement proof as users of other construction helpers.
    if is_assembly_feature(feature) {
        return Ok(Mapped::Nothing);
    }
    if helpers::is_helper(feature) {
        return helpers::map(feature, ctx, report);
    }
    if operation_kind(feature) != Some("mesh_import") {
        {
            let ids: BTreeSet<&str> = ctx
                .arena("features")
                .iter()
                .filter(|row| operation_kind(row) == Some("mesh_import"))
                .flat_map(|row| {
                    operation(row)
                        .pointer("/tessellations/value")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .chain(
                            row.get("outputs")
                                .and_then(Value::as_array)
                                .into_iter()
                                .flatten(),
                        )
                })
                .filter_map(Value::as_str)
                .collect();
            fn uses_mesh(value: &Value, ids: &BTreeSet<&str>) -> bool {
                match value {
                    Value::String(id) => ids.contains(id.as_str()),
                    Value::Array(values) => values.iter().any(|v| uses_mesh(v, ids)),
                    Value::Object(values) => values.values().any(|v| uses_mesh(v, ids)),
                    _ => false,
                }
            }
            if uses_mesh(definition, &ids) {
                return Err(
                    "an operation using a mesh body as an operand is not supported yet".to_owned(),
                );
            }
        }
    }
    match operation_kind(feature) {
        Some("mesh_import") => map_mesh(feature, definition, ctx).map(Mapped::Feature),
        // A folder, a PartDesign Body or another node that orders the tree and builds nothing.
        Some("tree_node") => Ok(Mapped::Nothing),
        // A raster image placed for reference (a Fusion Canvas): it builds no geometry.
        Some("reference_image") => Ok(Mapped::Nothing),
        // A corner the source proves leaves its body as it was (topology included) needs no
        // SolidCraft feature: a corner of one flange, say, with nothing to relieve.
        Some("sheet_metal_corner")
            if definition.get("effect").and_then(Value::as_str) == Some("unchanged") =>
        {
            Ok(Mapped::Nothing)
        }
        // A reusable definition contributes no geometry until an instance inserts it.
        Some("sketch_block_definition") => Ok(Mapped::Nothing),
        Some("sketch_block_instance") => {
            blocks::validate(definition, ctx).map(|()| Mapped::Nothing)
        }
        Some("sketch") => sketch::map(feature, definition, ctx, report).map(Mapped::Feature),
        Some("spatial_sketch") => {
            spatial::map(feature, definition, ctx, report).map(Mapped::Feature)
        }
        Some("extrude") if new_piece::emptied(feature, ctx).is_some() => {
            let mapped = modify::remove_emptied(feature, ctx)?;
            report.push_coded(
                Severity::Degraded,
                describe(feature),
                "history/cut-removes-body",
                "The source records this cut leaving nothing of one body, so it was written as the removal of that body instead of an extrude; SolidCraft's check compares the bodies before and after.",
            );
            Ok(Mapped::Feature(mapped))
        }
        Some("extrude") => {
            let proven = feature_profile_cap(feature, ctx).inspect_err(|_| {
                ctx.profile_mismatch = true;
            })?;
            let replayed = ctx.replayed_targets.take();
            let kept = replayed.as_ref().map(|(slot, _)| *slot);
            let targets = replayed
                .map(|(_, names)| names)
                .or_else(|| infer::stated_targets(feature, ctx))
                .or_else(|| infer::selected_targets(feature, ctx));
            let copy = modify::copy_for_join(feature, ctx)?;
            let mut mapped = extrude::map(feature, definition, ctx, preceding)?;
            if proven {
                ctx.profile_unverified = false;
            }
            if let Some((copy, name)) = copy {
                if let Some(fields) = mapped.as_object_mut() {
                    fields.insert("targets".to_owned(), json!([name]));
                }
                ctx.extra.push(copy);
                report.push_coded(
                    Severity::Degraded,
                    describe(feature),
                    "history/body-copy-inferred",
                    "The source records no step that copies a body, but this join's result is an unchanged body with material added, in a slot that was empty: a copy of that body was written for the join, read from the recorded bodies; SolidCraft's check compares the rebuilt bodies.",
                );
            }
            if let Some(targets) = targets {
                for written in std::iter::once(&mut mapped).chain(ctx.extra.iter_mut()) {
                    if written.get("type").and_then(Value::as_str) == Some("extrude")
                        && matches!(
                            written.get("operation").and_then(Value::as_str),
                            Some("join" | "cut" | "intersect")
                        )
                    {
                        if let Some(fields) = written.as_object_mut() {
                            fields.entry("targets").or_insert_with(|| json!(targets));
                        }
                    }
                }
                // The body the join leaves keeps the name its first target has in SolidCraft.
                let output = kept.and_then(|slot| {
                    let mut outputs = feature.get("outputs")?.as_array()?.iter().filter_map(Value::as_str);
                    let ends = |id: &&str| recorded::slot(id) == Some(slot);
                    outputs.find(ends).map(str::to_owned)
                });
                let output = output.or_else(|| new_piece::handed_name(feature, ctx, &targets));
                if let (Some(output), Some(name)) = (output, targets.first()) {
                    ctx.named_bodies.retain(|(id, known)| *id != output && !targets.contains(known));
                    ctx.named_bodies.push((output, name.clone()));
                }
            }
            if ctx.measured == Some(recovered_profile::KIND) {
                report.push_coded(
                    Severity::Degraded,
                    describe(feature),
                    "history/profile-recovered",
                    "The source sketch of this extrude was deleted, so its profile was recovered from the boundary of the extrude's recorded result body; SolidCraft's check compares the rebuilt result with the source.",
                );
                if std::mem::take(&mut ctx.recovered_among) > 1 {
                    report.push_coded(
                        Severity::Degraded,
                        describe(feature),
                        "history/profile-candidate-measured",
                        "The faces this extrude changed fit several profiles (axis, slab and region); the one reported rebuilt the source's recorded body in SolidCraft's replay, and where several would, the simplest was taken.",
                    );
                }
                if let Some(how) = ctx.redrawn.take() {
                    let (code, note) = match how {
                        recovered_profile::Redrawn::Seated => (
                            "history/profile-seated",
                            "Straight sides of the recovered profile were set into the planes of the flat faces they run along: the recorded vertices they were read from lay off those planes by less than the tolerance.",
                        ),
                        recovered_profile::Redrawn::Widened => (
                            "history/profile-widened",
                            "The sketch of this cut is not the original one: its outline was redrawn past the body, round the material the cut leaves standing, which removes the same solid.",
                        ),
                    };
                    report.push_coded(Severity::Degraded, describe(feature), code, note);
                }
                if std::mem::take(&mut ctx.assumed) {
                    report.push_coded(
                        Severity::Degraded,
                        describe(feature),
                        "history/profile-plane-assumed",
                        "The recorded bodies do not show on which plane of this two-sided extrude the deleted sketch lay or which side it ran first, so one of the placements that rebuild the same solid was chosen; the sketch's position and the extent's sides may differ from the source.",
                    );
                }
            }
            Ok(Mapped::Feature(mapped))
        }
        Some("revolve") => revolve::map(feature, definition, ctx).map(Mapped::Feature),
        Some("loft") => loft::map(feature, definition, ctx, preceding).map(Mapped::Feature),
        Some("sweep") => sweep::map(feature, definition, ctx).map(Mapped::Feature),
        Some("sphere") => primitive::sphere(feature, definition, ctx).map(Mapped::Feature),
        Some("torus") => primitive::torus(feature, definition, ctx).map(Mapped::Feature),
        Some("coil") => primitive::coil(feature, definition, ctx).map(Mapped::Feature),
        Some("helical_sweep") => helix::map(feature, definition, ctx, report, preceding).map(Mapped::Feature),
        Some("primitive") => primitive::placed(feature, definition, ctx).map(Mapped::Feature),
        Some("block") => primitive::block(feature, definition, ctx).map(Mapped::Feature),
        Some("shell") => shell::map(feature, definition, ctx).map(Mapped::Feature),
        Some("draft") => draft::map(feature, definition, ctx).map(Mapped::Feature),
        Some("combine") => modify::combine(feature, definition, ctx).map(Mapped::Feature),
        Some("split_face") => modify::split_face(feature, definition, ctx, preceding).map(Mapped::Feature),
        Some("split_body") => modify::split(feature, definition, ctx),
        Some("delete_body") => modify::remove(feature, definition, ctx).map(Mapped::Feature),
        Some("mirror_shape") => Err(
            "replacing a source shape with its mirror is not supported yet; SolidCraft mirrors keep the original body".to_owned(),
        ),
        Some("unresolved")
            if matches!(
                definition.get("family").and_then(Value::as_str),
                Some("thread" | "detailed_thread")
            ) =>
        {
            // The decoder found the thread but admitted none of its record layouts, so the
            // design carries no designation, nominal size, pitch, faces or modeled flag:
            // nothing says whether it is a cosmetic annotation or a modeled groove.
            Err("threads whose construction is unresolved are not supported yet: the source's thread record was not decoded, so its designation, size, faces, and whether it is cosmetic or modeled are unknown".to_owned())
        }
        Some("cosmetic_thread") => thread::map(feature, definition, ctx, report).map(Mapped::Feature),
        Some("pattern")
            if definition.pointer("/pattern/kind").and_then(Value::as_str) == Some("mirror")
                && definition
                    .get("seeds")
                    .and_then(Value::as_array)
                    .is_some_and(|seeds| {
                        seeds.iter().any(|seed| {
                            seed.get("kind").and_then(Value::as_str) == Some("bodies")
                        })
                    }) =>
        {
            modify::mirror(feature, definition, ctx).map(Mapped::Feature)
        }
        Some("pattern") => pattern::map(feature, definition, ctx, preceding).map(Mapped::Feature),
        Some("fillet" | "chamfer") => {
            blend::map(feature, definition, ctx, report).map(Mapped::Feature)
        }
        Some("move_face") => move_face::map(feature, definition, ctx).map(Mapped::Feature),
        Some("move_body") => move_body::map(feature, definition, ctx, preceding)
            .or_else(|why| {
                ctx.extra.clear();
                let import = move_body::recorded_copy(feature, definition, ctx).ok_or(why.clone())?;
                report.push_coded(
                    Severity::Degraded,
                    describe(feature),
                    "history/body-fallback-imported",
                    format!(
                        "Its recorded shape was imported, as the body can't be copied ({why}); the import does not follow changes to the copied body"
                    ),
                );
                Ok(import)
            })
            .map(Mapped::Feature),
        Some("delete_face") => delete_face::map(feature, definition, ctx).map(Mapped::Feature),
        Some("hole") => hole::map(feature, definition, ctx, report).map(Mapped::Feature),
        Some("sheet_metal") => sheet::typed(feature, definition, ctx, preceding),
        Some("sheet_metal_base_flange") => {
            sheet::base_flange(feature, definition, ctx).map(Mapped::Feature)
        }
        Some("sheet_metal_contour_flange") => {
            sheet::contour_flange(feature, definition, ctx).map(Mapped::Feature)
        }
        Some("sheet_metal_edge_flange") => {
            sheet::edge_flange(feature, definition, ctx, preceding).map(Mapped::Feature)
        }
        Some("sheet_metal_hem") => Err(sheet::hem_refusal(definition)),
        Some("sheet_metal_attached_plate") => {
            sheet::attached_plate(feature, definition, ctx, preceding).map(Mapped::Feature)
        }
        Some("sheet_metal_bend")
            if feature
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| ctx.consumed_bends.contains(id)) =>
        {
            Ok(Mapped::Consumed)
        }
        Some("sheet_metal_bend") => Err(sheet::bend_refusal()),
        Some("stored_geometry") if feature.pointer("/source_properties/design_reference").is_some() => {
            reference::map(feature, feature.pointer("/source_properties/design_reference").unwrap_or(&Value::Null), ctx, report).map(Mapped::Feature)
        }
        Some("stored_geometry") => base::stored(feature, ctx, report).map(Mapped::Feature),
        Some("base_feature") if base::holds_none(definition) => Ok(Mapped::Nothing),
        Some("base_feature") if base::hands_on(feature, definition, ctx) => Ok(Mapped::Nothing),
        Some("base_feature") => base::map(feature, definition, ctx).map(Mapped::Feature),
        Some("insert_bodies") => base::insert(feature, definition, ctx).map(Mapped::Feature),
        Some("native") if definition.get("projection_reason").and_then(Value::as_str).is_some() => {
            Err(definition.get("projection_reason").and_then(Value::as_str).unwrap_or("its projection is not supported yet").to_owned())
        }
        // Older Fusion decoders retain canvases as native operations. Match the
        // record class, never the editable feature name: a canvas changes no solid.
        Some("native") if definition.get("kind").and_then(Value::as_str) == Some("Canvas") => {
            Ok(Mapped::Nothing)
        }
        // cadmpeg synthesizes this sentinel when body states have no timeline owner.
        // It is evidence of an unplaced change, not a geometry-neutral native row.
        Some("native")
            if feature.get("id").and_then(Value::as_str)
                == Some("f3d:history-tail:feature#body") =>
        {
            Err("a Fusion body-state change has no resolved timeline position; not supported yet: cadmpeg must associate the trailing body states with their owning feature before this history can continue".to_owned())
        }
        // A flat-pattern record describes the flattened sheet; it changes no solid.
        Some("native")
            if matches!(
                definition.get("kind").and_then(Value::as_str),
                Some("FlatPattern" | "FlatPatternDefinition")
            ) =>
        {
            Ok(Mapped::Nothing)
        }
        Some("native")
            if definition
                .get("kind")
                .and_then(Value::as_str)
                .and_then(|name| name.strip_prefix("InventorClass:"))
                .is_some_and(|class| {
                    class.len() == 8 && class.bytes().all(|byte| byte.is_ascii_hexdigit())
                }) =>
        {
            let class = definition
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or_default();
            Err(format!(
                "{class} is not supported yet: cadmpeg retained its native construction; keep the original geometry and report this record class with the feature ID"
            ))
        }
        _ => Err(format!("{} is not mapped yet", kind(feature))),
    }
}

/// Assembly timeline rows build no part geometry; occurrences and joints carry them. A
/// component transfer copies an occurrence or moves it to another owner: the occurrence
/// tree places the result, whether or not cadmpeg resolves which occurrence it was.
fn is_assembly_feature(feature: &Value) -> bool {
    match operation_kind(feature) {
        Some("insert_component" | "component_transfer" | "assembly_joint") => true,
        // cadmpeg retains unresolved As-built joints as native operations with a stable
        // source tag. Display names may be edited and must never identify an operation.
        // A Fusion Capture Position stores occurrence poses and a Motion Link couples joint
        // motions: both act on the assembly only, and the occurrence tree places the parts.
        Some("native") => {
            matches!(
                feature.get("source_tag").and_then(Value::as_str),
                Some("As-built" | "As-built Joint")
            ) || operation(feature)
                .get("kind")
                .and_then(Value::as_str)
                .is_some_and(|kind| {
                    matches!(
                        kind.strip_prefix("f3d:").unwrap_or(kind),
                        "Position" | "MotionLink"
                    )
                })
        }
        _ => false,
    }
}

/// The tagged operation enum, looking through the definition wrapper.
fn operation_enum(feature: &Value) -> &Value {
    let definition = feature.get("definition").unwrap_or(&Value::Null);
    match definition.get("kind").and_then(Value::as_str) {
        Some("post_process") => definition
            .pointer("/value/operation")
            .unwrap_or(&Value::Null),
        Some("operation") => definition.get("value").unwrap_or(&Value::Null),
        _ => &Value::Null,
    }
}

/// The payload of the feature's operation on the CADIR v11 wire.
fn operation(feature: &Value) -> &Value {
    operation_enum(feature).get("value").unwrap_or(&Value::Null)
}

fn operation_kind(feature: &Value) -> Option<&str> {
    operation_enum(feature).get("kind").and_then(Value::as_str)
}

/// The CADIR operation name of a feature (`extrude`, `fillet`, …).
fn kind(feature: &Value) -> String {
    if operation_kind(feature) == Some("stored_geometry")
        && feature
            .pointer("/source_properties/design_reference")
            .is_some()
    {
        return "design_reference".into();
    }

    operation_kind(feature).unwrap_or("unknown").to_owned()
}

/// The message for an input selection of a form that is not mapped, naming that form:
/// `noun` is `face`, `edge` or `body`, `kind` the CADIR selection kind that was found.
pub(crate) fn unsupported_selection(noun: &str, kind: Option<&str>) -> String {
    let nouns = if noun == "body" {
        "bodies".to_owned()
    } else {
        format!("{noun}s")
    };
    match kind {
        Some("historical") => {
            format!("a {noun} from an earlier history state is not supported yet")
        }
        Some("historical_set") => {
            format!("{nouns} from an earlier history state are not supported yet")
        }
        Some("historical_partial") => format!(
            "a {noun} selection from an earlier history state with some {nouns} unresolved is \
             not supported yet"
        ),
        Some("native" | "native_set") => format!(
            "a native {noun} reference is not supported yet: cadmpeg does not resolve it to a \
             model {noun}"
        ),
        Some("unresolved") => format!(
            "an unresolved {noun} reference is not supported yet: cadmpeg did not resolve it \
             to a model {noun}"
        ),
        Some("generated") => {
            format!("a {noun} generated by an earlier feature is not supported yet")
        }
        Some("local") => {
            format!("a {noun} local to an earlier feature is not supported yet")
        }
        Some("faces" | "edges" | "bodies") => {
            format!("a {noun} selection in this form is not supported yet")
        }
        Some(other) => format!("a {noun} selection of kind {other} is not supported yet"),
        None => format!("a {noun} selection with no kind is not supported yet"),
    }
}

/// A short description of a feature's form, from its extent, start, hole form or group
/// count. It holds no names and no sizes.
pub(crate) fn variant(feature: &Value) -> Option<String> {
    let op = operation(feature);
    let kind = kind(feature);
    let text = |pointer: &str| op.pointer(pointer).and_then(Value::as_str);
    let end = |termination: Option<&str>| match termination {
        Some("blind") => "blind",
        Some("through_all") => "through all",
        Some("to_face") => "to a face",
        Some("to_plane") => "to a plane",
        Some("to_vertex") => "to a vertex",
        Some("to_first") => "to the first face",
        Some("to_last") => "to the last face",
        Some("to_shape") => "to a shape",
        _ => "other end",
    };
    let mut parts = Vec::new();
    match kind.as_str() {
        "extrude" => {
            parts.push(match text("/extent/kind") {
                Some("symmetric") => "symmetric".to_owned(),
                Some("two_sided") => format!(
                    "two sides, {} and {}",
                    end(text("/extent/first/termination/kind")),
                    end(text("/extent/second/termination/kind"))
                ),
                _ => end(text("/extent/side/termination/kind")).to_owned(),
            });
            match text("/start/kind") {
                Some("from_face") => parts.push("start from a face".to_owned()),
                Some("from_plane") => parts.push("start from a plane".to_owned()),
                Some("offset_profile_plane") => parts.push("offset start".to_owned()),
                _ => {}
            }
        }
        "hole" => {
            let form = op
                .pointer("/shape/construction/value/kind/kind")
                .and_then(Value::as_str)
                .unwrap_or("other");
            parts.push(form.replace('_', " "));
            parts.push(end(text("/extent/kind")).to_owned());
        }
        "fillet" | "chamfer" => {
            let groups = op
                .get("groups")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            if groups > 0 {
                parts.push(format!(
                    "{groups} {} group{}",
                    if kind == "fillet" {
                        "radius"
                    } else {
                        "distance"
                    },
                    if groups == 1 { "" } else { "s" }
                ));
            }
        }
        _ => return None,
    }
    Some(format!("{kind}, {}", parts.join(", ")))
}

/// A feature's source name, else its kind, for the report and the timeline.
fn name(feature: &Value) -> Option<&str> {
    feature
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.trim().is_empty())
}

/// A feature as the report names it.
fn describe(feature: &Value) -> String {
    match name(feature) {
        Some(name) => format!("feature \"{name}\""),
        None => format!("{} feature", kind(feature)),
    }
}

#[cfg(test)]
mod unread_tests;

#[cfg(test)]
mod tests {
    #[test]
    fn a_3d_sketch_with_wires_is_no_empty_placeholder() {
        let sketch = |wires: Value| {
            json!({"type":"sketch","sketch":{
                "points":[{"id":"origin","pos":[0.0, 0.0],"fixed":true}],
                "curves":[],"constraints":[],"view":{"three_d":true},"wires":wires}})
        };
        assert!(empty_sketch_reason(&sketch(json!([{"id":"w1"}]))).is_none());
        assert!(empty_sketch_reason(&sketch(json!([]))).is_some());
    }

    #[test]
    fn a_refused_fillet_stops_the_history_there_and_keeps_everything_before_it() {
        let outcome = |name: &str, kind: &str| FeatureOutcome {
            blend_diagnostics: Default::default(),
            body_unchecked: Default::default(),
            fillet_order_evidence: Default::default(),
            source_id: None,
            selected_face_ids: Vec::new(),
            output: Default::default(),
            name: Some(name.to_owned()),
            kind: kind.to_owned(),
            status: FeatureStatus::Mapped,
            reason: None,
            ordinal: None,
            variant: None,
            profile_unverified: false,
            reapplied: false,
            imported: false,
            final_body: false,
            inferred: None,
        };
        let mut history = History::default();
        for (id, kind) in [
            (1u64, "sketch"),
            (2, "extrude"),
            (3, "fillet"),
            (4, "extrude"),
        ] {
            history.features.push(json!({"id": id, "type": kind}));
        }
        // Source rows: the sketch and the extrude are rows 0 and 1, the fillet row 2.
        history.sources = [(1, 0), (2, 1), (3, 2), (4, 3)].into_iter().collect();
        let mut mapping = Mapping {
            causes: Default::default(),
            notes: Default::default(),
            result: Ok(history),
            features: vec![
                outcome("Sketch", "sketch"),
                outcome("Extrude", "extrude"),
                outcome("Round", "fillet"),
                outcome("Later", "extrude"),
            ],
            references: History::default(),
            keep_sketches: true,
        };
        shorten(
            &mut mapping,
            2,
            "the fillet is not the recorded body".to_owned(),
        );
        let kept: Vec<u64> = mapping
            .result
            .as_ref()
            .unwrap()
            .features
            .iter()
            .filter_map(|feature| feature.get("id").and_then(Value::as_u64))
            .collect();
        // The sketch and the extrude before the fillet stay; the fillet and what follows go.
        assert_eq!(kept, [1, 2]);
        let status: Vec<_> = mapping.features.iter().map(|f| f.status).collect();
        assert_eq!(
            status,
            [
                FeatureStatus::Mapped,
                FeatureStatus::Mapped,
                FeatureStatus::Blocked,
                FeatureStatus::Blocked
            ]
        );
        assert_eq!(
            mapping.features[2].reason.as_deref(),
            Some("the fillet is not the recorded body")
        );
    }

    #[test]
    fn a_fillet_is_checked_against_the_body_recorded_after_it() {
        for kind in ["delete_face", "move_face", "move_body", "fillet"] {
            assert!(super::edits_a_recorded_body(Some(kind)), "{kind}");
        }
        for kind in ["extrude", "chamfer", "shell"] {
            assert!(!super::edits_a_recorded_body(Some(kind)), "{kind}");
        }
        assert!(!super::edits_a_recorded_body(None));
    }

    use serde_json::json;

    use super::*;
    use crate::testing::design;
    use crate::testing::{cube, design_with as with};

    #[test]
    fn a_stopped_prefix_is_unreachable_only_when_nothing_after_it_builds() {
        let mut history = History {
            features: vec![
                json!({"id": 1, "type": "sketch"}),
                json!({"id": 2, "type": "extrude"}),
            ],
            sources: [(1, 0), (2, 1)].into(),
            ..History::default()
        };
        history.growth = vec![
            Growth::Inert,
            Growth::Builds,
            Growth::Rounds,
            Growth::Rounds,
        ];
        assert_eq!(history.unreachable_prefix(), Some(false));
        history.growth = vec![
            Growth::Inert,
            Growth::Builds,
            Growth::Removes,
            Growth::Inert,
        ];
        assert_eq!(history.unreachable_prefix(), Some(true));
        history.growth = vec![
            Growth::Inert,
            Growth::Builds,
            Growth::Rounds,
            Growth::Builds,
        ];
        assert_eq!(history.unreachable_prefix(), None);
        // Nothing follows the last retained feature: the whole history has its own check.
        history.growth = vec![Growth::Inert, Growth::Builds, Growth::Inert];
        assert_eq!(history.unreachable_prefix(), None);
    }

    #[test]
    fn source_features_are_classed_by_what_they_can_do_to_the_bodies_before_them() {
        let with_op = |kind: &str, op: &str| json!({"definition": {"kind": "operation", "value": {"kind": kind, "value": {"op": op}}}});
        assert_eq!(growth_of(&with_op("fillet", "")), Growth::Rounds);
        assert_eq!(growth_of(&with_op("extrude", "cut")), Growth::Removes);
        assert_eq!(growth_of(&with_op("extrude", "join")), Growth::Builds);
        assert_eq!(growth_of(&with_op("revolve", "intersect")), Growth::Removes);
        assert_eq!(growth_of(&with_op("sweep", "cut")), Growth::Builds);
        assert_eq!(growth_of(&with_op("sketch", "")), Growth::Inert);
        let mut suppressed = with_op("extrude", "join");
        suppressed["suppressed"] = json!(true);
        assert_eq!(growth_of(&suppressed), Growth::Inert);
    }

    #[test]
    fn a_moved_history_keeps_every_name_its_projections_give() {
        let link = |id: u64| {
            json!({"kind": "project", "face_name": format!("F{id}:top"),
                "edge_name": format!("F{id}:side:l1|F{id}:top#[F{id}:side:l1]"),
                "curve_edges": [format!("F{id}:top|F{id}:side:l2")],
                "curve_sides": [[format!("F{id}:side:l2")], []]})
        };
        let mut history = History {
            features: vec![
                json!({"id": 1, "name": "Block", "type": "extrude"}),
                json!({"id": 2, "name": "Outline", "type": "sketch", "sketch": {"links": [link(1)]}}),
            ],
            next_id: 3,
            ..History::default()
        };
        history.relocate(10, 2, "Part", &mut Default::default());
        assert_eq!(history.features[1]["sketch"]["links"], json!([link(11)]));
    }

    #[test]
    fn split_blends_keep_source_state_and_expand_later_feature_seeds() {
        let mut history = History {
            features: vec![
                json!({"id": 1, "name": "Block", "type": "extrude"}),
                json!({"id": 2, "name": "Treatment", "type": "fillet", "radius": "1 mm"}),
                json!({"id": 3, "name": "Treatment (2)", "type": "pattern", "features": ["Block", "Treatment"]}),
            ],
            next_id: 4,
            sources: BTreeMap::from([(1, 0), (2, 1), (3, 2)]),
            stored_bodies: BTreeMap::from([(2, Vec::new())]),
            ..History::default()
        };
        let original = history.clone();
        split_blend(
            &mut history,
            1,
            1,
            vec![
                blend::Selection {
                    body: "First".to_owned(),
                    points: vec![[0.0; 3]],
                },
                blend::Selection {
                    body: "Second".to_owned(),
                    points: vec![[10.0; 3]],
                },
            ],
        )
        .unwrap();
        assert_eq!(
            history.features[3]["features"],
            json!(["Block", "Treatment", "Treatment (3)"])
        );
        assert_eq!(history.features[1]["id"], 4);
        assert_eq!(history.features[1]["name"], "Treatment");
        assert_eq!(history.features[2]["id"], 2);
        assert_eq!(history.features[2]["name"], "Treatment (3)");
        assert_eq!(history.features[1]["radius"], history.features[2]["radius"]);
        assert_eq!(history.sources.get(&4), Some(&1));
        assert_eq!(history.sources.get(&2), Some(&1));
        let mut rows: Vec<FeatureOutcome> = (0..3)
            .map(|_| FeatureOutcome {
                source_id: None,
                selected_face_ids: Vec::new(),
                fillet_order_evidence: None,
                blend_diagnostics: Vec::new(),
                output: Default::default(),
                name: None,
                kind: "fillet".to_owned(),
                status: FeatureStatus::Mapped,
                reason: None,
                ordinal: None,
                variant: None,
                profile_unverified: false,
                body_unchecked: false,
                reapplied: false,
                imported: false,
                final_body: false,
                inferred: None,
            })
            .collect();
        crate::output_links::history(&mut rows, &history, 10);
        assert_eq!(rows[1].output.ids, [14, 12]);
        assert_eq!(rows[1].output.method, dutchman_core::OutputMatch::Emitted);

        assert_eq!(
            history.stored_bodies.keys().copied().collect::<Vec<_>>(),
            [2]
        );
        assert_eq!(history.next_id, 5);
        let mut over_limit = original;
        over_limit.features[2]["features"] = json!(vec!["Treatment"; pattern::MAX_SEEDS]);
        let selections = ["First", "Second"]
            .into_iter()
            .map(|body| blend::Selection {
                body: body.to_owned(),
                points: vec![[0.0; 3]],
            })
            .collect();
        assert!(split_blend(&mut over_limit, 1, 1, selections)
            .unwrap_err()
            .contains("10000 seeds"));
    }

    #[test]
    fn a_check_of_one_step_clears_only_that_step() {
        let row = |kind: &str| FeatureOutcome {
            source_id: None,
            selected_face_ids: Vec::new(),
            fillet_order_evidence: None,
            blend_diagnostics: Vec::new(),
            output: Default::default(),
            name: None,
            kind: kind.to_owned(),
            status: FeatureStatus::Mapped,
            reason: None,
            ordinal: None,
            variant: None,
            profile_unverified: false,
            body_unchecked: false,
            reapplied: false,
            imported: false,
            final_body: false,
            inferred: None,
        };
        let kinds = ["sketch", "extrude", "fillet", "extrude"];
        let mut mapping = Mapping {
            causes: Default::default(),
            notes: Report::default(),
            result: Ok(History {
                features: (1..)
                    .zip(kinds)
                    .map(|(id, kind)| json!({"id": id, "type": kind}))
                    .collect(),
                sources: [(1, 0), (2, 1), (3, 2), (4, 3)].into(),
                ..History::default()
            }),
            features: kinds.map(row).into(),
            references: History::default(),
            keep_sketches: true,
        };
        for (confirmed, marked) in [
            (vec![], vec![1, 2, 3]),
            (vec![1], vec![2, 3]),
            (vec![1, 3], vec![2]),
            (vec![0, 1, 2, 3], vec![]),
        ] {
            let count = mark_unchecked(&mut mapping, &confirmed.into_iter().collect());
            let found: Vec<usize> = (0..4)
                .filter(|index| mapping.features[*index].body_unchecked)
                .collect();
            assert_eq!((count, found), (marked.len(), marked));
        }
    }

    /// The reference sketches map the same from the arenas they read as from the whole
    /// model, and read no other arena (a debug build panics on one).
    #[test]
    fn sketches_read_the_same_from_the_arenas_they_need() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../dutchman-core/tests/fixtures");
        let mut mapped = 0;
        for name in [
            "design_sketch_constraints.f3d",
            "design_copy_paste.f3d",
            "generated_unit_cube.f3d",
            "container_metadata_only.f3d",
        ] {
            let Ok(model) = dutchman_core::read(
                dutchman_core::Format::FusionArchive,
                &root.join(name),
                &mut Report::default(),
            ) else {
                continue;
            };
            let whole = SketchWire::new();
            whole
                .set(Some(
                    dutchman_core::ir_wire::to_value(&model.ir).unwrap()["model"].clone(),
                ))
                .unwrap();
            let subset = SketchWire::new();
            let (mut a_notes, mut b_notes) = (Report::default(), Report::default());
            let a = sketches_where(&model, &whole, &mut a_notes, &|_| true);
            let b = sketches_where(&model, &subset, &mut b_notes, &|_| true);
            let keys = |wire: &SketchWire| -> Vec<String> {
                wire.get()
                    .and_then(Option::as_ref)
                    .and_then(Value::as_object)
                    .map(|rows| rows.keys().cloned().collect())
                    .unwrap_or_default()
            };
            if let Some(held) = subset.get().and_then(Option::as_ref) {
                assert!(keys(&subset)
                    .iter()
                    .all(|k| wire::SKETCH_ARENAS.contains(&k.as_str())));
                let full = whole.get().and_then(Option::as_ref).unwrap();
                for arena in wire::SKETCH_ARENAS {
                    assert_eq!(held.get(arena), full.get(arena), "{name}: {arena}");
                }
            }
            assert_eq!(a.1, b.1, "{name}");
            assert_eq!(a.0.features, b.0.features, "{name}");
            assert_eq!(a.0.params, b.0.params, "{name}");
            assert_eq!(a.0.next_id, b.0.next_id, "{name}");
            assert_eq!(format!("{a_notes:?}"), format!("{b_notes:?}"), "{name}");
            mapped += a.0.features.len();
        }
        assert!(mapped > 0, "no fixture sketch mapped");
    }

    #[test]
    fn unsupported_selections_name_their_form() {
        assert_eq!(
            unsupported_selection("face", Some("historical")),
            "a face from an earlier history state is not supported yet"
        );
        assert!(unsupported_selection("edge", Some("native")).contains("a native edge reference"));
        assert!(unsupported_selection("face", Some("unresolved"))
            .starts_with("an unresolved face reference"));
        assert!(unsupported_selection("face", Some("generated"))
            .starts_with("a face generated by an earlier feature"));
        assert!(
            unsupported_selection("body", Some("local")).contains("local to an earlier feature")
        );
        assert_eq!(
            unsupported_selection("body", Some("historical_set")),
            "bodies from an earlier history state are not supported yet"
        );
        assert!(unsupported_selection("edge", Some("historical_partial"))
            .contains("with some edges unresolved"));
        assert!(unsupported_selection("edge", Some("weird")).contains("of kind weird"));
        assert!(unsupported_selection("edge", None).contains("with no kind"));
    }

    #[test]
    fn variants_describe_the_form_without_sizes() {
        let extrude = json!({"definition": {"kind":"operation", "value": {"kind": "extrude", "value": {"start": {"kind": "from_face"}, "extent": {"kind": "one_sided", "side": {"termination": {"kind": "to_plane"}}}}}}});
        assert_eq!(
            variant(&extrude).as_deref(),
            Some("extrude, to a plane, start from a face")
        );
        let hole = json!({"definition": {"kind":"operation", "value": {"kind": "hole", "value": {"shape": {"construction": {"kind": "form", "value": {"kind": {"kind": "counterbore"}}}, "diameter": 5.0}, "extent": {"kind": "through_all"}}}}});
        assert_eq!(
            variant(&hole).as_deref(),
            Some("hole, counterbore, through all")
        );
        let fillet = json!({"definition": {"kind":"operation", "value": {"kind": "fillet", "value": {"groups": [{"radius": 1.0}, {"radius": 2.0}]}}}});
        assert_eq!(variant(&fillet).as_deref(), Some("fillet, 2 radius groups"));
        assert_eq!(
            variant(
                &json!({"definition": {"kind":"operation", "value": {"kind": "native", "value": {"parameters": {}}}}})
            ),
            None
        );
    }

    #[test]
    fn row_lookups_reuse_one_borrowed_index_per_arena() {
        let faces: Vec<_> = (0..16_384)
            .map(|i| json!({"id": format!("synthetic:face:{i}"), "ordinal": i}))
            .collect();
        let model = json!({"faces": faces, "points": [{"id": "point"}]});
        let ctx = Context::testing(&model);
        assert!(ctx.rows.values().all(|index| index.get().is_none()));
        for row in ctx.arena("faces").iter().rev() {
            let id = row["id"].as_str().unwrap();
            assert!(std::ptr::eq(ctx.row("faces", id).unwrap(), row));
        }
        let index = ctx.rows["faces"].get().unwrap();
        assert_eq!(index.len(), 16_384);
        // Repeated misses also reuse the index; unrelated arenas stay unindexed.
        for _ in 0..16_384 {
            assert!(ctx.row("faces", "missing").is_none());
        }
        assert!(std::ptr::eq(ctx.rows["faces"].get().unwrap(), index));
        assert!(ctx.rows["points"].get().is_none());
        assert!(ctx.row("unknown", "point").is_none());
    }

    #[test]
    fn row_index_keeps_first_duplicate_and_arena_scope() {
        let model = json!({
            "faces": [null, {"id": 7}, {"id": "same", "value": 1},
                      {"id": "same", "value": 2}],
            "points": [{"id": "same", "value": 3}],
            "metadata": {"id": "same"}
        });
        let ctx = Context::testing(&model);
        assert_eq!(ctx.row("faces", "same").unwrap()["value"], 1);
        assert_eq!(ctx.row("points", "same").unwrap()["value"], 3);
        assert!(ctx.row("metadata", "same").is_none());
        assert!(ctx.row("faces", "7").is_none());
        assert!(Context::testing(&Value::Null)
            .row("faces", "same")
            .is_none());
    }

    /// A model-history feature row, as the mappers read it.
    fn feature(key: u32, ordinal: u64, name: &str, definition: Value) -> Value {
        json!({
            "id": format!("f3d:model:feature#{key}"),
            "ordinal": ordinal,
            "name": name,
            "suppressed": false,
            "definition": {"kind": "operation", "value": definition},
            "dependencies": [], "source_properties": {}, "source_content": [], "outputs": [],
        })
    }

    /// A design datum plane (the XY plane). A timeline orders its features by position, so the
    /// legacy ordinal is not stated.
    fn datum(key: u32) -> Value {
        design::datum(key, "XY Plane")
    }

    fn opaque(key: u32, name: &str) -> Value {
        design::native(key, name, "Mystery")
    }

    #[test]
    fn spatial_dimension_parameters_follow_assembly_renaming() {
        let mut history = History {
            params: vec![json!({"name":"rise", "expr":"30 mm", "unit":"mm"})],
            features: vec![
                json!({"id":1, "type":"sketch", "sketch": {"wire_constraints": [{"id":"k1", "type":"distance", "a":{"wire":"w1","index":0}, "b":{"wire":"w1","index":1}, "param":"rise", "value":30.0}]}}),
            ],
            ..History::default()
        };
        let mut taken = ["rise".to_owned()].into_iter().collect();
        history.relocate(10, 2, "Part", &mut taken);
        assert_eq!(history.params[0]["name"], "Part_rise");
        assert_eq!(
            history.features[0]["sketch"]["wire_constraints"][0]["param"],
            "Part_rise"
        );
        assert_eq!(history.features[0]["id"], 11);
    }

    #[test]
    fn a_dimension_two_parts_use_is_one_parameter() {
        let part = |expr: &str| History {
            params: vec![
                json!({"name":"base", "expr":expr, "unit":"mm"}),
                json!({"name":"rise", "expr":"base * 2", "unit":"mm"}),
                json!({"name":"own", "expr":"1 mm", "unit":"mm"}),
            ],
            param_ids: [("p1", "base"), ("p2", "rise")]
                .map(|(id, name)| (id.to_owned(), name.to_owned()))
                .into(),
            features: vec![json!({"id":1, "type":"sketch", "sketch":{"constraints":[
                {"type":"distance","param":"rise"}, {"type":"distance","param":"own"}]}})],
            ..History::default()
        };
        let names = |history: &History| -> Vec<String> {
            let rows = history.params.iter();
            rows.map(|row| row["name"].as_str().unwrap().to_owned())
                .collect()
        };
        let uses = |history: &History| {
            let rows = &history.features[0]["sketch"]["constraints"];
            [rows[0]["param"].clone(), rows[1]["param"].clone()]
        };
        let write = |second: &str, file: &str| {
            let mut taken = ["rise".to_owned()].into();
            let mut written = WrittenParams::new();
            let mut first = part("3 mm");
            first.relocate_part(0, 1, "A", &mut taken, Some("one"), &mut written);
            assert_eq!(names(&first), ["base", "A_rise", "own"]);
            let mut next = part(second);
            next.relocate_part(5, 2, "B", &mut taken, Some(file), &mut written);
            next
        };
        let same = write("3 mm", "one");
        assert_eq!(names(&same), ["B_own"]);
        assert_eq!(uses(&same), ["A_rise", "B_own"]);
        // Another value is another parameter, and so is one that depends on it.
        let other = write("4 mm", "one");
        assert_eq!(names(&other), ["B_base", "B_rise", "B_own"]);
        assert_eq!(uses(&other), ["B_rise", "B_own"]);
        assert_eq!(other.params[1]["expr"], "B_base * 2");
        // An id means nothing in another file.
        assert_eq!(names(&write("3 mm", "two")), ["B_base", "B_rise", "B_own"]);
    }

    #[test]
    fn hole_location_sketch_follows_relocated_history() {
        let mut history = History {
            features: vec![
                json!({"id":3,"type":"sketch"}),
                json!({"id":4,"type":"hole","points":{"sketch":3,"ids":["p1"]}}),
            ],
            ..History::default()
        };
        history.relocate(10, 2, "Part", &mut Default::default());
        assert_eq!(history.features[0]["id"], 13);
        assert_eq!(history.features[1]["points"]["sketch"], 13);
        assert_eq!(history.features[1]["points"]["ids"], json!(["p1"]));
    }

    #[test]
    fn pattern_path_sketch_follows_relocated_history() {
        let mut history = History {
            features: vec![
                json!({"id":3,"type":"sketch"}),
                json!({"id":4,"type":"pattern",
                    "pattern":{"type":"path","path_sketch":3,"path":["c1"]}}),
            ],
            ..History::default()
        };
        history.relocate(10, 2, "Part", &mut Default::default());
        assert_eq!(history.features[0]["id"], 13);
        assert_eq!(history.features[1]["pattern"]["path_sketch"], 13);
        assert_eq!(history.features[1]["pattern"]["path"], json!(["c1"]));
    }

    #[test]
    fn body_renaming_updates_modify_operands() {
        let mut history = History {
            features: vec![
                json!({"body_names": ["Part"]}),
                json!({"target": "Part", "tools": ["Part"]}),
                json!({"bodies": ["Part"]}),
                json!({"body": "Part"}),
                json!({"targets": ["Part", "Other"]}),
            ],
            ..History::default()
        };
        let mut taken = ["Part".to_owned()].into_iter().collect();
        history.rename_bodies("Second", &mut taken, false);
        assert_eq!(history.features[0]["body_names"], json!(["Part (Second)"]));
        assert_eq!(history.features[1]["target"], "Part (Second)");
        assert_eq!(history.features[1]["tools"], json!(["Part (Second)"]));
        assert_eq!(history.features[2]["bodies"], json!(["Part (Second)"]));
        assert_eq!(history.features[3]["body"], "Part (Second)");
        assert_eq!(
            history.features[4]["targets"],
            json!(["Part (Second)", "Other"])
        );
    }

    #[test]
    fn a_step_on_a_body_nothing_makes_is_found_before_it_is_written() {
        let history = |targets: Value| History {
            features: vec![
                json!({"id": 1, "type": "extrude", "operation": "new_body", "body_names": ["Part"]}),
                json!({"id": 2, "name": "Join", "type": "extrude", "operation": "join", "targets": targets}),
            ],
            sources: BTreeMap::from([(1, 4), (2, 7)]),
            ..History::default()
        };
        // "Part" is renamed beside another component's body of that name.
        let taken: BodyNames = ["Part".to_owned()].into_iter().collect();
        for fine in ["Part", "Part (1)", "Part (1) (2)"] {
            assert_eq!(
                history(json!([fine])).lost_body("Second", &taken),
                None,
                "{fine}"
            );
        }
        let (source, why) = history(json!(["Part", "Gone (1)"]))
            .lost_body("Second", &taken)
            .unwrap();
        assert_eq!(source, 7);
        assert!(why.contains("Join") && why.contains("Gone (1)"), "{why}");
        // A body made without a name may be the one that is meant.
        let mut open = history(json!(["Body 3"]));
        open.features[0]
            .as_object_mut()
            .unwrap()
            .remove("body_names");
        assert_eq!(open.lost_body("Second", &taken), None);
        // An import keeps the names of its STEP.
        let mut import = history(json!(["Part"]));
        import.features[0]["type"] = json!("import");
        import.default_bodies = BTreeMap::from([("Part".to_owned(), "Part".to_owned())]);
        assert_eq!(import.lost_body("Second", &taken), None);
    }

    #[test]
    fn a_piece_solidcraft_named_follows_the_name_of_its_body() {
        let mut history = History {
            features: vec![
                json!({"body_names": ["Part", "Part (2)"]}),
                json!({"targets": ["Part (1)", "Part", "Part (2)", "Part (left)", "Part (1) (3)", "Part (2) (1)", "New (1)"]}),
            ],
            ..History::default()
        };
        let mut taken = ["Part".to_owned()].into_iter().collect();
        history.rename_bodies("Second", &mut taken, false);
        // A name of its own that only looks like a piece's stays.
        assert_eq!(
            history.features[1]["targets"],
            json!([
                "Part (Second) (1)",
                "Part (Second)",
                "Part (2)",
                "Part (left)",
                "Part (Second) (1) (3)",
                "Part (2) (1)",
                "New (1)"
            ])
        );
    }

    #[test]
    fn renamed_prefix_requires_fresh_automatic_cleanup_names() {
        let mut history = History {
            features: vec![
                json!({"type":"extrude", "body_names":["Body 1"]}),
                json!({"type":"extrude", "operation":"new_body"}),
            ],
            replayed_bodies: Some(vec!["Body 1".into(), "Body 1 (2)".into()]),
            ..History::default()
        };
        let mut taken = ["Body 1".to_owned()].into_iter().collect();
        assert!(history.rename_bodies("Panel", &mut taken, false));
        assert_eq!(history.features[0]["body_names"], json!(["Body 1 (Panel)"]));
        // An entirely explicit prefix can still use the textual rename directly.
        history.replayed_bodies = Some(vec!["Body 1 (Panel)".into()]);
        assert!(!history.rename_bodies("Panel", &mut taken, false));
    }

    #[test]
    fn a_history_whose_bodies_do_not_stay_takes_no_name() {
        let history = || History {
            features: vec![json!({"type": "import", "body_names": ["Body"]})],
            default_bodies: BTreeMap::from([("Body".to_owned(), "Body".to_owned())]),
            ..History::default()
        };
        let mut taken = BodyNames::default();
        history().rename_bodies("First", &mut taken, true);
        let mut second = history();
        second.rename_bodies("Second", &mut taken, false);
        assert!(second.default_bodies.contains_key("Body"));
        let mut third = history();
        third.rename_bodies("Third", &mut taken, false);
        assert!(third.default_bodies.contains_key("Body (2)"));
    }

    #[test]
    fn bodies_that_do_not_stay_are_named_after_their_component() {
        let history = || History {
            features: vec![
                json!({"type": "extrude", "body_names": ["Body 1", "Body 2"]}),
                json!({"type": "extrude", "operation": "cut", "targets": ["Body 2 (1)"]}),
            ],
            ..History::default()
        };
        let taken = BodyNames::default();
        let mut first = history();
        first.rename_bodies("First", &mut taken.with_bodies_of(&first), true);
        assert_eq!(
            first.features[0]["body_names"],
            json!(["Body 1 (First)", "Body 2 (First)"])
        );
        assert_eq!(first.features[1]["targets"], json!(["Body 2 (First) (1)"]));
        // A piece the first one leaves behind can't take a name the second one targets.
        let mut second = history();
        second.rename_bodies("Second", &mut taken.clone(), false);
        assert_eq!(second.features[1]["targets"], json!(["Body 2 (1)"]));
    }

    #[test]
    fn default_import_names_follow_shape_order_without_reserving_cadir_names() {
        let mut taken: BodyNames = ["Block".to_owned()].into_iter().collect();
        let mut history = History {
            features: vec![json!({"body_names": ["Block", "Block (2)"]})],
            default_bodies: BTreeMap::from([
                ("Block".to_owned(), "Block".to_owned()),
                ("Block (2)".to_owned(), "Block".to_owned()),
            ]),
            looks: BTreeMap::from([("Block".to_owned(), json!({"color": [255, 0, 0]}))]),
            face_looks: vec![json!({"body": "Block (2)", "color": [0, 0, 255]})],
            ..History::default()
        };
        history.rename_bodies("Component", &mut taken, false);
        assert!(history.features[0].get("body_names").is_none());
        assert_eq!(
            history.default_bodies.keys().cloned().collect::<Vec<_>>(),
            ["Block (2)", "Block (3)"]
        );
        assert_eq!(history.looks["Block (2)"]["color"], json!([255, 0, 0]));
        assert_eq!(history.face_looks[0]["body"], "Block (3)");
        assert_eq!(taken.explicit, BTreeSet::from(["Block".to_owned()]));
        let mut next = History {
            features: vec![json!({"body_names": ["Block (2)"]})],
            ..History::default()
        };
        next.rename_bodies("Later", &mut taken, false);
        assert_eq!(next.features[0]["body_names"], json!(["Block (2)"]));
    }

    #[test]
    fn known_cadir_versions_are_read_and_others_refused() {
        assert!(check_version(&json!({"ir_version": "6"})).is_ok());
        for version in ["7", "8", "9", "10", "11"] {
            assert!(check_version(&json!({"ir_version": version})).is_ok());
        }
        assert_eq!(
            check_version(&json!({"ir_version": "12"})).unwrap_err(),
            "unsupported CADIR version \"12\" (Dutchman reads 6, 7, 8, 9, 10, 11)"
        );
        assert!(check_version(&json!({})).is_err());
    }

    #[test]
    fn sketches_nothing_is_built_on_or_the_source_hides_start_hidden() {
        let history = History {
            features: vec![
                json!({"id": 1, "type": "sketch"}),
                json!({"id": 2, "type": "sketch"}),
                json!({"id": 3, "type": "sketch"}),
                json!({"id": 4, "type": "sketch"}),
                json!({"id": 5, "type": "extrude", "sketch": 1}),
                json!({"id": 6, "type": "loft", "sections": [{"sketch": 3}]}),
            ],
            hidden: vec![3],
            ..History::default()
        };
        // 1 is extruded and shown; 2 is built on by nothing; 3 is lofted but hidden in the
        // source; 4 is built on by nothing.
        assert_eq!(history.hidden_sketches(), [json!(2), json!(3), json!(4)]);
    }

    #[test]
    fn programs_that_hide_absorbed_sketches_are_the_documented_ones() {
        for format in ["sldprt", "inventor", "solidedge", "fcstd", "alibre", "creo"] {
            assert!(format_hides_absorbed_sketches(format), "{format}");
        }
        for format in ["f3d", "onshape", "step", "rhino", "nx"] {
            assert!(!format_hides_absorbed_sketches(format), "{format}");
        }
    }

    #[test]
    fn an_absorbed_sketch_is_hidden_unless_the_source_shows_it() {
        let features = vec![
            json!({"id": 1, "type": "sketch"}),
            json!({"id": 2, "type": "sketch"}),
            json!({"id": 3, "type": "sketch"}),
            json!({"id": 4, "type": "sketch"}),
            json!({"id": 5, "type": "extrude", "sketch": 1}),
            json!({"id": 6, "type": "extrude", "sketch": 2}),
            json!({"id": 7, "type": "extrude", "sketch": 3}),
        ];
        // 1 is absorbed and states nothing; 2 is absorbed and shown; 3 is absorbed and hidden;
        // 4 is built on by nothing and states nothing.
        let history = |hides_absorbed| History {
            features: features.clone(),
            hidden: vec![3],
            shown: vec![2],
            hides_absorbed,
            ..History::default()
        };
        assert_eq!(
            history(true).hidden_sketches(),
            [json!(1), json!(3), json!(4)]
        );
        // Fusion and Onshape state visibility or leave an absorbed sketch shown.
        assert_eq!(history(false).hidden_sketches(), [json!(3), json!(4)]);
        // A sketch the source shows is shown even when nothing builds on it.
        let mut shown = history(true);
        shown.shown.push(4);
        assert_eq!(shown.hidden_sketches(), [json!(1), json!(3)]);
    }

    #[test]
    fn a_source_sketch_row_states_hidden_shown_or_nothing() {
        let mut history = History::default();
        note_visibility(&mut history, &json!({"visible": false}), 1);
        note_visibility(&mut history, &json!({"visible": true}), 2);
        note_visibility(&mut history, &json!({}), 3);
        assert_eq!((history.hidden, history.shown), (vec![1], vec![2]));
    }

    #[test]
    fn a_model_without_history_is_flattened() {
        let err = map(
            &cube(),
            &mut Report::default(),
            crate::SolidCraftVersion::default(),
        )
        .result
        .unwrap_err();
        assert_eq!(err, "the design carries no feature history");
    }

    fn no_history_reason(losses: &[(&str, &str)]) -> String {
        let mut notes = Report::default();
        for (code, detail) in losses {
            notes.push_coded(Severity::Degraded, *code, code, *detail);
        }
        map_until(
            &cube(),
            &mut Report::default(),
            crate::SolidCraftVersion::default(),
            false,
            notes.losses(),
            None,
        )
        .result
        .unwrap_err()
    }

    #[test]
    fn a_timeline_cadmpeg_could_not_decode_is_named_instead_of_no_history() {
        let reason = no_history_reason(&[
            ("f3d/geometry.nurbs-surface-carrier", "8 spline surfaces were decoded."),
            (
                "f3d/design.intent-undecoded",
                "Design intent was dropped because its decoding failed, so the dimension-companion and configuration reports were not produced: F3D sheet-metal settings frame or typed link is invalid",
            ),
        ]);
        assert_eq!(
            reason,
            "the design's feature timeline is in the file, but cadmpeg could not decode it (sheet-metal settings frame or typed link is invalid)"
        );
        let reason = no_history_reason(&[(
            "f3d/feature.timeline-undecoded",
            "the timeline record is damaged",
        )]);
        assert!(
            reason.contains("cadmpeg could not decode it (the timeline record is damaged)"),
            "{reason}"
        );
    }

    #[test]
    fn a_design_with_no_timeline_and_no_decoder_failure_keeps_the_plain_reason() {
        let reason = no_history_reason(&[(
            "f3d/geometry.nurbs-surface-carrier",
            "8 spline surfaces were decoded.",
        )]);
        assert_eq!(reason, "the design carries no feature history");
        assert_eq!(
            no_history_reason(&[]),
            "the design carries no feature history"
        );
    }

    #[test]
    fn transition_geometry_preserves_non_body_features() {
        for kind in [
            "sketch",
            "spatial_sketch",
            "datum_principal_plane",
            "datum_plane",
            "datum_offset_plane",
            "datum_axis",
            "datum_point",
            "datum_coordinate_system",
            "binder",
            "tree_node",
            "insert_component",
            "component_transfer",
            "assembly_joint",
            "reference_image",
            "cosmetic_thread",
        ] {
            let feature = json!({"source_properties": {"transition_geometry": "unchanged"}, "definition": {"kind":"operation", "value": {"kind": kind, "value": {}}}});
            assert!(!unchanged_geometry(&feature), "{kind}");
        }
        let empty_base = json!({"source_properties": {"transition_geometry": "unchanged"}, "definition": {"kind":"operation", "value": {"kind": "base_feature", "value": {"bodies": {"kind": "resolved", "value": {"bodies": []}}}}}});
        assert!(!unchanged_geometry(&empty_base));
    }

    #[test]
    fn datum_planes_alone_build_no_geometry() {
        let model = with(cube(), vec![datum(1), datum(2)], Vec::new());
        let err = map(
            &model,
            &mut Report::default(),
            crate::SolidCraftVersion::default(),
        )
        .result
        .unwrap_err();
        assert_eq!(err, "no feature in the history builds geometry");
    }

    /// A v11 feature row whose operation is `kind` with payload `value`.
    fn op_row(
        id: &str,
        ordinal: u64,
        name: &str,
        kind: &str,
        value: Value,
        outputs: Value,
    ) -> Value {
        json!({"id": id, "ordinal": ordinal, "name": name, "suppressed": false,
            "definition": {"kind": "operation", "value": {"kind": kind, "value": value}},
            "dependencies": [], "source_properties": {}, "source_content": [], "outputs": outputs})
    }

    #[test]
    fn a_body_the_final_model_omits_is_named_mirrored_and_removed() {
        let model = json!({"features": [], "feature_result_topologies": [
            {"id": "r", "output_of": "f:extrude", "members": [{"kind": "body", "id": "1"}]}]});
        let mut ctx = Context::testing(&model);
        let extrude = json!({"id": "f:extrude", "name": "Extrude 1", "outputs": []});
        assert_eq!(
            extrude::body_names(&extrude, &mut ctx, "new_body"),
            Some(vec!["Body 1".to_owned()])
        );
        let generated = json!({"kind": "generated", "value": {
            "bodies": [{"feature": "f:extrude", "local_id": "1"}], "native": "n"}});
        let mut features = Vec::new();
        let mirror = op_row(
            "f:mirror",
            3,
            "Mirror 1",
            "pattern",
            json!({"seeds": [{"kind": "bodies", "value": generated}],
                "pattern": {"kind": "mirror", "plane_origin": {"x": 0.0, "y": 0.0, "z": 0.0},
                    "plane_normal": {"x": 1.0, "y": 0.0, "z": 0.0}}}),
            json!(["copy"]),
        );
        let Ok(Mapped::Feature(mapped)) =
            map_feature(&mirror, &mut ctx, &mut Report::default(), &mut features)
        else {
            panic!("the mirror maps");
        };
        assert_eq!(mapped["bodies"], json!(["Body 1"]));
        assert_eq!(mapped["combine"], json!(false));
        let remove = op_row(
            "f:remove",
            4,
            "Remove 1",
            "delete_body",
            json!({"bodies": generated, "mode": "delete_selected"}),
            json!([]),
        );
        let Ok(Mapped::Feature(mapped)) =
            map_feature(&remove, &mut ctx, &mut Report::default(), &mut features)
        else {
            panic!("the removal maps");
        };
        assert_eq!(mapped["type"], "remove");
        assert_eq!(mapped["bodies"], json!(["Body 1"]));
        assert_eq!(
            map_feature(&remove, &mut ctx, &mut Report::default(), &mut features).err(),
            Some("its generated body has no earlier mapped producer".to_owned())
        );
        let keep = op_row(
            "f:keep",
            5,
            "Keep 1",
            "delete_body",
            json!({"bodies": generated, "mode": "keep_selected"}),
            json!([]),
        );
        assert_eq!(
            map_feature(&keep, &mut ctx, &mut Report::default(), &mut features).err(),
            Some("removing every body except the selected ones is not supported yet".to_owned())
        );
        ctx.target_version = "0.30.0".parse().unwrap();
        assert_eq!(
            map_feature(&remove, &mut ctx, &mut Report::default(), &mut features).err(),
            Some(
                "removing a body is written for SolidCraft 0.40 or newer (target 0.30)".to_owned()
            )
        );
    }

    #[test]
    fn a_generated_body_name_is_not_given_to_a_later_body() {
        let model = json!({"features": [], "bodies": [{"id": "b", "name": null}],
            "feature_result_topologies": [
                {"id": "r", "output_of": "f:first", "members": [{"kind": "body", "id": "1"}]}]});
        let mut ctx = Context::testing(&model);
        let first = json!({"id": "f:first", "outputs": []});
        let later = json!({"id": "f:later", "outputs": ["b"]});
        assert_eq!(
            extrude::body_names(&first, &mut ctx, "new_body"),
            Some(vec!["Body 1".to_owned()])
        );
        assert_eq!(
            extrude::body_names(&later, &mut ctx, "new_body"),
            Some(vec!["Body 2".to_owned()])
        );
    }

    #[test]
    fn a_mirror_of_the_one_body_in_its_input_state_joins_when_it_outputs_that_body() {
        let state = |id: &str, of: &str, bodies: Value| {
            json!({"id": id, "input_of": of, "bodies": bodies, "faces": [], "edges": [],
                "vertices": [], "edge_geometry": []})
        };
        let model = json!({"features": [], "bodies": [{"id": "c", "name": null}],
            "feature_input_topologies": [
            state("one", "f:mirror", json!(["one:1"])),
            state("two", "f:two", json!(["two:1", "two:2"])),
            state("other", "f:else", json!(["other:1"]))]});
        let mut ctx = Context::testing(&model);
        ctx.named_bodies.push(("b".into(), "Body 1".into()));
        let seed = |state: &str, body: &str| {
            json!([{"kind": "bodies", "value": {"kind": "historical",
                "value": {"state": state, "bodies": [body], "native": "n"}}}])
        };
        let plane = json!({"kind": "mirror", "plane_origin": {"x": 0.0, "y": 0.0, "z": 0.0},
            "plane_normal": {"x": 0.0, "y": -1.0, "z": 0.0}});
        let mirror = |id: &str, seeds: Value, outputs: Value| {
            op_row(
                id,
                2,
                "Mirror 1",
                "pattern",
                json!({"seeds": seeds, "pattern": plane.clone()}),
                outputs,
            )
        };
        let mut features = Vec::new();
        let mut run = |row: &Value, ctx: &mut Context| match map_feature(
            row,
            ctx,
            &mut Report::default(),
            &mut features,
        ) {
            Ok(Mapped::Feature(mapped)) => Ok(mapped),
            Ok(_) => Err("built nothing".to_owned()),
            Err(reason) => Err(reason),
        };
        let joined = run(
            &mirror("f:mirror", seed("one", "one:1"), json!(["b"])),
            &mut ctx,
        )
        .unwrap();
        assert_eq!(joined["bodies"], json!(["Body 1"]));
        assert_eq!(joined["combine"], json!(true));
        let copied = run(
            &mirror("f:mirror", seed("one", "one:1"), json!(["c"])),
            &mut ctx,
        )
        .unwrap();
        assert_eq!(copied["combine"], json!(false));
        assert_eq!(copied["body_names"], json!(["Body 2"]));
        let removed = modify::remove(
            &json!({"id": "f:remove"}),
            &json!({"mode": "delete_selected", "bodies": {"kind": "bodies", "value": ["c"]}}),
            &mut ctx,
        )
        .unwrap();
        assert_eq!(removed["bodies"], copied["body_names"]);
        assert_eq!(
            run(
                &mirror("f:two", seed("two", "two:1"), json!(["b"])),
                &mut ctx
            )
            .unwrap_err(),
            "a body from an earlier history state is not supported yet when that state holds \
             several bodies"
        );
        assert_eq!(
            run(
                &mirror("f:mirror", seed("other", "other:1"), json!(["b"])),
                &mut ctx
            )
            .unwrap_err(),
            "its input body state belongs to another feature"
        );
        ctx.named_bodies.push(("d".into(), "Body 2".into()));
        assert_eq!(
            run(
                &mirror("f:mirror", seed("one", "one:1"), json!(["b"])),
                &mut ctx
            )
            .unwrap_err(),
            "its one input body is not the one body an earlier feature named"
        );
    }

    #[test]
    fn skipped_opaque_fusion_does_not_block_later_history() {
        let skipped = design::native(1, "", "f3d:opaque");
        let model = with(cube(), vec![skipped, datum(2)], Vec::new());
        let mapping = map(
            &model,
            &mut Report::default(),
            crate::SolidCraftVersion::default(),
        );
        assert_eq!(mapping.features[0].status, FeatureStatus::LeftOut);
        assert_eq!(
            mapping.features[0].reason.as_deref(),
            Some("an unidentified Fusion operation that changes no stored body was skipped")
        );
        assert_eq!(mapping.features[1].status, FeatureStatus::NotNeeded);
    }

    #[test]
    fn block_definitions_do_not_block_later_history() {
        let model = json!({});
        let mut ctx = Context::testing(&model);
        let mut report = Report::default();
        let mut preceding = Vec::new();
        for sketch in [Value::Null, json!("sketch:1")] {
            let feature = json!({"definition": {"kind": "operation",
                "value": {"kind": "sketch_block_definition", "value": {"sketch": sketch}}}});
            assert!(matches!(
                map_feature(&feature, &mut ctx, &mut report, &mut preceding),
                Ok(Mapped::Nothing)
            ));
        }
    }

    #[test]
    fn a_reference_image_builds_nothing() {
        let model = json!({"features": []});
        let mut ctx = Context::testing(&model);
        let canvas = json!({"id": "f3d:model:feature#7", "ordinal": 7, "name": "Canvas 1", "definition": {"kind": "operation", "value": {"kind": "reference_image", "value": {"asset": "f3d:model:asset#1"}}}, "dependencies": [], "source_properties": {}, "source_content": [], "outputs": []});
        let mut features = Vec::new();
        let mapped = map_feature(&canvas, &mut ctx, &mut Report::default(), &mut features);
        assert!(matches!(mapped, Ok(Mapped::Nothing)));
        assert!(features.is_empty());
    }

    #[test]
    fn localized_validation_reason_blocks_only_the_suffix() {
        let reasons = ["first", "second", "third"].map(|pick| {
            format!("a pick states {pick}, but the document stores no state at its anchor")
        });
        let reason = reasons.join("; ");
        let mut features = (1..=4)
            .map(|n| {
                design::feature(
                    n,
                    &format!("Step {n}"),
                    design::extrude(
                        1,
                        Some(json!({"kind":"between","start":{"kind":"at_origin"},
                "end":{"kind":"amount","value":{"kind":"literal","value":1.0}}})),
                        json!({"kind":"new_body"}),
                    ),
                )
            })
            .collect::<Vec<_>>();
        features.push(design::feature(
            5,
            "Refused",
            json!({"kind":"native","value":{
            "kind":"dutchman:validation-refused", "native_options":{},
            "source_settings":{"dutchman:validation_reason":{
                "kind":"text","value":{"kind":"literal","value":reason}}}}}),
        ));
        features.push(design::feature(
            6,
            "Later",
            design::extrude(
                1,
                Some(json!({"kind":"between","start":{"kind":"at_origin"},
                "end":{"kind":"amount","value":{"kind":"literal","value":1.0}}})),
                json!({"kind":"new_body"}),
            ),
        ));
        let model = design::with_design(
            cube(),
            features,
            vec![design::square_sketch(1, 1, 1.0)],
            Vec::new(),
        );
        let mapping = map(
            &model,
            &mut Report::default(),
            crate::SolidCraftVersion::default(),
        );
        assert!(mapping
            .result
            .unwrap()
            .stop
            .as_deref()
            .unwrap()
            .ends_with(reason.as_str()));
        for name in ["Step 1", "Step 2", "Step 3", "Step 4"] {
            assert_eq!(
                mapping
                    .features
                    .iter()
                    .find(|f| f.name.as_deref() == Some(name))
                    .unwrap()
                    .status,
                FeatureStatus::Mapped
            );
        }
        let refused = mapping
            .features
            .iter()
            .find(|f| f.name.as_deref() == Some("Refused"))
            .unwrap();
        assert_eq!(refused.status, FeatureStatus::Blocked);
        assert_eq!(refused.reason.as_deref(), Some(reason.as_str()));
        assert_eq!(
            mapping
                .features
                .iter()
                .find(|f| f.name.as_deref() == Some("Later"))
                .unwrap()
                .status,
            FeatureStatus::Blocked
        );
    }

    #[test]
    fn unordered_modeling_group_keeps_the_built_prefix() {
        let mut model = design::with_design(
            cube(),
            vec![
                design::feature(
                    1,
                    "Block",
                    design::extrude(
                        1,
                        Some(
                            json!({"kind":"between","start":{"kind":"at_origin"},"end":{"kind":"amount","value":{"kind":"literal","value":1.0}}}),
                        ),
                        json!({"kind":"new_body"}),
                    ),
                ),
                design::native(2, "Refused", "unknown_operation"),
                design::native(3, "Later", "unknown_operation"),
            ],
            vec![design::square_sketch(1, 1, 1.0)],
            Vec::new(),
        );
        let mut wire = dutchman_core::ir_wire::to_value(&model.ir).unwrap();
        wire["design"]["containers"][0]["value"]["members"] = json!([
            {"kind":"feature","value":design::feature_id(1)},
            {"kind":"container","value":"synthetic:design:container#group"},
            {"kind":"feature","value":design::feature_id(3)}]);
        wire["design"]["containers"]
            .as_array_mut()
            .unwrap()
            .push(json!({
            "kind":"unordered","value":{"id":"synthetic:design:container#group","kind":"group",
                "members":[{"kind":"feature","value":design::feature_id(2)}]}}));
        model.ir = dutchman_core::ir_wire::from_value(wire).unwrap();
        let mapping = map(
            &model,
            &mut Report::default(),
            crate::SolidCraftVersion::default(),
        );
        let history = mapping.result.unwrap();
        assert!(history.stop.as_deref().unwrap().contains("unordered group"));
        assert!(mapping
            .features
            .iter()
            .any(|f| f.status == FeatureStatus::Mapped));
        let refused = mapping
            .features
            .iter()
            .find(|f| f.name.as_deref() == Some("Refused"))
            .unwrap();
        assert_eq!(refused.status, FeatureStatus::Blocked);
        let later = mapping
            .features
            .iter()
            .find(|f| f.name.as_deref() == Some("Later"))
            .unwrap();
        assert_eq!(later.status, FeatureStatus::Blocked);
    }

    #[test]
    fn tree_nodes_build_nothing_and_block_nothing() {
        let body = design::native(2, "Body", "tree_node");
        let unsupported = design::native(3, "Unsupported", "unknown_operation");
        let later = design::native(4, "Later", "unknown_operation");
        let model = with(cube(), vec![datum(1), body, unsupported, later], Vec::new());
        let mapping = map(
            &model,
            &mut Report::default(),
            crate::SolidCraftVersion::default(),
        );
        assert!(mapping.result.unwrap_err().contains("Unsupported"));
        let statuses: Vec<FeatureStatus> = mapping.features.iter().map(|f| f.status).collect();
        assert_eq!(
            statuses,
            [
                FeatureStatus::NotNeeded,
                FeatureStatus::NotNeeded,
                FeatureStatus::Blocked,
                FeatureStatus::Blocked,
            ]
        );
        assert_eq!(mapping.features[1].kind, "tree_node");
        for row in &mapping.features {
            assert!(
                row.status == FeatureStatus::Mapped
                    || row
                        .reason
                        .as_deref()
                        .is_some_and(|reason| !reason.trim().is_empty())
            );
        }
    }

    #[test]
    fn components_inserted_and_joints_made_in_the_timeline_stop_the_history() {
        // The design layer does not project a component insertion, a copy or a move, or a joint,
        // so each is a native row and the history stops at the first of them. Before the switch
        // the mapper read them as features that build no geometry and went on.
        let insert = design::native(2, "Component Insert 1", "insert_component");
        let joint = design::native(3, "Joint 1", "assembly_joint");
        let model = with(cube(), vec![datum(1), insert, joint], Vec::new());
        let mapping = map(
            &model,
            &mut Report::default(),
            crate::SolidCraftVersion::default(),
        );
        assert_eq!(
            mapping.result.unwrap_err(),
            "feature \"Component Insert 1\": the source states only its own kind (\"test:insert_component\")"
        );
        let statuses: Vec<FeatureStatus> = mapping.features.iter().map(|f| f.status).collect();
        assert_eq!(statuses[0], FeatureStatus::NotNeeded);
        assert_eq!(statuses[1], FeatureStatus::Blocked);
    }

    #[test]
    fn fusion_component_markers_are_not_needed_and_positions_emit_no_feature() {
        let model = with(
            cube(),
            vec![
                datum(1),
                design::native(2, "Component marker", "f3d:NewComponent"),
                design::native(3, "Captured position", "f3d:Position"),
                datum(4),
            ],
            Vec::new(),
        );
        let mapping = map(
            &model,
            &mut Report::default(),
            crate::SolidCraftVersion::default(),
        );
        assert_eq!(
            mapping.result.unwrap_err(),
            "no feature in the history builds geometry"
        );
        let statuses: Vec<_> = mapping.features.iter().map(|f| f.status).collect();
        assert_eq!(statuses, [FeatureStatus::NotNeeded; 3]);
        assert_eq!(mapping.features[1].kind, "insert_component");
    }

    #[test]
    fn component_copies_and_moves_in_the_timeline_stop_the_history() {
        let copy = design::native(2, "CopyPaste 1", "component_transfer");
        let moved = design::native(3, "CutPaste 1", "component_transfer");
        let model = with(cube(), vec![datum(1), copy, moved], Vec::new());
        let mapping = map(
            &model,
            &mut Report::default(),
            crate::SolidCraftVersion::default(),
        );
        assert_eq!(
            mapping.result.unwrap_err(),
            "feature \"CopyPaste 1\": the source states only its own kind (\"test:component_transfer\")"
        );
        let statuses: Vec<FeatureStatus> = mapping.features.iter().map(|f| f.status).collect();
        assert_eq!(statuses[0], FeatureStatus::NotNeeded);
        assert_eq!(statuses[1], FeatureStatus::Blocked);
    }

    #[test]
    fn a_placed_datum_plane_is_not_needed() {
        let placed = design::datum_plane(
            2,
            "DatumPlane",
            [0.0, 0.0, 15.0],
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 0.0],
        );
        let model = with(cube(), vec![datum(1), placed], Vec::new());
        let mapping = map(
            &model,
            &mut Report::default(),
            crate::SolidCraftVersion::default(),
        );
        assert_eq!(
            mapping.result.unwrap_err(),
            "no feature in the history builds geometry"
        );
        let statuses: Vec<FeatureStatus> = mapping.features.iter().map(|f| f.status).collect();
        assert_eq!(
            statuses,
            [FeatureStatus::NotNeeded, FeatureStatus::NotNeeded]
        );
    }

    #[test]
    fn the_first_unmapped_feature_names_the_reason() {
        let model = with(
            cube(),
            vec![datum(1), opaque(3, "Earlier"), opaque(2, "Later")],
            Vec::new(),
        );
        let err = map(
            &model,
            &mut Report::default(),
            crate::SolidCraftVersion::default(),
        )
        .result
        .unwrap_err();
        assert_eq!(
            err,
            "feature \"Earlier\": the source states only its own kind (\"test:Mystery\")"
        );
    }

    #[test]
    fn solidworks_weld_rows_keep_their_individual_status() {
        let model = with(
            cube(),
            vec![
                design::native(1, "Renamed", "sldprt:Weld Folder"),
                design::native(2, "Bead", "sldprt:Weld Bead"),
                opaque(3, "Real blocker"),
            ],
            Vec::new(),
        );
        let mapping = map(
            &model,
            &mut Report::default(),
            crate::SolidCraftVersion::default(),
        );
        assert_eq!(mapping.features[0].status, FeatureStatus::NotNeeded);
        assert_eq!(mapping.features[1].status, FeatureStatus::Blocked);
        assert!(mapping.features[1]
            .reason
            .as_deref()
            .unwrap()
            .contains("weld beads are not supported yet"));
        assert_eq!(
            mapping.features[2].reason.as_deref(),
            Some("the source states only its own kind (\"test:Mystery\")")
        );
    }

    #[test]
    fn native_canvases_are_left_out_by_name_and_history_continues() {
        let model = with(
            cube(),
            vec![
                datum(1),
                design::native(2, "Reference", "f3d:Canvas"),
                opaque(3, "Later"),
            ],
            Vec::new(),
        );
        let mapping = map(
            &model,
            &mut Report::default(),
            crate::SolidCraftVersion::default(),
        );
        // An image builds nothing: the history goes on to the feature after it.
        let stop = mapping.result.unwrap_err();
        assert!(stop.starts_with("feature \"Later\""), "{stop}");
        assert_eq!(
            mapping.features.get(1).map(|f| f.status),
            Some(FeatureStatus::LeftOut)
        );
        assert!(mapping
            .features
            .get(1)
            .and_then(|f| f.reason.as_deref())
            .is_some_and(|reason| reason.contains("its image is not in the decoded design")));

        // A display name alone must never exempt an unknown geometry operation.
        let model = with(
            cube(),
            vec![
                datum(1),
                design::native(4, "Canvas", "UnknownSolidOperation"),
            ],
            Vec::new(),
        );
        assert!(map(
            &model,
            &mut Report::default(),
            crate::SolidCraftVersion::default(),
        )
        .result
        .is_err());
    }

    #[test]
    fn fusion_unplaced_body_states_stop_with_a_specific_reason() {
        let mut tail = opaque(2, "Synthetic tail");
        tail["id"] = json!("f3d:history-tail:feature#body");
        let model = with(cube(), vec![datum(1), tail], Vec::new());
        let mapping = map(
            &model,
            &mut Report::default(),
            crate::SolidCraftVersion::default(),
        );
        let reason = mapping.result.unwrap_err();
        // The design layer carries a native feature as its own kind alone, so the sentinel id
        // no longer reaches the mapper: the row stops the history with the projection's reason.
        assert!(
            reason.contains("the source states only its own kind"),
            "{reason}"
        );
        assert_eq!(
            mapping.features.last().unwrap().status,
            FeatureStatus::Blocked
        );

        // An editable display name cannot turn an arbitrary native row into a tail.
        let model = with(
            cube(),
            vec![datum(1), opaque(2, "Unprojected body history")],
            Vec::new(),
        );
        let reason = map(
            &model,
            &mut Report::default(),
            crate::SolidCraftVersion::default(),
        )
        .result
        .unwrap_err();
        assert!(reason.ends_with("the source states only its own kind (\"test:Mystery\")"));
    }

    #[test]
    fn inventor_flat_patterns_stop_the_history() {
        // Without a proven no-op transition, this synthetic native flat-pattern
        // row stops history and names the feature in its plain-language refusal.
        let model = with(
            cube(),
            vec![
                datum(1),
                design::native(2, "Flat Pattern", "FlatPattern"),
                opaque(3, "Later"),
            ],
            Vec::new(),
        );
        let mapping = map(
            &model,
            &mut Report::default(),
            crate::SolidCraftVersion::default(),
        );
        assert_eq!(
            mapping.result.unwrap_err(),
            "feature \"Flat Pattern\": the source states only its own kind (\"test:FlatPattern\")"
        );
        let statuses: Vec<FeatureStatus> = mapping.features.iter().map(|f| f.status).collect();
        assert_eq!(statuses.get(1), Some(&FeatureStatus::Blocked));
    }

    #[test]
    fn other_native_kinds_still_stop_the_history() {
        let model = with(
            cube(),
            vec![
                datum(1),
                design::native(2, "Flat Pattern 2", "FlatPatternSomethingElse"),
            ],
            Vec::new(),
        );
        let err = map(
            &model,
            &mut Report::default(),
            crate::SolidCraftVersion::default(),
        )
        .result
        .unwrap_err();
        assert_eq!(
            err,
            "feature \"Flat Pattern 2\": the source states only its own kind (\"test:FlatPatternSomethingElse\")"
        );
    }

    /// A stored-geometry feature imports exactly the bodies it outputs, solids and sheets.
    #[allow(clippy::unwrap_used, clippy::indexing_slicing)]
    fn stored_outputs(outputs: Value) -> Result<Value, String> {
        let mut source = cube();
        source.ir = cadmpeg_ir::examples::unit_cube().unwrap();
        source.fidelity = None;
        let mut wire = dutchman_core::ir_wire::to_value(&source.ir).unwrap();
        let template = wire["geometry"].clone();
        for (prefix, label) in [("skin", "Skin"), ("zother", "Other")] {
            let text = serde_json::to_string(&template)
                .unwrap()
                .replace("synthetic:cube:", &format!("synthetic:{prefix}:"));
            let mut copy: Value = serde_json::from_str(&text).unwrap();
            copy["bodies"][0]["name"] = json!(label);
            copy["bodies"][0]["kind"] = json!("sheet");
            for arena in [
                "points", "vertices", "curves", "edges", "coedges", "loops", "surfaces", "faces",
                "shells", "regions", "bodies",
            ] {
                wire["geometry"][arena]
                    .as_array_mut()
                    .unwrap()
                    .extend(copy[arena].as_array().unwrap().iter().cloned());
            }
        }
        // The reader holds each arena in id order, which the appended copies are not in.
        for arena in wire["geometry"].as_object_mut().unwrap().values_mut() {
            if let Some(rows) = arena.as_array_mut() {
                rows.sort_by_key(|row| row["id"].as_str().unwrap_or_default().to_owned());
            }
        }
        let first = wire["geometry"]["bodies"]
            .as_array()
            .unwrap()
            .iter()
            .position(|body| {
                body["id"]
                    .as_str()
                    .is_some_and(|id| id.starts_with("synthetic:cube:"))
            })
            .unwrap();
        wire["geometry"]["bodies"][first]["name"] = json!("Solid");
        source.ir = dutchman_core::ir_wire::from_str(&wire.to_string()).unwrap();
        let model = &wire["model"];
        let mut ctx = Context::new(model).with_geometry(&wire["geometry"]);
        ctx.set_source(&source);
        let outputs: Value = serde_json::from_str(
            &outputs
                .to_string()
                .replace("b#1", "synthetic:cube:body#0")
                .replace("b#2", "synthetic:skin:body#0")
                .replace("b#3", "synthetic:zother:body#0"),
        )
        .unwrap();
        let stored = json!({"id": "f#1", "ordinal": 0, "name": "Composite1", "suppressed": false, "outputs": outputs, "definition": {"kind": "operation", "value": {"kind": "stored_geometry", "value": {}}}, "dependencies": [], "source_properties": {}, "source_content": []});
        match map_feature(&stored, &mut ctx, &mut Report::default(), &mut Vec::new())? {
            Mapped::Feature(mapped) => Ok(mapped),
            Mapped::Nothing | Mapped::Consumed => Err("mapped to nothing".to_owned()),
        }
    }

    #[test]
    fn stored_geometry_imports_its_solid_and_sheet_outputs_only() {
        let mapped = stored_outputs(json!(["b#1", "b#2"])).unwrap();
        assert_eq!(mapped["type"], "import");
        assert_eq!(mapped["name"], "Composite1");
        assert_eq!(
            mapped["_bodies"],
            json!(["synthetic:cube:body#0", "synthetic:skin:body#0"])
        );
        assert_eq!(mapped["body_names"], json!(["Solid", "Skin"]));
        let sheets = stored_outputs(json!(["b#2", "b#3"])).unwrap();
        assert_eq!(
            sheets["_bodies"],
            json!(["synthetic:skin:body#0", "synthetic:zother:body#0"])
        );
        assert_eq!(sheets["body_names"], json!(["Skin", "Other"]));
    }

    #[test]
    fn stored_geometry_without_outputs_is_reported_not_guessed() {
        assert_eq!(stored_outputs(json!([])).unwrap_err(), "it holds no bodies");
    }

    #[test]
    fn suppressed_features_are_left_out_and_reported() {
        let mut hidden = opaque(2, "Hidden");
        hidden["suppressed"] = design::lit(json!(true));
        let model = with(cube(), vec![datum(1), hidden], Vec::new());
        let mut report = Report::default();
        let err = map(&model, &mut report, crate::SolidCraftVersion::default())
            .result
            .unwrap_err();
        assert_eq!(err, "no feature in the history builds geometry");
        // The design layer's own notes about the feature may come first; the suppression is
        // reported under the feature's described name.
        let loss = report
            .losses()
            .iter()
            .find(|loss| loss.subject == "feature \"Hidden\"")
            .unwrap_or_else(|| panic!("{:?}", report.losses()));
        assert!(loss.detail.contains("suppressed in the source"), "{loss:?}");
    }

    #[test]
    fn a_removal_is_checked_without_measures_of_the_bodies_it_leaves() {
        let left = crate::verify::StoredBody {
            lengths: None,
            center: [0.0; 3],
            exact: true,
            volume: None,
            volume_bound: 0.0,
            faces: None,
            merged: None,
            complete: false,
        };
        let mut history = History {
            features: vec![json!({"id": 1, "type": "remove"})],
            sources: [(1, 10)].into_iter().collect(),
            ..History::default()
        };
        history.measured.insert(1, REMOVAL_KIND);
        history.removals.insert(
            1,
            Emptied {
                volume: 25.0,
                bound: 0.0,
                faces: 6,
                merged: None,
            },
        );
        history.stored_bodies.insert(1, vec![left]);
        let checked = history.recovered();
        assert!(checked.iter().all(|one| one.removed.is_some()));
        assert_eq!(
            checked
                .first()
                .and_then(|one| one.stored.as_ref())
                .map(Vec::len),
            Some(1)
        );
    }

    #[test]
    fn a_confirmed_removal_counts_as_compared() {
        let mut history = History {
            features: vec![json!({"id": 1, "type": "remove"})],
            sources: [(1, 0)].into_iter().collect(),
            ..History::default()
        };
        assert_eq!(history.uncompared(), 1);
        history.confirmed_removals.insert(1);
        assert_eq!(history.uncompared(), 0);
    }

    /// A replay that shows one body and runs no commands, so it names no input edges.
    #[derive(Debug)]
    struct NoCommands;

    impl crate::SolidCraftEvaluator for NoCommands {
        fn evaluate(&self, _: &[u8], _: std::time::Duration, _: &str) -> Result<Value, String> {
            Ok(json!({"bodies": [{"name": "Body"}], "timeline": []}))
        }
        fn run(
            &self,
            _: &[u8],
            _: &[Value],
            _: std::time::Duration,
            _: &str,
        ) -> Result<Vec<Value>, String> {
            Err("Synthetic commands were not run".into())
        }
    }

    #[test]
    fn a_wrong_final_body_says_nothing_about_a_face_extrude_solidcraft_builds() {
        let mut history = History::default();
        history.features = vec![
            json!({"id": 1, "type": "extrude", "name": "Pad"}),
            json!({"id": 2, "type": "fillet", "name": "Round"}),
        ];
        let differs = |why: &str| infer::Fit::Differs(why.to_owned());
        let open = |fit: &infer::Fit| leaves_open(fit, &history, &[1]);
        assert!(open(&infer::Fit::Unknown));
        assert!(open(&differs("feature \"Round\" failed: too large")));
        assert!(open(&differs("the volumes differ")));
        assert!(!open(&differs("feature \"Pad\" failed: no face")));
        assert!(!open(&infer::Fit::Exhausted("time".to_owned())));
    }

    #[test]
    fn a_volume_measured_of_the_recorded_body_counts_as_recorded() {
        let feature = json!({"id": "f", "source_properties": {
            "affected_bodies": "2", "body_centers": "1:0,0,0;2:5,0,0"}});
        let body = |volume| crate::verify::StoredBody {
            lengths: None,
            center: [0.0; 3],
            exact: true,
            volume,
            volume_bound: 0.0,
            faces: Some(6),
            merged: None,
            complete: false,
        };
        let source = json!({});
        let ctx = Context::testing(&source);
        let recorded = |stored: &[_]| changed_volumes_recorded(&feature, &ctx, stored);
        assert!(recorded(&[body(None), body(Some(8.0))]));
        // Only the other body was measured, or the list is not the one the slots belong to.
        assert!(!recorded(&[body(Some(8.0)), body(None)]));
        assert!(!recorded(&[body(Some(8.0))]));
    }

    #[test]
    fn a_face_extrude_of_a_history_that_ends_early_is_held_to_the_recorded_bodies() {
        let mut history = History::default();
        history.stored_bodies.insert(
            1,
            vec![crate::verify::StoredBody {
                lengths: None,
                center: [0.0; 3],
                exact: true,
                volume: Some(1.0),
                volume_bound: 0.0,
                faces: None,
                merged: None,
                complete: false,
            }],
        );
        // The second has a record with a face count alone, which its length would not change.
        history.stored_bodies.insert(
            2,
            vec![crate::verify::StoredBody {
                lengths: None,
                center: [0.0; 3],
                exact: true,
                volume: None,
                volume_bound: 0.0,
                faces: Some(6),
                merged: None,
                complete: false,
            }],
        );
        history.changed_volumes.insert(1);
        let mut results = vec![(0, String::new(), Some(1)), (1, String::new(), Some(2))];
        hold_to_recorded_bodies(&mut history, &mut results);
        // The one with a volume is left to the check of each feature; the other is refused.
        assert_eq!(history.measured.get(&1), Some(&recovered_profile::KIND));
        assert_eq!(results, [(1, String::new(), Some(2))]);
    }

    #[test]
    fn a_projected_face_names_its_body_as_the_assembly_does() {
        let mut history = History::default();
        history.features = vec![
            json!({"id": 1, "type": "extrude", "body_names": ["Part"]}),
            json!({"id": 2, "type": "sketch", "sketch": {"links": [
                {"kind": "project", "source": {"body": "Part"}},
            ]}}),
        ];
        history.rename_bodies(
            "Second",
            &mut ["Part".to_owned()].into_iter().collect(),
            false,
        );
        let body = &history.features[1]["sketch"]["links"][0]["source"]["body"];
        assert_eq!(body, "Part (Second)");
    }

    #[test]
    fn faces_of_equal_area_are_the_same_whatever_their_last_digits() {
        let replay = |faces: &[(f64, f64)]| crate::verify::Replay {
            bodies: vec![("B".to_owned(), Vec::new())],
            faces: vec![faces
                .iter()
                .map(|&(area, height)| crate::verify::ReplayedFace {
                    name: "f".to_owned(),
                    area,
                    normal: Some([0.0, 0.0, 1.0]),
                    cylinder: None,
                    point: [0.0, 0.0, height],
                })
                .collect()],
        };
        let one = replay(&[(5.0, 1.0), (5.000_000_000_000_1, 2.0)]);
        assert!(same_shapes(
            &one,
            &replay(&[(5.0, 2.0), (5.000_000_000_000_1, 1.0)])
        ));
        assert!(!same_shapes(&one, &replay(&[(5.0, 1.0), (5.0, 1.0)])));
        assert!(!same_shapes(&one, &replay(&[(5.0, 1.0), (6.0, 2.0)])));
    }

    #[test]
    fn an_extrude_of_a_face_is_projected_only_where_that_rebuilds_the_same_bodies() {
        let projected = json!({"plane": {"type": "face"},
            "sketch": {"curves": [], "links": [{"id": "j1"}]}});
        let face = |area| crate::verify::ReplayedFace {
            name: "f".to_owned(),
            area,
            normal: Some([0.0, 0.0, 1.0]),
            cylinder: None,
            point: [0.0; 3],
        };
        for (drawn_type, linked_area, adopted) in [
            ("all", Some(4.0), true),
            ("whole_boundaries", Some(4.0), true),
            ("all", Some(5.0), false),
            ("all", None, false),
        ] {
            let mut history = History::default();
            history.features = vec![
                json!({"id": 1, "type": "sketch", "plane": {"type": "custom"}}),
                json!({"id": 2, "type": "extrude", "sketch": 1, "profiles": {"type": drawn_type}}),
            ];
            let drawn = history.features.clone();
            let mut replay = |history: &History, _: &[u64], _: bool| -> Replayed {
                let linked = history.features[1]["profiles"]["type"] == "linked_faces";
                let area = if linked { linked_area } else { Some(4.0) };
                Ok(vec![area
                    .map(|area| crate::verify::Replay {
                        bodies: vec![("B".to_owned(), Vec::new())],
                        faces: vec![vec![face(area)]],
                    })
                    .ok_or_else(|| "no profile".to_owned())])
            };
            assert_eq!(
                project_face(&mut history, 1, 1, &projected, &mut replay),
                adopted
            );
            assert_eq!(history.features == drawn, !adopted);
        }
    }

    #[test]
    fn renamed_faces_are_read_anew_only_where_a_proof_uses_their_names() {
        let plain = blend::Pending {
            carriers: Vec::new(),
            chain: false,
            radius: None,
            named_edges: Vec::new(),
            feature: 1,
            outcome: 1,
            subject: String::new(),
            edges: Vec::new(),
            angle_chamfer: false,
            curvature: false,
            square_faces: false,
            unequal: None,
            face: None,
            extra: None,
            trimmed: false,
            path: false,
        };
        let naming = blend::Pending {
            curvature: true,
            ..plain.clone()
        };
        let state = |name: &str| {
            Ok(crate::verify::Replay {
                bodies: vec![(name.to_owned(), Vec::new())],
                faces: Vec::new(),
            })
        };
        let names = |replayed: &Replayed| -> Vec<String> {
            let states = replayed.as_ref().unwrap().iter();
            states
                .map(|state| {
                    state
                        .as_ref()
                        .map_or_else(Clone::clone, |s| s.bodies[0].0.clone())
                })
                .collect()
        };
        for (pending, answer, asked, want) in [
            (&plain, state("new"), 0, ["old", "old", "old"]),
            (&naming, state("new"), 1, ["old", "new", "old"]),
            // A state that can't be read anew must not leave the old names standing.
            (&naming, Err("none".to_owned()), 1, ["old", "none", "old"]),
        ] {
            let mut replayed: Replayed = Ok(vec![state("old"), state("old"), state("old")]);
            let mut calls = 0;
            let mut replay = |_: &History, steps: &[u64], _: bool| -> Replayed {
                calls += 1;
                assert_eq!(steps, [7]);
                Ok(vec![answer.clone()])
            };
            read_anew(
                &mut replayed,
                1,
                7,
                pending,
                &History::default(),
                &mut replay,
            );
            assert_eq!(calls, asked);
            assert_eq!(names(&replayed), want);
        }
    }

    #[test]
    fn a_component_history_proves_its_pending_picks_on_the_replay() {
        let mut history = History::default();
        for (id, kind) in [(1u64, "extrude"), (2, "fillet")] {
            history.features.push(json!({"id": id, "type": kind}));
        }
        history.sources = [(1, 0), (2, 1)].into_iter().collect();
        history.blends.push(blend::Pending {
            carriers: Vec::new(),
            chain: false,
            radius: None,
            named_edges: Vec::new(),
            feature: 1,
            outcome: 1,
            subject: String::new(),
            edges: Vec::new(),
            angle_chamfer: false,
            curvature: false,
            square_faces: false,
            unequal: None,
            face: None,
            extra: None,
            trimmed: false,
            path: false,
        });
        let outcome = |kind: &str| FeatureOutcome {
            blend_diagnostics: Default::default(),
            body_unchecked: Default::default(),
            fillet_order_evidence: Default::default(),
            source_id: None,
            selected_face_ids: Vec::new(),
            output: Default::default(),
            name: None,
            kind: kind.to_owned(),
            status: FeatureStatus::Mapped,
            reason: None,
            ordinal: None,
            variant: None,
            profile_unverified: false,
            reapplied: false,
            imported: false,
            final_body: false,
            inferred: None,
        };
        let mut mapping = Mapping {
            causes: Default::default(),
            notes: Default::default(),
            result: Ok(history),
            features: vec![outcome("extrude"), outcome("fillet")],
            references: History::default(),
            keep_sketches: false,
        };
        let writer = crate::SolidCraftWriter {
            evaluator: Some(std::sync::Arc::new(NoCommands)),
            ..crate::SolidCraftWriter::default()
        };
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../dutchman-core/tests/fixtures/generated_unit_cube.f3d");
        let model = dutchman_core::read(
            dutchman_core::Format::FusionArchive,
            &path,
            &mut dutchman_core::Report::default(),
        )
        .unwrap();
        let stored =
            dutchman_core::design_history::states::measures::DesignStates::new(&model, &[], true);
        let mut report = dutchman_core::Report::default();
        writer.check_own_history(&model, &mut mapping, &stored, &mut report);
        assert!(mapping
            .result
            .as_ref()
            .map_or(true, |kept| kept.blends.is_empty()));
        assert!(mapping.features[1]
            .reason
            .as_deref()
            .is_some_and(|why| why.contains("input edges")));
    }

    #[test]
    fn a_whole_sketch_of_several_profiles_waits_for_confirmation() {
        let model = json!({"sketches": [
            {"id": "two", "profiles": [[{"entity": "a", "reversed": false}], [{"entity": "b", "reversed": false}]]},
            {"id": "one", "profiles": [[{"entity": "a", "reversed": false}]]},
        ]});
        let ctx = Context::testing(&model);
        let whole = |sketch: &str| {
            feature(
                1,
                0,
                "Extrude",
                json!({"kind": "extrude", "value": {
                    "profile": {"kind": "planar", "value": {"kind": "sketch", "value": sketch}}
                }}),
            )
        };
        assert!(whole_of_several(&whole("two"), &ctx));
        assert!(!whole_of_several(&whole("one"), &ctx));
        let picked = feature(
            1,
            0,
            "Extrude",
            json!({"kind": "extrude", "value": {
                "profile": {"kind": "planar", "value": {"kind": "sketch_profiles",
                    "value": {"sketch": "two", "profiles": [0]}}}
            }}),
        );
        assert!(!whole_of_several(&picked, &ctx));

        let mut history = History {
            features: vec![
                json!({"id": 1, "name": "Sketch 1", "type": "sketch"}),
                json!({"id": 2, "name": "Extrude 1", "type": "extrude"}),
                json!({"id": 3, "name": "Extrude 4", "type": "extrude"}),
            ],
            sources: BTreeMap::from([(1, 0), (2, 1), (3, 2)]),
            ..History::default()
        };
        assert_eq!(history.first_unconfirmed(&BTreeSet::new()), None);
        history.unconfirmed.insert(3);
        let (source, why) = history.first_unconfirmed(&BTreeSet::new()).unwrap();
        assert_eq!(source, 2);
        assert!(
            why.starts_with("feature \"Extrude 4\": its profile is the whole of a sketch"),
            "{why}"
        );
        history.unconfirmed.clear();
        history.measured.insert(3, "profile region");
        let (source, why) = history.first_unconfirmed(&BTreeSet::new()).unwrap();
        assert_eq!(source, 2);
        assert!(
            why.contains("its profile region was inferred by measurement"),
            "{why}"
        );
        history.measured.insert(2, "starting face");
        let (source, why) = history.first_unconfirmed(&BTreeSet::new()).unwrap();
        assert_eq!(source, 1);
        assert!(
            why.contains("its starting face was inferred by measurement"),
            "{why}"
        );
        // Only the step's own agreement confirms it, not a later step's.
        let first = |rows: &[usize]| {
            let rows = rows.iter().copied().collect();
            history.first_unconfirmed(&rows).map(|(source, _)| source)
        };
        assert_eq!(first(&[2]), Some(1));
        assert_eq!(first(&[1]), Some(2));
        assert_eq!(first(&[1, 2]), None);
    }

    #[test]
    fn body_centers_with_incomplete_bodies_are_unknown() {
        let feature = json!({"source_properties": {
            "body_centers": "1:0,0,10",
            "body_centers_exact": "1",
            "body_centers_incomplete": "2;3",
        }});
        assert!(stored_body_centers(&feature).is_none());
    }

    #[test]
    fn body_centers_with_incomplete_evidence_are_unknown_even_with_all_centers() {
        let feature = json!({"source_properties": {
            "body_centers": "1:0,0,10;2:5,0,20",
            "body_centers_exact": "1,2",
            "body_centers_incomplete": "2",
        }});
        assert!(stored_body_centers(&feature).is_none());
    }

    #[test]
    fn body_centers_with_empty_incomplete_list_are_usable() {
        let feature = json!({"source_properties": {
            "body_centers": "1:0,0,10;2:5,0,20",
            "body_centers_exact": "1",
            "body_centers_incomplete": "",
        }});
        assert_eq!(
            stored_body_centers(&feature),
            Some(vec![
                crate::verify::StoredBody {
                    lengths: None,
                    center: [0.0, 0.0, 10.0],
                    exact: true,
                    volume: None,
                    volume_bound: 0.0,
                    faces: None,
                    merged: None,
                    complete: false,
                },
                crate::verify::StoredBody {
                    lengths: None,
                    center: [5.0, 0.0, 20.0],
                    exact: false,
                    volume: None,
                    volume_bound: 0.0,
                    faces: None,
                    merged: None,
                    complete: false,
                },
            ])
        );
    }

    #[test]
    fn body_centers_without_incomplete_property_are_usable() {
        let feature = json!({"source_properties": {
            "body_centers": "1:0,0,10;2:5,0,20",
            "body_centers_exact": "1",
        }});
        assert_eq!(
            stored_body_centers(&feature),
            Some(vec![
                crate::verify::StoredBody {
                    lengths: None,
                    center: [0.0, 0.0, 10.0],
                    exact: true,
                    volume: None,
                    volume_bound: 0.0,
                    faces: None,
                    merged: None,
                    complete: false,
                },
                crate::verify::StoredBody {
                    lengths: None,
                    center: [5.0, 0.0, 20.0],
                    exact: false,
                    volume: None,
                    volume_bound: 0.0,
                    faces: None,
                    merged: None,
                    complete: false,
                },
            ])
        );
    }

    #[test]
    fn a_base_feature_holding_its_final_body_has_no_stored_state_to_compare() {
        let feature = json!({"name": "Base Feature 1",
            "source_properties": {"body_centers": "1:0,0,10"}});
        let outcome = |final_body: bool| FeatureOutcome {
            source_id: None,
            selected_face_ids: Vec::new(),
            fillet_order_evidence: None,
            blend_diagnostics: Vec::new(),
            output: Default::default(),
            name: Some("Base Feature 1".to_owned()),
            kind: "base_feature".to_owned(),
            status: FeatureStatus::Mapped,
            reason: None,
            ordinal: Some(0),
            variant: None,
            profile_unverified: false,
            body_unchecked: false,
            reapplied: false,
            imported: false,
            final_body,
            inferred: None,
        };
        assert_eq!(
            compared_state(&outcome(false), &feature).map(|c| c.len()),
            Some(1)
        );
        assert!(compared_state(&outcome(true), &feature).is_none());
    }

    /// Two per-body features of one unequal chamfer whose bodies need opposite flips: each is
    /// settled on its own body's cut.
    #[test]
    fn unequal_chamfers_settle_their_flip_per_body() {
        let mut history = History {
            features: vec![
                json!({"id": 5, "type": "chamfer", "body": "A"}),
                json!({"id": 6, "type": "chamfer", "body": "B"}),
            ],
            ..History::default()
        };
        let along = [1.0, 0.0, 0.0];
        let cuts = [
            blend::Cut::testing(
                "A",
                along,
                [[0.0, 1.0, 10.0], [0.0, 0.0, 7.0]],
                ([0.0, 0.0, 10.0], [10.0, 0.0, 10.0]),
            ),
            blend::Cut::testing(
                "B",
                along,
                [[20.0, 0.0, 9.0], [20.0, 3.0, 10.0]],
                ([20.0, 0.0, 10.0], [30.0, 0.0, 10.0]),
            ),
        ];
        let edge = |x0: f64, [_, y, z]: [f64; 3]| crate::verify::ReplayedEdge {
            start: [x0, y, z],
            end: [x0 + 10.0, y, z],
            mid: [x0 + 5.0, y, z],
            length: 10.0,
            name: String::new(),
            index: None,
            circle: None,
        };
        // A is cut as the source has it unflipped, B only flipped.
        let mut replays = 0;
        let mut replay = |history: &History, _: &[u64], _: bool| -> Replayed {
            replays += 1;
            let flipped = |id: u64| {
                history
                    .features
                    .iter()
                    .any(|f| f["id"] == id && f["flip"] == true)
            };
            let cut = |name: &str, x0: f64, points: [[f64; 3]; 2], right: bool| {
                let edges = if right {
                    points.iter().map(|&p| edge(x0, p)).collect()
                } else {
                    Vec::new()
                };
                (name.to_owned(), edges)
            };
            let bodies = vec![
                cut("A", 0.0, [[0.0, 1.0, 10.0], [0.0, 0.0, 7.0]], !flipped(5)),
                cut("B", 20.0, [[20.0, 0.0, 9.0], [20.0, 3.0, 10.0]], flipped(6)),
            ];
            Ok(vec![Ok(crate::verify::Replay {
                bodies,
                faces: Vec::new(),
            })])
        };
        assert_eq!(
            orient_unequal(&mut history, 0, 1, &cuts, &mut replay),
            Ok(true)
        );
        assert_eq!(replays, 3);
        assert!(history.features[0].get("flip").is_none());
        assert_eq!(history.features[1]["flip"], true);
    }

    /// A two-offset fillet is flipped inside its style, where SolidCraft reads it.
    #[test]
    fn two_offset_fillets_keep_their_flip_in_the_style() {
        let mut history = History {
            features: vec![json!({"id": 5, "type": "fillet", "body": "A",
                "style": {"type": "two_distance", "distance2": "3 mm"}})],
            ..History::default()
        };
        let cuts = [blend::Cut::testing(
            "A",
            [1.0, 0.0, 0.0],
            [[0.0, 1.0, 10.0], [0.0, 0.0, 7.0]],
            ([0.0, 0.0, 10.0], [10.0, 0.0, 10.0]),
        )];
        let mut replay = |history: &History, _: &[u64], _: bool| -> Replayed {
            let flipped = history.features.iter().any(|f| f["style"]["flip"] == true);
            let edges = [[1.0, 10.0], [0.0, 7.0]].map(|[y, z]| crate::verify::ReplayedEdge {
                start: [0.0, y, z],
                end: [10.0, y, z],
                mid: [5.0, y, z],
                length: 10.0,
                name: String::new(),
                index: None,
                circle: None,
            });
            let edges = if flipped { edges.to_vec() } else { Vec::new() };
            Ok(vec![Ok(crate::verify::Replay {
                bodies: vec![("A".to_owned(), edges)],
                faces: Vec::new(),
            })])
        };
        assert_eq!(
            orient_unequal(&mut history, 0, 0, &cuts, &mut replay),
            Ok(true)
        );
        assert!(history.features[0].get("flip").is_none());
    }
}

#[cfg(test)]
mod original_root_names {
    use super::*;

    #[test]
    fn freecad_multi_root_original_names_keep_appearance_bindings() {
        let mut looks = History {
            features: vec![serde_json::json!({"body_names":["First", "Second"]})],
            looks: BTreeMap::from([("First".into(), serde_json::json!({"color":[1,2,3]}))]),
            face_looks: vec![serde_json::json!({"body":"Second","color":[4,5,6]})],
            hidden_bodies: vec!["Second".into()],
            ..History::default()
        };
        looks.namespace_import_bodies("Assembly part");
        assert_eq!(
            looks.import_body_names(),
            Some(&serde_json::json!([
                "Assembly part (First)",
                "Assembly part (Second)"
            ]))
        );
        assert!(looks.looks.contains_key("Assembly part (First)"));
        assert_eq!(
            looks.face_looks.first().unwrap()["body"],
            "Assembly part (Second)"
        );
        assert_eq!(looks.hidden_bodies, ["Assembly part (Second)"]);
    }
}

#[cfg(test)]
mod recorded_result_tests {
    use serde_json::json;

    #[test]
    fn an_inferred_features_result_body_is_attached_by_slot() {
        use super::{attach_recorded_result, Context};
        use crate::verify::{profile_bodies_differ, Placed, StoredBody};
        let body = |by: &str, id: &str, faces: usize| {
            json!({"id": format!("nest-{id}"), by: "f:ext",
                "topology": {"body": {"id": format!("h#s-{id}")},
                    "faces": (0..faces).map(|n| json!({"id": format!("f{n}")})).collect::<Vec<_>>()}})
        };
        let model =
            json!({"history_bodies": [body("consumed_by", "2", 6), body("produced_by", "3", 7)]});
        let ctx = Context::testing(&model);
        let feature = json!({"id": "f:ext", "source_properties": {
            "body_centers": "2:0,0,0;3:5,0,0;4:9,9,9", "body_centers_exact": "2,3,4"}});
        let stored = |center: f64| StoredBody {
            lengths: None,
            center: [center, 0.0, 0.0],
            exact: true,
            volume: None,
            volume_bound: 0.0,
            faces: None,
            merged: None,
            complete: false,
        };
        let mut centers = vec![stored(0.0), stored(5.0), stored(9.0)];
        attach_recorded_result(&feature, &ctx, &mut centers);
        // Slot 3 has a recorded result; slots 2 and 4 have none, keep their centers and
        // carry no measures.
        assert_eq!(centers.len(), 3);
        assert_eq!(centers[0].faces, None);
        assert_eq!(centers[1].faces, Some(7));
        assert_eq!(centers[2].faces, None);
        let replayed = |faces: u64| {
            [(0.0, 1), (5.0, faces), (9.0, 1)]
                .map(|(x, faces)| Placed {
                    lengths: None,
                    center: Some([x, 0.0, 0.0]),
                    size: Some(1.0),
                    volume: Some(1.0),
                    faces: Some(faces),
                    kernel_faces: None,
                })
                .to_vec()
        };
        assert_eq!(
            profile_bodies_differ(Some(&centers), Some(&replayed(7))),
            None
        );
        assert!(profile_bodies_differ(Some(&centers), Some(&replayed(8)))
            .is_some_and(|why| why.contains("face")));
        // The slot without a result body is still compared: a replay that lost it differs.
        assert!(profile_bodies_differ(Some(&centers), Some(&replayed(7)[1..])).is_some());
    }
}
