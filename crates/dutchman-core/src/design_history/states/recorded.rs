//! The bodies a feature changed, as the stored states on both sides of it hold them.

use std::collections::{BTreeMap, BTreeSet};

use cadmpeg_ir::attributes::{AttributeTarget, AttributeValue, SourceAttribute};
use cadmpeg_ir::design::evaluation::{Evaluation, EvaluationStatus, StateBase};
use cadmpeg_ir::design::feature::{Feature, FeatureOperation};
use cadmpeg_ir::design::refs::{Evaluated, Position};
use cadmpeg_ir::document::{CadIr, Topology};
use cadmpeg_ir::ids::AttributeId;
use cadmpeg_ir::references::InstanceTarget;
use serde_json::Value;

use super::measures::{holders, touched, Holders};
use super::{input_evaluation, StateIndex};

/// One body in one stored state.
#[derive(Clone, Debug, PartialEq)]
pub struct RecordedBody {
    /// The body's id, the same in every state that holds it.
    pub id: String,
    /// The evaluation that holds the state; `None` for the design as it ends.
    pub evaluation: Option<String>,
    /// Where the state stands in the timeline: equal for two bodies of one state.
    pub state: usize,
    /// The records of the body alone.
    pub records: Topology,
}

/// The bodies a feature changed, made or consumed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recorded {
    /// Those bodies before the feature.
    pub before: Vec<RecordedBody>,
    /// Those bodies after it.
    pub after: Vec<RecordedBody>,
    /// Every body the states on both sides of the feature hold, changed or not.
    pub kept: BTreeSet<String>,
}

/// The records of `body` in `records`, with those it shares.
fn alone(records: &Topology, held: &Holders<'_>, body: &str) -> Topology {
    crate::ir_retain::geometry(records, &|id| {
        held.get(id)
            .is_some_and(|by| by.is_none_or(|by| by == body))
    })
}

/// The attribute a component's history slice carries the bodies moved out of it in.
const MOVED: &str = "dutchman:moved_bodies";

/// The attribute a component's history slice carries the bodies the design ends with in another
/// component in.
const HELD: &str = "dutchman:bodies_held_elsewhere";

/// The attribute a component's history slice carries the bodies other components made in.
const FOREIGN: &str = "dutchman:foreign_bodies";

/// The attribute a component's history slice carries those of its features in that leave the
/// bodies other components made alone, though an undecided pick lists candidates.
const SETTLED: &str = "dutchman:settled_features";

/// The attribute a component's history slice carries in, for each of its steps, the bodies
/// another component's step changed since this component's step before it.
const ELSEWHERE: &str = "dutchman:changed_elsewhere";

/// How [`ELSEWHERE`] names a body of a step.
fn pair(feature: &str, body: &str) -> String {
    format!("{feature}\t{body}")
}

/// The candidates of a pick the reader could not decide.
const CANDIDATES: &str = "candidates";

/// Whether `value` holds a pick the reader could not decide.
fn undecided(value: &Value) -> bool {
    match value {
        Value::Array(rows) => rows.iter().any(undecided),
        Value::Object(fields) => fields.contains_key(CANDIDATES) || fields.values().any(undecided),
        _ => false,
    }
}

/// The bodies `feature`'s operands name: by id, or by the slot of a selected body. With
/// `candidates`, those an undecided pick may mean count too.
fn named(feature: &Feature, candidates: bool) -> (BTreeSet<String>, BTreeSet<u64>) {
    let (mut ids, mut slots) = (BTreeSet::new(), BTreeSet::new());
    let mut values: Vec<Value> = serde_json::to_value(&feature.definition)
        .into_iter()
        .collect();
    while let Some(value) = values.pop() {
        match value {
            Value::String(text) => {
                ids.insert(text);
            }
            Value::Array(rows) => values.extend(rows),
            Value::Object(mut fields) => {
                if !candidates {
                    fields.remove(CANDIDATES);
                }
                // A body selection lists its bodies as ids, or as a producer and its slot.
                if let Some(Value::Array(bodies)) = fields.get("bodies") {
                    slots.extend(bodies.iter().filter_map(|body| match body {
                        Value::String(id) => slot(id),
                        body => body.get("local_id")?.as_str()?.trim().parse().ok(),
                    }));
                }
                values.extend(fields.into_iter().map(|(_, value)| value));
            }
            _ => {}
        }
    }
    (ids, slots)
}

/// The number a body's id ends in.
fn slot(id: &str) -> Option<u64> {
    let digits = id.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    id.get(digits..)?.parse().ok()
}

/// The bodies of `records` that hold geometry. A body a feature emptied keeps its record, and
/// counts as absent until a later one fills it.
fn filled<'t>(records: &Topology, held: &Holders<'t>) -> BTreeSet<String> {
    let faces = records.faces.iter().map(|face| face.id.as_str());
    let edges = records.edges.iter().map(|edge| edge.id.as_str());
    let vertices = records.vertices.iter().map(|vertex| vertex.id.as_str());
    faces
        .chain(edges)
        .chain(vertices)
        .filter_map(|id| held.get(id).copied().flatten())
        .map(str::to_owned)
        .collect()
}

/// The records of a body without their ids: equal for a body and its copy in another file.
fn shape(records: &Topology) -> Option<[Vec<String>; 3]> {
    fn without_ids<'r, T: serde::Serialize + 'r>(
        rows: impl IntoIterator<Item = &'r T>,
    ) -> Option<Vec<String>> {
        let mut out = Vec::new();
        for row in rows {
            let mut row = serde_json::to_value(row).ok()?;
            let fields = row.as_object_mut()?;
            fields.remove("id");
            fields.remove("source_object");
            out.push(row.to_string());
        }
        out.sort_unstable();
        Some(out)
    }
    let transforms = records.bodies.iter().map(|body| &body.transform);
    let transforms = transforms
        .map(|transform| serde_json::to_string(transform).ok())
        .collect::<Option<_>>()?;
    Some([
        transforms,
        without_ids(&records.points)?,
        without_ids(&records.surfaces)?,
    ])
}

/// Marks `slice`, the history of one component, with the bodies the design moves out of it.
/// Whether `slice` is marked as taking bodies another component's history made.
pub(super) fn takes_foreign_bodies(slice: &CadIr) -> bool {
    marked(slice, FOREIGN).next().is_some()
}

/// Whether `slice`, a component's history, is marked as holding `body` of another component.
pub fn takes_from_elsewhere(slice: &CadIr, body: &str) -> bool {
    marked(slice, FOREIGN).any(|id| id == body)
}

/// The bodies `slice`, a component's history, is marked as holding of other components.
pub(crate) fn foreign_marks(slice: &CadIr) -> BTreeSet<String> {
    marked(slice, FOREIGN).map(str::to_owned).collect()
}

pub(crate) fn mark_moved(slice: &mut CadIr, moved: &BTreeSet<String>) {
    mark(slice, "dutchman:slice:attribute#moved-bodies", MOVED, moved);
}

/// Marks `slice`, the history of one component, with the bodies the design ends with in another
/// or that a step of another used up.
pub(crate) fn mark_held_elsewhere(slice: &mut CadIr, held: &BTreeSet<String>) {
    let id = "dutchman:slice:attribute#bodies-held-elsewhere";
    mark(slice, id, HELD, held);
}

/// Marks `slice`, the history of one component, with the bodies other components made.
pub(crate) fn mark_foreign(slice: &mut CadIr, foreign: &BTreeSet<String>) {
    let id = "dutchman:slice:attribute#foreign-bodies";
    mark(slice, id, FOREIGN, foreign);
}

/// Marks `slice`, the history of one component, with what [`StateIndex::changed_elsewhere`]
/// found of its steps.
pub(crate) fn mark_elsewhere(slice: &mut CadIr, elsewhere: &BTreeSet<String>) {
    let id = "dutchman:slice:attribute#changed-elsewhere";
    mark(slice, id, ELSEWHERE, elsewhere);
}

/// Marks `slice`, the history of one component, with its features whose undecided picks change
/// no body another component made.
pub(crate) fn mark_settled(slice: &mut CadIr, settled: &BTreeSet<String>) {
    let id = "dutchman:slice:attribute#settled-features";
    mark(slice, id, SETTLED, settled);
}

fn mark(slice: &mut CadIr, id: &str, name: &str, bodies: &BTreeSet<String>) {
    let Ok(id) = AttributeId::mint(id) else {
        return;
    };
    if bodies.is_empty() {
        return;
    }
    let values = bodies.iter().cloned().map(AttributeValue::String).map(Some);
    slice.model.attributes.push(SourceAttribute {
        id,
        target: InstanceTarget::new(AttributeTarget::Document),
        name: name.to_owned(),
        values: values.collect(),
    });
}

/// The bodies `slice` carries in its attribute `name`.
fn marked<'i>(slice: &'i CadIr, name: &'i str) -> impl Iterator<Item = &'i str> {
    slice
        .model
        .attributes
        .iter()
        .filter(move |attribute| attribute.name == name)
        .flat_map(|attribute| attribute.values.iter())
        .filter_map(|value| match value {
            Some(AttributeValue::String(id)) => Some(id.as_str()),
            _ => None,
        })
}

/// Whether `body` lies in the same place in both sets of records, by its transform, points,
/// curves and surfaces.
pub(super) fn same_place(one: &Topology, other: &Topology, body: &str) -> bool {
    let place = |records: &Topology| {
        let mut own = alone(records, &holders(records), body);
        own.points.sort_by(|a, b| a.id.cmp(&b.id));
        own.curves.sort_by(|a, b| a.id.cmp(&b.id));
        own.surfaces.sort_by(|a, b| a.id.cmp(&b.id));
        let transforms: Vec<_> = own.bodies.into_iter().map(|body| body.transform).collect();
        (transforms, own.points, own.curves, own.surfaces)
    };
    place(one) == place(other)
}

impl StateIndex<'_> {
    /// The bodies of the stored states that a feature of another component than `definition`
    /// made, and that `definition` doesn't end with. A state describes the whole design, so
    /// between two states of one component lie the steps of others, whose bodies would look
    /// changed by the component's own step. A maker that names no component, as a base feature
    /// may, tells nothing: it may hand a body on to this one.
    pub(crate) fn foreign_bodies(&self, definition: &str) -> BTreeSet<String> {
        let features = self.ir.design.features.iter();
        let components: BTreeMap<&str, &str> = features
            .filter_map(|f| Some((f.id.as_str(), f.component.as_ref()?.as_str())))
            .collect();
        // Nothing to tell apart, and no state to resolve for it.
        if components
            .values()
            .all(|component| *component == definition)
        {
            return BTreeSet::new();
        }
        let definitions = self.ir.model.product_definitions.iter();
        let own: BTreeSet<&str> = definitions
            .filter(|row| row.id.as_str() == definition)
            .flat_map(|row| row.bodies.iter().map(|body| body.as_str()))
            .collect();
        self.makers()
            .iter()
            .filter(|(body, by)| {
                !own.contains(body.as_str())
                    && components
                        .get(by.as_str())
                        .is_some_and(|component| *component != definition)
            })
            .map(|(body, _)| body.clone())
            .collect()
    }

    /// The bodies of other components that look changed by a step of `definition` but were
    /// changed by their own component: a step of the component that holds the body in the end
    /// ran since `definition`'s step before, and the body is after this step exactly as that
    /// step left it. A component's history states only its own steps, so the state before one
    /// of them may be older than that change.
    pub(crate) fn changed_elsewhere(&self, definition: &str) -> BTreeSet<String> {
        let features = self.ir.design.features.iter();
        let components: BTreeMap<&str, &str> = features
            .filter_map(|f| Some((f.id.as_str(), f.component.as_ref()?.as_str())))
            .collect();
        // Every step with a state after it, by where it stands.
        let steps: BTreeMap<usize, (&str, &Evaluation)> = self
            .outputs
            .places
            .iter()
            .filter_map(|(id, place)| {
                let at = *self.outputs.positions.get(&place.after)?;
                let after = self.evaluations.at(place.scope, &place.after)?;
                Some((at, (id.as_str(), after)))
            })
            .collect();
        let body_after = |after: &Evaluation, body: &str| {
            let state = self.resolve(after)?;
            let records = state.state.records();
            let held = holders(records);
            filled(records, &held)
                .contains(body)
                .then(|| alone(records, &held, body))
        };
        let mut found = BTreeSet::new();
        for part in &self.ir.model.product_definitions {
            let owner = part.id.as_str();
            if owner == definition {
                continue;
            }
            for body in part.bodies.iter().map(|body| body.as_str()) {
                let (mut theirs, mut own) = (None, None);
                for (&at, &(id, after)) in &steps {
                    match components.get(id) {
                        Some(&component) if component == owner => theirs = Some((at, after)),
                        Some(&component) if component == definition => {
                            let since = theirs.filter(|(at, _)| own.is_none_or(|own| *at > own));
                            own = Some(at);
                            let Some((_, left)) = since else { continue };
                            let left = body_after(left, body);
                            if left.is_some() && left == body_after(after, body) {
                                found.insert(pair(id, body));
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        found
    }

    /// The features of `definition` with an undecided pick that change none of the `foreign`
    /// bodies. The whole design stores the state right before each of them; the component's
    /// own history has only that after its last step, between which others may have worked.
    pub(crate) fn settled_features(
        &self,
        definition: &str,
        foreign: &BTreeSet<String>,
    ) -> BTreeSet<String> {
        if foreign.is_empty() {
            return BTreeSet::new();
        }
        let features = self.ir.design.features.iter();
        features
            .filter(|row| row.component.as_ref().map(|part| part.as_str()) == Some(definition))
            .filter(|row| serde_json::to_value(&row.definition).is_ok_and(|row| undecided(&row)))
            .filter(|row| {
                self.recorded(row.id.as_str()).is_some_and(|recorded| {
                    let mut changed = recorded.before.iter().chain(&recorded.after);
                    !changed.any(|body| foreign.contains(&body.id))
                })
            })
            .map(|row| row.id.as_str().to_owned())
            .collect()
    }

    /// For each body a feature of `part`, a component's slice, takes from another component:
    /// that body as the last earlier feature of the whole design that picks or outputs it
    /// left it. The slice's own states may still hold it as it was before that. Keyed by the
    /// taking feature and the body, with the id of that earlier feature; absent when its
    /// state isn't stored.
    pub(super) fn operand_shapes(
        &self,
        part: &CadIr,
    ) -> BTreeMap<(String, String), (String, RecordedBody)> {
        let foreign: BTreeSet<&str> = marked(part, FOREIGN).collect();
        let mut shapes = BTreeMap::new();
        if foreign.is_empty() {
            return shapes;
        }
        let rank = |id: &str| {
            let place = self.outputs.places.get(id)?;
            self.outputs.positions.get(&place.after).copied()
        };
        let makers = self.makers();
        let order: BTreeMap<usize, &Feature> = self
            .ir
            .design
            .features
            .iter()
            .filter_map(|row| Some((rank(row.id.as_str())?, row)))
            .collect();
        for taker in &part.design.features {
            let Some(at) = rank(taker.id.as_str()) else {
                continue;
            };
            let (ids, _) = named(taker, false);
            for id in ids.iter().filter(|id| foreign.contains(id.as_str())) {
                let last = order.range(..at).map(|(_, row)| row).rev().find(|row| {
                    makers.get(id).is_some_and(|by| by == row.id.as_str())
                        || named(row, false).0.contains(id)
                });
                let body = last.and_then(|row| {
                    let recorded = self.recorded(row.id.as_str())?;
                    let body = recorded.after.into_iter().find(|b| &b.id == id)?;
                    Some((row.id.as_str().to_owned(), body))
                });
                if let Some(body) = body {
                    shapes.insert((taker.id.as_str().to_owned(), id.clone()), body);
                }
            }
        }
        shapes
    }

    /// The bodies the design ends with in a component other than `definition`, and not in it.
    /// A base feature may name no component of its own and still make its body in one: its step
    /// then stands in a history that doesn't end with the body.
    pub(crate) fn held_elsewhere(&self, definition: &str) -> BTreeSet<String> {
        let (own, others): (Vec<_>, Vec<_>) = self
            .ir
            .model
            .product_definitions
            .iter()
            .partition(|row| row.id.as_str() == definition);
        let own: BTreeSet<&str> = own
            .iter()
            .flat_map(|row| row.bodies.iter().map(|body| body.as_str()))
            .collect();
        others
            .iter()
            .flat_map(|row| row.bodies.iter().map(|body| body.as_str()))
            .filter(|body| !own.contains(body))
            .map(str::to_owned)
            .collect()
    }

    /// The bodies `definition` makes that a step of another component uses up, as a combine
    /// does with its tools: none of `definition`'s own steps takes them away.
    pub(crate) fn consumed_elsewhere(&self, definition: &str) -> BTreeSet<String> {
        let component = |feature: &Feature| {
            let part = feature.component.as_ref()?;
            Some(part.as_str().to_owned())
        };
        let features = &self.ir.design.features;
        let takers: Vec<&Feature> = features
            .iter()
            .filter(|row| component(row).is_some_and(|part| part != definition))
            .collect();
        if takers.is_empty() {
            return BTreeSet::new();
        }
        let definitions = self.ir.model.product_definitions.iter();
        let ends: BTreeSet<&str> = definitions
            .flat_map(|row| row.bodies.iter().map(|body| body.as_str()))
            .collect();
        let made: BTreeSet<String> = self
            .makers()
            .iter()
            .filter(|(body, _)| !ends.contains(body.as_str()))
            .filter(|(_, by)| {
                let mut makers = features.iter().filter(|row| row.id.as_str() == by.as_str());
                makers.any(|row| component(row).as_deref() == Some(definition))
            })
            .map(|(body, _)| body.clone())
            .collect();
        let mut consumed = BTreeSet::new();
        for taker in takers {
            // Only a step that names one of them can use it up, and few steps do.
            let taken: Vec<String> = named(taker, false).0.intersection(&made).cloned().collect();
            if taken.is_empty() {
                continue;
            }
            let Some(recorded) = self.recorded(taker.id.as_str()) else {
                continue;
            };
            let holds = |rows: &[RecordedBody], id: &str| rows.iter().any(|body| body.id == id);
            consumed.extend(
                taken
                    .into_iter()
                    .filter(|id| holds(&recorded.before, id) && !holds(&recorded.after, id)),
            );
        }
        consumed
    }

    /// The bodies the source says the history of this document doesn't end with, since they are
    /// another component's: those a base feature moves there ([`Self::moved_bodies`]), and those
    /// a slice is marked with as held or used up by another component.
    pub fn bodies_elsewhere(&self) -> BTreeSet<String> {
        let mut bodies = self.moved_bodies();
        bodies.extend(marked(self.ir, HELD).map(str::to_owned));
        bodies
    }

    /// The bodies a base feature moves elsewhere, as into a new component: each is gone at
    /// the feature, and a new body with the same points and surfaces is there instead. Those
    /// marked on a component's slice, whose own history lacks that feature, count too.
    pub fn moved_bodies(&self) -> BTreeSet<String> {
        let mut moved: BTreeSet<String> = marked(self.ir, MOVED).map(str::to_owned).collect();
        for feature in &self.ir.design.features {
            let moves = self.moves(feature.id.as_str());
            moved.extend(moves.into_iter().map(|(gone, _)| gone));
        }
        moved
    }

    /// The bodies the base feature `feature` moves, each with the new one that is in its place.
    pub fn moves(&self, feature: &str) -> Vec<(String, String)> {
        let stored = |row: &&Feature| {
            matches!(row.definition.operation, FeatureOperation::Stored { .. })
        };
        let mut rows = self.ir.design.features.iter();
        let Some(recorded) = rows
            .find(|row| row.id.as_str() == feature)
            .filter(stored)
            .and_then(|_| self.recorded(feature))
        else {
            return Vec::new();
        };
        let only = |rows: &[RecordedBody], others: &[RecordedBody]| {
            rows.iter()
                .filter(|row| others.iter().all(|other| other.id != row.id))
                .filter_map(|row| Some((row.id.clone(), shape(&row.records)?)))
                .collect::<Vec<_>>()
        };
        let mut new = only(&recorded.after, &recorded.before);
        let mut moves = Vec::new();
        for (id, gone) in only(&recorded.before, &recorded.after) {
            // Each new body accounts for one that is gone.
            if let Some(at) = new.iter().position(|(_, shape)| *shape == gone) {
                moves.push((id, new.swap_remove(at).0));
            }
        }
        moves
    }

    /// Whether two stored states hold the same bodies, whatever their components' poses.
    pub(super) fn same_bodies(&self, one: &Evaluation, other: &Evaluation) -> bool {
        self.resolve(one)
            .zip(self.resolve(other))
            .is_some_and(|(one, other)| one.state.records() == other.state.records())
    }

    /// Whether `feature` never changes the shape of a body: a sketch, a datum, or a step that
    /// only places components.
    fn shapeless(&self, feature: &str) -> bool {
        self.outputs.bodyless.contains(feature)
            || self
                .ir
                .design
                .features
                .iter()
                .find(|row| row.id.as_str() == feature)
                .is_some_and(|row| {
                    matches!(
                        row.definition.operation,
                        FeatureOperation::Joint(_)
                            | FeatureOperation::RigidGroup(_)
                            | FeatureOperation::Place(_)
                            | FeatureOperation::PlaceSet(_)
                            | FeatureOperation::Decal(_)
                    )
                })
    }

    /// The bodies the stored changes from `before` to `after` name, or to the design as it ends
    /// at `end` without `after`.
    fn changed<'t>(
        &'t self,
        before: &'t Evaluation,
        after: Option<&Evaluation>,
        end: &Position,
        held: &[&Holders<'t>],
    ) -> Option<BTreeSet<&'t str>> {
        let mut bodies = BTreeSet::new();
        let mut seen = BTreeSet::new();
        let mut at = before;
        while after.is_none_or(|after| after.id != at.id) {
            if !seen.insert(at.id.as_str()) {
                return None;
            }
            let content = at.content.as_ref()?;
            bodies.extend(touched(&content.delta, held)?);
            match &content.base {
                StateBase::Evaluation(base) => {
                    at = self.evaluations.ids.get(base.as_str()).copied()?;
                }
                StateBase::Current(base) if after.is_none() && base == end => break,
                _ => return None,
            }
        }
        Some(bodies)
    }

    /// The bodies that differ between the states before and after `feature`. `None` when the
    /// design does not store both; the state before the first body is empty and needs no record.
    /// Each body of the state stored after `feature`, alone. A body's shape as it is stored
    /// there, also where the reader cannot measure it.
    pub fn bodies_after(&self, feature: &str) -> Option<Vec<RecordedBody>> {
        let place = self.outputs.places.get(feature)?;
        let after = self.evaluations.at(place.scope, &place.after)?;
        let rank = *self.outputs.positions.get(&place.after)?;
        let state = self.resolve(after)?;
        let records = state.state.records();
        let held = holders(records);
        Some(
            records
                .bodies
                .iter()
                .map(|body| body.id.as_str())
                .map(|id| RecordedBody {
                    id: id.to_owned(),
                    evaluation: Some(after.id.as_str().to_owned()),
                    state: rank,
                    records: alone(records, &held, id),
                })
                .collect(),
        )
    }

    pub fn recorded(&self, feature: &str) -> Option<Recorded> {
        let place = self.outputs.places.get(feature)?;
        let before = input_evaluation(self, feature, None);
        let after = self.evaluations.at(place.scope, &place.after);
        // Without a state of its own, the feature's result is the design as it ends only when
        // the state before it is stated against that, or the scope says it ends right here:
        // a component's history states every state by itself.
        let ends = |evaluation: &Evaluation| {
            evaluation.content.as_ref().is_some_and(
                |content| matches!(&content.base, StateBase::Current(end) if *end == place.after),
            )
        };
        let last = place.scope.current.iter().any(|current| {
            current.status == EvaluationStatus::Current && current.at == place.after
        });
        if after.is_none() && !before.is_some_and(|before| last || ends(before)) {
            return None;
        }
        let rank = |position| self.outputs.positions.get(position).copied();
        let after_rank = rank(&place.after)?;
        // Without a state before it, the design starts empty when no step before it makes a body.
        let before_rank = match before.map(|before| &before.of) {
            Some(Evaluated::State(position)) => Some(rank(position)?),
            Some(_) => return None,
            None => None,
        };
        // An earlier state stands for the one just before the feature when no step between
        // them changes a body.
        let start = rank(&place.before)?;
        let skipped = self.outputs.places.iter().any(|(id, other)| {
            other.scope.definition == place.scope.definition
                && rank(&other.after)
                    .is_some_and(|at| before_rank.is_none_or(|rank| at > rank) && at <= start)
                && !self.shapeless(id)
        });
        if skipped {
            return None;
        }
        let (old, new) = (
            match before {
                Some(before) => Some(self.resolve(before)?),
                None => None,
            },
            match after {
                Some(after) => Some(self.resolve(after)?),
                None => None,
            },
        );
        let empty = Topology::default();
        let (old, new) = (
            old.as_ref().map_or(&empty, |state| state.state.records()),
            new.as_ref()
                .map_or(&self.ir.geometry, |state| state.state.records()),
        );
        let (held_old, held_new) = (holders(old), holders(new));
        // The changes between the two states name the bodies that can differ; when they do not
        // lead from one to the other, every body is compared.
        let bodies = before
            .and_then(|before| self.changed(before, after, &place.after, &[&held_old, &held_new]));
        let (every_old, every_new) = (filled(old, &held_old), filled(new, &held_new));
        let ids = |every: &BTreeSet<String>| -> BTreeSet<String> {
            let ids = every.iter();
            ids.filter(|id| {
                bodies
                    .as_ref()
                    .is_none_or(|bodies| bodies.contains(id.as_str()))
            })
            .cloned()
            .collect()
        };
        let (mut had, mut has) = (ids(&every_old), ids(&every_new));
        let mut foreign: BTreeSet<&str> = marked(self.ir, FOREIGN).collect();
        let mut unsettled = false;
        // A body the feature takes as its own operand is part of the step, whoever made it.
        if !foreign.is_empty() {
            let mut features = self.ir.design.features.iter();
            if let Some(row) = features.find(|row| row.id.as_str() == feature) {
                let settled = marked(self.ir, SETTLED).any(|id| id == feature);
                unsettled = !settled
                    && serde_json::to_value(&row.definition).is_ok_and(|row| undecided(&row));
                let (ids, slots) = named(row, unsettled);
                foreign.retain(|id| {
                    !ids.contains(*id) && slot(id).is_none_or(|slot| !slots.contains(&slot))
                });
            }
        }
        had.retain(|id| !foreign.contains(id.as_str()));
        has.retain(|id| !foreign.contains(id.as_str()));
        let elsewhere: BTreeSet<&str> = marked(self.ir, ELSEWHERE).collect();
        if !elsewhere.is_empty() {
            let row = self.ir.design.features.iter();
            let taken = row
                .filter(|row| row.id.as_str() == feature)
                .flat_map(|row| named(row, false).0)
                .collect::<BTreeSet<_>>();
            let own =
                |id: &String| taken.contains(id) || !elsewhere.contains(pair(feature, id).as_str());
            had.retain(own);
            has.retain(own);
        }
        let mut found = Recorded {
            kept: every_old.intersection(&every_new).cloned().collect(),
            ..Recorded::default()
        };
        for id in had.union(&has) {
            let one = had.contains(id).then(|| alone(old, &held_old, id));
            let other = has.contains(id).then(|| alone(new, &held_new, id));
            if one == other {
                continue;
            }
            found.before.extend(one.map(|records| RecordedBody {
                id: id.clone(),
                evaluation: before.map(|before| before.id.as_str().to_owned()),
                state: before_rank.unwrap_or_default(),
                records,
            }));
            found.after.extend(other.map(|records| RecordedBody {
                id: id.clone(),
                evaluation: after.map(|after| after.id.as_str().to_owned()),
                state: after_rank,
                records,
            }));
        }
        // Its pick may mean a body of another component that it changes.
        if unsettled && found.before.is_empty() && found.after.is_empty() {
            return None;
        }
        Some(found)
    }
}
