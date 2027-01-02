//! A format-neutral projection of CADIR v11 `design` history into the model-history rows
//! that Dutchman's history mappers read.
//!
//! A solid extrusion joining unread input targets creates a new body only when
//! its component has no earlier potentially body-producing feature or cached input body.
//! Otherwise projection names the unread join targets in its refusal.
//!
//! No native reader states a history only in `design` except Solid Edge. The mappers read the
//! `model` arenas (`features`, `sketches`, `sketch_entities`), so a document whose `model`
//! history is empty and whose `design` history is not gets those rows built here, once, right
//! after decoding.
//!
//! The projection copies only what `design` states. A field `design` leaves silent is left out
//! of the row, or written as the row's own `unresolved` state where the row requires the field,
//! so the mapper refuses it with its own reason. A feature of a kind not projected
//! yet, or one whose operands are not projected yet, becomes a `native` row: the mapper reports
//! it as an unmapped feature and the history stops there. Every projected row carries
//! `source_properties.projected_from = "design"`, and the report says the history came from the
//! design layer.
//!
//! A design of several scopes (one per product definition) or a scope that states each
//! feature's component projects every component's own history: each row names its owner in
//! `product_definition`, the component the design states or the definition of its scope, and a
//! sketch a component uses that another component builds is read from the design wherever it
//! is built. The rows of a component come after those of every component whose sketches it
//! uses. A design of one scope that states no component leaves the rows unowned, as the root's
//! history is.
//!
//! A datum feature (a plane, an axis or a point) is projected from what the design resolved, so
//! the mapper reads its placement and a later feature can use it. A dimension bound to a
//! parameter is projected as the value the design resolved the parameter to, and the row names
//! the parameter in source property `bound_parameter`; a parameter with no resolved value
//! declines the feature, naming the parameter.

mod body;
pub use body::fixed_motion;
mod coil;
pub(crate) mod configuration;
mod datum;
mod dress_up;
mod edge_names;
mod extent;
mod face_edges;
mod font;
pub(crate) mod foreign_picks;
mod helix;
pub mod hidden;
mod hole;
mod json;
mod known;
mod loft;
mod native_picks;
mod ops;
mod parameters;
mod pattern;
mod plane;
mod primitive;
pub mod profile_curves;
#[cfg(feature = "onshape")]
mod reference;
pub mod retention;
mod shape_binder;
mod sheet;
mod sketch;
mod sketch_text;
mod spatial;
mod spatial_pieces;
mod spatial_profiles;
pub mod states;
mod sweep;
pub(crate) mod timeline;

#[cfg(test)]
pub(crate) mod tests;

use std::collections::{BTreeMap, BTreeSet};

use cadmpeg_ir::CadIr;
use serde_json::{json, Value};

use crate::{Report, Severity};

use json::{kind, payload, text};

pub use parameters::Parameter;

/// The design parameters of every scope the design layer states completely, scope by scope.
pub fn parameters(ir: &CadIr) -> Vec<Parameter> {
    let Ok(view) = crate::ir_read::ReadView::new(ir) else {
        return Vec::new();
    };
    parameters_in(&view)
}

/// The parameters of every scope in `view`.
pub(crate) fn parameters_in(view: &crate::ir_read::ReadView) -> Vec<Parameter> {
    view.design()
        .rows("scopes")
        .iter()
        .filter_map(|scope| text(scope, "definition"))
        .flat_map(|definition| parameters_read(view, definition))
        .collect()
}

/// The design parameters of one scope, complete or none.
pub(crate) fn parameters_read(
    view: &crate::ir_read::ReadView,
    definition: &str,
) -> Vec<parameters::Parameter> {
    parameters::read(view, definition).rows
}

/// The ordered history of one scope, complete or none.
pub(crate) fn timeline_read(
    view: &crate::ir_read::ReadView,
    definition: &str,
) -> Vec<timeline::scoped::Timeline> {
    timeline::scoped::read(view, definition).rows
}

/// The product definition whose design scope owns each sketch, by sketch id: the scope whose
/// timeline holds the sketch's owning feature. A scope the design layer cannot order completely
/// owns none.
pub fn sketch_owners(ir: &CadIr) -> BTreeMap<String, String> {
    let mut owners = BTreeMap::new();
    let Ok(view) = crate::ir_read::ReadView::new(ir) else {
        return owners;
    };
    for scope in view.design().rows("scopes") {
        let Some(definition) = text(scope, "definition") else {
            continue;
        };
        let members: BTreeSet<String> = timeline_read(&view, definition)
            .into_iter()
            .flat_map(|timeline| timeline.members)
            .collect();
        for sketch in view.design().rows("sketches") {
            if let (Some(id), Some(owner)) = (text(sketch, "id"), text(sketch, "owner")) {
                if members.contains(owner) {
                    owners.insert(id.to_owned(), definition.to_owned());
                }
            }
        }
    }
    owners
}

/// One scope's history: its features in the order the source states them.
pub(crate) struct ScopeHistory {
    /// The product definition whose design the scope is.
    pub definition: String,
    pub members: Vec<String>,
    /// The members the source rolled back.
    pub rolled_back: BTreeSet<String>,
}

/// The history of every scope of `design`, scope by scope in the design's own order, or `None`
/// when the design states no history it can order.
pub(crate) fn histories(design: &cadmpeg_ir::document::Design) -> Option<Vec<ScopeHistory>> {
    let history = cadmpeg_ir::document::Design {
        scopes: design.scopes.clone(),
        containers: design.containers.clone(),
        configurations: design.configurations.clone(),
        ..Default::default()
    };
    let order = timeline::order(&serde_json::to_value(&history).ok()?).ok()?;
    Some(
        order
            .scopes
            .into_iter()
            .map(|scope| ScopeHistory {
                definition: scope.definition,
                members: scope.members,
                rolled_back: scope.rolled_back,
            })
            .collect(),
    )
}

/// The boolean a dimension states as a literal.
pub(crate) fn literal_bool(dimension: &Value) -> Option<bool> {
    json::literal(dimension).and_then(Value::as_bool)
}

/// The stable report subject of this projection.
const SUBJECT: &str = "design history";

/// The loss code of a history read from the design layer.
pub const CODE_PROJECTED: &str = "design-history/projected";
/// A target body that the source leaves unread, taken from a timeline that holds only one.
pub const CODE_INFERRED_TARGET: &str = "design-history/target-body-inferred";
/// Final body identities that could not be attached to timeline producers.
pub const CODE_UNBOUND_PARTS: &str = "design-history/parts-unbound";
/// The loss code of a feature the projection leaves to the mapper as an unmapped feature.
pub const CODE_FEATURE: &str = "design-history/feature-not-projected";
/// The loss code of a history the projection declines as a whole.
pub const CODE_DECLINED: &str = "design-history/not-projected";
/// The loss code of features the source rolled back.
pub const CODE_ROLLED_BACK: &str = "design-history/rolled-back";
/// The loss code of a sketch whose entities the design does not state as construction or not.
pub const CODE_CONSTRUCTION: &str = "design-history/construction-unstated";
/// A sketch entity defined by a form that states no solved curve has no row.
pub const CODE_NO_GEOMETRY: &str = "design-history/entity-without-geometry";

/// What the projection wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Projected {
    /// Rows written to `model.features`, synthesized sketch features included.
    pub features: usize,
    /// Rows written to `model.sketches`.
    pub sketches: usize,
    /// Features left as `native` rows.
    pub unprojected: usize,
}

/// Whether the design explicitly stores snapshots in an unordered group, with no recipe.
/// An absent or unreadable timeline alone is insufficient evidence.
pub fn without_design_history(ir: &CadIr) -> bool {
    // Only these two arenas: the stored states can hold far more than the rest of the design.
    let (Ok(containers), Ok(features)) = (
        serde_json::to_value(&ir.design.containers),
        serde_json::to_value(&ir.design.features),
    ) else {
        return false;
    };
    let design = Value::Object(
        [
            ("containers".to_owned(), containers),
            ("features".to_owned(), features),
        ]
        .into_iter()
        .collect(),
    );
    let containers: Vec<_> = json::rows(&design, "containers").collect();
    let [container] = containers.as_slice() else {
        return false;
    };
    // Sketch owners in a root group still describe editable sketch history. Only
    // snapshot features (or no features at all) identify a history-free design.
    let snapshot = ir.design.features.is_empty()
        || json::rows(&design, "features").any(|feature| {
            feature
                .pointer("/definition/operation/kind")
                .and_then(Value::as_str)
                == Some("stored")
        });
    snapshot
        && kind(container) == Some("unordered")
        && text(payload(container), "kind") == Some("group")
        && json::rows(&design, "features").all(|feature| {
            matches!(
                feature
                    .pointer("/definition/operation/kind")
                    .and_then(Value::as_str),
                Some("stored" | "sketch")
            )
        })
}

fn project_without_history(design: &Value, report: &mut Report) -> Option<(Value, Projected)> {
    let sketches = sketch::Sketches::new(design);
    let mut rows = Vec::new();
    let mut entities = Vec::new();
    for record in json::rows(design, "sketches") {
        let id = text(record, "id")?;
        let (row, built_entities, _) = match sketches.build(id) {
            Ok(built) => built,
            Err(reason) => {
                report.push(
                    Severity::Degraded,
                    SUBJECT,
                    format!("sketch not supported yet: {reason}"),
                );
                return None;
            }
        };
        rows.push(row);
        entities.extend(built_entities);
    }
    let written = Projected {
        features: 0,
        sketches: rows.len(),
        unprojected: 0,
    };
    let constraints = sketch::constraints(design, &rows);
    report.push(
        Severity::Info,
        SUBJECT,
        "this design was saved without design history; its bodies and sketches are carried across",
    );
    Some((
        json!({
            "features": [],
            "sketches": rows,
            "sketch_entities": entities,
            "sketch_constraints": constraints,
            "spatial_sketches": [],
            "spatial_sketch_entities": [],
            "spatial_sketch_constraints": [],
        }),
        written,
    ))
}

/// Zero-based source timeline ordinals for anonymous validation diagnostics.
pub(crate) fn validation_ordinals(ir: &CadIr) -> BTreeMap<String, usize> {
    serde_json::to_value(&ir.design)
        .ok()
        .and_then(|design| timeline::order(&design).ok())
        .map(|order| {
            order
                .members
                .into_iter()
                .enumerate()
                .map(|(n, id)| (id, n))
                .collect()
        })
        .unwrap_or_default()
}

/// Builds the model-history rows (`features`, `sketches`, `sketch_entities`) the history
/// mappers read from `ir.design`, as JSON rows of the document view. The document itself keeps
/// no such rows: the design layer is its only history.
///
/// Returns the rows and what they hold, or `None` when the design states no history; a history
/// it declines is named in the report.
///
/// A conversion projects the same document many times over: what one projection found is kept
/// for the next of the same contents.
pub fn project(ir: &CadIr, report: &mut Report) -> Option<(Value, Projected)> {
    known::projection(ir, report, project_anew)
}

fn project_anew(ir: &CadIr, report: &mut Report) -> Option<(Value, Projected)> {
    let mut design = serde_json::to_value(&ir.design).ok()?;
    sketch_text::project(&mut design, &sketch_text::Native::read(ir), report);
    project_design(ir, &design, report)
}

/// Project the serialized design through the same timeline and operation gates.
fn project_design(ir: &CadIr, design: &Value, report: &mut Report) -> Option<(Value, Projected)> {
    if without_design_history(ir) {
        return project_without_history(design, report);
    }
    if ir.design.features.is_empty() {
        return None;
    }
    let mut plan = match Plan::new(design) {
        Ok(plan) => plan,
        Err(reason) => {
            report.push_coded(
                Severity::Degraded,
                SUBJECT,
                CODE_DECLINED,
                format!(
                    "the history in the design layer is not projected yet: {reason}; kept the final geometry"
                ),
            );
            return None;
        }
    };
    #[cfg(feature = "onshape")]
    {
        plan.references = reference::references(ir, &plan.features);
    }
    plan.split_out = ir.fragment;
    plan.foreign_bodies = states::foreign_marks(ir);
    plan.saves_sheet = ir
        .geometry
        .bodies
        .iter()
        .any(|body| body.kind == cadmpeg_ir::topology::BodyKind::Sheet);
    if plan.order.scopes.len() == 1 && ops::one_component_builds(&plan) {
        plan.final_body_count = Some(
            ir.geometry
                .bodies
                .iter()
                .filter(|body| body.kind == cadmpeg_ir::topology::BodyKind::Solid)
                .count(),
        );
        plan.saved_general_count = ir
            .geometry
            .bodies
            .iter()
            .filter(|body| body.kind == cadmpeg_ir::topology::BodyKind::General)
            .count();
    }
    let outputs_index = states::StateIndex::new(ir);
    plan.datum_inputs = plan
        .order
        .members
        .iter()
        .filter(|id| {
            plan.features
                .get(*id)
                .and_then(|feature| feature.pointer("/definition/operation/value/link"))
                .is_some()
        })
        .filter(|id| outputs_index.has_current_input(id))
        .cloned()
        .collect();
    plan.recorded_extrudes = plan
        .order
        .members
        .iter()
        .filter(|id| {
            plan.features
                .get(*id)
                .and_then(|feature| feature.pointer("/definition/operation"))
                .and_then(kind)
                == Some("extrude")
        })
        .filter(|id| {
            // Equal bodies on both sides are evidence too: the step is left out by its name.
            outputs_index.recorded(id).is_some()
        })
        .cloned()
        .collect();
    // Fusion keeps a step whose target body it lost, and the step then changes nothing.
    plan.lost_targets = plan
        .order
        .members
        .iter()
        .filter(|id| {
            plan.features
                .get(*id)
                .and_then(|feature| feature.pointer("/definition/operation"))
                .is_some_and(names_no_target)
                && outputs_index.unchanged(id)
        })
        .cloned()
        .collect();
    for id in &plan.order.members {
        let extrude = plan.features.get(id);
        if let Some(heights) = extrude.and_then(|row| extent::new_heights(row, &outputs_index)) {
            plan.symmetric_heights.insert(id.clone(), heights);
        }
    }
    plan.effectless = plan
        .order
        .members
        .iter()
        .filter(|id| {
            plan.features
                .get(*id)
                .and_then(|feature| feature.pointer("/definition/operation"))
                .and_then(kind)
                == Some("native")
        })
        .filter(|id| {
            outputs_index
                .recorded(id)
                .is_some_and(|recorded| recorded.before.is_empty() && recorded.after.is_empty())
        })
        .cloned()
        .collect();
    plan.combine_inputs = plan
        .order
        .members
        .iter()
        .filter(|id| {
            plan.features
                .get(*id)
                .and_then(|feature| feature.pointer("/definition/operation"))
                .and_then(kind)
                == Some("combine")
        })
        .filter_map(|id| {
            let recorded = outputs_index.recorded(id)?;
            // A body without a face is a name with nothing under it.
            let changed = recorded.before.into_iter();
            let changed = changed.filter(|body| !body.records.faces.is_empty());
            let mut held = recorded.kept;
            held.extend(changed.map(|body| body.id));
            Some((id.clone(), held))
        })
        .collect();
    // A Delete Face whose picks name nothing can still be read from the states around it.
    plan.recorded_deletes = plan
        .order
        .members
        .iter()
        .filter(|id| {
            plan.features
                .get(*id)
                .and_then(|feature| feature.pointer("/definition/operation"))
                .and_then(kind)
                == Some("delete_faces")
        })
        .filter(|id| outputs_index.recorded(id).is_some())
        .cloned()
        .collect();
    plan.collect_join_proofs(&outputs_index);
    plan.collect_target_producers(&outputs_index);
    // The faces and edges a pick can only name in the state just before its feature.
    plan.input_topologies = plan
        .order
        .members
        .iter()
        // The states around a feature are its results too: read them while they are at hand.
        .inspect(|id| outputs_index.read_results(id))
        .filter(|id| plan.reads_input_topology(id))
        .filter_map(|id| {
            if plan
                .features
                .get(id)
                .and_then(|f| f.pointer("/definition/operation/kind"))
                .and_then(Value::as_str)
                .is_some_and(|kind| matches!(kind, "pattern" | "transform_bodies" | "extract"))
            {
                outputs_index.input_bodies(id)
            } else {
                let topology = outputs_index.input_topology(id)?;
                if let Some(operation) = plan
                    .features
                    .get(id)
                    .and_then(|feature| feature.pointer("/definition/operation"))
                    .filter(|operation| kind(operation) == Some("thread"))
                {
                    // A nearby base snapshot is not the thread's captured input
                    // face. Keep only states containing the selected identity.
                    let picks = operation.pointer("/value/face/picks/value")?.as_array()?;
                    let [pick] = picks.as_slice() else {
                        return None;
                    };
                    let resolved = pick.get("resolved")?.as_array()?;
                    let [face] = resolved.as_slice() else {
                        return None;
                    };
                    if kind(face) != Some("face")
                        || !topology
                            .get("faces")?
                            .as_array()?
                            .contains(face.get("value")?)
                    {
                        return None;
                    }
                }
                Some(topology)
            }
        })
        .collect();
    // Blends may pin their picks to a specific historical input position. Keep those
    // separate from the implicit input so a missing pin cannot use a nearby state.
    for id in &plan.order.members {
        let Some(operation) = plan
            .features
            .get(id)
            .and_then(|f| f.pointer("/definition/operation"))
        else {
            continue;
        };
        if !matches!(kind(operation), Some("fillet" | "chamfer")) {
            continue;
        }
        for key in ["sets", "groups"] {
            for group in payload(operation)
                .get(key)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .take(256)
            {
                let Some(at) = group
                    .pointer("/edges/at")
                    .filter(|at| kind(at) == Some("pinned"))
                else {
                    continue;
                };
                if let Some(topology) = outputs_index.pinned_input_topology(id, at) {
                    if !plan.input_topologies.contains(&topology) {
                        plan.input_topologies.push(topology);
                    }
                }
            }
        }
    }
    // Blends with neither a stored state of their scope nor one found elsewhere.
    plan.unevaluated_blends = plan
        .order
        .members
        .iter()
        .filter(|id| !outputs_index.has_evaluations(id))
        .filter(|id| {
            !plan
                .input_topologies
                .iter()
                .any(|state| text(state, "input_of") == Some(id.as_str()))
        })
        .cloned()
        .collect();
    // A blend whose edges are given by a rule does not always state whether it ran on past
    // them: the body stored right after the blend says which edges it took.
    plan.blend_results = plan
        .order
        .members
        .iter()
        .filter(|id| {
            plan.features
                .get(*id)
                .and_then(|feature| feature.pointer("/definition/operation"))
                .is_some_and(face_edges::by_rule)
        })
        .filter_map(|id| Some((id.clone(), outputs_index.result_edges(id)?)))
        .collect();
    let mut out = Rows::default();
    plan.result_topologies = plan.order.members.iter().filter_map(|id| {
        // An explicit tool result names this feature's result independently of the
        // model checkpoint, which may contain unrelated or later sampled bodies.
        let mut bodies = outputs_index.identity_results(id);
        if bodies.is_empty() { bodies = outputs_index.made_by(id).into_iter().map(|body| body.id).collect(); }
        if bodies.is_empty() { return None; }
        Some(json!({"id":format!("design-result:{id}"),"output_of":id,
            "members":bodies.iter().map(|body| json!({"kind":"body","id":body})).collect::<Vec<_>>()}))
    }).collect();
    // The readers below take no stored state, which can outweigh the rest of the design.
    let mut design = match design.as_object() {
        Some(arenas) => Value::Object(
            arenas
                .iter()
                .filter(|(arena, _)| *arena != "evaluations")
                .map(|(arena, rows)| (arena.clone(), rows.clone()))
                .collect(),
        ),
        None => design.clone(),
    };
    // Attached sketches may pick a linked plane rather than carry a second
    // copy of its solved frame. Give the sketch reader the same proven plane.
    if let Some(features) = design.get_mut("features").and_then(Value::as_array_mut) {
        for feature in features {
            if feature
                .pointer("/definition/operation/value/link")
                .is_none()
            {
                continue;
            }
            let Ok(projected) = datum::project_in(feature, &plan) else {
                continue;
            };
            if projected.get("kind").and_then(Value::as_str) != Some("datum_plane") {
                continue;
            }
            if let (Some(frame), Some(construction)) = (
                projected.pointer("/value/frame"),
                feature
                    .pointer_mut("/definition/operation/value/element/value")
                    .and_then(Value::as_object_mut),
            ) {
                construction.insert(
                    "resolved".into(),
                    json!({"origin":frame.get("origin"),
                    "normal":frame.get("normal"),"x_axis":frame.get("u_axis")}),
                );
            }
        }
    }
    let sketches = sketch::Sketches::new(&design);
    let binder = parameters::Binder::new(&design);
    // Both lists are read once, so the check below stays linear in the feature count.
    let referenced = referenced_by_others(&plan.features);
    let sketch_owners: BTreeSet<&str> = json::rows(&plan.design, "sketches")
        .filter_map(|sketch| text(sketch, "owner"))
        .collect();
    for id in &plan.order.members {
        let geometry_free = plan.features.get(id).is_some_and(|feature| {
            feature
                .pointer("/definition/operation/kind")
                .and_then(Value::as_str)
                == Some("native")
                && feature
                    .pointer("/definition/operation/value/kind")
                    .and_then(Value::as_str)
                    .is_some_and(|kind| {
                        // Specific native handlers in ops::project keep the first chance,
                        // including handlers that explain why replay must stop.
                        kind.starts_with("sldprt:")
                            && !matches!(
                                kind.rsplit(':').next(),
                                Some(
                                    "tree_node"
                                        | "mirror_shape"
                                        | "JointOrigin"
                                        | "As-built"
                                        | "As-built Joint"
                                )
                            )
                    })
                && unsupported_envelope(feature).is_none()
                && !plan.order.refusals.contains_key(id)
                && plan.owned.get(id).is_none_or(Vec::is_empty)
                && !referenced.contains(id.as_str())
                && !sketch_owners.contains(id.as_str())
                && outputs_index.unchanged(id)
        });
        if geometry_free {
            report.push_coded(
                Severity::Info,
                plan.features.get(id).and_then(|feature| text(feature, "name")).unwrap_or(id),
                "design-history/no-solid-geometry",
                "the feature was left out because it makes no solid geometry; its complete stored states before and after are equal",
            );
            continue;
        }
        plan.feature(id, &sketches, &binder, &mut out, report);
    }
    // Sketches outside the timeline remain reference geometry. Their owning
    // feature supplies identity, not an invented position in editable history.
    for record in json::rows(&design, "sketches") {
        let Some(id) = text(record, "id") else {
            continue;
        };
        if out.sketches.iter().any(|row| text(row, "id") == Some(id)) {
            continue;
        }
        if plan.sketch_features.contains_key(id) {
            continue;
        }
        match sketches.build(id) {
            Ok((row, entities, _)) => {
                out.sketches.push(row);
                out.entities.extend(entities);
            }
            Err(reason) => report.push(
                Severity::Degraded,
                text(record, "name").unwrap_or(id),
                format!("reference sketch not supported yet: {reason}"),
            ),
        }
    }
    // 3D sketches no timeline row binds stay reference geometry the same way: a later feature
    // may name their curves, and an owner whose own sketch has no stated plane still leaves them.
    for record in json::rows(&design, "spatial_sketches") {
        let Some(id) = text(record, "id") else {
            continue;
        };
        if out
            .spatial_sketches
            .iter()
            .any(|row| text(row, "id") == Some(id))
        {
            continue;
        }
        match spatial::project(&design, id) {
            Ok((mut row, entities, constraints)) => {
                if let Some(fields) = row.as_object_mut() {
                    fields.remove("construction_notes");
                    if let Some(loss) = fields
                        .remove("constraint_loss")
                        .and_then(|v| v.as_str().map(str::to_owned))
                    {
                        report.push(Severity::Degraded, text(record, "name").unwrap_or(id), loss);
                    }
                    if let Some(profiles) = plan.spatial_profiles.sketches.get(id) {
                        fields.insert("profiles".into(), json!(profiles));
                    }
                }
                out.spatial_sketches.push(row);
                out.spatial_entities.extend(entities);
                out.spatial_constraints.extend(constraints);
            }
            Err(reason) => report.push(
                Severity::Info,
                text(record, "name").unwrap_or(id),
                format!("reference 3D sketch not supported yet: {reason}"),
            ),
        }
    }
    // Output identity is optional: never use it to select timeline members.
    let historical_bodies: BTreeSet<&str> = plan
        .input_topologies
        .iter()
        .filter_map(|state| state.get("bodies").and_then(Value::as_array))
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let final_bodies: BTreeSet<&str> = ir
        .geometry
        .bodies
        .iter()
        .map(|body| body.id.as_str())
        .collect();
    let mut bound = BTreeSet::new();
    for row in &mut out.features {
        if let Some(id) = row.get("id").and_then(Value::as_str) {
            // Stored geometry names the bodies it holds in its own operation.
            let held = plan
                .features
                .get(id)
                .and_then(|f| f.pointer("/definition/operation"))
                .filter(|op| {
                    op.get("kind").and_then(Value::as_str) == Some("stored")
                        && op.get("value").is_some_and(ops::is_imported_solid)
                })
                .and_then(|op| op.pointer("/value/bodies"))
                .and_then(Value::as_array)
                .map(|bodies| {
                    bodies
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                });
            let named = held.is_none();
            let mut outputs = held.unwrap_or_else(|| outputs_index.final_outputs(id));
            if named && outputs.is_empty() {
                outputs = outputs_index.named_outputs(id);
                if plan
                    .features
                    .get(id)
                    .and_then(|f| f.pointer("/definition/operation/kind"))
                    .and_then(Value::as_str)
                    != Some("transform_bodies")
                {
                    let sketch = row
                        .pointer("/definition/value/kind")
                        .and_then(Value::as_str)
                        == Some("sketch");
                    let produced: BTreeSet<String> = outputs_index
                        .made_by(id)
                        .into_iter()
                        .map(|body| body.id)
                        .collect();
                    outputs.retain(|id| {
                        final_bodies.contains(id.as_str())
                            || produced.contains(id)
                            || (sketch && historical_bodies.contains(id.as_str()))
                    });
                }
            }
            if !outputs.is_empty() {
                bound.extend(outputs.iter().cloned());
                row["outputs"] = json!(outputs);
            }
        }
    }
    let unbound = ir
        .geometry
        .bodies
        .iter()
        .filter(|body| !bound.contains(body.id.as_str()))
        .count();
    if unbound > 0 && !out.features.is_empty() {
        report.push_coded(
            Severity::Degraded,
            SUBJECT,
            CODE_UNBOUND_PARTS,
            format!("{unbound} final bodies could not be bound to their producing features; timeline rows are kept, but part identities and colors are not bound to those rows"),
        );
    }
    out.finish(report, &plan)
}

/// The property of an extrude whose picked boundary closed only over the rounding of its pieces:
/// a reading for the stored bodies to confirm.
pub const PROFILE_OVER_ROUNDING: &str = "profile_over_rounding";

/// The property of an extrude whose profile the source states as sketch regions and faces of a
/// body, read by its regions alone: right only where the faces lie inside them, which the stored
/// bodies have to confirm.
pub const PROFILE_BESIDE_FACES: &str = "profile_beside_faces";

/// The history the design states, ahead of any row.
struct Plan {
    design: Value,
    references: BTreeMap<String, Result<String, String>>,
    spatial_profiles: spatial_profiles::Profiles,
    input_topologies: Vec<Value>,
    proven_joins: BTreeMap<String, String>,
    /// The bodies each feature made, for the features a Boolean or hole target names.
    target_producers: BTreeMap<String, Vec<String>>,
    datum_inputs: BTreeSet<String>,
    /// The extrudes whose stored states show what they changed.
    recorded_extrudes: BTreeSet<String>,
    /// Those of them whose picked boundary closed only over the rounding of its pieces.
    over_rounding: std::cell::RefCell<BTreeSet<String>>,
    beside_faces: std::cell::RefCell<BTreeSet<String>>,
    /// The operations the source only names whose stored states before and after are equal.
    effectless: BTreeSet<String>,
    /// Steps whose target body the file no longer names, with equal states before and after.
    lost_targets: BTreeSet<String>,
    /// The bodies of the state stored before each combine whose result is stored too.
    combine_inputs: BTreeMap<String, BTreeSet<String>>,
    /// How far the new flat faces of each symmetric extrude from a face lie from that face, where
    /// the source leaves open whether its amount is the whole of the two sides or each of them.
    symmetric_heights: BTreeMap<String, Vec<f64>>,
    /// The bodies other components make, where the design is a part cut out of a larger one.
    foreign_bodies: BTreeSet<String>,
    /// Delete Faces whose states before and after are stored.
    recorded_deletes: BTreeSet<String>,
    unevaluated_blends: BTreeSet<String>,
    /// The edges of the state stored just after each blend, by feature id: the edges the blend
    /// did not take prove whether it ran on past the edges its selection names.
    blend_results: BTreeMap<String, Value>,
    /// How many solids the source saves, where one component builds them all.
    final_body_count: Option<usize>,
    /// How many bodies the source saves that are not proven to be a solid or a sheet, where
    /// `final_body_count` is stated.
    saved_general_count: usize,
    /// The design is a part cut out of a larger one, whose other components it does not hold.
    split_out: bool,
    /// The source saves a sheet body.
    saves_sheet: bool,
    result_topologies: Vec<Value>,
    order: timeline::Order,
    /// Design feature records by id.
    features: BTreeMap<String, Value>,
    /// The id of the feature row that carries each sketch, by sketch id.
    sketch_features: BTreeMap<String, String>,
    /// The sketches each timeline feature owns and no timeline feature carries, by owner id.
    owned: BTreeMap<String, Vec<String>>,
    /// Timeline position of each feature, for input-state selection checks.
    positions: BTreeMap<String, usize>,
    /// The product definition that owns each timeline feature: the component the design states,
    /// else the definition of the scope whose timeline holds it when the design states several
    /// scopes. A feature of a design of one scope that states no component has none, as the
    /// root's history has none.
    owners: BTreeMap<String, Option<String>>,
}

impl Plan {
    fn collect_join_proofs(&mut self, index: &states::StateIndex<'_>) {
        self.proven_joins = self
            .order
            .members
            .iter()
            .filter(|id| {
                self.features
                    .get(*id)
                    .and_then(|feature| feature.pointer("/definition/operation/value/output"))
                    .is_some_and(ops::reads_join_proof)
            })
            .filter_map(|id| index.unique_join(id).map(|body| (id.clone(), body)))
            .collect();
    }

    /// Reads the stored result of every feature that a Boolean or hole target names.
    fn collect_target_producers(&mut self, index: &states::StateIndex<'_>) {
        let named: BTreeSet<&str> = self
            .features
            .values()
            .flat_map(|feature| {
                [
                    "/definition/operation/value/output/boolean/targets/picks/value",
                    "/definition/operation/value/targets/picks/value",
                ]
                .into_iter()
                .filter_map(|path| feature.pointer(path)?.as_array())
            })
            .flatten()
            .filter_map(body::named_feature)
            .collect();
        self.target_producers = named
            .into_iter()
            .filter_map(|id| Some((id.to_owned(), index.new_bodies(id)?)))
            .collect();
    }

    fn new(design: &Value) -> Result<Self, String> {
        let mut order = timeline::order(design)?;
        let features: BTreeMap<String, Value> = json::rows(design, "features")
            .filter_map(|feature| Some((text(feature, "id")?.to_owned(), feature.clone())))
            .collect();
        for id in &order.members {
            if !features.contains_key(id) {
                return Err(format!(
                    "the timeline names a feature that is not stated ({id})"
                ));
            }
        }
        // Linked documents carry their own scopes for companion conversion. Their
        // features must not also run in the host before the Insert Design.
        let linked: BTreeSet<&str> = features
            .values()
            .filter_map(|feature| {
                let origin = feature.pointer("/definition/operation/value/origin")?;
                (text(origin, "kind") == Some("linked"))
                    .then(|| {
                        origin
                            .pointer("/document/definition")
                            .and_then(Value::as_str)
                    })
                    .flatten()
            })
            .collect();
        let source_members: BTreeSet<String> = order
            .scopes
            .iter()
            .filter(|scope| linked.contains(scope.definition.as_str()))
            .flat_map(|scope| scope.members.iter().cloned())
            .collect();
        order
            .scopes
            .retain(|scope| !linked.contains(scope.definition.as_str()));
        order.members.retain(|id| !source_members.contains(id));
        sort_scopes(design, &features, &mut order)?;
        let several = order.scopes.len() > 1;
        let mut owners = BTreeMap::new();
        for scope in &order.scopes {
            for id in &scope.members {
                let component = features
                    .get(id)
                    .and_then(|feature| text(feature, "component"))
                    .map(str::to_owned);
                owners.insert(
                    id.clone(),
                    component.or_else(|| several.then(|| scope.definition.clone())),
                );
            }
        }
        let in_timeline: BTreeSet<&str> = order.members.iter().map(String::as_str).collect();
        let mut sketch_features = BTreeMap::new();
        for id in &order.members {
            if let Some(sketch) = features.get(id).and_then(sketch_of) {
                sketch_features.insert(sketch.to_owned(), id.clone());
            }
        }
        let mut owned: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut sketches: Vec<(&str, &str)> = json::rows(design, "sketches")
            .filter_map(|sketch| Some((text(sketch, "id")?, text(sketch, "owner")?)))
            .collect();
        sketches.sort_unstable();
        for (sketch, owner) in sketches {
            if sketch_features.contains_key(sketch) || !in_timeline.contains(owner) {
                continue;
            }
            // A stored body is a snapshot, not a recipe using its owned sketch.
            // Keep that sketch for reference without inventing a timeline row.
            if features
                .get(owner)
                .and_then(|feature| feature.pointer("/definition/operation/kind"))
                .and_then(Value::as_str)
                == Some("stored")
            {
                continue;
            }
            sketch_features.insert(sketch.to_owned(), synthetic(owner, sketch));
            owned
                .entry(owner.to_owned())
                .or_default()
                .push(sketch.to_owned());
        }
        let positions = order
            .members
            .iter()
            .enumerate()
            .map(|(position, id)| (id.clone(), position))
            .collect();
        Ok(Self {
            design: design.clone(),
            spatial_profiles: spatial_profiles::Profiles::new(design),
            input_topologies: Vec::new(),
            proven_joins: BTreeMap::new(),
            target_producers: BTreeMap::new(),
            recorded_extrudes: BTreeSet::new(),
            over_rounding: Default::default(),
            beside_faces: Default::default(),
            effectless: BTreeSet::new(),
            lost_targets: BTreeSet::new(),
            combine_inputs: BTreeMap::new(),
            symmetric_heights: BTreeMap::new(),
            foreign_bodies: BTreeSet::new(),
            recorded_deletes: BTreeSet::new(),
            datum_inputs: BTreeSet::new(),
            unevaluated_blends: BTreeSet::new(),
            blend_results: BTreeMap::new(),
            final_body_count: None,
            saved_general_count: 0,
            split_out: false,
            saves_sheet: false,
            references: BTreeMap::new(),
            result_topologies: Vec::new(),
            positions,
            order,
            features,
            sketch_features,
            owned,
            owners,
        })
    }

    /// The feature the consumer's single stored input state follows, when it states one.
    fn input_after(&self, id: &str) -> Option<&str> {
        let mut states = self
            .input_topologies
            .iter()
            .filter(|s| text(s, "input_of") == Some(id) && s.get("selection_at").is_none());
        let first = states.next()?;
        if states.next().is_some() {
            return None;
        }
        json::state_input_after(first)
    }

    /// Whether the feature's operation can pick faces or edges of its input state.
    fn reads_input_topology(&self, id: &str) -> bool {
        self.features
            .get(id)
            .and_then(|feature| feature.pointer("/definition/operation"))
            .is_some_and(|operation| {
                matches!(
                    kind(operation),
                    Some(
                        "datum"
                            | "extrude"
                            | "sweep"
                            | "helical_sweep"
                            | "loft"
                            | "revolve"
                            | "hole"
                            | "thread"
                            | "fillet"
                            | "chamfer"
                            | "shell"
                            | "draft"
                            | "offset"
                            | "sheet_metal"
                            | "move_faces"
                            | "delete_faces"
                            | "replace_faces"
                            | "delete_bodies"
                            | "split"
                            | "pattern"
                            | "transform_bodies"
                            | "extract"
                    )
                )
            })
    }

    /// Skip only an unnamed Fusion placeholder with no recipe, stored result or consumer.
    fn skippable_opaque(&self, feature: &Value, operation: &Value, id: &str) -> bool {
        let own_kind = text(payload(operation), "kind");
        kind(operation) == Some("native")
            && own_kind.is_some_and(|kind| kind.starts_with("f3d:"))
            && text(feature, "name").is_none_or(str::is_empty)
            && payload(operation).as_object().is_some_and(|fields| {
                fields.keys().all(|key| {
                    matches!(key.as_str(), "kind" | "native_options" | "source_settings")
                })
            })
            && ["native_options", "source_settings"].iter().all(|key| {
                payload(operation)
                    .get(key)
                    .is_none_or(|v| v.as_object().is_some_and(serde_json::Map::is_empty))
            })
            && self.owned.get(id).is_none_or(Vec::is_empty)
            && (self.effectless.contains(id)
                || !json::rows(&self.design, "evaluations").any(|evaluation| {
                    contains_reference(evaluation.get("of").unwrap_or(&Value::Null), id)
                }))
            && !self.features.iter().any(|(other, feature)| {
                self.positions.get(other) > self.positions.get(id) && input_references(feature, id)
            })
    }

    /// Writes the rows of one timeline feature: the sketches it owns, then itself.
    fn feature(
        &self,
        id: &str,
        sketches: &sketch::Sketches<'_>,
        binder: &parameters::Binder<'_>,
        out: &mut Rows,
        report: &mut Report,
    ) {
        let Some(feature) = self.features.get(id) else {
            return;
        };
        let name = text(feature, "name").unwrap_or(id).to_owned();
        let state = suppressed(feature);
        let rolled_back = self.order.rolled_back.contains(id);
        let owner_state = state.as_ref().ok().copied().flatten().unwrap_or(false);
        for sketch in self.owned.get(id).into_iter().flatten() {
            let row_id = self
                .sketch_features
                .get(sketch)
                .cloned()
                .unwrap_or_default();
            let label = sketches.name(sketch).unwrap_or(&name).to_owned();
            report_without_geometry(sketches, sketch, &label, report);
            let built = sketches.build(sketch).map(|(row, entities, unstated)| {
                (sketch_operation(sketch), row, entities, unstated)
            });
            out.sketch_feature(
                Header {
                    id: row_id,
                    name: label,
                    suppressed: Some(owner_state),
                    rolled_back,
                    native_ref: None,
                    bound: Vec::new(),
                    owner: self.owners.get(id).cloned().flatten(),
                },
                built,
                report,
            );
        }
        let operation = feature
            .pointer("/definition/operation")
            .unwrap_or(&Value::Null);
        let (suppressed, refusal) = match (&state, unsupported_envelope(feature)) {
            (Err(reason), _) => (None, Some(reason.clone())),
            (Ok(state), refusal) => (*state, self.order.refusals.get(id).cloned().or(refusal)),
        };
        let mut header = Header {
            id: id.to_owned(),
            name,
            suppressed,
            rolled_back,
            native_ref: text(feature, "native_ref").map(str::to_owned),
            bound: Vec::new(),
            owner: self.owners.get(id).cloned().flatten(),
        };
        // Assembly features do not change the part's body state. Their outcomes come
        // from the assembly mapper, including refusals, rather than stopping this history.
        if matches!(kind(operation), Some("joint" | "rigid_group")) {
            let mut row = out.row(&header);
            set_operation(
                &mut row,
                json!({"kind": "assembly_joint", "value": {"joint": id}}),
            );
            out.features.push(row);
            return;
        }
        // Fusion's component marker owns no body geometry. Keep the same assembly
        // row as the legacy Fusion history so SolidCraft reports it as NotNeeded.
        // Position is only a captured snapshot, and a motion link the decoder leaves native
        // couples joint motions: final poses and joints live in the assembly arena.
        if kind(operation) == Some("native") {
            match text(payload(operation), "kind") {
                Some("f3d:NewComponent") => {
                    let mut row = out.row(&header);
                    set_operation(&mut row, json!({"kind": "insert_component", "value": {}}));
                    out.features.push(row);
                    return;
                }
                Some("f3d:Position" | "f3d:MotionLink") => return,
                _ => {}
            }
        }
        if refusal.is_none() && self.skippable_opaque(feature, operation, id) {
            let mut row = out.row(&header);
            if let Some(properties) = row
                .get_mut("source_properties")
                .and_then(Value::as_object_mut)
            {
                properties.insert("skipped_opaque_fusion".into(), json!("true"));
            }
            set_operation(&mut row, native_operation("unidentified Fusion operation"));
            out.features.push(row);
            return;
        }
        if kind(operation) == Some("spatial_sketch") {
            let built = refusal.map_or_else(
                || {
                    payload(operation)
                        .as_str()
                        .ok_or_else(|| "the 3D sketch it binds is not resolved".to_owned())
                        .and_then(|id| spatial::project(&self.design, id))
                },
                Err,
            );
            match built {
                Ok((mut sketch, entities, constraints)) => {
                    if let Some(notes) = sketch
                        .as_object_mut()
                        .and_then(|s| s.remove("construction_notes"))
                        .and_then(|v| v.as_array().cloned())
                    {
                        for note in notes.iter().filter_map(Value::as_str) {
                            report.push(Severity::Info, &header.name, note);
                        }
                    }
                    if let Some(loss) = sketch
                        .as_object_mut()
                        .and_then(|s| s.remove("constraint_loss"))
                        .and_then(|v| v.as_str().map(str::to_owned))
                    {
                        report.push(Severity::Degraded, &header.name, loss);
                    }
                    if let Some(profiles) = payload(operation)
                        .as_str()
                        .and_then(|id| self.spatial_profiles.sketches.get(id))
                    {
                        if let Some(fields) = sketch.as_object_mut() {
                            fields.insert("profiles".into(), json!(profiles));
                        }
                    }
                    let mut row = out.row(&header);
                    if sketch.get("construction_stated").and_then(Value::as_bool) == Some(false) {
                        if let Some(properties) = row
                            .get_mut("source_properties")
                            .and_then(Value::as_object_mut)
                        {
                            properties.insert("construction_stated".into(), json!("false"));
                        }
                        report.push_coded(
                            Severity::Info,
                            text(&sketch, "name").or_else(|| text(&sketch, "id")).unwrap_or(&header.name),
                            CODE_CONSTRUCTION,
                            "the source did not state which sketch entities are construction geometry; they were read as profile geometry",
                        );
                    }
                    set_operation(
                        &mut row,
                        json!({"kind":"spatial_sketch","value":{"sketch":payload(operation)}}),
                    );
                    out.features.push(row);
                    out.spatial_sketches.push(sketch);
                    out.spatial_entities.extend(entities);
                    out.spatial_constraints.extend(constraints);
                }
                Err(reason) => out.operation_feature(header, operation, Err(reason), report),
            }
            return;
        }
        if let Some(sketch) = sketch_of(feature) {
            let built = match refusal {
                Some(reason) => Err(reason),
                None => {
                    report_without_geometry(sketches, sketch, &header.name, report);
                    sketches.build(sketch).map(|(row, entities, unstated)| {
                        (sketch_operation(sketch), row, entities, unstated)
                    })
                }
            };
            out.sketch_feature(header, built, report);
            // The solved frame does not replace its construction provenance:
            // binders picked by the sketch are still used helpers.
            if let Some(plane) = json::rows(&self.design, "sketches")
                .find(|row| text(row, "id") == Some(sketch))
                .and_then(|row| row.get("plane"))
            {
                let mut references = Vec::new();
                crate::assembly::strings(plane, &mut references);
                let dependencies: Vec<String> = references
                    .into_iter()
                    .filter(|reference| *reference != id && self.features.contains_key(*reference))
                    .map(str::to_owned)
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
                if let Some(row) = out.features.last_mut() {
                    set_dependencies(row, &dependencies);
                }
            }
            return;
        }
        // Keep construction dependencies even when a datum cannot be projected:
        // a refused consumer must not make its picked helpers look unused.
        let datum_dependencies: Vec<String> = if kind(operation) == Some("datum") {
            let mut references = Vec::new();
            crate::assembly::strings(operation, &mut references);
            references
                .into_iter()
                .filter(|reference| *reference != id && self.features.contains_key(*reference))
                .map(str::to_owned)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect()
        } else {
            Vec::new()
        };
        let (normalized, ignored) = ops::without_no_effect_options(operation);
        // A piece of a sphere or torus is a revolve, so its section is a sketch of its own.
        let piece = if refusal.is_none() && kind(operation) == Some("primitive") {
            let label = format!("{} profile", header.name);
            primitive::piece(
                payload(&normalized),
                id,
                self,
                &format!("{id}/profile"),
                &label,
                binder,
            )
            .map(|piece| piece.map(|piece| (label, piece)))
        } else {
            Ok(None)
        };
        let built = match (refusal, piece) {
            (Some(reason), _) | (None, Err(reason)) => Err(reason),
            (None, Ok(Some((label, piece)))) => {
                let mut dependencies = vec![synthetic(id, "profile")];
                if let Some(placement) = payload(operation).get("placement") {
                    dependencies.extend(ops::datum_references(placement, &self.features));
                }
                out.sketch_feature(
                    Header {
                        id: synthetic(id, "profile"),
                        name: label,
                        suppressed: header.suppressed,
                        rolled_back,
                        native_ref: None,
                        bound: piece.bound,
                        owner: header.owner.clone(),
                    },
                    Ok((
                        sketch_operation(&format!("{id}/profile")),
                        piece.sketch,
                        piece.entities,
                        false,
                    )),
                    report,
                );
                Ok((piece.revolve, dependencies))
            }
            (None, Ok(None)) if kind(operation) == Some("datum") => {
                datum::project_in(feature, self)
                    .map(|projected| (projected, datum_dependencies.clone()))
            }
            (None, Ok(None)) if self.references.contains_key(id) => self
                .references
                .get(id)
                .ok_or_else(|| "the linked design is missing".to_owned())
                .and_then(|value| {
                    value
                        .as_ref()
                        .map(|_| (json!({"kind":"stored_geometry","value":{}}), Vec::new()))
                        .map_err(Clone::clone)
                }),
            (None, Ok(None)) => ops::project(&normalized, id, self, sketches, binder),
        };
        // The parameters a projected row's dimensions bound are named on it, so the source's
        // names survive beside the resolved values.
        let bound = binder.take();
        if built.is_ok() {
            header.bound = bound;
            if kind(operation) == Some("hole") && hole::takes_timeline_body(operation, id, self) {
                report.push_coded(
                    Severity::Info,
                    &header.name,
                    CODE_INFERRED_TARGET,
                    "its target body is not stated in the file; Dutchman used the only body that exists at this point in the history",
                );
            }
            for option in ignored {
                report.push_coded(
                    Severity::Info,
                    &header.name,
                    "design-history/option-ignored",
                    format!("ignored {option}: it has no effect on geometry"),
                );
            }
        }
        let linked = built
            .is_ok()
            .then(|| self.references.get(id))
            .flatten()
            .and_then(|value| value.as_ref().ok());
        if built.is_err() && self.lost_targets.contains(id) {
            out.lost_target(&header, operation, report);
            return;
        }
        out.operation_feature(header, operation, built, report);
        if let (Some(reference), Some(properties)) = (
            linked,
            out.features
                .last_mut()
                .and_then(|row| row.get_mut("source_properties"))
                .and_then(Value::as_object_mut),
        ) {
            properties.insert("design_reference".into(), json!(reference));
        }
        if kind(operation) == Some("datum") {
            if let Some(row) = out.features.last_mut() {
                set_dependencies(row, &datum_dependencies);
            }
        }
        if let Some(properties) = out
            .features
            .last_mut()
            .and_then(|row| row.get_mut("source_properties"))
            .and_then(Value::as_object_mut)
        {
            // Its bodies have to show at once whether the region is the one the step used.
            if self.over_rounding.borrow().contains(id) {
                properties.insert(PROFILE_OVER_ROUNDING.to_owned(), json!("true"));
            }
            if self.beside_faces.borrow().contains(id) {
                properties.insert(PROFILE_BESIDE_FACES.to_owned(), json!("true"));
            }
            for key in [
                "historical_face_sketch",
                "historical_face_profiles",
                "affected_bodies",
                "tangent_propagation",
            ] {
                if let Some(text) = operation
                    .pointer(&format!(
                        "/value/source_settings/dutchman:{key}/value/value"
                    ))
                    .and_then(Value::as_str)
                {
                    properties.insert(key.to_owned(), json!(text));
                }
            }
        }
    }
}

/// Orders the scopes so that a scope comes after every scope that builds a sketch one of its
/// features uses (designing in the context of an assembly), keeping the design's own order
/// otherwise, and rewrites the flat order to match. Scopes that use each other's sketches have
/// no order, and the history is declined.
fn sort_scopes(
    design: &Value,
    features: &BTreeMap<String, Value>,
    order: &mut timeline::Order,
) -> Result<(), String> {
    if order.scopes.len() < 2 {
        return Ok(());
    }
    // The scope that builds each sketch: the one whose timeline holds the sketch's feature, or
    // its owner.
    let mut builder: BTreeMap<&str, usize> = BTreeMap::new();
    let mut scope_of: BTreeMap<&str, usize> = BTreeMap::new();
    for (index, scope) in order.scopes.iter().enumerate() {
        for id in &scope.members {
            scope_of.insert(id, index);
            if let Some(sketch) = features.get(id).and_then(sketch_of) {
                builder.insert(sketch, index);
            }
        }
    }
    for sketch in json::rows(design, "sketches") {
        if let (Some(id), Some(owner)) = (text(sketch, "id"), text(sketch, "owner")) {
            if let Some(index) = scope_of.get(owner) {
                builder.entry(id).or_insert(*index);
            }
        }
    }
    let mut needs: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); order.scopes.len()];
    for (index, scope) in order.scopes.iter().enumerate() {
        for id in &scope.members {
            let Some(feature) = features.get(id) else {
                continue;
            };
            let mut refs = Vec::new();
            crate::assembly::strings(feature.get("definition").unwrap_or(&Value::Null), &mut refs);
            if let Some(need) = needs.get_mut(index) {
                need.extend(
                    refs.into_iter()
                        .filter_map(|id| builder.get(id).copied())
                        .filter(|there| *there != index),
                );
            }
        }
    }
    let mut done: BTreeSet<usize> = BTreeSet::new();
    let mut sorted = Vec::new();
    while sorted.len() < order.scopes.len() {
        let next = (0..order.scopes.len())
            .find(|index| {
                !done.contains(index) && needs.get(*index).is_some_and(|need| need.is_subset(&done))
            })
            .ok_or("the components' histories use each other's sketches, so they have no order")?;
        done.insert(next);
        sorted.push(next);
    }
    let mut scopes: Vec<Option<timeline::ScopeOrder>> = std::mem::take(&mut order.scopes)
        .into_iter()
        .map(Some)
        .collect();
    order.scopes = sorted
        .into_iter()
        .filter_map(|index| scopes.get_mut(index).and_then(Option::take))
        .collect();
    order.members = order
        .scopes
        .iter()
        .flat_map(|scope| scope.members.iter().cloned())
        .collect();
    Ok(())
}

/// Says which entities of a sketch the design defines without a curve: they carry no
/// geometry, so the sketch has no row for them (not needed, rather than lost).
fn report_without_geometry(
    sketches: &sketch::Sketches<'_>,
    sketch: &str,
    subject: &str,
    report: &mut Report,
) {
    let unsolved = sketch::unsolved_entities(sketches, sketch);
    if unsolved.is_empty() {
        return;
    }
    report.push_coded(
        Severity::Info,
        subject.to_owned(),
        CODE_NO_GEOMETRY,
        format!(
            "the sketch entities {} are defined by a form that states no curve, so they carry no geometry and have no row",
            unsolved.join(", ")
        ),
    );
}

fn sketch_operation(sketch: &str) -> Value {
    json!({"kind": "sketch", "value": {"sketch": {"kind": "planar", "sketch": sketch}}})
}

/// The sketch a feature of the `sketch` operation names.
fn sketch_of(feature: &Value) -> Option<&str> {
    let operation = feature.pointer("/definition/operation")?;
    (kind(operation) == Some("sketch")).then(|| payload(operation).as_str())?
}

/// The id of the feature row that carries a sketch no timeline feature carries: its owner's id
/// and the sketch's key, so the same document gives the same ids on every decode.
pub(crate) fn synthetic(owner: &str, sketch: &str) -> String {
    let key = sketch.split_once('#').map_or(sketch, |(_, key)| key);
    format!("{owner}/sketch/{key}")
}

/// Whether the bodies an operation works on are picks the file states no body for.
fn names_no_target(operation: &Value) -> bool {
    operation
        .pointer("/value/output/boolean/targets/picks/value")
        .and_then(Value::as_array)
        .is_some_and(|picks| {
            !picks.is_empty()
                && picks.iter().all(|pick| {
                    pick.get("target").and_then(kind) == Some("native")
                        && ["resolved", "witness"].iter().all(|key| {
                            pick.get(*key).is_none_or(|value| {
                                value.is_null() || value.as_array().is_some_and(Vec::is_empty)
                            })
                        })
                })
        })
}

/// The suppression the design states. The inner `None` is a state the source does not state.
fn suppressed(feature: &Value) -> Result<Option<bool>, String> {
    let Some(state) = feature.get("suppressed") else {
        return Ok(None);
    };
    match json::literal(state) {
        Some(Value::Bool(state)) => Ok(Some(*state)),
        _ => Err("its suppression is bound to a parameter, which is not projected yet".to_owned()),
    }
}

/// A refusal for what a feature states outside its operation that changes its result.
fn unsupported_envelope(feature: &Value) -> Option<String> {
    if feature.get("unstated").is_some()
        && feature
            .pointer("/definition/operation/kind")
            .and_then(Value::as_str)
            == Some("stored")
        && feature
            .pointer("/definition/operation/value/tessellations")
            .and_then(Value::as_array)
            .is_some_and(|ids| !ids.is_empty())
    {
        return Some("a mesh is not stated by the reader; replay of an incomplete mesh import is not supported yet".into());
    }

    for (key, what) in [
        ("placement", "a placement of its result"),
        ("driven_by", "a driving feature"),
    ] {
        if feature.get(key).is_some() {
            return Some(format!("it states {what}, which is not projected yet"));
        }
    }
    None
}

/// The rows written so far.
#[derive(Default)]
struct Rows {
    features: Vec<Value>,
    spatial_sketches: Vec<Value>,
    spatial_entities: Vec<Value>,
    spatial_constraints: Vec<Value>,
    sketches: Vec<Value>,
    entities: Vec<Value>,
    unprojected: usize,
    rolled_back: usize,
}

/// What every feature row states about the feature itself.
struct Header {
    id: String,
    name: String,
    suppressed: Option<bool>,
    rolled_back: bool,
    native_ref: Option<String>,
    /// The names of the parameters the feature's dimensions are bound to.
    bound: Vec<String>,
    /// The product definition that owns the feature.
    owner: Option<String>,
}

type BuiltSketch = Result<(Value, Value, Vec<Value>, bool), String>;
type BuiltOperation = Result<(Value, Vec<String>), String>;

impl Rows {
    fn row(&self, header: &Header) -> Value {
        let mut properties = serde_json::Map::new();
        properties.insert("projected_from".to_owned(), json!("design"));
        if header.rolled_back {
            properties.insert("rolled_back".to_owned(), json!("true"));
        }
        if !header.bound.is_empty() {
            properties.insert("bound_parameter".to_owned(), json!(header.bound.join(", ")));
        }
        let mut row = json!({
            "id": header.id,
            "ordinal": self.features.len(),
            "name": header.name,
            "dependencies": [],
            "source_properties": properties,
            "source_content": [],
            "outputs": [],
        });
        if let Some(object) = row.as_object_mut() {
            if let Some(state) = header.suppressed {
                object.insert("suppressed".to_owned(), json!(state));
            }
            if let Some(native_ref) = &header.native_ref {
                object.insert("native_ref".to_owned(), json!(native_ref));
            }
            if let Some(owner) = &header.owner {
                object.insert("product_definition".to_owned(), json!(owner));
            }
        }
        row
    }

    fn sketch_feature(&mut self, header: Header, built: BuiltSketch, report: &mut Report) {
        let mut row = self.row(&header);
        let reason = match built {
            Ok((operation, sketch, entities, unstated)) => {
                set_operation(&mut row, operation);
                if unstated {
                    if let Some(properties) = row
                        .get_mut("source_properties")
                        .and_then(Value::as_object_mut)
                    {
                        properties.insert("construction_stated".to_owned(), json!("false"));
                    }
                }
                if admits_sketch(&row, &sketch, &entities) {
                    if unstated {
                        let subject = sketch
                            .get("name")
                            .and_then(Value::as_str)
                            .or_else(|| sketch.get("id").and_then(Value::as_str))
                            .unwrap_or(&header.name)
                            .to_owned();
                        report.push_coded(
                            Severity::Info,
                            subject,
                            CODE_CONSTRUCTION,
                            "the source did not state which sketch entities are construction geometry; they were read as profile geometry",
                        );
                    }
                    self.rolled_back += usize::from(header.rolled_back);
                    self.features.push(row);
                    self.sketches.push(sketch);
                    self.entities.extend(entities);
                    return;
                }
                "its rows are not accepted".to_owned()
            }
            Err(reason) => reason,
        };
        self.native(
            &header,
            "sketch",
            &native_operation("sketch"),
            &reason,
            report,
        );
    }

    fn operation_feature(
        &mut self,
        header: Header,
        operation: &Value,
        built: BuiltOperation,
        report: &mut Report,
    ) {
        // These SolidWorks rows describe folders or display-only beads, never body state.
        // Keep their stated kind so the mapper can distinguish them from solid operations.
        if kind(operation) == Some("native")
            && matches!(
                text(payload(operation), "kind"),
                Some(
                    "sldprt:Weld Folder"
                        | "sldprt:Weld Sub Folder"
                        | "sldprt:Detail Folder"
                        | "sldprt:Weld Bead"
                )
            )
        {
            let mut row = self.row(&header);
            set_operation(
                &mut row,
                native_operation(text(payload(operation), "kind").unwrap_or("native")),
            );
            if admits(&row) {
                self.rolled_back += usize::from(header.rolled_back);
                self.features.push(row);
                return;
            }
        }
        let label = kind(operation).unwrap_or("unknown");
        let reason = match built {
            Ok((definition, dependencies)) => {
                let mut row = self.row(&header);
                set_dependencies(&mut row, &dependencies);
                if kind(operation) == Some("datum") && payload(operation).get("link").is_some() {
                    if let Some(properties) = row
                        .get_mut("source_properties")
                        .and_then(Value::as_object_mut)
                    {
                        properties.insert("linked_plane".into(), json!("true"));
                    }
                }
                if kind(operation) == Some("native") {
                    if let Some(tag @ ("As-built" | "As-built Joint")) = operation
                        .pointer("/value/kind")
                        .and_then(Value::as_str)
                        .and_then(|kind| kind.rsplit(':').next())
                    {
                        if let Some(fields) = row.as_object_mut() {
                            fields.insert("source_tag".into(), json!(tag));
                        }
                    }
                }
                let unread_sheet_options = definition
                    .pointer("/value/unread_sheet_options")
                    .and_then(Value::as_bool)
                    == Some(true);
                let unread_source_settings_count = definition
                    .pointer("/value/unread_source_settings_count")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                set_operation(&mut row, definition);
                if admits(&row) {
                    self.rolled_back += usize::from(header.rolled_back);
                    let options = payload(operation)
                        .get("native_options")
                        .and_then(Value::as_object)
                        .filter(|options| !options.is_empty());
                    if label == "datum" {
                        if let Some(options) = options {
                            report.push_coded(
                                Severity::Info,
                                &header.name,
                                "design-history/native-options-kept",
                                format!(
                                    "datum provenance kept as notes: {}",
                                    options.keys().cloned().collect::<Vec<_>>().join(", ")
                                ),
                            );
                        }
                    } else if (matches!(label, "helical_sweep" | "loft") && options.is_some())
                        || (unread_sheet_options
                            && (options.is_some() || unread_source_settings_count == 0))
                    {
                        let family = match label {
                            "helical_sweep" => "helix",
                            "loft" => "loft",
                            _ => "sheet-metal native",
                        };
                        let keys = options
                            .map(|options| options.keys().cloned().collect::<Vec<_>>().join(", "))
                            .unwrap_or_else(|| "sheet-metal rule options".to_owned());
                        report.push_coded(Severity::Info, &header.name, "design-history/native-options-unread", format!("{family} options were not read: {keys}; rebuilt geometry must match the original"));
                    }
                    if unread_source_settings_count > 0 {
                        report.push_coded(
                            Severity::Info,
                            &header.name,
                            "design-history/native-options-unread",
                            format!("sheet-metal source settings were not read: {unread_source_settings_count} keys; rebuilt geometry must match the original"),
                        );
                    }
                    self.features.push(row);
                    return;
                }
                "its row is not accepted".to_owned()
            }
            Err(reason) => reason,
        };
        let reason = match (kind(operation), payload(operation).get("kind").and_then(Value::as_str)) {
            (Some("native"), Some(name)) if name.ends_with(":sheet_metal_attached_plate") =>
                "attached plates are not supported yet: this native feature does not state profile, side, attachment, or a paired bend reference".to_owned(),
            (Some("native"), Some(name)) if name.ends_with(":sheet_metal_bend") =>
                "attached-plate bends are not supported yet: this native feature does not state a bend-to-plate reference (plate), attachment, relief, or transition".to_owned(),
            _ => reason,
        };
        let native = match kind(operation) {
            Some("native") => text(payload(operation), "kind").unwrap_or(label).to_owned(),
            Some("unresolved") => payload(operation)
                .get("family")
                .and_then(Value::as_str)
                .map_or_else(
                    || "unresolved".to_owned(),
                    |family| format!("unresolved {family}"),
                ),
            _ => label.to_owned(),
        };
        self.native(&header, label, &native_operation(&native), &reason, report);
    }

    /// Writes a step that changes nothing, because the file no longer names its target body.
    fn lost_target(&mut self, header: &Header, operation: &Value, report: &mut Report) {
        let label = kind(operation).unwrap_or("native");
        let mut row = self.row(header);
        set_operation(&mut row, native_operation(label));
        report.push_coded(
            Severity::Degraded,
            &header.name,
            CODE_FEATURE,
            format!(
                "the {label} feature has lost its target body in the source file and changes nothing there (the stored states before and after it are equal), so it is left out"
            ),
        );
        self.features.push(row);
    }

    /// Writes a feature as an unmapped `native` row and says why.
    fn native(
        &mut self,
        header: &Header,
        label: &str,
        operation: &Value,
        reason: &str,
        report: &mut Report,
    ) {
        let mut row = self.row(header);
        let mut operation = operation.clone();
        if let Some(fields) = operation.get_mut("value").and_then(Value::as_object_mut) {
            fields.insert("projection_reason".into(), json!(reason));
        }
        // An image builds no geometry: the writer carries it beside the history, which goes on.
        let image = operation.pointer("/value/kind").and_then(Value::as_str) == Some("f3d:Canvas");
        set_operation(&mut row, operation);
        self.unprojected += 1;
        let then = if image {
            "it builds no geometry, so the history goes on"
        } else {
            "the history stops here"
        };
        report.push_coded(
            Severity::Degraded,
            &header.name,
            CODE_FEATURE,
            format!(
                "the {label} feature is not projected from the design layer yet: {reason}; {then}"
            ),
        );
        self.features.push(row);
    }

    fn finish(self, report: &mut Report, plan: &Plan) -> Option<(Value, Projected)> {
        if self.features.is_empty() {
            return None;
        }
        let written = Projected {
            features: self.features.len(),
            sketches: self.sketches.len(),
            unprojected: self.unprojected,
        };
        let constraints = sketch::constraints(&plan.design, &self.sketches);
        let rows = json!({
            "sketch_constraints": constraints,
            "feature_input_topologies": plan.input_topologies,
            "feature_result_topologies": plan.result_topologies,
            "features": self.features,
            "sketches": self.sketches,
            "sketch_entities": self.entities,
            "spatial_sketches": self.spatial_sketches,
            "spatial_sketch_entities": self.spatial_entities,
            "spatial_sketch_constraints": self.spatial_constraints,
        });
        if self.rolled_back > 0 {
            report.push_coded(
                Severity::Degraded,
                SUBJECT,
                CODE_ROLLED_BACK,
                format!(
                    "the source rolled its history back before {} of {} features; they are projected as active features because model history has no rolled-back state",
                    self.rolled_back,
                    plan.order.members.len()
                ),
            );
        }
        report.push_coded(
            Severity::Info,
            SUBJECT,
            CODE_PROJECTED,
            format!(
                "the history was read from the design layer: {} features and {} sketches; every projected row carries source property projected_from=design",
                written.features, written.sketches
            ),
        );
        Some((rows, written))
    }
}

/// A feature row the mappers cannot run, standing for a feature that is not projected yet.
fn native_operation(label: &str) -> Value {
    json!({"kind": "native", "value": {"kind": label, "parameters": {}}})
}

/// Whether the row reads as a model-history feature: every row is handed to the mappers, which
/// refuse a row they cannot read with their own reason.
fn admits(_row: &Value) -> bool {
    true
}

fn admits_sketch(_row: &Value, _sketch: &Value, _entities: &[Value]) -> bool {
    true
}

fn set_dependencies(row: &mut Value, dependencies: &[String]) {
    if let Some(object) = row.as_object_mut() {
        object.insert("dependencies".to_owned(), json!(dependencies));
    }
}

fn set_operation(row: &mut Value, operation: Value) {
    if let Some(object) = row.as_object_mut() {
        object.insert(
            "definition".to_owned(),
            json!({"kind": "operation", "value": operation}),
        );
    }
}

/// Internal admission checks for the Solid Edge design-layer port.
#[cfg(test)]
mod solid_edge_admission {
    use super::*;

    fn project_solid_edge(
        format: crate::Format,
        ir: &CadIr,
        report: &mut Report,
    ) -> Result<Option<(Value, Projected)>, &'static str> {
        match format {
            crate::Format::SolidEdgePart | crate::Format::SolidEdgeSheetMetal => {
                let result = project(ir, report);
                if let Some((rows, projected)) = &result {
                    if projected.unprojected > 0 {
                        for feature in rows
                            .get("features")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                        {
                            if feature
                                .pointer("/definition/value/kind")
                                .and_then(Value::as_str)
                                == Some("native")
                            {
                                report.push_coded(
                                    Severity::Degraded,
                                    feature.get("name").and_then(Value::as_str).unwrap_or("Solid Edge feature"),
                                    CODE_FEATURE,
                                    "this Solid Edge design operation is not supported yet; kept the final geometry",
                                );
                            }
                        }
                    }
                }
                Ok(result)
            }
            _ => Err("design-port history for this document kind is not supported yet"),
        }
    }

    #[test]
    fn parts_match_shared_extrude_and_revolve_projection() {
        for operation in [
            tests::extrude(1, Some(tests::blind(10.0)), tests::new_body()),
            tests::revolve(
                1,
                json!({"kind":"between","start":{"kind":"at_origin"},
                    "end":{"kind":"amount","value":{"kind":"literal","value":std::f64::consts::TAU}}}),
            ),
        ] {
            let ir = tests::design_only(
                vec![tests::feature(1, "Feature", operation)],
                vec![tests::square_sketch(1, 1)],
                None,
            );
            for format in [
                crate::Format::SolidEdgePart,
                crate::Format::SolidEdgeSheetMetal,
            ] {
                let actual = project_solid_edge(format, &ir, &mut Report::default())
                    .unwrap()
                    .unwrap();
                let expected = project(&ir, &mut Report::default()).unwrap();
                assert_eq!(actual, expected);
                assert_eq!(actual.1.unprojected, 0);
            }
        }
    }

    #[test]
    fn parts_use_shared_projection_and_assemblies_are_refused_without_mutation() {
        let ir = tests::design_only(
            vec![tests::feature(
                1,
                "Unsupported hem",
                tests::native("solidedge:hem"),
            )],
            vec![],
            None,
        );
        let before = crate::ir_wire::to_value(&ir).unwrap();
        for format in [
            crate::Format::SolidEdgePart,
            crate::Format::SolidEdgeSheetMetal,
        ] {
            let mut report = Report::default();
            let actual = project_solid_edge(format, &ir, &mut report)
                .unwrap()
                .unwrap();
            let expected = project(&ir, &mut Report::default()).unwrap();
            assert_eq!(actual, expected);
            assert!(report
                .losses()
                .iter()
                .any(|loss| loss.detail.contains("this Solid Edge design operation")));
        }
        let mut report = Report::default();
        assert!(
            project_solid_edge(crate::Format::SolidEdgeAssembly, &ir, &mut report)
                .unwrap_err()
                .contains("not supported yet")
        );
        assert!(report.losses().is_empty());
        assert_eq!(before, crate::ir_wire::to_value(&ir).unwrap());
    }
}

#[cfg(test)]
mod visibility_retention_tests;

// Traverse typed JSON references without interpreting native file bytes.
fn contains_reference(value: &Value, id: &str) -> bool {
    match value {
        Value::String(value) => value == id,
        Value::Array(values) => values.iter().any(|value| contains_reference(value, id)),
        Value::Object(values) => values.values().any(|value| contains_reference(value, id)),
        _ => false,
    }
}

/// The features that another feature's definition, placement, or driver names.
fn referenced_by_others(features: &BTreeMap<String, Value>) -> BTreeSet<&str> {
    fn collect<'a>(
        value: &'a Value,
        owner: &str,
        features: &BTreeMap<String, Value>,
        found: &mut BTreeSet<&'a str>,
    ) {
        match value {
            Value::String(id) if id != owner && features.contains_key(id) => {
                found.insert(id);
            }
            Value::Array(values) => {
                for value in values {
                    collect(value, owner, features, found);
                }
            }
            Value::Object(values) => {
                for value in values.values() {
                    collect(value, owner, features, found);
                }
            }
            _ => {}
        }
    }
    let mut found = BTreeSet::new();
    for (owner, record) in features {
        for key in ["definition", "placement", "driven_by"] {
            if let Some(value) = record.get(key) {
                collect(value, owner, features, &mut found);
            }
        }
    }
    found
}

fn input_references(value: &Value, id: &str) -> bool {
    match value {
        Value::Array(values) => values.iter().any(|value| input_references(value, id)),
        Value::Object(values) => values.iter().any(|(key, value)| {
            (key == "inputs" && contains_reference(value, id)) || input_references(value, id)
        }),
        _ => false,
    }
}

/// Resolve a blend seed against its own input evaluation, with bounded state composition.
pub fn resolve_blend_input(ir: &cadmpeg_ir::CadIr, feature: &str) -> Result<Value, String> {
    states::blend_input(ir, feature)
        .ok_or_else(|| "the blend input evaluation is not available yet".to_owned())
}
