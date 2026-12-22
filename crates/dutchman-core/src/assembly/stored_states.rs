//! The stored history states a component's slice keeps.
//!
//! A design stores each state of its history as the difference from another state, and the first
//! of them from the bodies the whole design ends with. No row a slice keeps names a state, and a
//! state copied whole would name bodies the slice does not hold, which the reader refuses. So a
//! slice restates the states of its own timeline over the bodies its steps change, read or end
//! with. Selecting the same records from every state keeps each difference exact: a record is
//! stated, removed or inherited in the slice where it is in the source.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use cadmpeg_ir::design::evaluation::{Evaluation, StateBase, StateContent, StateDelta};
use cadmpeg_ir::design::ids::ContainerId;
use cadmpeg_ir::design::refs::{EntityRef, Evaluated, Member, Position, RecordRef};
use cadmpeg_ir::design::scope::DesignScope;
use cadmpeg_ir::document::{Design, Topology};
use cadmpeg_ir::CadIr;
use serde_json::Value;

use super::strings;
use crate::ir_retain;

/// The records of a whole document by the bodies they belong to, in every state that holds them.
/// Built once and shared by all component slices.
pub(super) struct Index {
    ids: HashMap<String, usize>,
    /// The bodies whose geometry reaches a record, in any state.
    bodies_of: Vec<Vec<usize>>,
    /// The records each body reaches in any state, itself included.
    reach: BTreeMap<usize, Vec<usize>>,
    /// The evaluations that state or remove a record.
    touched: Vec<Vec<usize>>,
    /// The records of each current state an evaluation starts from, by that evaluation.
    extents: BTreeMap<usize, Extent>,
}

/// The current state a chain of evaluations starts from.
struct Extent {
    records: Vec<usize>,
    names: BTreeMap<EntityRef, cadmpeg_ir::design::names::NameEntry>,
}

/// The record that owns `row`, for the arenas whose records have one owner.
fn owners(topology: &Topology) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    out.extend(
        topology
            .regions
            .iter()
            .map(|r| (r.id.as_str(), r.body.as_str())),
    );
    out.extend(
        topology
            .shells
            .iter()
            .map(|r| (r.id.as_str(), r.region.as_str())),
    );
    out.extend(
        topology
            .faces
            .iter()
            .map(|r| (r.id.as_str(), r.shell.as_str())),
    );
    out.extend(
        topology
            .loops
            .iter()
            .map(|r| (r.id.as_str(), r.face.as_str())),
    );
    out.extend(
        topology
            .coedges
            .iter()
            .map(|r| (r.id.as_str(), r.owner_loop.as_str())),
    );
    out
}

fn removed_id(record: &RecordRef) -> &str {
    match record {
        RecordRef::Body(id) => id.as_str(),
        RecordRef::Region(id) => id.as_str(),
        RecordRef::Shell(id) => id.as_str(),
        RecordRef::Face(id) => id.as_str(),
        RecordRef::Loop(id) => id.as_str(),
        RecordRef::Coedge(id) => id.as_str(),
        RecordRef::Edge(id) => id.as_str(),
        RecordRef::Vertex(id) => id.as_str(),
        RecordRef::Point(id) => id.as_str(),
        RecordRef::Surface(id) => id.as_str(),
        RecordRef::Curve(id) => id.as_str(),
        RecordRef::Subd(id) => id.as_str(),
        RecordRef::Pcurve(id) => id.as_str(),
        RecordRef::ProceduralSurface(id) => id.as_str(),
        RecordRef::ProceduralCurve(id) => id.as_str(),
    }
}

impl Index {
    pub fn new(ir: &CadIr) -> Result<Self, String> {
        let mut index = Self {
            ids: HashMap::new(),
            bodies_of: Vec::new(),
            reach: BTreeMap::new(),
            touched: Vec::new(),
            extents: BTreeMap::new(),
        };
        if ir
            .design
            .evaluations
            .iter()
            .all(|evaluation| evaluation.content.is_none())
        {
            return Ok(index);
        }
        let held: Vec<&Topology> = std::iter::once(&ir.geometry)
            .chain(
                ir.design
                    .evaluations
                    .iter()
                    .filter_map(|evaluation| Some(&evaluation.content.as_ref()?.delta.records)),
            )
            .collect();
        for topology in &held {
            ir_retain::each_identity(topology, &mut |id| {
                let next = index.ids.len();
                index.ids.entry(id.to_owned()).or_insert(next);
            });
        }
        let count = index.ids.len();
        index.touched = vec![Vec::new(); count];
        for (at, evaluation) in ir.design.evaluations.iter().enumerate() {
            let Some(content) = &evaluation.content else {
                continue;
            };
            let (ids, touched) = (&index.ids, &mut index.touched);
            let mut touch = |id: &str| {
                if let Some(list) = ids.get(id).and_then(|id| touched.get_mut(*id)) {
                    if list.last() != Some(&at) {
                        list.push(at);
                    }
                }
            };
            ir_retain::each_identity(&content.delta.records, &mut touch);
            for removed in &content.delta.removed {
                touch(removed_id(removed));
            }
            for entity in content.delta.names.keys() {
                touch(entity.id());
            }
        }
        index.reaches(&held)?;
        index.current_extents(ir);
        Ok(index)
    }

    /// Follows each body down through its regions, shells, faces, loops and coedges, and from
    /// those to the edges and carriers they name. A record that another body owns is not followed:
    /// a reference to an adjacent body does not bring that body along.
    fn reaches(&mut self, held: &[&Topology]) -> Result<(), String> {
        let count = self.ids.len();
        let mut below: Vec<Vec<usize>> = vec![Vec::new(); count];
        let mut owned = vec![false; count];
        for topology in held {
            for body in &topology.bodies {
                if let Some(&id) = self.ids.get(body.id.as_str()) {
                    self.reach.entry(id).or_default();
                    if let Some(flag) = owned.get_mut(id) {
                        *flag = true;
                    }
                }
            }
            for (child, parent) in owners(topology) {
                let Some(&child) = self.ids.get(child) else {
                    continue;
                };
                if let Some(flag) = owned.get_mut(child) {
                    *flag = true;
                }
                if let Some(list) = self
                    .ids
                    .get(parent)
                    .and_then(|parent| below.get_mut(*parent))
                {
                    list.push(child);
                }
            }
        }
        for topology in held {
            ir_retain::each_record(topology, &mut |id, row: Value| {
                let Some(&from) = self.ids.get(id) else {
                    return;
                };
                let mut refs = Vec::new();
                strings(&row, &mut refs);
                if let Some(list) = below.get_mut(from) {
                    list.extend(
                        refs.into_iter()
                            .filter_map(|to| self.ids.get(to).copied())
                            .filter(|to| {
                                *to != from && !owned.get(*to).copied().unwrap_or_default()
                            }),
                    );
                }
            })?;
        }
        for list in &mut below {
            list.sort_unstable();
            list.dedup();
        }
        self.bodies_of = vec![Vec::new(); count];
        for (&body, reach) in &mut self.reach {
            let mut seen = BTreeSet::from([body]);
            let mut pending = vec![body];
            while let Some(id) = pending.pop() {
                for &next in below.get(id).into_iter().flatten() {
                    if seen.insert(next) {
                        pending.push(next);
                    }
                }
            }
            for &id in &seen {
                if let Some(list) = self.bodies_of.get_mut(id) {
                    list.push(body);
                }
            }
            *reach = seen.into_iter().collect();
        }
        Ok(())
    }

    /// Reads the current state of every evaluation stated against one. One the reader refuses is
    /// left out, with the evaluations that build on it.
    fn current_extents(&mut self, ir: &CadIr) {
        let mut resolver = ir.evaluation_resolver().with_max_cached_states(0);
        for (at, evaluation) in ir.design.evaluations.iter().enumerate() {
            let Some(StateBase::Current(position)) =
                evaluation.content.as_ref().map(|content| &content.base)
            else {
                continue;
            };
            let Ok(state) = resolver.resolve_current(&evaluation.scope, position) else {
                continue;
            };
            let mut records = Vec::new();
            ir_retain::each_identity(state.records(), &mut |id| {
                records.extend(self.ids.get(id).copied());
            });
            records.sort_unstable();
            self.extents.insert(
                at,
                Extent {
                    records,
                    names: state.names().clone(),
                },
            );
        }
    }

    fn bodies(&self, id: &str) -> impl Iterator<Item = usize> + '_ {
        self.ids
            .get(id)
            .and_then(|id| self.bodies_of.get(*id))
            .into_iter()
            .flatten()
            .copied()
    }
}

/// A chain of differences read as one: what a state holds instead of its base's records.
#[derive(Default)]
struct Difference {
    records: Topology,
    removed: BTreeMap<String, RecordRef>,
    names: BTreeMap<EntityRef, Option<cadmpeg_ir::design::names::NameEntry>>,
}

impl Difference {
    /// Applies `delta`, of which only the records `keep` accepts belong to the slice.
    fn apply(&mut self, delta: &StateDelta, keep: &dyn Fn(&str) -> bool) {
        for record in &delta.removed {
            let id = removed_id(record);
            if keep(id) {
                self.removed.insert(id.to_owned(), record.clone());
            }
        }
        let gone = &self.removed;
        ir_retain::retain_geometry(&mut self.records, &|id| !gone.contains_key(id));
        let stated = ir_retain::geometry(&delta.records, keep);
        ir_retain::each_identity(&stated, &mut |id| {
            self.removed.remove(id);
        });
        ir_retain::overlay(&mut self.records, stated);
        for (entity, entry) in &delta.names {
            if keep(entity.id()) {
                self.names.insert(entity.clone(), entry.clone());
            }
        }
    }

    fn delta(mut self, from_nothing: bool) -> StateDelta {
        if from_nothing {
            self.removed.clear();
            self.names.retain(|_, entry| entry.is_some());
        }
        StateDelta {
            records: self.records,
            removed: self.removed.into_values().collect(),
            names: self.names,
            ..StateDelta::default()
        }
    }
}

/// The timeline a slice restates its states on.
pub(super) struct Timeline<'a> {
    /// The scope the slice keeps, as the slice states it.
    pub scope: &'a DesignScope,
    /// The scope's configuration in the source.
    pub configuration: Option<&'a cadmpeg_ir::design::ids::ConfigurationId>,
    /// The members of the scope's source history, in order.
    pub members: &'a [String],
    /// The container the slice's kept features stand in.
    pub container: &'a ContainerId,
}

/// The stored states of `timeline` over the bodies of `slice`, for the features `slice` keeps.
pub(super) fn retain(
    slice: &Design,
    kept_bodies: &Topology,
    source: &CadIr,
    index: &Index,
    timeline: &Timeline<'_>,
) -> Result<Vec<Evaluation>, String> {
    let rows = &source.design.evaluations;
    // The number of members of the source history that stand before a position.
    let ranks: HashMap<&str, usize> = timeline
        .members
        .iter()
        .enumerate()
        .map(|(at, id)| (id.as_str(), at.saturating_add(1)))
        .collect();
    let start = source
        .design
        .scopes
        .iter()
        .find(|scope| scope.definition == timeline.scope.definition)
        .and_then(|scope| scope.roots.first());
    let rank = |position: &Position| match position {
        Position::Start(id) => (start == Some(id)).then_some(0),
        Position::After(Member::Feature(id)) => ranks.get(id.as_str()).copied(),
        Position::After(Member::Container(_)) => None,
    };
    let state = |at: usize| -> Option<(&Evaluation, &StateContent, &Position)> {
        let row = rows.get(at)?;
        let Evaluated::State(position) = &row.of else {
            return None;
        };
        (row.scope == timeline.scope.definition
            && row.configuration.as_ref() == timeline.configuration)
            .then_some((row, row.content.as_ref()?, position))
    };
    let by_id: HashMap<&str, usize> = rows
        .iter()
        .enumerate()
        .rev()
        .map(|(at, row)| (row.id.as_str(), at))
        .collect();
    let kept: BTreeMap<usize, &str> = slice
        .features
        .iter()
        .filter_map(|feature| Some((*ranks.get(feature.id.as_str())?, feature.id.as_str())))
        .collect();
    if kept.is_empty() {
        return Ok(Vec::new());
    }

    // The bodies of the slice: those it ends with, those its features name, and those its
    // features change.
    let mut bodies: BTreeSet<usize> = kept_bodies
        .bodies
        .iter()
        .filter_map(|body| index.ids.get(body.id.as_str()).copied())
        .collect();
    for feature in &slice.features {
        let row = serde_json::to_value(feature).map_err(|err| err.to_string())?;
        let mut refs = Vec::new();
        strings(&row, &mut refs);
        for id in refs {
            bodies.extend(index.bodies(id));
        }
    }
    let mut candidates = Vec::new();
    for at in 0..rows.len() {
        let Some((_, content, position)) = state(at) else {
            continue;
        };
        let here = rank(position);
        if let Some(here) = here {
            candidates.push((here, at));
        }
        let base = match &content.base {
            StateBase::Empty => Some(0),
            StateBase::Current(position) => rank(position),
            StateBase::Evaluation(id) => by_id
                .get(id.as_str())
                .and_then(|at| state(*at))
                .and_then(|(_, _, position)| rank(position)),
        };
        // The difference between two states is the work of the members between them.
        let (Some(here), Some(base)) = (here, base) else {
            continue;
        };
        let (from, to) = (here.min(base), here.max(base));
        if !kept
            .keys()
            .any(|rank| (from..to).contains(&rank.saturating_sub(1)))
        {
            continue;
        }
        ir_retain::each_identity(&content.delta.records, &mut |id| {
            bodies.extend(index.bodies(id));
        });
        for record in &content.delta.removed {
            bodies.extend(index.bodies(removed_id(record)));
        }
    }
    candidates.sort_unstable();
    let ids: BTreeSet<usize> = bodies
        .iter()
        .filter_map(|body| index.reach.get(body))
        .flatten()
        .copied()
        .collect();
    let keep = |id: &str| index.ids.get(id).is_some_and(|id| ids.contains(id));
    let touched: BTreeSet<usize> = ids
        .iter()
        .filter_map(|id| index.touched.get(*id))
        .flatten()
        .copied()
        .collect();

    // One state per position of the slice's timeline. After a kept feature that is the state the
    // source holds there, else the first one it holds before the next kept feature. The members
    // left out before the first kept feature all stand at the timeline's start.
    let mut chosen: BTreeMap<usize, (usize, Position)> = BTreeMap::new();
    for &(at_rank, at) in &candidates {
        match kept.range(..=at_rank).next_back() {
            None => {
                chosen.insert(0, (at, Position::Start(timeline.container.clone())));
            }
            Some((&feature_rank, feature)) => {
                if let std::collections::btree_map::Entry::Vacant(entry) =
                    chosen.entry(feature_rank)
                {
                    let member = serde_json::from_value(Value::String((*feature).to_owned()))
                        .map_err(|err| err.to_string())?;
                    entry.insert((at, Position::After(Member::Feature(member))));
                }
            }
        }
    }

    // Each chosen state's chain back to the state its source chain starts from.
    let mut chains = Vec::new();
    for (at, position) in chosen.into_values() {
        let mut chain = vec![at];
        let mut seen = BTreeSet::from([at]);
        let mut current = at;
        let complete = loop {
            let Some(content) = rows.get(current).and_then(|row| row.content.as_ref()) else {
                break false;
            };
            match &content.base {
                StateBase::Empty => break true,
                StateBase::Current(_) => break index.extents.contains_key(&current),
                StateBase::Evaluation(id) => {
                    let Some(&base) = by_id.get(id.as_str()) else {
                        break false;
                    };
                    if !seen.insert(base) {
                        break false;
                    }
                    chain.push(base);
                    current = base;
                }
            }
        };
        if complete {
            chains.push((chain, position));
        }
    }
    // A state is written after the one it builds on, so a base is always one already written.
    chains.sort_by_key(|(chain, _)| chain.len());
    let mut written: BTreeSet<usize> = BTreeSet::new();
    let mut out = Vec::new();
    for (chain, position) in chains {
        let Some(&at) = chain.first() else { continue };
        let Some(row) = rows.get(at) else { continue };
        let split = chain
            .iter()
            .position(|link| written.contains(link))
            .unwrap_or(chain.len());
        let base = chain.get(split).and_then(|link| rows.get(*link));
        let mut difference = Difference::default();
        if base.is_none() {
            if let Some(extent) = chain.last().and_then(|root| index.extents.get(root)) {
                difference.records = ir_retain::geometry(&source.geometry, &|id| {
                    keep(id)
                        && index
                            .ids
                            .get(id)
                            .is_some_and(|id| extent.records.binary_search(id).is_ok())
                });
                difference.names = extent
                    .names
                    .iter()
                    .filter(|(entity, _)| keep(entity.id()))
                    .map(|(entity, entry)| (entity.clone(), Some(entry.clone())))
                    .collect();
            }
        }
        for link in chain.iter().take(split).rev() {
            if !touched.contains(link) {
                continue;
            }
            if let Some(content) = rows.get(*link).and_then(|row| row.content.as_ref()) {
                difference.apply(&content.delta, &keep);
            }
        }
        out.push(Evaluation {
            id: row.id.clone(),
            scope: timeline.scope.definition.clone(),
            configuration: timeline.scope.active_configuration.clone(),
            of: Evaluated::State(position),
            status: row.status,
            content: Some(StateContent {
                base: base.map_or(StateBase::Empty, |base| {
                    StateBase::Evaluation(base.id.clone())
                }),
                delta: difference.delta(base.is_none()),
            }),
            native_ref: row.native_ref.clone(),
        });
        written.insert(at);
    }
    Ok(out)
}
