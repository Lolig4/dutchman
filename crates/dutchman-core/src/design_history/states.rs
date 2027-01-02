//! The bodies the stored states of the design layer hold that the final geometry does not: the
//! body a feature made and a later feature consumed, and the earlier state of a body a later
//! feature changed.
//!
//! The design layer states each stored state as an evaluation of a position of the history: the
//! model after a member, or at the start of a container. The bodies a feature's input state
//! holds and its own state does not are the bodies it consumed; the bodies its own state holds
//! and its input state does not are the bodies it made. A body the final geometry does not hold,
//! or holds with other faces, exists only in these states, so a conversion that wants it reads
//! the state again through [`topology`].

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use cadmpeg_core::decode::ResourceLimits;
use cadmpeg_ir::design::container::Container;
use cadmpeg_ir::design::evaluation::{Evaluation, StateBase, StateDelta};
use cadmpeg_ir::design::feature::FeatureOperation;
use cadmpeg_ir::design::ids::{ContainerId, FeatureId};
use cadmpeg_ir::design::names::{GenerationRole, NameKind, TopoName};
use cadmpeg_ir::design::refs::{EntityRef, Evaluated, Member, Position};
use cadmpeg_ir::design::scope::DesignScope;
use cadmpeg_ir::document::Topology;
use cadmpeg_ir::geometry::procedural_surfaces::ProceduralSurfaceDefinition;
use cadmpeg_ir::queries::state_view::{EvaluationResolver, ResolvedState};
use cadmpeg_ir::CadIr;
use serde_json::{json, Value};

pub mod measures;
mod qualified;
mod recorded;
mod solved;
pub(crate) use recorded::{
    foreign_marks, mark_elsewhere, mark_foreign, mark_held_elsewhere, mark_moved, mark_settled,
};
pub use recorded::{takes_from_elsewhere, Recorded, RecordedBody};
pub use solved::solve_surfaces;

/// A body only a stored state of the history holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateBody {
    /// The body's id in the state that holds it.
    pub id: String,
    /// The body's name, when the state gives it one.
    pub name: Option<String>,
    /// The evaluation that holds the state.
    pub evaluation: String,
    /// The body of the final geometry this is an earlier state of, when the final geometry holds
    /// a body of the same id with other faces.
    pub state_of: Option<String>,
}

/// Where a feature stands: its scope, the position before it and the position after it.
struct Place<'a> {
    scope: &'a DesignScope,
    before: Position,
    after: Position,
    /// The nearest feature before this one in its own container whose end state is this
    /// feature's input state: the members between that feature and this one (sketches,
    /// datums, spreadsheets) leave the bodies as they are. `None` when the walk back reaches the
    /// start of the container or a nested container.
    input_after: Option<FeatureId>,
}

/// A feature's walk-out row: the feature, the position before it, the position after it, and
/// the feature its input state follows.
type Walked = (FeatureId, Position, Position, Option<FeatureId>);

/// The members of `container` in order, nested containers flattened, as `(feature, the position
/// before it, the position after it, the feature its input state follows)`. `bodyless` holds the
/// features that never change a body.
fn walk(
    containers: &BTreeMap<&str, &Container>,
    bodyless: &BTreeSet<&str>,
    id: &ContainerId,
    seen: &mut BTreeSet<String>,
    out: &mut Vec<Walked>,
    positions: &mut BTreeMap<Position, usize>,
) {
    if !seen.insert(id.as_str().to_owned()) {
        return;
    }
    let Some(container) = containers.get(id.as_str()) else {
        return;
    };
    let members: Vec<&Member> = match container {
        Container::Ordered { members, .. } => members.iter().collect(),
        // No order is stated in a container of another kind, so no position before a member of
        // it is.
        Container::Unordered { .. } | Container::Unstated { .. } => return,
    };
    let mut before = Position::Start(id.clone());
    positions.insert(before.clone(), out.len());
    let mut anchor: Option<FeatureId> = None;
    for member in members {
        let after = Position::After(member.clone());
        match member {
            Member::Feature(feature) => {
                out.push((
                    feature.clone(),
                    before.clone(),
                    after.clone(),
                    anchor.clone(),
                ));
                if !bodyless.contains(feature.as_str()) {
                    anchor = Some(feature.clone());
                }
            }
            Member::Container(inner) => {
                walk(containers, bodyless, inner, seen, out, positions);
                anchor = None;
            }
        }
        positions.insert(after.clone(), out.len());
        before = after;
    }
}

/// Timeline positions shared by all output lookups in one projection.
pub(super) struct OutputIndex<'a> {
    places: BTreeMap<String, Place<'a>>,
    bodyless: BTreeSet<&'a str>,
    named: BTreeMap<&'a str, Vec<String>>,
    positions: BTreeMap<Position, usize>,
    new_body_births: BTreeMap<String, (String, usize)>,
}

impl<'a> OutputIndex<'a> {
    pub(super) fn new(ir: &'a CadIr) -> Self {
        let containers: BTreeMap<&str, &Container> = ir
            .design
            .containers
            .iter()
            .map(|container| (container.id().as_str(), container))
            .collect();
        // Features that only state a sketch, a datum or a spreadsheet: the model after one is the
        // model before it.
        let bodyless: BTreeSet<&str> = ir
            .design
            .features
            .iter()
            .filter(|feature| {
                let generates_body = ir.design.names.entries().values().any(|entry| {
                    matches!(&entry.name, Some(TopoName::Generated {
                        kind: NameKind::Body, feature: producer, ..
                    }) if producer == &feature.id)
                });
                !generates_body
                    && matches!(
                        feature.definition.operation,
                        FeatureOperation::Sketch(_)
                            | FeatureOperation::SpatialSketch(_)
                            | FeatureOperation::Spreadsheet(_)
                            | FeatureOperation::Datum(_)
                    )
            })
            .map(|feature| feature.id.as_str())
            .collect();
        let mut places = BTreeMap::new();
        let mut positions = BTreeMap::new();
        let mut order = Vec::new();
        for scope in &ir.design.scopes {
            let first = order.len();
            let mut seen = BTreeSet::new();
            for root in &scope.roots {
                walk(
                    &containers,
                    &bodyless,
                    root,
                    &mut seen,
                    &mut order,
                    &mut positions,
                );
            }
            for (id, before, after, input_after) in order.iter().skip(first) {
                // The scan returned the first occurrence, including across scopes.
                places.entry(id.as_str().to_owned()).or_insert(Place {
                    scope,
                    before: before.clone(),
                    after: after.clone(),
                    input_after: input_after.clone(),
                });
            }
        }
        let mut named: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for (entity, entry) in ir.design.names.entries() {
            if let (
                EntityRef::Body(body),
                Some(TopoName::Generated {
                    kind: NameKind::Body,
                    feature,
                    role: Some(GenerationRole::Body),
                    ..
                }),
            ) = (entity, &entry.name)
            {
                named
                    .entry(feature.as_str())
                    .or_default()
                    .push(body.as_str().to_owned());
            }
        }
        let new_bodies: BTreeSet<&str> = ir
            .design
            .features
            .iter()
            .filter_map(|feature| {
                let FeatureOperation::Extrude(extrude) = &feature.definition.operation else {
                    return None;
                };
                let output = serde_json::to_value(&extrude.output).ok()?;
                (output.pointer("/boolean/kind").and_then(Value::as_str) == Some("new_body"))
                    .then_some(feature.id.as_str())
            })
            .collect();
        let mut new_body_births = BTreeMap::new();
        for (producer, bodies) in &named {
            if !new_bodies.contains(producer) {
                continue;
            }
            let Some(place) = places.get(*producer) else {
                continue;
            };
            let Some(rank) = positions.get(&place.after) else {
                continue;
            };
            for body in bodies {
                new_body_births.insert(
                    body.clone(),
                    (place.scope.definition.as_str().to_owned(), *rank),
                );
            }
        }
        Self {
            bodyless,
            places,
            named,
            positions,
            new_body_births,
        }
    }

    #[cfg(test)]
    pub(super) fn final_outputs(&self, ir: &CadIr, feature: &str) -> Vec<String> {
        StateIndex::new(ir).final_outputs(feature)
    }

    pub(super) fn named_outputs(&self, feature: &str) -> Vec<String> {
        if self.bodyless.contains(feature) {
            return Vec::new();
        }
        self.named.get(feature).cloned().unwrap_or_default()
    }
}

/// Borrowed evaluation lookups. Keep source order within buckets, including duplicate ids:
/// the former scans selected the first matching record.
struct Evaluations<'a> {
    /// The scopes with any evaluation at all.
    scopes: BTreeSet<&'a str>,
    ids: BTreeMap<&'a str, &'a Evaluation>,
    states: BTreeMap<(&'a str, u8, &'a str), Vec<&'a Evaluation>>,
    tools: BTreeMap<&'a str, Vec<&'a Evaluation>>,
    #[cfg(test)]
    visited: std::cell::Cell<usize>,
}

fn position_key(position: &Position) -> (u8, &str) {
    match position {
        Position::Start(id) => (0, id.as_str()),
        Position::After(Member::Feature(id)) => (1, id.as_str()),
        Position::After(Member::Container(id)) => (2, id.as_str()),
    }
}

impl<'a> Evaluations<'a> {
    fn new(evaluations: &'a [Evaluation]) -> Self {
        let mut index = Self {
            scopes: evaluations.iter().map(|e| e.scope.as_str()).collect(),
            ids: BTreeMap::new(),
            states: BTreeMap::new(),
            tools: BTreeMap::new(),
            #[cfg(test)]
            visited: std::cell::Cell::new(0),
        };
        for evaluation in evaluations {
            index
                .ids
                .entry(evaluation.id.as_str())
                .or_insert(evaluation);
            match &evaluation.of {
                Evaluated::State(position) if evaluation.content.is_some() => {
                    let (kind, id) = position_key(position);
                    index
                        .states
                        .entry((evaluation.scope.as_str(), kind, id))
                        .or_default()
                        .push(evaluation);
                }
                Evaluated::Tool(feature) => {
                    index
                        .tools
                        .entry(feature.as_str())
                        .or_default()
                        .push(evaluation);
                }
                _ => {}
            }
        }
        index
    }

    fn at(&self, scope: &DesignScope, position: &Position) -> Option<&'a Evaluation> {
        let (kind, id) = position_key(position);
        self.states
            .get(&(scope.definition.as_str(), kind, id))?
            .iter()
            .copied()
            .find(|evaluation| {
                #[cfg(test)]
                self.visited.set(self.visited.get() + 1);
                evaluation.configuration == scope.active_configuration
            })
    }
}

/// Stored evaluation records shared by all feature and body reads of one immutable document.
/// The bounded cache lives only for the caller's conversion.
pub struct StateIndex<'a> {
    #[cfg(test)]
    resolve_calls: std::cell::Cell<usize>,
    ir: &'a CadIr,
    outputs: OutputIndex<'a>,
    evaluations: Evaluations<'a>,
    resolved: RefCell<BTreeMap<String, Option<Rc<StoredState>>>>,
    cache_order: RefCell<VecDeque<String>>,
    resolver: RefCell<EvaluationResolver<'a>>,
    input_evaluations: BTreeMap<usize, Option<&'a Evaluation>>,
    /// The same evaluations by the scope that states them.
    scope_evaluations: BTreeMap<&'a str, BTreeMap<usize, Option<&'a Evaluation>>>,
    pinned_evaluations: BTreeMap<Position, Option<&'a Evaluation>>,
    results: RefCell<BTreeMap<String, Results>>,
    makers: Makers,
}

/// The feature after which each body of a stored state first exists. Finding it resolves every
/// state, so the indexes made for one document, also in several threads, can share it.
pub(crate) type Makers = Arc<OnceLock<BTreeMap<String, String>>>;

/// What [`StateIndex::read_results`] keeps of one feature.
struct Results {
    identity: Vec<String>,
    made: Vec<StateBody>,
    finals: Vec<String>,
    named: Vec<String>,
}

struct StoredState {
    sampled_input: OnceCell<Option<Value>>,
    body_names: OnceCell<BTreeMap<String, Option<String>>>,
    body_faces: RefCell<BTreeMap<String, BTreeSet<String>>>,
    state: Rc<ResolvedState>,
    shared_records: OnceCell<Rc<Topology>>,
    names: Vec<Value>,
    name_count: usize,
}

impl StoredState {
    fn faces(&self, body: &str) -> BTreeSet<String> {
        self.body_faces
            .borrow_mut()
            .entry(body.to_owned())
            .or_insert_with(|| faces(self.state.records(), body))
            .clone()
    }
}

impl<'a> StateIndex<'a> {
    /// Index the timeline once, sharing resolutions within a bounded conversion cache.
    pub fn new(ir: &'a CadIr) -> Self {
        let outputs = OutputIndex::new(ir);
        let mut input_evaluations = BTreeMap::new();
        let mut scope_evaluations: BTreeMap<&str, BTreeMap<usize, Option<&Evaluation>>> =
            BTreeMap::new();
        let mut pinned_evaluations = BTreeMap::new();
        let active_scopes: BTreeSet<_> = ir
            .design
            .scopes
            .iter()
            .map(|scope| (&scope.definition, &scope.active_configuration))
            .collect();
        for evaluation in &ir.design.evaluations {
            let Evaluated::State(position) = &evaluation.of else {
                continue;
            };
            if evaluation.content.is_none()
                || !active_scopes.contains(&(&evaluation.scope, &evaluation.configuration))
            {
                continue;
            }
            let Some(rank) = outputs.positions.get(position) else {
                continue;
            };
            pinned_evaluations
                .entry(position.clone())
                .and_modify(|entry| *entry = None)
                .or_insert(Some(evaluation));
            // Two evaluations at the same global boundary do not establish a unique input.
            input_evaluations
                .entry(*rank)
                .and_modify(|entry| *entry = None)
                .or_insert(Some(evaluation));
            scope_evaluations
                .entry(evaluation.scope.as_str())
                .or_default()
                .entry(*rank)
                .and_modify(|entry| *entry = None)
                .or_insert(Some(evaluation));
        }
        Self {
            #[cfg(test)]
            resolve_calls: std::cell::Cell::new(0),
            ir,
            outputs,
            evaluations: Evaluations::new(&ir.design.evaluations),
            resolved: RefCell::new(BTreeMap::new()),
            cache_order: RefCell::new(VecDeque::new()),
            resolver: RefCell::new(ir.evaluation_resolver().with_max_cached_states(0)),
            input_evaluations,
            scope_evaluations,
            pinned_evaluations,
            results: RefCell::new(BTreeMap::new()),
            makers: Makers::default(),
        }
    }

    /// This index with the makers another index of the same document found or will find.
    pub(crate) fn sharing(self, makers: &Makers) -> Self {
        Self {
            makers: Arc::clone(makers),
            ..self
        }
    }

    fn makers(&self) -> &BTreeMap<String, String> {
        self.makers.get_or_init(|| measures::makers(self))
    }

    /// Reads what the states around `feature` say it made, and keeps the answers of
    /// [`Self::identity_results`], [`Self::made_by`] and [`Self::final_outputs`]. The cache of
    /// states is bounded, so asking each of them for a whole long timeline in turn would resolve
    /// every state again each time; asking feature by feature resolves it once.
    pub(super) fn read_results(&self, feature: &str) {
        let results = Results {
            identity: self.identity_results(feature),
            made: self.made_by(feature),
            finals: self.final_outputs(feature),
            named: self.named_outputs(feature),
        };
        self.results
            .borrow_mut()
            .insert(feature.to_owned(), results);
    }

    fn resolve(&self, evaluation: &Evaluation) -> Option<Rc<StoredState>> {
        #[cfg(test)]
        self.resolve_calls.set(self.resolve_calls.get() + 1);
        // Match cadmpeg's first-record semantics for duplicate evaluation ids.
        let evaluation = self.evaluations.ids.get(evaluation.id.as_str()).copied()?;
        if let Some(state) = self.resolved.borrow().get(evaluation.id.as_str()) {
            return state.clone();
        }
        let most = most_sampled(self.ir.design.features.len());
        let limits = ResourceLimits::default();
        // Check the entire ancestry even for aliases (cycles, missing content and depth).
        let mut chain = Vec::new();
        let mut current = evaluation;
        let mut seen = BTreeSet::new();
        loop {
            if !seen.insert(current.id.as_str())
                || u64::try_from(chain.len()).ok()? > limits.max_state_chain_depth
            {
                return None;
            }
            chain.push(current);
            let content = current.content.as_ref()?;
            let StateBase::Evaluation(parent) = &content.base else {
                break;
            };
            current = self.evaluations.ids.get(parent.as_str()).copied()?;
        }
        // Validation must reach the root, but composition can start at the nearest
        // cached ancestor. This also keeps chains longer than the cache linear.
        if let Some(at) = chain
            .iter()
            .position(|item| self.resolved.borrow().contains_key(item.id.as_str()))
        {
            chain.truncate(at.checked_add(1)?);
        }
        let mut parent: Option<(&Evaluation, Rc<StoredState>)> = None;
        for item in chain.into_iter().rev() {
            let cached = self.resolved.borrow().get(item.id.as_str()).cloned();
            let state = if let Some(cached) = cached {
                cached?
            } else if item
                .content
                .as_ref()
                .is_some_and(|content| content.delta == StateDelta::default())
                && parent.as_ref().is_some_and(|(base, _)| {
                    base.scope == item.scope && base.configuration == item.configuration
                })
            {
                parent.as_ref()?.1.clone()
            } else {
                let state = if let Some((base, state)) = &parent {
                    self.resolver.borrow_mut().resolve_with_parent(
                        &base.id,
                        &state.state,
                        &item.id,
                        &limits,
                    )
                } else {
                    self.resolver.borrow_mut().resolve(&item.id, &limits)
                }
                .ok()?;
                Rc::new(StoredState {
                    sampled_input: OnceCell::new(),
                    body_names: OnceCell::new(),
                    body_faces: RefCell::new(BTreeMap::new()),
                    shared_records: OnceCell::new(),
                    name_count: state.names().len(),
                    names: state.names().iter().filter(|_| {
                        state.records().bodies.len() <= most
                            && state.records().faces.len() <= most
                            && state.names().len() <= most
                    }).map(|(entity, entry)| json!({"entity": entity, "name": entry.name, "native": entry.native})).collect(),
                    state: Rc::new(state),
                })
            };
            // Bound retained states, including aliases, to the resolver's existing ceiling.
            let mut cache = self.resolved.borrow_mut();
            if !cache.contains_key(item.id.as_str()) {
                let mut order = self.cache_order.borrow_mut();
                if cache.len() >= 64 {
                    if let Some(oldest) = order.pop_front() {
                        cache.remove(&oldest);
                    }
                }
                order.push_back(item.id.as_str().to_owned());
            }
            cache.insert(item.id.as_str().to_owned(), Some(state.clone()));
            parent = Some((item, state));
        }
        parent.map(|(_, state)| state)
    }

    /// Resolve a stored evaluation using this conversion's bounded shared cache.
    pub fn resolved_state(&self, evaluation: &Evaluation) -> Option<Rc<ResolvedState>> {
        self.resolve(evaluation).map(|stored| stored.state.clone())
    }

    /// Bodies made by a feature, using the shared state resolutions.
    /// The bodies a feature's tool result names without stating any geometry for them. They
    /// prove which body the feature made, and nothing about its shape.
    pub(super) fn identity_results(&self, feature: &str) -> Vec<String> {
        if let Some(results) = self.results.borrow().get(feature) {
            return results.identity.clone();
        }
        let Some(place) = self.outputs.places.get(feature) else {
            return Vec::new();
        };
        let mut found = BTreeSet::new();
        for evaluation in self.evaluations.tools.get(feature).into_iter().flatten() {
            if evaluation.scope != place.scope.definition
                || evaluation.configuration != place.scope.active_configuration
            {
                continue;
            }
            let Some(state) = self.resolve(evaluation) else {
                continue;
            };
            for body in &state.state.records().bodies {
                let id = body.id.as_str();
                if state.faces(id).is_empty() {
                    found.insert(id.to_owned());
                }
            }
        }
        found.into_iter().collect()
    }

    pub fn made_by(&self, feature: &str) -> Vec<StateBody> {
        if let Some(results) = self.results.borrow().get(feature) {
            return results.made.clone();
        }
        if self.outputs.bodyless.contains(feature) {
            return Vec::new();
        }
        let mut found = made_by_in(self, feature);
        // A producer may have both a state-transition output and a separately
        // captured tool result. Neither form of evidence replaces the other.
        let seen: BTreeSet<String> = found.iter().map(|body| body.id.clone()).collect();
        found.extend(self.captured_by(feature, seen));
        found
    }

    /// The bodies only a captured result of `feature`'s own tool holds: its complete result, as
    /// the producer stated it, rather than the state of the model where a later feature's input
    /// was sampled.
    pub fn made_by_tool(&self, feature: &str) -> Vec<StateBody> {
        self.captured_by(feature, BTreeSet::new())
    }

    fn captured_by(&self, feature: &str, mut seen: BTreeSet<String>) -> Vec<StateBody> {
        // A feature's unmerged tool can retain its full result after a later
        // input checkpoint replaces the model state at the same position.
        let Some(place) = self.outputs.places.get(feature) else {
            return Vec::new();
        };
        let tools = self
            .evaluations
            .tools
            .get(feature)
            .into_iter()
            .flatten()
            .copied()
            .filter(|evaluation| {
                matches!(&evaluation.of, Evaluated::Tool(id) if id.as_str() == feature)
                    && evaluation.scope == place.scope.definition
                    && evaluation.configuration == place.scope.active_configuration
            })
            .filter_map(|evaluation| Some((evaluation, self.resolve(evaluation)?)))
            .flat_map(|(evaluation, state)| {
                state
                    .state
                    .records()
                    .bodies
                    .iter()
                    .filter_map(|body| {
                        let id = body.id.as_str();
                        let held_faces = state.faces(id);
                        if held_faces.is_empty() {
                            return None;
                        }
                        let final_body = self
                            .ir
                            .geometry
                            .bodies
                            .iter()
                            .any(|body| body.id.as_str() == id);
                        if final_body
                            && held_faces == faces(&self.ir.geometry, id)
                            && recorded::same_place(&self.ir.geometry, state.state.records(), id)
                        {
                            return None;
                        }
                        Some(StateBody {
                            id: id.to_owned(),
                            name: body.name.clone(),
                            evaluation: evaluation.id.as_str().to_owned(),
                            state_of: final_body.then(|| id.to_owned()),
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .filter(|body| seen.insert(body.id.clone()));
        tools.collect()
    }
    /// Bodies consumed by a feature, using the shared state resolutions.
    pub fn consumed_by(&self, feature: &str) -> Vec<StateBody> {
        consumed_by_in(self, feature)
    }
    /// Records of a stored evaluation, resolved once for this index.
    pub fn records(&self, id: &str) -> Option<Rc<Topology>> {
        let evaluation = self.evaluations.ids.get(id)?;
        let state = self.resolve(evaluation)?;
        Some(
            state
                .shared_records
                .get_or_init(|| Rc::new(state.state.records().clone()))
                .clone(),
        )
    }
    /// Records held by a historical body.
    pub fn topology(&self, body: &StateBody) -> Option<Topology> {
        let evaluation = self.evaluations.ids.get(body.evaluation.as_str())?;
        Some(self.resolve(evaluation)?.state.records().clone())
    }
    pub(super) fn final_outputs(&self, feature: &str) -> Vec<String> {
        if let Some(results) = self.results.borrow().get(feature) {
            return results.finals.clone();
        }
        if self.outputs.bodyless.contains(feature) {
            return Vec::new();
        }
        final_outputs_at(self, self.outputs.places.get(feature))
    }
    pub(super) fn named_outputs(&self, feature: &str) -> Vec<String> {
        if let Some(results) = self.results.borrow().get(feature) {
            return results.named.clone();
        }
        if self.outputs.bodyless.contains(feature) {
            return Vec::new();
        }
        let local = self
            .outputs
            .places
            .get(feature)
            .and_then(|place| self.evaluations.at(place.scope, &place.after))
            .and_then(|evaluation| self.resolve(evaluation))
            .map(|state| {
                state
                    .names
                    .iter()
                    .filter_map(|entry| {
                        (entry.pointer("/entity/kind").and_then(Value::as_str) == Some("body")
                            && entry.pointer("/name/value/feature").and_then(Value::as_str)
                                == Some(feature))
                        .then(|| {
                            entry
                                .pointer("/entity/value")
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                        })
                        .flatten()
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if local.is_empty() {
            self.outputs.named_outputs(feature)
        } else {
            local
        }
    }
    /// A unique join witnessed by adjacent stored states: one body gains faces
    /// while retaining an earlier face, and every other body's face inventory stays put.
    pub(super) fn unique_join(&self, feature: &str) -> Option<String> {
        if self.outputs.bodyless.contains(feature) {
            return None;
        }
        let place = self.outputs.places.get(feature)?;
        let (_, before, input) = bodies_before(self, place)?;
        let (_, after, output) = bodies(self, place.scope, &place.after)?;
        if before.is_empty() || !before.keys().eq(after.keys()) {
            return None;
        }
        let mut target = None;
        for id in before.keys() {
            let old = input.faces(id);
            let new = output.faces(id);
            if old == new {
                continue;
            }
            if target.is_some() || old.is_disjoint(&new) || new.difference(&old).next().is_none() {
                return None;
            }
            target = Some(id.clone());
        }
        target
    }

    /// Exact equality of two uniquely stored, current states, including topology,
    /// names, ownership, membership, and placements. Missing content is no proof.
    pub(super) fn unchanged(&self, feature: &str) -> bool {
        let Some(place) = self.outputs.places.get(feature) else {
            return false;
        };
        // A stale base is not evidence, even if the endpoint claims to be current.
        if self.ir.design.evaluations.iter().any(|evaluation| {
            evaluation.scope == place.scope.definition
                && evaluation.configuration == place.scope.active_configuration
                && evaluation.status != cadmpeg_ir::design::evaluation::EvaluationStatus::Current
        }) {
            return false;
        }
        let unique = |position: &Position| {
            let mut matches = self.ir.design.evaluations.iter().filter(|evaluation| {
                evaluation.scope == place.scope.definition
                    && evaluation.configuration == place.scope.active_configuration
                    && evaluation.of == Evaluated::State(position.clone())
            });
            let evaluation = matches.next()?;
            if matches.next().is_some() || evaluation.content.is_none() {
                return None;
            }
            self.resolve(evaluation)
        };
        match (unique(&place.before), unique(&place.after)) {
            (Some(before), Some(after)) => before.state == after.state,
            _ => false,
        }
    }

    /// The bodies that exist right after `feature` and not right before it, final or not.
    /// Without a readable state before it, every body after it counts as new.
    pub(super) fn new_bodies(&self, feature: &str) -> Option<Vec<String>> {
        let place = self.outputs.places.get(feature)?;
        let (_, after, _) = bodies(self, place.scope, &place.after)?;
        let before = bodies_before(self, place)
            .map(|(_, bodies, _)| bodies)
            .unwrap_or_default();
        Some(
            after
                .into_keys()
                .filter(|id| !before.contains_key(id))
                .collect(),
        )
    }

    /// Counts of the stored model bodies immediately before and after a feature.
    pub fn body_counts(&self, feature: &str) -> Option<(usize, usize)> {
        let place = self.outputs.places.get(feature)?;
        let (_, before, _) = bodies_before(self, place)?;
        let (_, after, _) = bodies(self, place.scope, &place.after)?;
        Some((before.len(), after.len()))
    }
    /// Body inventory for a pattern, including states with several bodies so the
    /// mapper can report the ambiguity rather than falling back to final identities.
    pub(super) fn input_bodies(&self, feature: &str) -> Option<Value> {
        let place = self.outputs.places.get(feature)?;
        let (id, held, _) = bodies_before(self, place)?;
        Some(
            json!({"id":id,"input_of":feature,"bodies":held.into_keys().collect::<Vec<_>>(),
            "faces":[],"edges":[],"vertices":[],"edge_geometry":[],"face_owners":[],"face_geometry":[],"body_writers":[]}),
        )
    }
    pub(super) fn has_current_input(&self, feature: &str) -> bool {
        let Some(place) = self.outputs.places.get(feature) else {
            return false;
        };
        self.evaluations
            .at(place.scope, &place.before)
            .is_some_and(|evaluation| {
                evaluation.status == cadmpeg_ir::design::evaluation::EvaluationStatus::Current
                    && self.resolve(evaluation).is_some()
            })
    }

    /// Whether the design layer stores any evaluation in `feature`'s scope.
    pub(super) fn has_evaluations(&self, feature: &str) -> bool {
        self.outputs.places.get(feature).is_some_and(|place| {
            self.evaluations
                .scopes
                .contains(place.scope.definition.as_str())
        })
    }

    /// Whether the anchor has a stored state, without sampling or requiring body geometry.
    pub(crate) fn selection_has_anchor(&self, feature: &str, at: &Value) -> bool {
        let Some(place) = self.outputs.places.get(feature) else {
            return false;
        };
        let evaluation = match at.get("kind").and_then(Value::as_str) {
            Some("input") => self.evaluations.at(place.scope, &place.before),
            Some("pinned") => {
                let Some(position) = at
                    .get("value")
                    .and_then(|v| serde_json::from_value::<Position>(v.clone()).ok())
                else {
                    return false;
                };
                self.evaluations.at(place.scope, &position)
            }
            _ => return true,
        };
        evaluation.is_some_and(|evaluation| self.resolve(evaluation).is_some())
    }

    /// The exact stored input evaluation projected to selection topology.
    pub fn input_topology(&self, feature: &str) -> Option<Value> {
        input_topology_in(self, feature, None)
    }
    /// The edges of the state stored just after `feature`, by id: the body the feature left
    /// keeps every edge it did not take, which tells a blend whether it ran on past the edges
    /// its selection names. `None` where the design layer stores no state there.
    pub(super) fn result_edges(&self, feature: &str) -> Option<Value> {
        result_edges_in(self, feature)
    }
    /// The one face of the state `feature` starts from that lies on `surface`; none where no
    /// face does, or several do.
    pub(super) fn input_face_on(
        &self,
        feature: &str,
        surface: &cadmpeg_ir::geometry::SolvedSurfaceGeometry,
    ) -> Option<String> {
        let state = self.resolve(input_evaluation(self, feature, None)?)?;
        let records = state.state.records();
        let carriers: BTreeSet<&str> = records
            .surfaces
            .iter()
            .filter(|row| row.geometry.solved() == Some(surface))
            .map(|row| row.id.as_str())
            .collect();
        let mut faces = records
            .faces
            .iter()
            .filter(|face| carriers.contains(face.surface.as_str()));
        let face = faces.next()?;
        faces.next().is_none().then(|| face.id.as_str().to_owned())
    }
    /// A pinned selection names an exact position, never a nearest-state fallback.
    pub(super) fn pinned_input_topology(&self, feature: &str, at: &Value) -> Option<Value> {
        let position: Position = serde_json::from_value(at.get("value")?.clone()).ok()?;
        let mut topology = input_topology_in(self, feature, Some(&position))?;
        topology
            .as_object_mut()?
            .insert("selection_at".into(), at.clone());
        Some(topology)
    }
}

/// A stored state's evaluation id, body names by body id, and records.
type StateBodies = (String, BTreeMap<String, Option<String>>, Rc<StoredState>);

/// The bodies of the state of `scope` at `position`, with their names, when it is stored and
/// resolves.
fn bodies(index: &StateIndex<'_>, scope: &DesignScope, position: &Position) -> Option<StateBodies> {
    let evaluation = index.evaluations.at(scope, position)?;
    let state = index.resolve(evaluation)?;
    let named = state
        .body_names
        .get_or_init(|| {
            state
                .state
                .records()
                .bodies
                .iter()
                .map(|body| (body.id.as_str().to_owned(), body.name.clone()))
                .collect()
        })
        .clone();
    Some((evaluation.id.as_str().to_owned(), named, state))
}

/// The bodies the model holds before the feature at `place`. The steps between it and the last
/// feature that can change a body, such as a sketch, store no state of their own.
fn bodies_before(index: &StateIndex<'_>, place: &Place<'_>) -> Option<StateBodies> {
    if index.evaluations.at(place.scope, &place.before).is_some() {
        return bodies(index, place.scope, &place.before);
    }
    let last = Position::After(Member::Feature(place.input_after.clone()?));
    bodies(index, place.scope, &last)
}

/// The ids of the faces of `body` in `topology`.
fn faces(topology: &Topology, body: &str) -> BTreeSet<String> {
    let regions: BTreeSet<&str> = topology
        .regions
        .iter()
        .filter(|region| region.body.as_str() == body)
        .map(|region| region.id.as_str())
        .collect();
    let shells: BTreeSet<&str> = topology
        .shells
        .iter()
        .filter(|shell| regions.contains(shell.region.as_str()))
        .map(|shell| shell.id.as_str())
        .collect();
    topology
        .faces
        .iter()
        .filter(|face| shells.contains(face.shell.as_str()))
        .map(|face| face.id.as_str().to_owned())
        .collect()
}

/// The bodies the state after `feature` holds that the state before it does not, and the final
/// geometry does not hold either (or holds with other faces): the bodies the feature made that
/// only the history keeps. Empty when the design layer stores no state on either side of it.
pub fn made_by(ir: &CadIr, feature: &str) -> Vec<StateBody> {
    StateIndex::new(ir).made_by(feature)
}

fn made_by_in(index: &StateIndex<'_>, feature: &str) -> Vec<StateBody> {
    let ir = index.ir;
    let Some(place) = index.outputs.places.get(feature) else {
        return Vec::new();
    };
    let Some((evaluation, after, records)) = bodies(index, place.scope, &place.after) else {
        return Vec::new();
    };
    let before = bodies_before(index, place)
        .map(|(_, mut bodies, records)| {
            // An emptied body is absent: a later step that fills it makes it.
            bodies.retain(|id, _| !records.faces(id).is_empty());
            bodies
        })
        .unwrap_or_default();
    let mut found = Vec::new();
    for (id, name) in after {
        if before.contains_key(&id) {
            continue;
        }
        // A body the state names without any face states no shape: it is an identity, which
        // `identity_results` reports, and no body a conversion could read again.
        if records.faces(&id).is_empty() {
            continue;
        }
        let state_of = if ir.geometry.bodies.iter().any(|body| body.id.as_str() == id) {
            // The final geometry holds this body: the state is only of use when a later feature
            // has changed it. A move keeps every face and changes where they lie.
            if faces(&ir.geometry, &id) == records.faces(&id)
                && recorded::same_place(&ir.geometry, records.state.records(), &id)
            {
                continue;
            }
            Some(id.clone())
        } else {
            None
        };
        found.push(StateBody {
            id,
            name,
            evaluation: evaluation.clone(),
            state_of,
        });
    }
    found
}

/// Final bodies first appearing in the stored state after this feature. These are
/// ordinary output bindings, rather than historical bodies requiring an import.
#[cfg(test)]
pub(super) fn final_outputs(ir: &CadIr, feature: &str) -> Vec<String> {
    StateIndex::new(ir).final_outputs(feature)
}

fn final_outputs_at(index: &StateIndex<'_>, place: Option<&Place<'_>>) -> Vec<String> {
    let ir = index.ir;
    let Some(place) = place else {
        return Vec::new();
    };
    let Some((_, after, records)) = bodies(index, place.scope, &place.after) else {
        return Vec::new();
    };
    let before = bodies_before(index, place)
        .map(|(_, bodies, _)| bodies)
        .unwrap_or_default();
    after
        .into_keys()
        .filter(|id| {
            !before.contains_key(id)
                && ir.geometry.bodies.iter().any(|body| body.id.as_str() == id)
                && faces(&ir.geometry, id) == records.faces(id)
        })
        .collect()
}

/// Final bodies the design layer's name table states `feature` generated as a body. A source
/// with no stored states binds its parts through these names.
#[cfg(test)]
pub(super) fn named_outputs(ir: &CadIr, feature: &str) -> Vec<String> {
    ir.design
        .names
        .entries()
        .iter()
        .filter_map(|(entity, entry)| match (entity, &entry.name) {
            (
                EntityRef::Body(body),
                Some(TopoName::Generated {
                    kind: NameKind::Body,
                    feature: producer,
                    role: Some(GenerationRole::Body),
                    ..
                }),
            ) if producer.as_str() == feature => Some(body.as_str()),
            _ => None,
        })
        .filter(|id| {
            ir.geometry
                .bodies
                .iter()
                .any(|body| body.id.as_str() == *id)
        })
        .map(str::to_owned)
        .collect()
}

/// The bodies the state before `feature` holds that the state after it does not: the bodies the
/// feature consumed. Empty when the design layer stores no state on either side of it.
pub fn consumed_by(ir: &CadIr, feature: &str) -> Vec<StateBody> {
    StateIndex::new(ir).consumed_by(feature)
}

fn consumed_by_in(index: &StateIndex<'_>, feature: &str) -> Vec<StateBody> {
    let Some(place) = index.outputs.places.get(feature) else {
        return Vec::new();
    };
    let Some((_, after, _)) = bodies(index, place.scope, &place.after) else {
        return Vec::new();
    };
    let Some((evaluation, before, _)) = bodies_before(index, place) else {
        return Vec::new();
    };
    before
        .into_iter()
        .filter(|(id, _)| !after.contains_key(id))
        .map(|(id, name)| StateBody {
            id,
            name,
            evaluation: evaluation.clone(),
            state_of: None,
        })
        .collect()
}

/// The records of the stored state that holds `body`.
pub fn topology(ir: &CadIr, body: &StateBody) -> Option<Topology> {
    StateIndex::new(ir).topology(body)
}

/// The most edges of a stored input state the projection samples in a design with a long
/// history, and in any design.
const SAMPLED_EDGES: usize = 2_000;
const MOST_SAMPLED_EDGES: usize = 20_000;
/// The edges sampled for all steps together, which bounds what a short history may hold more of
/// in one state.
const SAMPLED_BY_ALL_STEPS: usize = 1_000_000;

/// The most bodies, faces, edges or names of one state sampled in a design with `steps` features.
fn most_sampled(steps: usize) -> usize {
    (SAMPLED_BY_ALL_STEPS / steps.max(1)).clamp(SAMPLED_EDGES, MOST_SAMPLED_EDGES)
}

/// The input topology of `feature` as the history mappers read it: the faces and edges of the
/// state stored just before it, with each edge sampled and the faces beside it named. A face
/// that borders an edge the projection cannot sample (a carrier other than a line or a circle)
/// is left out, so a pick of it is refused rather than read from a partial boundary. `None`
/// when the design layer stores no state before the feature, or the state exceeds the sampling bounds.
#[cfg(test)]
pub(crate) fn input_topology(ir: &CadIr, feature: &str) -> Option<Value> {
    StateIndex::new(ir).input_topology(feature)
}

fn input_evaluation<'a>(
    index: &StateIndex<'a>,
    feature: &str,
    pinned: Option<&Position>,
) -> Option<&'a Evaluation> {
    let place = index.outputs.places.get(feature)?;
    let rank = index.outputs.positions.get(&place.before)?;
    let evaluation = if let Some(position) = pinned {
        if index.outputs.positions.get(position)? > rank {
            return None;
        }
        (*index.pinned_evaluations.get(position)?)?
    } else {
        // A scope that states its own evaluations has its input among them: the nearest
        // earlier one of another component is that component's shape. Streams that state
        // none are connected only by the global order.
        let states = index
            .scope_evaluations
            .get(place.scope.definition.as_str())
            .unwrap_or(&index.input_evaluations);
        let (_, evaluation) = states.range(..=*rank).next_back()?;
        (*evaluation)?
    };
    Some(evaluation)
}

/// Full topology from the same input evaluation used by blend selection projection.
pub(super) fn blend_input(ir: &CadIr, feature: &str) -> Option<Value> {
    let index = StateIndex::new(ir);
    let evaluation = input_evaluation(&index, feature, None)?;
    let state = index.resolve(evaluation)?;
    serde_json::to_value(state.state.records()).ok()
}

fn input_topology_in(
    index: &StateIndex<'_>,
    feature: &str,
    pinned: Option<&Position>,
) -> Option<Value> {
    let place = index.outputs.places.get(feature)?;
    let evaluation = input_evaluation(index, feature, pinned)?;
    let state = index.resolve(evaluation)?;
    let most = most_sampled(index.ir.design.features.len());
    // A state past the sampling bound is never sampled. Decide that on the typed
    // records before copying them to JSON: the copy of a
    // whole assembly's geometry for each blend ran a large assembly out of memory.
    if state.state.records().bodies.is_empty()
        || state.state.records().bodies.len() > most
        || state.state.records().faces.len() > most
        || state.state.records().edges.len() > most
    {
        return None;
    }
    if state.name_count > most {
        return None;
    }
    if let Some(position) = pinned {
        let pin_rank = index.outputs.positions.get(position)?;
        // A complete capture is not proof of an input body when that body's
        // declared new-body extrude has not executed at the pinned position.
        if state.state.records().bodies.iter().any(|body| {
            index
                .outputs
                .new_body_births
                .get(body.id.as_str())
                .is_some_and(|(scope, birth)| {
                    scope == place.scope.definition.as_str() && birth > pin_rank
                })
        }) {
            return None;
        }
    }
    let mut state = state
        .sampled_input
        .get_or_init(|| sample_input(&state, most))
        .clone()?;
    let fields = state.as_object_mut()?;
    fields.insert(
        "id".to_owned(),
        json!(if pinned.is_some() {
            format!("{feature}:{}:design-input", evaluation.id.as_str())
        } else {
            format!("{feature}:design-input")
        }),
    );
    fields.insert("input_of".to_owned(), json!(feature));
    // The feature whose end state is the input the consumer reads, so a pick pinned
    // to that state is recognized as an input pick.
    if let (None, Some(previous), Some(fields)) =
        (pinned, &place.input_after, state.as_object_mut())
    {
        fields.insert("input_after".to_owned(), json!(previous.as_str()));
    }
    Some(state)
}

/// The edges of the state stored just after `feature`, with their geometry: one the feature ran
/// out into goes on shorter under another id.
fn result_edges_in(index: &StateIndex<'_>, feature: &str) -> Option<Value> {
    let place = index.outputs.places.get(feature)?;
    let evaluation = index.evaluations.at(place.scope, &place.after)?;
    let state = index.resolve(evaluation)?;
    let most = most_sampled(index.ir.design.features.len());
    let records = state.state.records();
    // A state without a body is no body this feature left.
    if records.bodies.is_empty()
        || records.edges.len() > most
        || records.faces.len() > most
        || records.bodies.len() > most
    {
        return None;
    }
    let sampled = state
        .sampled_input
        .get_or_init(|| sample_input(&state, most))
        .as_ref()?;
    Some(json!({
        "id": format!("{feature}:design-result"),
        "output_of": feature,
        "edges": sampled.get("edges")?,
        "edge_geometry": sampled.get("edge_geometry")?,
    }))
}

/// Geometry sampling depends only on the resolved state, not the requesting feature.
fn sample_input(state: &StoredState, most: usize) -> Option<Value> {
    let entity_names = &state.names;
    let records = state.state.records();
    // Only the arenas read below: the points and curves of a state are most of it.
    // The curves that surfaces are swept from, to read those surfaces by.
    let swept: BTreeSet<&str> = records
        .procedural_surfaces
        .iter()
        .filter_map(|made| match made.definition() {
            ProceduralSurfaceDefinition::Extrusion(swept) => Some(swept.directrix().as_str()),
            _ => None,
        })
        .collect();
    let mut rows = serde_json::to_value(Topology {
        bodies: records.bodies.clone(),
        regions: records.regions.clone(),
        shells: records.shells.clone(),
        faces: records.faces.clone(),
        loops: records.loops.clone(),
        coedges: records.coedges.clone(),
        edges: records.edges.clone(),
        surfaces: records.surfaces.clone(),
        curves: records
            .curves
            .iter()
            .filter(|curve| swept.contains(curve.id.as_str()))
            .cloned()
            .collect(),
        procedural_surfaces: records.procedural_surfaces.clone(),
        ..Topology::default()
    })
    .ok()?;
    solve_surfaces(&mut rows);
    let by_id = |arena: &str| -> BTreeMap<&str, &Value> {
        rows.get(arena)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|row| Some((row.get("id")?.as_str()?, row)))
            .collect()
    };
    let (bodies, faces, loops, coedges, surfaces) = (
        by_id("bodies"),
        by_id("faces"),
        by_id("loops"),
        by_id("coedges"),
        by_id("surfaces"),
    );
    let regions = by_id("regions");
    let shells = by_id("shells");
    let owner = |face: &str| -> Option<&str> {
        let shell = faces.get(face)?.get("shell")?.as_str()?;
        let region = shells.get(shell)?.get("region")?.as_str()?;
        let body = regions.get(region)?.get("body")?.as_str()?;
        bodies.contains_key(body).then_some(body)
    };
    if faces.len() > most {
        return None;
    }
    let text = |row: &Value, key: &str| row.get(key).and_then(Value::as_str).map(str::to_owned);
    // The faces each edge borders.
    let mut edge_faces: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for (&face, row) in &faces {
        let loop_ids: Vec<&Value> = match row.get("loops") {
            Some(set) if set.get("kind").and_then(Value::as_str) == Some("classified") => {
                let mut ids = vec![set.get("outer")?];
                ids.extend(set.get("inner")?.as_array()?);
                ids
            }
            Some(set) => set.get("loops")?.as_array()?.iter().collect(),
            None => return None,
        };
        for id in loop_ids {
            let ring = loops.get(id.as_str()?)?;
            for coedge in ring.pointer("/boundary/coedges")?.as_array()? {
                let edge = text(coedges.get(coedge.as_str()?)?, "edge")?;
                edge_faces.entry(edge).or_default().push(face);
            }
        }
    }
    // Wire edges are input geometry too, even when no face borders them.
    let stored_edges = by_id("edges");
    if stored_edges.len() > most {
        return None;
    }
    for edge in stored_edges.keys() {
        edge_faces.entry((*edge).to_owned()).or_default();
    }
    if edge_faces.len() > most {
        return None;
    }
    // All faces incident to each vertex, including faces reached through other
    // edges. Build this before sampling so an unread carrier cannot hide adjacency.
    let mut vertex_faces: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (edge, beside) in &edge_faces {
        if let Some(ends) = stored_edges
            .get(edge.as_str())
            .and_then(|row| row.get("ends"))
        {
            for at in ["start", "end"] {
                if let Some(vertex) = ends.get(at).and_then(Value::as_str) {
                    vertex_faces
                        .entry(vertex)
                        .or_default()
                        .extend(beside.iter().copied());
                }
            }
        }
    }
    let mut sampled = Vec::new();
    let mut unsampled: BTreeSet<&str> = BTreeSet::new();
    let carriers = crate::input_edges::Carriers::new(records);
    let placements: BTreeMap<&str, _> = records
        .bodies
        .iter()
        .rev()
        .map(|row| {
            let placed = row.transform;
            (
                row.id.as_str(),
                placed.unwrap_or_else(cadmpeg_ir::transform::Transform::identity),
            )
        })
        .collect();
    for (edge, beside) in &edge_faces {
        // Shared carriers can border faces from different bodies. Sampling is
        // unambiguous only when those bodies have the same placement. A wire edge
        // borders no face, so every body of the state is a candidate for it.
        let owning: Vec<&str> = if beside.is_empty() {
            bodies.keys().copied().collect()
        } else {
            beside.iter().filter_map(|face| owner(face)).collect()
        };
        let first_body = bodies.keys().next().copied()?;
        let edge_body = owning.first().copied().unwrap_or(first_body);
        let same_placement = owning
            .iter()
            .all(|body| placements.get(body) == placements.get(edge_body));
        match same_placement
            .then(|| crate::input_edges::sample(&carriers, edge, edge_body))
            .flatten()
        {
            Some(mut sample) => {
                if let Some(fields) = sample.as_object_mut() {
                    fields.insert("faces".to_owned(), json!(beside));
                    // Which vertex each sampled end is, for selections that name a vertex.
                    if let Some(ends) = stored_edges.get(edge.as_str()).and_then(|e| e.get("ends"))
                    {
                        fields.insert("ends_vertices".to_owned(), ends.clone());
                        let at = |key: &str| {
                            ends.get(key)
                                .and_then(Value::as_str)
                                .and_then(|id| vertex_faces.get(id))
                                .into_iter()
                                .flatten()
                                .copied()
                                .collect::<Vec<_>>()
                        };
                        fields.insert(
                            "ends_faces".to_owned(),
                            json!({"start": at("start"), "end": at("end")}),
                        );
                    }
                }
                sampled.push(sample);
            }
            None => unsampled.extend(beside.iter().copied()),
        }
    }
    let mut kept = Vec::new();
    let mut face_geometry = Vec::new();
    let mut owners = Vec::new();
    for (&face, row) in &faces {
        if let Some(body) = owner(face) {
            owners.push(json!({"face": face, "body": body}));
        }
        if unsampled.contains(face) {
            continue;
        }
        let Some(surface) = text(row, "surface")
            .and_then(|id| surfaces.get(id.as_str()).copied())
            .and_then(|surface| surface.pointer("/geometry/value"))
        else {
            continue;
        };
        let reversed = match row.get("sense").and_then(Value::as_str) {
            Some("forward") => false,
            Some("reversed") => true,
            _ => continue,
        };
        kept.push(face);
        face_geometry.push(json!({"face": face, "surface": surface, "reversed": reversed}));
    }
    let edges: Vec<&str> = edge_faces.keys().map(String::as_str).collect();
    Some(json!({
        "bodies": bodies.keys().collect::<Vec<_>>(),
        "faces": kept, "edges": edges, "edge_geometry": sampled, "entity_names": entity_names,
        "face_geometry": face_geometry, "face_owners": owners,
        "body_writers": [], "vertices": [],
    }))
}

#[cfg(test)]
mod tests;
