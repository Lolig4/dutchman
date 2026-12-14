//! The parts of a decoded design, numbered, so one can be looked at, converted or reported on
//! alone.
//!
//! A design that places components is read as an [`Assembly`] of part models; a sub-assembly
//! is a part whose model holds an assembly of its own. Every part gets a number, counted from
//! 1 in the order [`catalog`] lists them: a part, then (when it is a sub-assembly) the parts
//! inside it, then the next part beside it. The number depends only on the design's
//! structure, so it is the same on every run and every machine, and it says nothing about
//! the part: it is what `dutchman diagnose` reports and `dutchman convert --part` takes.
//!
//! A design that places no components is one part, number 1.
//!
//! A part's history can be cut short too: [`stop_at_feature`] keeps its first N features and
//! leaves its stored shape alone, so writing it again tries the history up to feature N. N
//! counts the features in timeline order, leaving out those the source suppresses
//! ([`history_length`] says how many there are).
//!
//! Part names are private. [`PartInfo::name`] is for the key that stays on the user's
//! machine, never for anything shared.

use cadmpeg_ir::design::evaluation::{StateBase, StateContent, StateDelta};
use cadmpeg_ir::design::refs::Member;
use cadmpeg_ir::report::strictness::Strictness;
use serde_json::Value;

use crate::{Assembly, Model};

/// One numbered part of a design.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartInfo {
    /// Its number, from 1.
    pub number: usize,
    /// The number of the sub-assembly that holds it, when one does.
    pub parent: Option<usize>,
    /// How many sub-assemblies it sits inside.
    pub depth: usize,
    /// Whether it is a sub-assembly: it holds other parts.
    pub assembly: bool,
    /// How many bodies it holds itself.
    pub bodies: usize,
    /// How many entities (bodies, faces, edges, features, sketches…) it holds itself.
    pub entities: u64,
    /// The same for it and everything inside it.
    pub subtree_entities: u64,
    /// Its name in the design. Private: keep it on this machine.
    pub name: String,
}

/// Why a part number cannot be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SelectError {
    /// The design has no such part.
    Missing { number: usize, total: usize },
    /// The part only holds other parts, and has no geometry of its own.
    HoldsOnly { number: usize },
}

impl std::fmt::Display for SelectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing { number, total } if *total == 0 => {
                write!(f, "there is no part {number}: this design has no parts")
            }
            Self::Missing { number, total } => write!(
                f,
                "there is no part {number}: this design has {total} {} (numbered 1 to {total}, \
                 as `dutchman diagnose` numbers them)",
                if *total == 1 { "part" } else { "parts" }
            ),
            Self::HoldsOnly { number } => write!(
                f,
                "part {number} only holds other parts and has no geometry of its own; add \
                 --with-children to convert it with the parts inside it, or choose one of them"
            ),
        }
    }
}

/// The entities a model holds (its bodies, faces, edges, features, sketches and the rest of
/// CADIR's arenas), as a size to rank parts by.
pub fn entity_count(model: &Model) -> u64 {
    let m = &model.ir.model;
    let g = &model.ir.geometry;
    let mut total = 0usize;
    macro_rules! count { ($($arena:ident),+ $(,)?) => { $( total = total.saturating_add(g.$arena.len()); )+ }; }
    count!(
        bodies, regions, shells, faces, loops, coedges, edges, vertices, points, curves, surfaces,
        pcurves,
    );
    macro_rules! count { ($($arena:ident),+ $(,)?) => { $( total = total.saturating_add(m.$arena.len()); )+ }; }
    count!(product_definitions, occurrences);
    let d = &model.ir.design;
    total = total.saturating_add(d.features.len());
    total = total.saturating_add(d.sketches.len());
    total = total.saturating_add(d.parameters.len());
    total as u64
}

/// Every part of `model`, in number order.
pub fn catalog(model: &Model) -> Vec<PartInfo> {
    let mut out = Vec::new();
    match &model.assembly {
        None => out.push(PartInfo {
            number: 1,
            parent: None,
            depth: 0,
            assembly: false,
            bodies: model.ir.geometry.bodies.len(),
            entities: entity_count(model),
            subtree_entities: entity_count(model),
            name: model.name.clone(),
        }),
        Some(assembly) => list(assembly, None, 0, &mut out),
    }
    out
}

fn list(assembly: &Assembly, parent: Option<usize>, depth: usize, out: &mut Vec<PartInfo>) {
    for part in &assembly.parts {
        let number = out.len() + 1;
        let at = out.len();
        out.push(PartInfo {
            number,
            parent,
            depth,
            assembly: part.assembly.is_some(),
            bodies: part.ir.geometry.bodies.len(),
            entities: entity_count(part),
            subtree_entities: 0,
            name: part.name.clone(),
        });
        if let Some(inner) = &part.assembly {
            list(inner, Some(number), depth + 1, out);
        }
        let inside: u64 = out.iter().skip(at + 1).map(|p| p.entities).sum();
        if let Some(this) = out.get_mut(at) {
            this.subtree_entities = this.entities.saturating_add(inside);
        }
    }
}

/// The model of part `number` alone: its bodies and their history. With `children`, a
/// sub-assembly is kept with the parts inside it; without, only what it holds itself.
pub fn select(model: &Model, number: usize, children: bool) -> Result<Model, SelectError> {
    let total = catalog(model).len();
    let missing = SelectError::Missing { number, total };
    if number == 0 || number > total {
        return Err(missing);
    }
    let Some(assembly) = &model.assembly else {
        return Ok(model.clone());
    };
    let mut seen = 0usize;
    let part = walk(assembly, number, &mut seen).ok_or(missing)?;
    let Some(inner) = &part.assembly else {
        let mut alone = part.clone();
        alone.assembly = None;
        return Ok(alone);
    };
    if children {
        return Ok(part.clone());
    }
    match inner.own_part.and_then(|at| inner.parts.get(at)) {
        Some(own) => {
            let mut alone = own.clone();
            alone.assembly = None;
            Ok(alone)
        }
        None => Err(SelectError::HoldsOnly { number }),
    }
}

/// How many features of `model`'s history a conversion would try: those of its design layer's
/// timeline that are not suppressed.
pub fn history_length(model: &Model) -> usize {
    if let Some(order) = reader_order(model) {
        return order.iter().filter(|(_, suppressed)| !suppressed).count();
    }
    let suppressed = crate::contents::suppressed(model);
    let Ok(view) = crate::ir_read::ReadView::new(&model.ir) else {
        return 0;
    };
    let scopes: Vec<String> = view
        .design()
        .rows("scopes")
        .iter()
        .filter_map(|row| row.get("definition").and_then(Value::as_str))
        .map(str::to_owned)
        .collect();
    scopes
        .iter()
        .flat_map(|definition| crate::design_history::timeline_read(&view, definition))
        .map(|timeline| timeline.members.len())
        .sum::<usize>()
        .saturating_sub(suppressed.len())
}

/// Why a history cannot be cut at a feature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PastTheEnd {
    /// The feature asked for.
    pub number: usize,
    /// How many features the history has.
    pub total: usize,
    /// Why a feature the history has cannot be cut after: its design layer does not state one
    /// order of its features, or the cut would break a record that is kept.
    pub refused: Option<String>,
}

impl std::fmt::Display for PastTheEnd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(why) = &self.refused {
            return write!(
                f,
                "the history cannot be cut after feature {} of {}: {why}",
                self.number, self.total
            );
        }
        write!(
            f,
            "there is no feature {}: this history has {} {}",
            self.number,
            self.total,
            if self.total == 1 {
                "feature"
            } else {
                "features"
            }
        )
    }
}

impl std::error::Error for PastTheEnd {}

/// `model` with its history cut after feature `number`: the features before it and that one
/// stay (with any suppressed feature among them), and those after it go. 0 leaves no history.
/// The stored shape stays as it is, so a failure in the stored shape fails at every `number`.
pub fn stop_at_feature(model: &Model, number: usize) -> Result<Model, PastTheEnd> {
    let mut cut = model.clone();
    cut_history(&mut cut, number)?;
    Ok(cut)
}

fn cut_history(model: &mut Model, number: usize) -> Result<(), PastTheEnd> {
    let total = history_length(model);
    if number > total {
        return Err(PastTheEnd {
            number,
            total,
            refused: None,
        });
    }
    if number == total {
        return Ok(());
    }
    if let Some(order) = reader_order(model) {
        cut_reader_rows(model, &order, number);
        return Ok(());
    }
    if number == 0 {
        model.ir.design = Default::default();
        return Ok(());
    }
    let refuse = |why: String| PastTheEnd {
        number,
        total,
        refused: Some(why),
    };
    let Some((definition, order)) = timeline(model) else {
        return Err(refuse(
            "the design layer does not state one order of its features".to_owned(),
        ));
    };
    // The features after the one asked for, counting only those the source does not suppress,
    // are the ones that go. A suppressed feature before that one stays.
    let suppressed = crate::contents::suppressed(model);
    let mut active = 0usize;
    let mut last = None;
    for (at, _) in order.iter().enumerate() {
        if suppressed.contains(&(at as u64)) {
            continue;
        }
        active += 1;
        if active == number {
            last = Some(at);
            break;
        }
    }
    let Some(last) = last else {
        return Err(refuse("that feature is not on the timeline".to_owned()));
    };
    let mut ir = model.ir.clone();
    let mut doomed = Vec::new();
    for id in order.iter().skip(last.saturating_add(1)) {
        let Some(feature) = ir
            .design
            .features
            .iter()
            .find(|feature| feature.id.as_str() == id)
        else {
            return Err(refuse(format!(
                "the timeline names {id}, which is not stated"
            )));
        };
        doomed.push(Member::Feature(feature.id.clone()));
    }
    release_finished_shape(&mut ir, &definition).map_err(&refuse)?;
    let mut editor = ir
        .edit(&Strictness::default())
        .map_err(|why| refuse(why.to_string()))?;
    for member in doomed.iter().rev() {
        editor
            .remove_member(member)
            .map_err(|why| refuse(why.to_string()))?;
    }
    model.ir = ir;
    Ok(())
}

/// States that no feature of the scope `definition` makes the finished shape, so features can
/// be removed from the end of the history while that shape stays. A scope's current state is the one after its last
/// feature. Left in place, it would come to describe the feature the cut ends at, whose own
/// stored state says otherwise, and cadmpeg refuses two states for one moment.
///
/// Fusion, Inventor and SolidWorks files describe earlier states as changes from the finished
/// one. Those based on it directly get their records in full first, so every state still
/// resolves to what it did.
fn release_finished_shape(ir: &mut cadmpeg_ir::CadIr, definition: &str) -> Result<(), String> {
    use cadmpeg_ir::process::state::ProcessBase;
    let on_finished = |base: &StateBase| matches!(base, StateBase::Current(_));
    if ir.process.states.iter().any(|state| {
        state.content.as_ref().is_some_and(
            |content| matches!(&content.base, ProcessBase::Design(base) if on_finished(base)),
        )
    }) {
        return Err("a manufacturing step is based on the finished shape".to_owned());
    }
    let limits = cadmpeg_core::decode::ResourceLimits::default();
    let mut whole = Vec::new();
    let mut resolver = ir.evaluation_resolver();
    for (at, evaluation) in ir.design.evaluations.iter().enumerate() {
        let Some(content) = &evaluation.content else {
            continue;
        };
        if evaluation.scope.as_str() != definition || !on_finished(&content.base) {
            continue;
        }
        let state = resolver
            .resolve(&evaluation.id, &limits)
            .map_err(|why| why.to_string())?;
        let stated = &content.delta;
        whole.push((
            at,
            StateContent {
                base: StateBase::Empty,
                delta: StateDelta {
                    removed: Vec::new(),
                    names: some_values(state.names()),
                    // What the state itself says of owners and members; the rest still follows
                    // from the product definitions, which the cut leaves alone.
                    owners: without_removals(&stated.owners),
                    members: without_removals(&stated.members),
                    instance_bodies: some_values(state.instance_bodies()),
                    poses: some_values(state.poses()),
                    records: state.into_records(),
                },
            },
        ));
    }
    drop(resolver);
    for (at, content) in whole {
        if let Some(evaluation) = ir.design.evaluations.get_mut(at) {
            evaluation.content = Some(content);
        }
    }
    for scope in &mut ir.design.scopes {
        if scope.definition.as_str() != definition {
            continue;
        }
        for current in std::mem::take(&mut scope.current) {
            scope.unproduced.extend(current.bodies);
        }
    }
    Ok(())
}

/// `map` as entries a state sets.
fn some_values<K: Ord + Clone, V: Clone>(
    map: &std::collections::BTreeMap<K, V>,
) -> std::collections::BTreeMap<K, Option<V>> {
    map.iter()
        .map(|(key, value)| (key.clone(), Some(value.clone())))
        .collect()
}

/// `map` without the entries that only take one away from a state's base.
fn without_removals<K: Ord + Clone, V: Clone>(
    map: &std::collections::BTreeMap<K, Option<V>>,
) -> std::collections::BTreeMap<K, Option<V>> {
    map.iter()
        .filter(|(_, value)| value.is_some())
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

/// The arena of the Onshape bundle reader's own history rows that holds its features.
const READER_FEATURES: &str = "features";

/// The storage ids of the features Dutchman's own Onshape reader keeps in the document's native
/// records, in history order, with whether each is suppressed. A conversion maps those rows
/// instead of the design layer's, so they decide where its history ends. `None` when no such
/// reader made the model.
fn reader_order(model: &Model) -> Option<Vec<(String, bool)>> {
    let namespace = model.ir.native.namespace_any("onshape")?;
    let (_, records) = namespace
        .arenas()
        .iter()
        .find(|(name, _)| name.as_str() == READER_FEATURES)?;
    let mut order: Vec<_> = records
        .iter()
        .map(|record| {
            let ordinal = record.field("ordinal").and_then(|value| value.as_u64());
            let suppressed = record.field("suppressed").and_then(|value| value.as_bool());
            (ordinal, record.id().to_owned(), suppressed == Some(true))
        })
        .collect();
    order.sort();
    Some(
        order
            .into_iter()
            .map(|(_, id, suppressed)| (id, suppressed))
            .collect(),
    )
}

/// Cuts the Onshape bundle reader's rows after the unsuppressed feature `number` (none stay at
/// 0). The design layer beside them describes the whole history, so it goes: nothing converts
/// from it here, and it would still name the features that were cut.
fn cut_reader_rows(model: &mut Model, order: &[(String, bool)], number: usize) {
    let mut active = 0usize;
    let mut kept = std::collections::BTreeSet::new();
    for (id, suppressed) in order {
        if active == number {
            break;
        }
        if !suppressed {
            active += 1;
        }
        kept.insert(id.as_str());
    }
    let namespace = model
        .ir
        .native
        .namespace_any_mut(cadmpeg_ir::codec_id!("onshape"));
    for (name, records) in namespace.arenas_mut() {
        if name.as_str() == READER_FEATURES {
            records.retain(|record| kept.contains(record.id()));
        }
    }
    model.ir.design = Default::default();
}

/// The scope that holds `model`'s history and its features in order, when the design layer
/// states one timeline for the whole design.
fn timeline(model: &Model) -> Option<(String, Vec<String>)> {
    let view = crate::ir_read::ReadView::new(&model.ir).ok()?;
    let mut found = None;
    for scope in view.design().rows("scopes") {
        let definition = scope.get("definition").and_then(Value::as_str)?;
        for timeline in crate::design_history::timeline_read(&view, definition) {
            if found.is_some() {
                return None;
            }
            found = Some((definition.to_owned(), timeline.members));
        }
    }
    found
}

/// A sub-assembly's parts, or the design's, around part `number`.
fn holder<'a>(
    owner: &'a Model,
    assembly: &'a Assembly,
    number: usize,
    seen: &mut usize,
) -> Option<(&'a Model, &'a Assembly, usize)> {
    for (at, part) in assembly.parts.iter().enumerate() {
        *seen += 1;
        if *seen == number {
            return Some((owner, assembly, at));
        }
        if let Some(inner) = &part.assembly {
            if let Some(found) = holder(part, inner, number, seen) {
                return Some(found);
            }
        }
    }
    None
}

/// Part `number` with the parts listed either side of it in what holds it, each where it is
/// placed and with no joints between them, its history cut after feature `stop_at` when given.
/// A design of one part is that part.
pub fn with_neighbours(
    model: &Model,
    number: usize,
    stop_at: Option<usize>,
) -> Result<Model, NeighbourError> {
    let total = catalog(model).len();
    let missing = NeighbourError::Part(SelectError::Missing { number, total });
    if number == 0 || number > total {
        return Err(missing);
    }
    let Some(assembly) = &model.assembly else {
        return match stop_at {
            Some(stop_at) => stop_at_feature(model, stop_at).map_err(NeighbourError::Feature),
            None => Ok(model.clone()),
        };
    };
    let mut seen = 0usize;
    let (owner, assembly, at) = holder(model, assembly, number, &mut seen).ok_or(missing)?;
    let wanted = at.saturating_sub(1)..=at.saturating_add(1);
    let mut parts = Vec::new();
    let mut definitions = Vec::new();
    let mut identities = Vec::new();
    let mut moved = vec![None; assembly.parts.len()];
    for (index, part) in assembly.parts.iter().enumerate() {
        if !wanted.contains(&index) {
            continue;
        }
        if let Some(slot) = moved.get_mut(index) {
            *slot = Some(parts.len());
        }
        let mut part = part.clone();
        if index == at {
            if let Some(stop_at) = stop_at {
                cut_history(&mut part, stop_at).map_err(NeighbourError::Feature)?;
            }
        }
        parts.push(part);
        definitions.push(assembly.definitions.get(index).cloned().flatten());
        // A part cut short is no longer the same as another with its identity.
        let cut = index == at && stop_at.is_some();
        identities.push(
            assembly
                .identities
                .get(index)
                .cloned()
                .flatten()
                .filter(|_| !cut),
        );
    }
    let placements = assembly
        .placements
        .iter()
        .filter_map(|placement| {
            let part = moved.get(placement.part).copied().flatten()?;
            let mut placement = placement.clone();
            placement.part = part;
            Some(placement)
        })
        .collect();
    let mut view = owner.clone();
    view.assembly = Some(Assembly {
        own_part: assembly
            .own_part
            .and_then(|part| moved.get(part).copied().flatten()),
        parts,
        definitions,
        identities,
        placements,
        joints: Vec::new(),
        links: Vec::new(),
        left_out: Vec::new(),
        held: Vec::new(),
        joint_notes: Vec::new(),
        stored_placements: Vec::new(),
    });
    Ok(view)
}

/// Why [`with_neighbours`] has no view to give.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NeighbourError {
    /// The design has no such part.
    Part(SelectError),
    /// Its history has no such feature.
    Feature(PastTheEnd),
}

impl std::fmt::Display for NeighbourError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Part(why) => why.fmt(f),
            Self::Feature(why) => why.fmt(f),
        }
    }
}

fn walk<'a>(assembly: &'a Assembly, number: usize, seen: &mut usize) -> Option<&'a Model> {
    for part in &assembly.parts {
        *seen += 1;
        if *seen == number {
            return Some(part);
        }
        if let Some(inner) = &part.assembly {
            if let Some(found) = walk(inner, number, seen) {
                return Some(found);
            }
        }
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    use crate::design_history::tests::{
        blind, cut, design_only, extrude, feature, feature_id, new_body, square_sketch,
    };
    use serde_json::json;

    /// A model whose history holds `Base`, `Hole` (suppressed in the source), `Pocket`, then
    /// `Slot`, each the extrusion of a sketch it owns, in timeline order.
    fn with_history() -> Model {
        let mut hole = feature(2, "Hole", extrude(2, Some(blind(2.0)), cut()));
        hole["suppressed"] = json!({"kind": "literal", "value": true});
        let ir = design_only(
            vec![
                feature(1, "Base", extrude(1, Some(blind(5.0)), new_body())),
                hole,
                feature(3, "Pocket", extrude(3, Some(blind(1.0)), cut())),
                feature(4, "Slot", extrude(4, Some(blind(1.0)), cut())),
            ],
            vec![
                square_sketch(1, 1),
                square_sketch(2, 2),
                square_sketch(3, 3),
                square_sketch(4, 4),
            ],
            None,
        );
        Model {
            ir,
            fidelity: None,
            name: "part".to_owned(),
            source_file: None,
            assembly: None,
            source_step: None,
            merge_bodies: false,
            openscad: None,
            configuration_geometry: Default::default(),
        }
    }

    fn names(model: &Model) -> Vec<String> {
        let view = crate::ir_read::ReadView::new(&model.ir).unwrap();
        let mut named = Vec::new();
        for scope in view.design().rows("scopes") {
            let definition = scope["definition"].as_str().unwrap();
            for timeline in crate::design_history::timeline_read(&view, definition) {
                for id in timeline.members {
                    let feature = view
                        .design()
                        .rows("features")
                        .iter()
                        .find(|row| row["id"] == id.as_str())
                        .unwrap();
                    named.push(feature["name"].as_str().unwrap().to_owned());
                }
            }
        }
        named
    }

    fn timeline_order(model: &Model) -> Option<Vec<String>> {
        timeline(model).map(|(_, order)| order)
    }

    /// The state each evaluation of `ir` resolves to, by what it is the state of.
    fn stored_states(
        ir: &cadmpeg_ir::CadIr,
    ) -> Vec<(
        cadmpeg_ir::design::refs::Evaluated,
        cadmpeg_ir::document::Topology,
    )> {
        let limits = cadmpeg_core::decode::ResourceLimits::default();
        let mut resolver = ir.evaluation_resolver();
        ir.design
            .evaluations
            .iter()
            .filter(|evaluation| evaluation.content.is_some())
            .map(|evaluation| {
                let state = resolver.resolve(&evaluation.id, &limits).unwrap();
                (evaluation.of.clone(), state.into_records())
            })
            .collect()
    }

    fn errors(ir: &cadmpeg_ir::CadIr) -> usize {
        cadmpeg_ir::validate::validate_neutral(ir)
            .unwrap()
            .findings
            .iter()
            .filter(|finding| finding.severity >= cadmpeg_ir::report::Severity::Error)
            .count()
    }

    /// Cuts `part` after each of its features. The finished shape stays, no error is added, and
    /// every kept feature keeps the stored state after it, the last one included.
    fn cuts_everywhere(part: &Model) {
        use cadmpeg_ir::design::refs::{Evaluated, Position};
        let whole = stored_states(&part.ir);
        let before = errors(&part.ir);
        let total = history_length(part);
        assert!(total > 1);
        for number in 0..=total {
            let cut =
                stop_at_feature(part, number).unwrap_or_else(|why| panic!("cut {number}: {why}"));
            assert_eq!(history_length(&cut), number);
            assert_eq!(cut.ir.geometry, part.ir.geometry);
            if number == 0 {
                continue;
            }
            assert!(errors(&cut.ir) <= before, "cut {number} adds an error");
            let kept = timeline_order(&cut).unwrap();
            let stays = |of: &Evaluated| match of {
                Evaluated::State(Position::After(Member::Feature(id))) => {
                    kept.iter().any(|feature| feature == id.as_str())
                }
                Evaluated::State(Position::Start(_)) => true,
                Evaluated::Tool(id) => kept.iter().any(|feature| feature == id.as_str()),
                Evaluated::State(Position::After(Member::Container(_))) => false,
            };
            let expected: Vec<_> = whole.iter().filter(|(of, _)| stays(of)).cloned().collect();
            let mut left = stored_states(&cut.ir);
            left.retain(|(of, _)| stays(of));
            assert_eq!(left, expected, "cut {number}");
        }
    }

    #[test]
    #[cfg(feature = "freecad")]
    fn a_freecad_history_can_end_at_every_feature() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/design_history.FCStd");
        let model = crate::read(
            crate::Format::FreeCadDocument,
            &path,
            &mut crate::Report::default(),
        )
        .unwrap();
        let part = select(&model, 1, false).unwrap();
        assert!(!part.ir.design.evaluations.is_empty());
        cuts_everywhere(&part);

        // The same history as Fusion, Inventor and SolidWorks files state it: the state after
        // the last feature is the finished shape, and an earlier one is a change from it.
        let mut chained = part.clone();
        let scope = chained
            .ir
            .design
            .scopes
            .iter()
            .find(|scope| !scope.current.is_empty())
            .unwrap();
        let at = scope.current[0].at.clone();
        let finished = chained
            .ir
            .resolved_current_state(&scope.definition, &at)
            .unwrap();
        let limits = cadmpeg_core::decode::ResourceLimits::default();
        let last = chained.ir.design.evaluations.last().unwrap().id.clone();
        let earlier = chained
            .ir
            .resolved_evaluation_state(&last, &limits)
            .unwrap();
        let held = |state: cadmpeg_ir::design::edit::state_view::ResolvedState| {
            cadmpeg_ir::design::evaluation::HeldState {
                names: state.names().clone(),
                records: state.into_records(),
            }
        };
        let mut delta = StateDelta::between(&held(earlier), &held(finished));
        let content = chained
            .ir
            .design
            .evaluations
            .last_mut()
            .unwrap()
            .content
            .as_mut()
            .unwrap();
        delta.owners = without_removals(&content.delta.owners);
        delta.members = without_removals(&content.delta.members);
        *content = StateContent {
            base: StateBase::Current(at),
            delta,
        };
        cuts_everywhere(&chained);
    }

    #[test]
    fn a_history_is_cut_in_timeline_order_counting_only_active_features() {
        let model = with_history();
        // Hole is suppressed, so the history has three features to try.
        assert_eq!(history_length(&model), 3);
        assert_eq!(names(&model), ["Base", "Hole", "Pocket", "Slot"]);
        assert!(names(&stop_at_feature(&model, 0).unwrap()).is_empty());
        assert_eq!(names(&stop_at_feature(&model, 1).unwrap()), ["Base"]);
        // The suppressed feature between stays with the one after it.
        assert_eq!(
            names(&stop_at_feature(&model, 2).unwrap()),
            ["Base", "Hole", "Pocket"]
        );
        assert_eq!(
            names(&stop_at_feature(&model, 3).unwrap()),
            ["Base", "Hole", "Pocket", "Slot"]
        );
        let past = stop_at_feature(&model, 4).unwrap_err();
        assert_eq!(
            past.to_string(),
            "there is no feature 4: this history has 3 features"
        );
    }

    #[test]
    fn a_cut_history_keeps_no_record_of_the_features_that_went() {
        let cut = stop_at_feature(&with_history(), 1).unwrap();
        let design = &cut.ir.design;
        let kept = feature_id(1);
        assert_eq!(design.features.len(), 1);
        assert_eq!(design.features[0].id.as_str(), kept);
        // The sketches the dropped features owned went with them.
        assert_eq!(design.sketches.len(), 1);
        assert_eq!(design.sketches[0].owner.as_str(), kept);
        let mut report = crate::Report::default();
        let rows = crate::design_history::project(&cut.ir, &mut report)
            .unwrap()
            .1;
        assert_eq!((rows.features, rows.sketches), (2, 1));
    }

    #[test]
    fn missing_part_messages_name_the_range() {
        let text = SelectError::Missing {
            number: 9,
            total: 3,
        }
        .to_string();
        assert!(text.contains("there is no part 9"), "{text}");
        assert!(text.contains("3 parts (numbered 1 to 3"), "{text}");
        assert!(SelectError::Missing {
            number: 2,
            total: 1
        }
        .to_string()
        .contains("1 part ("));
    }
}
