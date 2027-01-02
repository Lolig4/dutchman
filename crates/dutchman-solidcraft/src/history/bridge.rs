//! The bridge over a step that can't be rebuilt: the bodies the source recorded after it are
//! imported in place of the bodies it changed, and the editable history goes on from them.
//!
//! The last resort only. A step is bridged when a run over the history with every other way of
//! reading and writing it still stops there ([`run`]). Only a step whose bodies are recorded
//! before and after it can be bridged ([`map`]); a body keeps its name, so later steps find it.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};

use dutchman_core::design_history::states::measures::DesignStates;
use dutchman_core::design_history::states::{Recorded, StateIndex};
use dutchman_core::time::Instant;
use dutchman_core::{FeatureOutcome, FeatureStatus, Model, Report, Severity};
use serde_json::{json, Value};

use super::{infer, Context, History, Mapping};
use crate::verify::{Placed, StoredBody};

/// What the reason of a bridged step begins with, when SolidCraft refused the written step.
const REFUSED: &str = "its recorded result was imported, as the rebuilt step was refused: ";
/// The same, when SolidCraft built something else than the source did.
const DIFFERS: &str = "its recorded result was imported, as the rebuilt step differs from it: ";

/// The most steps one part imports: each costs another run over the history.
const MOST: usize = 32;

/// Why the check of a step that was mapped, so that all its operands were read and named,
/// stopped at it. A step the mapping itself refused has none: that is a gap of Dutchman's or
/// of the source, and the history stops there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cause {
    /// SolidCraft refused the written step.
    Refused,
    /// What SolidCraft built differs from the recorded bodies.
    Differs,
    /// The stored state can't be checked against, so nothing can be said about the step.
    Incomplete,
}

impl Cause {
    /// Whether the step's recorded result may stand in for it.
    fn bridged(cause: Option<Self>) -> bool {
        matches!(cause, Some(Self::Refused | Self::Differs))
    }
}

/// A step to bridge: why it can't be rebuilt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Bridge {
    /// Where the step stands among the source features.
    pub(crate) at: usize,
    /// SolidCraft's reason, or Dutchman's.
    pub(crate) reason: String,
    /// What the check of the written step found.
    pub(crate) cause: Cause,
}

impl Bridge {
    /// The reason its row keeps.
    pub(super) fn said(&self) -> String {
        let start = if self.cause == Cause::Differs {
            DIFFERS
        } else {
            REFUSED
        };
        format!("{start}{}", self.reason)
    }
}

/// What a run over a part's history does besides rebuilding it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Retries {
    /// The source features to import the recorded result of, by id.
    pub(crate) bridges: BTreeMap<String, Bridge>,
    /// The source features whose stated profile the recorded bodies contradict.
    pub(crate) contradicted: BTreeSet<String>,
    /// Whether the edge groups of one size of a fillet are read as one.
    pub(crate) merge_fillets: bool,
    /// The source fillets to write without tangent chain: only the picked edges are rounded.
    /// Each with what stopped it as the source states it, the reason to give when no other way
    /// of writing it builds either.
    pub(crate) unchained: BTreeMap<String, Bridge>,
    /// The arrangement to write a source fillet's edge sets in, by id
    /// ([`super::blend::arranged`]); [`AS_STATED`] once every one was tried.
    pub(crate) arranged: BTreeMap<String, usize>,
}

/// No arrangement: the edge sets as the source states them.
pub(crate) const AS_STATED: usize = usize::MAX;

impl Retries {
    /// Bridges the step, and forgets the bridges after it: they were chosen behind a step that
    /// did not give the recorded body, and may be rebuildable now.
    pub(crate) fn bridge(&mut self, id: String, bridge: Bridge) {
        // What stops a fillet written in another way says little about the source's own.
        let bridge = match self.unchained.get(&id) {
            Some(stated) if stated.at == bridge.at => stated.clone(),
            _ => bridge,
        };
        self.bridges.retain(|_, later| later.at < bridge.at);
        if let Some(arranged) = self.arranged.get_mut(&id) {
            *arranged = AS_STATED;
        }
        self.bridges.insert(id, bridge);
    }

    /// Writes the fillet without its tangent chain, which `stated` stopped. Whether that is new.
    pub(crate) fn unchain(&mut self, id: String, stated: Bridge) -> bool {
        let new = !self.unchained.contains_key(&id);
        self.unchained.entry(id).or_insert(stated);
        new
    }
}

/// The next thing to try where a history stops.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Next {
    /// Read the profile of this source feature from the recorded bodies.
    Contradicted(String),
    /// Read a fillet's edge groups of one size as one.
    MergeFillets,
    /// Round only the picked edges of this source fillet, not those tangent to them.
    Unchain(String, Bridge),
    /// Write this source fillet's edge sets in this arrangement, with its chain.
    Arrange(String, usize),
    /// Nothing else rebuilds the step.
    Bridge(String, Bridge),
}

/// What to try for the blocked `row`, at `at`. `merged_goes_further` says whether the history
/// gets past it with a fillet's edge groups read as one, and `arrangements` in how many ways its
/// edge sets can be arranged; both are asked only for a fillet.
pub(crate) fn next_for(
    row: &FeatureOutcome,
    at: usize,
    cause: Option<Cause>,
    tried: &Retries,
    merged_goes_further: impl FnOnce() -> bool,
    arrangements: impl FnOnce() -> usize,
) -> Option<Next> {
    let id = row.source_id.clone()?;
    let reason = row.reason.clone().unwrap_or_default();
    if reason.starts_with(super::CONTRADICTED) && !tried.contradicted.contains(&id) {
        return Some(Next::Contradicted(id));
    }
    if row.kind == "fillet" && !tried.merge_fillets && merged_goes_further() {
        return Some(Next::MergeFillets);
    }
    let arranged = tried.arranged.get(&id).copied().unwrap_or(0);
    // A step is only arranged after it was refused or differed as stated. Whatever stops an
    // arrangement, also an edge an earlier set took away, says no more than that it is not the one.
    let again = (arranged != 0 && arranged != AS_STATED).then_some(Cause::Refused);
    let cause = cause
        .filter(|cause| Cause::bridged(Some(*cause)))
        .or(again)?;
    if row.kind == "fillet" && !tried.unchained.contains_key(&id) {
        return Some(Next::Unchain(id, Bridge { at, reason, cause }));
    }
    if row.kind == "fillet" && arranged != AS_STATED && arranged < arrangements() {
        return Some(Next::Arrange(id, arranged.saturating_add(1)));
    }
    Some(Next::Bridge(id, Bridge { at, reason, cause }))
}

/// One run over a part's history, with every check and retry a part gets.
pub(crate) trait Attempt {
    fn mapping(&self) -> &Mapping;
    /// The first step the mapping itself stopped at, before any replay.
    fn unmapped(&self) -> Option<usize>;
}

/// The first step a history stops at.
pub(crate) fn stop(mapping: &Mapping) -> Option<usize> {
    mapping
        .features
        .iter()
        .position(|row| row.status == FeatureStatus::Blocked)
}

/// The step the mapping itself stopped at, for want of an operand or a way to write it. One
/// that was written in every way it can be read, and refused by SolidCraft each time, is none.
pub(crate) fn unmapped(mapping: &Mapping) -> Option<usize> {
    stop(mapping).filter(|at| !mapping.causes.contains_key(at))
}

/// Whether `model` records the bodies before and after the source feature `id`, and the
/// reader vouches for the state after it: else it can't be bridged, and is not probed for.
pub(crate) fn recorded<'a, 's: 'a>(
    model: &'a Model,
    stored: &'a DesignStates<'s>,
) -> impl Fn(&str) -> bool + 'a {
    let states = StateIndex::new(&model.ir);
    move |id| {
        states
            .recorded(id)
            .is_some_and(|found| !(found.before.is_empty() && found.after.is_empty()))
            // A state that may leave bodies out would delete them.
            && stored
                .after(model, id)
                .is_some_and(|step| step.complete && !step.may_be_short)
    }
}

/// What finding one bridge, or one whole run, cost.
struct Cost<'a> {
    replays: &'a AtomicUsize,
    since: Instant,
    counted: usize,
    probes: usize,
}

impl<'a> Cost<'a> {
    fn new(replays: &'a AtomicUsize) -> Self {
        Self {
            replays,
            since: Instant::now(),
            counted: replays.load(Ordering::Relaxed),
            probes: 0,
        }
    }

    /// The cost since the last call, in words, and starts counting anew.
    fn take(&mut self) -> String {
        let now = self.replays.load(Ordering::Relaxed);
        let said = format!(
            "{} probes, {} replays, {:.0} s",
            self.probes,
            now.saturating_sub(self.counted),
            self.since.elapsed().as_secs_f64()
        );
        *self = Self::new(self.replays);
        said
    }
}

fn imports(row: &FeatureOutcome) -> bool {
    row.imported && row.status == FeatureStatus::Mapped
}

/// Whether `row` is a step that was rebuilt and shapes a body.
fn rebuilds(row: &FeatureOutcome) -> bool {
    row.status == FeatureStatus::Mapped
        && !row.imported
        && !row.reapplied
        && !matches!(row.kind.as_str(), "sketch" | "spatial_sketch" | "tree_node")
        && !row.kind.starts_with("datum")
}

/// The imported steps that no rebuilt step follows: they carry no history on, and the body the
/// history ends with holds their result anyway.
fn useless(mapping: &Mapping) -> BTreeSet<String> {
    let rows = &mapping.features;
    let after = rows.iter().rposition(rebuilds).map_or(0, |last| last + 1);
    rows.iter()
        .skip(after)
        .filter(|row| imports(row))
        .filter_map(|row| row.source_id.clone())
        .collect()
}

/// Whether the imports of a run carry rebuilt history on.
fn carries_on(mapping: &Mapping) -> bool {
    mapping.result.is_ok() && mapping.features.iter().any(imports) && useless(mapping).is_empty()
}

/// Runs the history again with the steps it stops at imported, for as long as there are such
/// steps, and gives the last run whose imports rebuilt steps follow; else `first`.
///
/// `again` is a whole run with all its checks. `probe` only finds the next thing to try behind
/// what is chosen already, so that not every bridge costs a whole run. `replays` counts what
/// SolidCraft is asked, for the line logged per bridge and per whole run.
pub(crate) fn run<T: Attempt, E>(
    recorded: &dyn Fn(&str) -> bool,
    replays: &AtomicUsize,
    first: T,
    mut again: impl FnMut(&Retries) -> Result<T, E>,
    mut probe: impl FnMut(&Retries) -> Result<Option<Next>, E>,
) -> Result<T, E> {
    let mut retries = Retries::default();
    let mut current = None;
    let mut best: Option<T> = None;
    // How far a probe got, and with what.
    let mut reached: Option<(usize, Retries)> = None;
    // What the last whole run did; the first did nothing but rebuild.
    let mut ran = Retries::default();
    let mut cost = Cost::new(replays);
    for _ in 0..MOST {
        let run: &T = current.as_ref().unwrap_or(&first);
        let mapping = run.mapping();
        let Some(at) = stop(mapping) else { break };
        eprintln!(
            "bridge: stop {at} {:?} unmapped {:?}: {:?}",
            mapping.causes.get(&at),
            run.unmapped(),
            mapping.features.get(at).map(|row| (&row.name, &row.reason))
        );
        let Some(row) = mapping.features.get(at) else {
            break;
        };
        let Some(id) = row.source_id.clone() else {
            break;
        };
        if retries.bridges.contains_key(&id) || !recorded(&id) {
            break;
        }
        // A step the mapping refused, or one the check says nothing certain about, stays the
        // stop.
        let cause = mapping.causes.get(&at).copied();
        let Some(cause) = cause.filter(|_| run.unmapped() != Some(at)) else {
            break;
        };
        if !Cause::bridged(Some(cause)) {
            break;
        }
        // A whole run has had every retry for its first stop.
        // Except a fillet's tangent chain, which is switched off before anything is imported.
        let bridge = Bridge {
            at,
            reason: row.reason.clone().unwrap_or_default(),
            cause,
        };
        if !(row.kind == "fillet" && retries.unchain(id.clone(), bridge.clone())) {
            eprintln!(
                "bridge: step {at} (\"{}\"): 0 probes",
                row.name.as_deref().unwrap_or("?")
            );
            retries.bridge(id, bridge);
        }
        while retries.bridges.len() < MOST {
            let found = probe(&retries)?;
            cost.probes += 1;
            let got = match &found {
                Some(Next::Bridge(_, bridge)) => Some(bridge.at),
                Some(_) => None,
                None => Some(usize::MAX),
            };
            if let Some(got) = got.filter(|got| reached.as_ref().is_none_or(|(far, _)| got > far)) {
                reached = Some((got, retries.clone()));
            }
            match found {
                Some(Next::Contradicted(id)) if retries.contradicted.insert(id.clone()) => {}
                Some(Next::MergeFillets) if !retries.merge_fillets => retries.merge_fillets = true,
                Some(Next::Unchain(id, stated)) if retries.unchain(id.clone(), stated.clone()) => {}
                Some(Next::Arrange(id, way)) if retries.arranged.get(&id) != Some(&way) => {
                    retries.arranged.insert(id, way);
                }
                Some(Next::Bridge(id, bridge)) if retries.bridges.contains_key(&id) => {
                    // The import of a chosen step did not work: no whole run is needed to
                    // see that.
                    eprintln!(
                        "bridge: step {} not importable after {}: {}",
                        bridge.at,
                        cost.take(),
                        bridge.reason
                    );
                    retries.bridges.remove(&id);
                    break;
                }
                // The last whole run confirmed this step, and nothing before it was changed
                // since: only another whole run can say that it does not hold.
                Some(Next::Bridge(_, bridge))
                    if bridge.at < at
                        && retries.contradicted == ran.contradicted
                        && retries.merge_fillets == ran.merge_fillets =>
                {
                    break;
                }
                Some(Next::Bridge(id, bridge)) if recorded(&id) => {
                    eprintln!(
                        "bridge: step {} after {}: {:?} {}",
                        bridge.at,
                        cost.take(),
                        bridge.cause,
                        bridge.reason
                    );
                    retries.bridge(id, bridge);
                }
                _ => break,
            }
        }
        if retries == ran {
            break;
        }
        ran = retries.clone();
        let next = again(&retries)?;
        eprintln!(
            "bridge: whole run with {} imported steps: {}",
            retries.bridges.len(),
            cost.take()
        );
        if let Some(previous) = current.replace(next) {
            best = further_of(best, previous);
        }
    }
    // A run that jumped back to an earlier step may end before what a probe got to.
    let got = |run: Option<&T>| run.map_or(0, |run| got_to(run.mapping()));
    if let Some((far, with)) = reached {
        let ended = got(current.as_ref().filter(|run| carries_on(run.mapping())))
            .max(got(best.as_ref()))
            .max(got_to(first.mapping()));
        if far > ended && with != ran && !with.bridges.is_empty() {
            let next = again(&with)?;
            if let Some(previous) = current.replace(next) {
                best = further_of(best, previous);
            }
            retries = with;
        }
    }
    if let Some(run) = &current {
        // Imports at the end, behind which nothing is rebuilt, are taken out again.
        let tail = useless(run.mapping());
        if !tail.is_empty() {
            let kept = retries.bridges.len();
            retries.bridges.retain(|id, _| !tail.contains(id));
            if !retries.bridges.is_empty() && retries.bridges.len() < kept {
                let trimmed = again(&retries)?;
                eprintln!(
                    "bridge: whole run without the last imports: {}",
                    cost.take()
                );
                best = further_of(best, trimmed);
            }
        }
    }
    // Without an import, a run is kept when switching a chain off got it further.
    let further = |run: &T| {
        retries.bridges.is_empty()
            && !retries.unchained.is_empty()
            && stop(run.mapping()).unwrap_or(usize::MAX)
                > stop(first.mapping()).unwrap_or(usize::MAX)
    };
    let kept = match current {
        Some(run) if further(&run) => Some(run),
        Some(run) => further_of(best, run),
        None => best,
    };
    Ok(kept
        .filter(|run| got_to(run.mapping()) >= got_to(first.mapping()))
        .unwrap_or(first))
}

/// Where a history stops, or behind every step when it does not.
fn got_to(mapping: &Mapping) -> usize {
    stop(mapping).unwrap_or(usize::MAX)
}

/// The run that gets further, of those whose imports rebuilt steps follow: the later one when
/// both get as far.
fn further_of<T: Attempt>(best: Option<T>, run: T) -> Option<T> {
    if !carries_on(run.mapping()) {
        return best;
    }
    match best {
        Some(best) if got_to(best.mapping()) > got_to(run.mapping()) => Some(best),
        _ => Some(run),
    }
}

/// One report entry for each step `mapping` imports: the step, why it can't be rebuilt, and
/// what that means for editing. A step SolidCraft refused and one that came out different
/// have codes of their own.
pub(crate) fn note(mapping: &Mapping, report: &mut Report) {
    if mapping.result.is_err() {
        return;
    }
    for row in mapping.features.iter().filter(|row| imports(row)) {
        let reason = row.reason.as_deref().unwrap_or(REFUSED);
        let code = if reason.starts_with(DIFFERS) {
            "history/step-imported-differs"
        } else {
            "history/step-imported-refused"
        };
        report.push_coded(
            Severity::Degraded,
            format!("feature \"{}\"", row.name.as_deref().unwrap_or("?")),
            code,
            format!("{reason}; changes made before this step don't reach the steps after it"),
        );
    }
}

/// The step SolidCraft's replay of a mapping refuses, as `why` names it.
pub(crate) fn refused(mapping: &Mapping, why: &str) -> Option<usize> {
    let history = mapping.result.as_ref().ok()?;
    let feature = history.features.iter().find(|feature| {
        feature
            .get("name")
            .and_then(Value::as_str)
            .is_some_and(|name| why.starts_with(&format!("feature \"{name}\" failed:")))
    })?;
    history.sources.get(&feature.get("id")?.as_u64()?).copied()
}

/// How closely an imported body's volume matches the one the source records, besides the
/// bound of that record. The record check's own tolerance admits a wrong body this close.
const VOLUME: f64 = 1e-6;

/// Whether an imported body is the recorded one by its volume and its faces.
fn same_measures(recorded: &StoredBody, placed: &Placed) -> bool {
    let volume = recorded.volume.is_none_or(|want| {
        placed
            .volume
            .is_some_and(|got| (got - want).abs() <= want.abs() * VOLUME + recorded.volume_bound)
    });
    // The faces both kernels hold, or those of both with the ones of one surface joined: never
    // one kind against the other.
    let kernel = recorded.faces.is_some() && recorded.faces == placed.kernel_faces;
    let faces = recorded
        .faces
        .zip(placed.faces)
        .is_none_or(|(want, got)| got == recorded.merged.unwrap_or(want));
    volume && (kernel || faces)
}

/// The bodies the source stores after `feature`, by slot.
fn centers(feature: &Value, ctx: &Context) -> Option<BTreeMap<u64, StoredBody>> {
    let mut stored = super::stored_body_centers(feature)?;
    super::stored_body_faces(feature, ctx, &mut stored);
    super::attach_recorded_result(feature, ctx, &mut stored);
    feature
        .pointer("/source_properties/body_centers")
        .and_then(Value::as_str)?
        .split(';')
        .filter(|entry| !entry.is_empty())
        .zip(stored)
        .map(|(entry, body)| Some((entry.rsplit_once(':')?.0.trim().parse().ok()?, body)))
        .collect()
}

/// The bodies of the last state the source stores before `feature`, by slot.
fn centers_before(feature: &Value, ctx: &Context) -> Option<BTreeMap<u64, StoredBody>> {
    let ordinal = |row: &Value| row.get("ordinal").and_then(Value::as_u64);
    let at = ordinal(feature)?;
    let scope = feature.get("product_definition");
    let row = ctx
        .arena("features")
        .iter()
        .filter(|row| row.get("product_definition") == scope)
        .filter(|row| row.get("suppressed").and_then(Value::as_bool) != Some(true))
        .filter(|row| row.pointer("/source_properties/body_centers").is_some())
        .filter(|row| ordinal(row).is_some_and(|other| other < at))
        .max_by_key(|row| ordinal(row))?;
    centers(row, ctx)
}

/// The name in the rebuilt history of each body `recorded` holds before the step: the one it
/// was given under the same id or, failing that, the one body of the replay that stands where
/// the source stores it.
fn old_names(
    feature: &Value,
    recorded: &Recorded,
    ctx: &Context,
    replayed: &[(String, Placed)],
) -> Option<BTreeMap<String, String>> {
    let once = |name: &str| replayed.iter().filter(|(other, _)| other == name).count() == 1;
    let mut before = None;
    let mut names = BTreeMap::new();
    for body in &recorded.before {
        let mut known = ctx
            .named_bodies
            .iter()
            .filter(|(id, name)| *id == body.id && once(name))
            .map(|(_, name)| name);
        let name = match known.next() {
            Some(name) => name.clone(),
            None => {
                if before.is_none() {
                    before = Some(centers_before(feature, ctx)?);
                }
                let slot = super::recorded::slot(&body.id)?;
                let mut stored = *before.as_ref()?.get(&slot)?;
                // How the faces are counted can differ; the place and volume tell bodies apart.
                stored.faces = None;
                stored.complete = false;
                let mut fits = replayed.iter().filter(|(_, placed)| {
                    placed.center.is_some()
                        && placed.size.is_some()
                        && crate::verify::profile_bodies_differ(
                            Some(std::slice::from_ref(&stored)),
                            Some(std::slice::from_ref(placed)),
                        )
                        .is_none()
                });
                let ((name, _), None) = (fits.next()?, fits.next()) else {
                    return None;
                };
                name.clone()
            }
        };
        if !once(&name) || names.values().any(|taken| *taken == name) {
            return None;
        }
        names.insert(body.id.clone(), name);
    }
    Some(names)
}

/// A name no body of the history has yet, after `wanted`.
fn free_name(wanted: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut name = wanted.to_owned();
    let mut n = 2;
    while taken(&name) {
        name = format!("{wanted} ({n})");
        n += 1;
    }
    name
}

/// Writes the bridge over `feature`: what comes before the last import goes to `ctx.extra`,
/// and the last import is returned as the step's feature.
pub(super) fn map(
    feature: &Value,
    ctx: &mut Context,
    history: &History,
    params: &[Value],
    check: &mut infer::Check<'_>,
) -> Result<Value, String> {
    let target = ctx.target_version;
    if !crate::VersionGate::RemoveBody.supported(target)
        || !crate::VersionGate::HistoryBody.supported(target)
    {
        return Err("importing a step's result needs SolidCraft 0.40 or newer".to_owned());
    }
    let id = feature
        .get("id")
        .and_then(Value::as_str)
        .ok_or("the step has no identity")?;
    whole_states(feature)?;
    let step = super::name(feature).unwrap_or("Step").to_owned();
    let recorded = ctx
        .states()
        .and_then(|states| states.recorded(id))
        .ok_or("the source does not record the bodies before and after it")?;
    if recorded.before.is_empty() && recorded.after.is_empty() {
        return Err("the source records no body it changes".to_owned());
    }
    let after = if recorded.after.is_empty() {
        BTreeMap::new()
    } else {
        centers(feature, ctx).ok_or("the source does not record where every body is after it")?
    };
    let held = if recorded.before.is_empty() {
        BTreeMap::new()
    } else {
        let replayed = check
            .bodies(&infer::so_far(ctx, history, params), &[])
            .ok_or("SolidCraft could not measure the bodies before it")?;
        old_names(feature, &recorded, ctx, &replayed)
            .ok_or("the bodies it changes can't be told apart in the rebuilt history")?
    };
    let model = ctx.source.ok_or("its source geometry is not available")?;
    let texts = recorded
        .after
        .iter()
        .map(|body| {
            super::base::recorded_step(
                "imported step",
                &step,
                model,
                &body.id,
                body.records.clone(),
            )
        })
        .collect::<Result<Vec<_>, _>>()?;

    let mut written = Vec::new();
    if !held.is_empty() {
        let label = format!("{step} (imported: earlier bodies removed)");
        written.push(json!({"id": ctx.id(), "name": label, "type": "remove",
            "suppressed": false, "bodies": held.values().collect::<Vec<_>>()}));
    }
    let gone: BTreeSet<&String> = held
        .iter()
        .filter(|(body, _)| recorded.after.iter().all(|left| left.id != **body))
        .map(|(_, name)| name)
        .collect();
    ctx.named_bodies.retain(|(_, name)| !gone.contains(name));
    ctx.generated_bodies
        .retain(|(_, name)| !gone.contains(name));
    ctx.imported_slots.retain(|(_, name)| !gone.contains(name));
    let mut named: Vec<(String, u64)> = Vec::new();
    for (number, (body, text)) in recorded.after.iter().zip(texts).enumerate() {
        let slot = super::recorded::slot(&body.id).ok_or("a recorded body has no slot")?;
        let name = held.get(&body.id).cloned().unwrap_or_else(|| {
            let wanted = body
                .records
                .bodies
                .first()
                .and_then(|own| own.name.as_deref())
                .filter(|name| !name.trim().is_empty())
                .unwrap_or("Body");
            free_name(wanted, |name| {
                ctx.body_name_taken(name)
                    || held.values().any(|known| known == name)
                    || named.iter().any(|(known, _)| known == name)
            })
        });
        ctx.named_bodies.retain(|(known, _)| *known != body.id);
        ctx.named_bodies.push((body.id.clone(), name.clone()));
        if !ctx.imported_slots.iter().any(|(_, known)| *known == name) {
            ctx.imported_slots.push((slot, name.clone()));
        }
        ctx.generated_bodies
            .push(((id.to_owned(), slot.to_string()), name.clone()));
        let label = if number == 0 {
            format!("{step} (imported)")
        } else {
            format!("{step} (imported {})", number + 1)
        };
        let mut import = json!({"id": ctx.id(), "name": label, "type": "import",
            "suppressed": false, "file": format!("{label}.step"), "step": "",
            "body_names": [name]});
        if let Some(fields) = import.as_object_mut() {
            fields.insert(super::base::STEP.to_owned(), Value::String(text));
        }
        named.push((name, slot));
        written.push(import);
    }
    ctx.builds = true;
    ctx.measured = Some(super::EDIT_KIND);
    let mut prefix = history.clone();
    prefix.features.extend(written.iter().cloned());
    let stored: Vec<StoredBody> = after.values().copied().collect();
    let replayed = check
        .bodies(&infer::so_far(ctx, &prefix, params), &stored)
        .ok_or("SolidCraft could not measure the imported bodies")?;
    for (name, slot) in &named {
        let stored = after
            .get(slot)
            .ok_or("the source does not store an imported body after it")?;
        let mut found = replayed.iter().filter(|(other, _)| other == name);
        let (Some((_, placed)), None) = (found.next(), found.next()) else {
            return Err("an imported body is not the only one of its name".to_owned());
        };
        if !same_measures(stored, placed) {
            return Err(
                "an imported body does not have the volume and faces the source records".to_owned(),
            );
        }
    }
    let last = written.pop().ok_or("it leaves no body to import")?;
    ctx.extra = written;
    Ok(last)
}

/// Refuses a step around which the stored states lack a body: what differs from them may be
/// their fault, and importing them would delete the body.
fn whole_states(feature: &Value) -> Result<(), String> {
    match super::lost_bodies::incomplete(feature) {
        Some(_) => Err("the stored states around it lack a body".to_owned()),
        None => Ok(()),
    }
}

/// The features written after the last imported body of a bridge.
pub(super) fn since_import<'a>(features: &'a [Value], bridged: &BTreeSet<u64>) -> &'a [Value] {
    let imported = |row: &Value| {
        row.get("id")
            .and_then(Value::as_u64)
            .is_some_and(|id| bridged.contains(&id))
    };
    let from = features.iter().rposition(imported).map_or(0, |at| at + 1);
    features.get(from..).unwrap_or_default()
}

#[cfg(test)]
#[path = "bridge_tests.rs"]
pub(crate) mod tests;
