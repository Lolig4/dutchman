//! Experimental drawing read transaction at the current cadmpeg pin.
//!
//! Drawings are model records, never design features. This boundary does not
//! interpret design frames as paper coordinates or synthesize history rows.
//! The pin predates DrawingDefinition and PmiAnnotation: their eventual adapter
//! must supply these same planning facts before this reader can be switched on.

use std::collections::{BTreeMap, BTreeSet};

use cadmpeg_ir::drawings::Drawing;
use cadmpeg_ir::semantic_annotations::SemanticAnnotation;

use crate::ir_read::{ReadView, Scope, ScopeRead};
use crate::Report;

use super::{plan_records, Options, Plan, MAX_OBJECTS};

const MAX_DEPTH: usize = 128;

/// Reports belong to the transaction too: a refused prefix cannot leak warnings.
#[derive(Debug)]
pub(super) struct Read {
    pub(super) plan: Plan,
    pub(super) report: Report,
}

/// Drawing ownership is document-wide at this pin. A multi-definition document
/// cannot safely assign its sheets to one definition, so it falls back in full.
pub(super) fn read(
    view: &ReadView,
    definition: &str,
    legacy: impl FnOnce(Scope<'_>) -> Vec<Read>,
) -> ScopeRead<Read, String> {
    view.read_design_first(definition, legacy, |scope, record| {
        let (drawings, annotations) = records(scope, record)?;
        if drawings.is_empty() {
            return Ok(Vec::new());
        }
        let mut report = Report::default();
        let plan = plan_records(&drawings, &annotations, &mut report, Options::default());
        Ok(vec![Read { plan, report }])
    })
}

/// The shared admission boundary for drawing writers at this pin.
pub(super) fn records(
    scope: Scope<'_>,
    record: &serde_json::Value,
) -> Result<(Vec<Drawing>, Vec<SemanticAnnotation>), String> {
    if scope.design.rows("scopes").len() != 1 {
        return Err("drawing ownership across multiple scopes is not supported yet".into());
    }
    if record.get("active_configuration").is_some() {
        return Err("drawing configuration overrides are not supported yet".into());
    }
    let drawings = model_records(scope, "drawings")?;
    let annotations = model_records(scope, "semantic_annotations")?;
    if drawings.len() > MAX_OBJECTS || annotations.len() > MAX_OBJECTS {
        return Err("the drawing exceeds the model record read limit".into());
    }
    // Deserialize only the pinned public model records. No native bytes,
    // design projection, or guessed replacement wire forms are read here.
    let drawings = drawings
        .iter()
        .map(|row| serde_json::from_value::<Drawing>(row.clone()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("the complete drawing record could not be read: {e}"))?;
    let annotations = annotations
        .iter()
        .map(|row| serde_json::from_value::<SemanticAnnotation>(row.clone()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("the complete annotation record could not be read: {e}"))?;
    validate(&drawings)?;
    Ok((drawings, annotations))
}

// An omitted arena is permitted by CADIR. A present non-array is unreadable,
// rather than evidence that the document contains no drawings or notes.
fn model_records<'a>(scope: Scope<'a>, arena: &str) -> Result<&'a [serde_json::Value], String> {
    scope
        .model
        .record_rows(arena)
        .map_err(|()| format!("the model {arena} arena could not be read as drawing records"))
}

fn validate(drawings: &[Drawing]) -> Result<(), String> {
    let mut by_id = BTreeMap::new();
    let mut objects = BTreeMap::new();
    for drawing in drawings {
        let id = drawing.id.as_str();
        if by_id.insert(id, drawing).is_some() {
            return Err(format!("the drawing id {id} is repeated"));
        }
        objects
            .entry(super::name(drawing))
            .and_modify(|value| *value = None)
            .or_insert(Some(id));
    }
    let mut edges = BTreeMap::new();
    let mut count = 0usize;
    for drawing in drawings {
        let mut targets = Vec::new();
        for id in drawing
            .views
            .iter()
            .chain(drawing.template.iter())
            .chain(drawing.base_view.iter())
        {
            count = count.saturating_add(1);
            if count > MAX_OBJECTS {
                return Err("the drawing exceeds the reference read limit".into());
            }
            if !by_id.contains_key(id.as_str()) {
                return Err(format!(
                    "the drawing reference {} could not be resolved",
                    id.as_str()
                ));
            }
            targets.push(id.as_str());
        }
        // These roles are the native witnesses consumed by the legacy planner.
        // Other roles (model sources, dimension associations) stay untouched;
        // their named omissions are part of the drawing output contract.
        for role in ["Views", "Group", "Anchor"] {
            for link in drawing.relationships.get(role).into_iter().flatten() {
                count = count.saturating_add(1);
                if count > MAX_OBJECTS {
                    return Err("the drawing exceeds the reference read limit".into());
                }
                let target = super::drawing_target(link, &objects).ok_or_else(|| {
                    format!(
                        "the drawing {} {role} reference could not be resolved",
                        super::name(drawing)
                    )
                })?;
                // Anchors point back into a group's members; they are not
                // containment edges and must not create artificial cycles.
                if role != "Anchor" {
                    targets.push(target);
                }
            }
        }
        edges.insert(drawing.id.as_str(), targets);
    }
    // Iterative DFS bounds both containment depth and work. Shared members are
    // allowed; only an edge into the current ancestry is a cycle.
    let mut finished: BTreeMap<&str, usize> = BTreeMap::new();
    for root in by_id.keys().copied() {
        let mut active = BTreeSet::new();
        let mut stack = vec![(root, false)];
        while let Some((id, leaving)) = stack.pop() {
            if leaving {
                active.remove(id);
                let height = edges
                    .get(id)
                    .into_iter()
                    .flatten()
                    .filter_map(|target| finished.get(target))
                    .copied()
                    .max()
                    .unwrap_or(0)
                    .saturating_add(1);
                if height > MAX_DEPTH {
                    return Err("the drawing reference chain exceeds the depth limit".into());
                }
                finished.insert(id, height);
                continue;
            }
            if active.contains(id) {
                return Err(format!("the drawing reference chain cycles at {id}"));
            }
            if finished.contains_key(id) {
                continue;
            }
            if active.len() >= MAX_DEPTH {
                return Err("the drawing reference chain exceeds the depth limit".into());
            }
            active.insert(id);
            stack.push((id, true));
            if let Some(targets) = edges.get(id) {
                for target in targets.iter().rev() {
                    stack.push((target, false));
                }
            }
        }
    }
    Ok(())
}
