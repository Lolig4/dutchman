//! Assemblies, as SolidCraft components and occurrences.
//!
//! Each part becomes a component holding the part's feature history, when it maps and checks
//! out as a single part's would, followed by its geometry as a suppressed Import unless the
//! history already is that geometry; else its geometry as a live Import. A part that repeats
//! one written earlier in the assembly (see [`crate::repeats`]) places that component. Each
//! sub-assembly
//! becomes a component whose own parts are components beneath it. Each placement becomes an
//! occurrence of the placed component inside the component of the assembly that places it
//! (the root for the top assembly), at the placement's transform.

use std::collections::{BTreeMap, BTreeSet};

/// Most hidden-occurrence paths written: a hidden occurrence deep inside components placed
/// many times can be reached many ways.
const MAX_HIDDEN_PATHS: usize = 4096;

use dutchman_core::design_history::states::measures::DesignStates;
use dutchman_core::placement::{compose, rigid, IDENTITY};
use dutchman_core::{Assembly, Joint, Motion, MotionLink};
use dutchman_core::{
    Check, Error, FeatureOutcome, FeatureStatus, Mode, Model, Outcome, PartHistory, Report,
    Severity, Stage,
};
use serde_json::{json, Value};

use crate::container::{split_import, Container};
use crate::document::{column_major, component_name, feature_name, import_feature, Live, ORIGINAL};
use crate::repeats::{self, PartPath};
use crate::{history, step, verify, SolidCraftWriter, FORMAT, HISTORY};

/// Public callers may build an assembly without the core's read report. Account for
/// reverse bindings that slicing could not attach to any of its component definitions.
fn report_appearance_bindings(model: &Model, report: &mut Report) -> bool {
    fn kept(model: &Model, ids: &mut BTreeSet<String>) {
        if let Some(assembly) = &model.assembly {
            for part in &assembly.parts {
                kept(part, ids);
            }
        } else {
            ids.extend(
                model
                    .ir
                    .model
                    .appearance_bindings
                    .iter()
                    .map(|b| b.id.to_string()),
            );
        }
    }
    fn parents(model: &Model, ids: &BTreeSet<String>, report: &mut Report) {
        let Some(assembly) = &model.assembly else {
            return;
        };
        for binding in &model.ir.model.appearance_bindings {
            if ids.contains(binding.id.as_str()) {
                continue;
            }
            let detail = model.unplaced_appearance_binding(binding);
            if !report
                .losses()
                .iter()
                .any(|loss| loss.subject == "appearance" && loss.detail.ends_with(&detail))
            {
                report.push_appearance(model.unplaced_appearance_cause(binding), detail);
            }
        }
        for part in &assembly.parts {
            parents(part, ids, report);
        }
    }
    let mut ids = BTreeSet::new();
    kept(model, &mut ids);
    parents(model, &ids, report);
    !ids.is_empty()
}

fn unwritten_appearances(part: &Model, report: &mut Report) {
    for binding in &part.ir.model.appearance_bindings {
        let cause = match part.unplaced_appearance_cause(binding) {
            dutchman_core::AppearanceLoss::Other
                if matches!(
                    binding.target.entity,
                    cadmpeg_ir::appearance::AppearanceTarget::Body(_)
                        | cadmpeg_ir::appearance::AppearanceTarget::Face(_)
                ) =>
            {
                dutchman_core::AppearanceLoss::UnwritableBody
            }
            cause => cause,
        };
        report.push_appearance(
            cause,
            format!(
                "Appearance binding {} is left out: its component has no written geometry",
                binding.id
            ),
        );
    }
}

fn planned_work(
    assembly: &Assembly,
    repeats: &BTreeMap<PartPath, PartPath>,
    path: &mut PartPath,
    total: &mut u64,
    weight: &mut u64,
    scope: (usize, &str),
    progress: &dutchman_core::Progress<'_>,
) {
    for (index, part) in assembly.parts.iter().enumerate() {
        path.push(index);
        progress.plan_part_assembly(part, scope.0, scope.1, assembly.parts.len() as u64);
        if !repeats.contains_key(path) {
            *total = total.saturating_add(1);
            *weight = weight.saturating_add((part.ir.design.features.len() as u64).max(1));
            if let Some(sub) = &part.assembly {
                planned_work(
                    sub,
                    repeats,
                    path,
                    total,
                    weight,
                    (std::ptr::from_ref(part) as usize, &part.name),
                    progress,
                );
            }
        }
        path.pop();
    }
}

/// Writes `assembly`, the assembly `model` places, as a SolidCraft design container, and
/// records what became of its parts' histories.
pub(crate) fn write(
    writer: &SolidCraftWriter,
    model: &Model,
    assembly: &Assembly,
    report: &mut Report,
    progress: Option<&dutchman_core::Progress<'_>>,
) -> Result<Vec<u8>, Error> {
    // Use the source catalog before mirrored definitions are added or repeats shared.
    for part in dutchman_core::parts::catalog(model) {
        if !part.assembly && part.bodies == 0 {
            report.push(
                Severity::Degraded,
                format!("part {}", part.number),
                "placed as an empty component: it has no bodies; check the source part and convert again",
            );
        }
    }
    let admitted = crate::placements::prepare(assembly, writer.joints, report)?;
    let assembly = &admitted;
    report.set_completeness(assembly.completeness());
    if writer.joints {
        joint_notes(assembly, report);
    } else {
        report.push(
            Severity::Info,
            "joints",
            "assembly joints left out by choice; selected placements retained",
        );
    }
    let has_appearances = report_appearance_bindings(model, report);
    let repeats = repeats::find(assembly);
    if !repeats.is_empty() {
        report.push(
            Severity::Info,
            "assembly",
            format!(
                "{} repeated {word_component} written once: each places the definition it repeats",
                repeats.len(),
                word_component = if repeats.len() == 1 {
                    "component"
                } else {
                    "components"
                }
            ),
        );
    }
    if let Some(p) = progress {
        // Feature counts are available in the resolved plan; a design without history
        // (including an assembly container) costs one unit. Repeated definitions cost once.
        let mut total = 1u64;
        let mut weight = (model.ir.design.features.len() as u64).max(1);
        planned_work(
            assembly,
            &repeats,
            &mut Vec::new(),
            &mut total,
            &mut weight,
            (0, &model.name),
            p,
        );
        p.plan_work(total, weight);
    }
    let source_losses = report.losses().to_vec();
    if let Some(p) = progress {
        p.begin_assembly_for(0, &model.name, assembly.parts.len() as u64);
    }
    let stored = DesignStates::new(model, &source_losses, true);
    let prepared = prepare_parts(
        writer,
        &stored,
        assembly,
        &repeats,
        &source_losses,
        report,
        progress,
    )
    .into_iter();
    let mut builder = Builder {
        progress,
        source_losses,
        writer,
        design: &stored,
        prepared,
        container: Container::empty(),
        report,
        next_id: 1,
        components: Vec::new(),
        occurrences: Vec::new(),
        features: Vec::new(),
        params: Vec::new(),
        sheet_rules: Vec::new(),
        taken: BTreeSet::new(),
        written_params: Default::default(),
        looks: BTreeMap::new(),
        face_looks: Vec::new(),
        has_appearances,
        bodies: history::BodyNames::default(),
        names: Vec::new(),
        placed: BTreeMap::new(),
        repeats,
        written: BTreeMap::new(),
        path: Vec::new(),
        histories: Vec::new(),
        outcomes: Vec::new(),
        inner: BTreeMap::new(),
        placements: BTreeMap::new(),
        groups: Vec::new(),
        own_group: None,
        hidden: BTreeSet::new(),
        written_from: BTreeMap::new(),
        written_elsewhere: Vec::new(),
        partial_hidden: BTreeSet::new(),
        reference_sketches: Vec::new(),
        emitted_sketches: BTreeMap::new(),
        slice_sketches: BTreeMap::new(),
        definition_components: BTreeMap::new(),
        written_sketches: BTreeSet::new(),
        unused_sketches: Vec::new(),
        hidden_bodies: Vec::new(),
        unlinked: Vec::new(),
    };
    let top = builder.assembly(assembly, 0)?;
    builder.hold(&assembly.held, &top);
    let (joints, links) = if writer.joints {
        builder.joints(&assembly.joints, &assembly.links, &top)
    } else {
        (Vec::new(), Vec::new())
    };
    if builder.features.is_empty() && !crate::geometry_free_assembly(model) {
        return Err(Error::Encode(
            "none of the assembly's parts has geometry SolidCraft can import".to_owned(),
        ));
    }
    let start = builder.features.len();
    let mut hidden = builder.sketches(model);
    hidden.append(&mut builder.reference_sketches);
    hidden.append(&mut builder.unused_sketches);
    if builder.features.len() > start {
        let own = builder
            .own_group
            .and_then(|index| builder.groups.get_mut(index));
        match own {
            Some((_, range)) if range.end == start => range.end = builder.features.len(),
            _ => {
                let base = builder
                    .own_group
                    .and_then(|index| builder.groups.get(index))
                    .map(|(name, _)| name.clone())
                    .unwrap_or_else(|| component_name(&model.name));
                let name = builder.unique(base);
                builder.groups.push((name, start..builder.features.len()));
            }
        }
    }
    let groups = builder.timeline_groups();
    builder.link_foreign_copies();
    history::base::store(&mut builder.features, &mut builder.container)?;
    let mut doc = json!({
        "format": FORMAT,
        "name": model.name,
        "units": "mm",
        "params": builder.params,
        "next_id": builder.next_id,
        "components": builder.components,
        "occurrences": builder.occurrences,
        "features": builder.features,
    });
    let mut appearances = serde_json::Map::new();
    if let (false, Some(fields)) = (groups.is_empty(), doc.as_object_mut()) {
        fields.insert("timeline_groups".to_owned(), json!(groups));
    }
    if !builder.looks.is_empty() {
        appearances.insert("bodies".to_owned(), json!(builder.looks));
    }
    if !builder.face_looks.is_empty() {
        appearances.insert("faces".to_owned(), json!(builder.face_looks));
    }
    if let (false, Some(fields)) = (appearances.is_empty(), doc.as_object_mut()) {
        fields.insert("appearances".to_owned(), Value::Object(appearances));
    }
    if let (Some(first), Some(fields)) = (builder.sheet_rules.first(), doc.as_object_mut()) {
        fields.insert(
            "sheet".to_owned(),
            json!({"active": first.get("name"), "rules": builder.sheet_rules}),
        );
    }
    if let (false, Some(fields)) = (joints.is_empty(), doc.as_object_mut()) {
        let mut assembly = json!({"joints": joints});
        if let (false, Some(asm_fields)) = (links.is_empty(), assembly.as_object_mut()) {
            asm_fields.insert("links".to_owned(), json!(links));
        }
        fields.insert("assembly".to_owned(), assembly);
    }
    let (hidden_occurrences, left_shown) = hidden_paths(
        &builder.occurrences,
        &builder.placements,
        &builder.hidden,
        MAX_HIDDEN_PATHS,
    );
    if left_shown != 0 {
        let kind = if builder.partial_hidden.is_empty() {
            "placements the source hides"
        } else {
            "source-hidden or editable-history placements"
        };
        builder.report.push(
            Severity::Degraded,
            "visibility",
            format!(
                "{left_shown} or more {kind} are left shown: hidden \
                 placements are written up to {MAX_HIDDEN_PATHS}"
            ),
        );
    }
    let partial_count = hidden_occurrences
        .iter()
        .filter(|path| {
            path.last()
                .is_some_and(|id| builder.partial_hidden.contains(id))
        })
        .count();
    let source_count = hidden_occurrences.len().saturating_sub(partial_count);
    if source_count != 0 {
        builder.report.push(
            Severity::Info,
            "visibility",
            format!("{source_count} component {word_placement} the source hides {verb_placement} placed hidden",
                word_placement = if source_count == 1 { "placement" } else { "placements" },
                verb_placement = if source_count == 1 { "is" } else { "are" }),
        );
    }
    if partial_count != 0 {
        builder.report.push(
            Severity::Info,
            "visibility",
            format!("{partial_count} editable-history component {word_placement} {verb_placement} placed hidden",
                word_placement = if partial_count == 1 { "placement" } else { "placements" },
                verb_placement = if partial_count == 1 { "is" } else { "are" }),
        );
    }
    let mut visibility = serde_json::Map::new();
    if !hidden.is_empty() {
        visibility.insert("hidden_sketches".to_owned(), json!(hidden));
    }
    if !hidden_occurrences.is_empty() {
        visibility.insert("hidden_occurrences".to_owned(), json!(hidden_occurrences));
    }
    let hidden_bodies = placed_body_names(
        &builder.occurrences,
        &builder.hidden_bodies,
        MAX_HIDDEN_PATHS,
    );
    if !hidden_bodies.is_empty() {
        visibility.insert("hidden_bodies".to_owned(), json!(hidden_bodies));
    }
    if let (false, Some(fields)) = (visibility.is_empty(), doc.as_object_mut()) {
        fields.insert("visibility".to_owned(), Value::Object(visibility));
    }
    let result = rooted(
        model,
        builder.writer.import_only,
        outcome(&builder.histories, builder.outcomes),
    );
    crate::state_tolerances(builder.report, &result);
    builder.report.set_outcome(result);
    let design = builder.container.finish(&doc)?;
    builder
        .writer
        .link_across(design, builder.unlinked, builder.report)
}

/// The body names an import feature lists.
fn body_names_of(feature: &Value) -> Vec<String> {
    feature
        .get("body_names")
        .and_then(Value::as_array)
        .map(|names| {
            names
                .iter()
                .filter_map(|name| name.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// Every path from the design to a hidden occurrence, as SolidCraft hides occurrences: the
/// occurrence ids from the root down. A hidden occurrence inside a component placed more than
/// once is hidden in each placement of it. At most `cap` paths are made; the second value
/// counts the paths left out past it (at least that many: making them stops at the cap).
/// The world names SolidCraft gives each placement of the bodies in `bodies` ((component, body
/// name)): the body's own name at the component's first placement, and `name (A/B)` at any
/// other, A/B being the occurrence names along its path from the root (SolidCraft's
/// `Document::world_body_name`). At most `cap` names per body.
fn placed_body_names(occurrences: &[Value], bodies: &[(u64, String)], cap: usize) -> Vec<String> {
    struct Occurrence<'a> {
        id: u64,
        parent: u64,
        component: u64,
        name: &'a str,
    }
    let rows: Vec<Occurrence> = occurrences
        .iter()
        .filter_map(|o| {
            Some(Occurrence {
                id: o.get("id")?.as_u64()?,
                parent: o.get("parent")?.as_u64()?,
                component: o.get("component")?.as_u64()?,
                name: o.get("name").and_then(Value::as_str).unwrap_or(""),
            })
        })
        .collect();
    // Every path from the root to a placement of `component`, outermost occurrence first.
    let paths_to = |component: u64| -> Vec<Vec<&Occurrence>> {
        let mut done = Vec::new();
        let mut partial: Vec<Vec<&Occurrence>> = rows
            .iter()
            .filter(|o| o.component == component)
            .map(|o| vec![o])
            .collect();
        for _ in 0..=rows.len() {
            let mut next = Vec::new();
            for path in partial {
                let Some(parent) = path.first().map(|o| o.parent) else {
                    continue;
                };
                if parent == 0 {
                    done.push(path);
                    continue;
                }
                for outer in rows.iter().filter(|o| o.component == parent) {
                    // Each partial path ends in at least one path, so a wide fan-out of
                    // placements per level is cut here rather than growing round on round.
                    if next.len() >= cap {
                        break;
                    }
                    if !path.iter().any(|o| o.id == outer.id) {
                        let mut longer = vec![outer];
                        longer.extend(path.iter().copied());
                        next.push(longer);
                    }
                }
            }
            if next.is_empty() || done.len() >= cap {
                break;
            }
            partial = next;
        }
        done
    };
    // The path of a component's first placement: its first occurrence, inside the first
    // placement of the component that occurrence sits in.
    let first_path = |component: u64| -> Vec<u64> {
        let mut path = Vec::new();
        let mut c = component;
        for _ in 0..=rows.len() {
            if c == 0 {
                break;
            }
            let Some(o) = rows.iter().find(|o| o.component == c) else {
                break;
            };
            path.insert(0, o.id);
            c = o.parent;
        }
        path
    };
    let mut names = Vec::new();
    for (component, body) in bodies {
        let first = first_path(*component);
        let mut paths = paths_to(*component);
        paths.truncate(cap);
        if paths.is_empty() {
            paths.push(Vec::new());
        }
        for path in paths {
            let ids: Vec<u64> = path.iter().map(|o| o.id).collect();
            let name = if path.is_empty() || ids == first {
                body.clone()
            } else {
                let label: Vec<&str> = path.iter().map(|o| o.name).collect();
                format!("{body} ({})", label.join("/"))
            };
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

fn hidden_paths(
    occurrences: &[Value],
    placements: &BTreeMap<u64, (u64, [[f64; 4]; 3])>,
    hidden: &BTreeSet<u64>,
    cap: usize,
) -> (Vec<Vec<u64>>, usize) {
    let parent_of: BTreeMap<u64, u64> = occurrences
        .iter()
        .filter_map(|o| Some((o.get("id")?.as_u64()?, o.get("parent")?.as_u64()?)))
        .collect();
    let mut paths = Vec::new();
    let mut left = 0usize;
    for &id in hidden {
        // Paths from the root to `id`, built upwards: each placement of the component the
        // occurrence sits in leads one level out.
        let mut partial = vec![vec![id]];
        for _ in 0..=occurrences.len() {
            let mut next = Vec::new();
            for path in partial {
                let Some(&parent) = path.first().and_then(|first| parent_of.get(first)) else {
                    continue;
                };
                if parent == 0 {
                    if paths.len() < cap {
                        paths.push(path);
                    } else {
                        left += 1;
                    }
                    continue;
                }
                for (&outer, &(component, _)) in placements {
                    if component == parent && !path.contains(&outer) {
                        let mut longer = vec![outer];
                        longer.extend(&path);
                        next.push(longer);
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            // Past the cap, the paths still being made are left out too.
            if paths.len() + next.len() > cap.saturating_mul(2) {
                left += next.len();
                break;
            }
            partial = next;
        }
    }
    paths.sort();
    paths.dedup();
    (paths, left)
}

/// What writing an assembly would do with its parts' histories, without restating geometry,
/// writing anything or running SolidCraft.
/// Reports each joint the assembly leaves out or changes: SolidCraft gets the joints Dutchman
/// converted and no other.
fn joint_notes(assembly: &Assembly, report: &mut Report) {
    for note in &assembly.joint_notes {
        report.push(Severity::Dropped, "joints", note.text.clone());
    }
}

pub(crate) fn plan(
    writer: &SolidCraftWriter,
    model: &Model,
    assembly: &Assembly,
    report: &mut Report,
) -> Outcome {
    if writer.joints {
        joint_notes(assembly, report);
    } else {
        report.push(
            Severity::Info,
            "joints",
            "assembly joints left out by choice; selected placements retained",
        );
    }
    let mut checks = Vec::new();
    let mut features = Vec::new();
    let repeats = repeats::find(assembly);
    let mut parts = Vec::new();
    repeats::leaves(assembly, &repeats, &mut Vec::new(), &mut parts);
    plan_parts(writer, &parts, report, &mut checks, &mut features);
    if writer.sketches && !writer.import_only {
        let (kept, _) = history::sketches(model, report);
        let mut emitted = BTreeMap::<String, Vec<u64>>::new();
        for feature in &kept.features {
            if let Some((id, source)) = feature
                .get("id")
                .and_then(Value::as_u64)
                .and_then(|id| Some((id, kept.sketch_sources.get(&id)?)))
            {
                emitted.entry(source.clone()).or_default().push(id);
            }
        }
        let mut rows = independent_sketch_outcomes(model, &emitted, &features);
        if !rows.is_empty() {
            crate::output_links::not_written(&mut rows);
            let check = sketches_check(writer);
            let mut part = part_history(model, &rows, check.clone());
            part.name = format!("{} independent sketches", model.name);
            let name = part.name.clone();
            report.push_part(part);
            checks.push((name, check));
            features.extend(rows);
        }
    }
    rooted(model, writer.import_only, outcome(&checks, features))
}

/// Why the design's own sketches, retained as editable sketches with no bodies, are checked.
const SKETCHES_AT_OPENING: &str = "independent editable sketches retained: no bodies to compare; \
     the final check that the design opens replays them";

/// The design's own retained sketches have no source bodies to compare with. They are in the
/// written design, so when SolidCraft checks it, the final opening check replays them and names
/// any that fails: they are then no reason to call the assembly's history unchecked. With no
/// such check, nothing replays them, and that is said.
fn sketches_check(writer: &SolidCraftWriter) -> Check {
    if let Some(why) = writer.memory_refusal() {
        return Check::Unverified(format!(
            "independent editable sketches retained; not replayed: {why}"
        ));
    }
    match writer.selected_evaluator(&writer.verification) {
        Ok(_) => Check::NotApplicable(SKETCHES_AT_OPENING.to_owned()),
        Err(why) => Check::Unverified(format!(
            "independent editable sketches retained; not replayed: {why}"
        )),
    }
}

/// An assembly whose own history is held only in its root's design layer (CADIR v11), which no
/// part's slice carries: when nothing else was written, that unmapped history is the stop.
fn rooted(model: &Model, import_only: bool, mut result: Outcome) -> Outcome {
    if !import_only
        && matches!(result.check, Check::NotApplicable(_))
        && crate::design_history_to_rebuild(model)
    {
        result.check = Check::Flattened(crate::history::DESIGN_ONLY_UNMAPPED.to_owned());
    }
    result
}

/// Whether `part` has features but no faces: no geometry to write, yet a history to keep.
fn faceless_history(part: &Model) -> bool {
    part.ir.geometry.faces.is_empty() && crate::states_steps(part)
}

fn plan_parts(
    writer: &SolidCraftWriter,
    parts: &[&Model],
    report: &mut Report,
    checks: &mut Vec<(String, Check)>,
    features: &mut Vec<FeatureOutcome>,
) {
    for part in parts {
        if writer
            .plan_deadline
            .is_some_and(|deadline| dutchman_core::time::Instant::now() >= deadline)
        {
            return;
        }
        // Leaves whose geometry cannot be written contribute no written history.
        // A faceless part with features still keeps its history, as conversion writes it.
        let keeps = faceless_history(part)
            && crate::VersionGate::RemoveBody.supported(writer.resolved_version());
        if writer.import_only || (step::restatable(part).is_err() && !keeps) {
            continue;
        }
        let file = part.source_file.as_deref().unwrap_or(&part.name);
        let mut part_report = Report::default();
        let mut mapping = history::map_until(
            part,
            &mut part_report,
            writer.resolved_version(),
            writer.sketches,
            &own_losses(&part.name, report.losses()),
            writer.plan_deadline,
        );
        writer.plan_blends(&mut mapping);
        crate::output_links::not_written(&mut mapping.features);
        features.extend(mapping.features.iter().cloned().map(|mut feature| {
            feature.name = Some(format!("{file}: {}", feature.name.unwrap_or_default()));
            feature
        }));
        let check = match &mapping.result {
            Ok(history) if history.stop.is_some() => {
                Check::Partial(crate::partial_summary(history))
            }
            Ok(_) => Check::Unverified("not checked: inspect writes nothing".to_owned()),
            Err(reason) => unwritten(
                part,
                &mapping.features,
                reason.clone(),
                report.history_left_out(Some(file)),
            ),
        };
        report.push_part(part_history(part, &mapping.features, check));
        match mapping.result {
            Ok(ref history) if history.stop.is_some() => {
                report.append_prefixed(part_report, file);
                report.push(
                    Severity::Degraded,
                    HISTORY,
                    format!("{file}: {}", crate::partial_summary(history)),
                );
                checks.push((
                    part.name.clone(),
                    Check::Partial(format!(
                        "{}; prefix unverified: inspect writes nothing",
                        crate::partial_summary(history)
                    )),
                ));
            }
            Ok(_) => {
                report.append_prefixed(part_report, file);
                checks.push((
                    part.name.clone(),
                    Check::Unverified("not checked: inspect writes nothing".to_owned()),
                ));
            }
            Err(reason) if !mapping.features.is_empty() => {
                report.append_prefixed(part_report, file);
                report.push(
                    Severity::Info,
                    HISTORY,
                    format!("{file}: flattened: {reason}"),
                );
                checks.push((part.name.clone(), Check::Flattened(reason)));
            }
            Err(_) => report.append_prefixed(part_report, file),
        }
    }
}

/// What became of `part`'s history, from its features and its check.
fn part_history(part: &Model, features: &[FeatureOutcome], check: Check) -> PartHistory {
    let counted = features
        .iter()
        .filter(|f| f.status != FeatureStatus::LeftOut);
    PartHistory {
        name: part.name.clone(),
        check,
        mapped: counted
            .clone()
            .filter(|f| matches!(f.status, FeatureStatus::Mapped | FeatureStatus::NotNeeded))
            .filter(|f| !f.imported)
            .count(),
        rebuilt: counted
            .clone()
            .filter(|f| f.status == FeatureStatus::Mapped && !f.reapplied && !f.imported)
            .count(),
        imported: counted
            .clone()
            .filter(|f| f.status == FeatureStatus::Mapped && f.imported)
            .count(),
        reapplied: counted
            .clone()
            .filter(|f| f.status == FeatureStatus::Mapped && f.reapplied)
            .count(),
        unchecked: counted
            .clone()
            .filter(|f| f.status == FeatureStatus::Mapped && f.body_unchecked && !f.reapplied)
            .count(),
        needing: counted
            .clone()
            .filter(|f| f.status != FeatureStatus::NotNeeded)
            .count(),
        total: counted.count(),
    }
}

/// The check of a part whose history was not written for `reason`: flattened when it has
/// source features, including features held only in its design layer, else none applies.
fn unwritten(
    part: &Model,
    features: &[FeatureOutcome],
    reason: String,
    left_out: Option<&str>,
) -> Check {
    // The decoder left this part's history out and wrote its geometry alone: that is its stop.
    if let Some(why) = left_out {
        return Check::Flattened(why.to_owned());
    }
    if features.is_empty() && !crate::design_history_to_rebuild(part) {
        Check::NotApplicable(reason)
    } else {
        Check::Flattened(reason)
    }
}

/// Parts and why, grouped by reason in first-seen order: at most [`LISTED`] names to a reason
/// and [`LISTED`] reasons, the rest counted, so a large assembly gets a short line.
fn parts_by_reason<'a>(parts: impl Iterator<Item = (&'a String, &'a String)>) -> String {
    let mut groups: Vec<(&str, Vec<&str>)> = Vec::new();
    for (name, why) in parts {
        match groups
            .iter_mut()
            .find(|(reason, _)| *reason == why.as_str())
        {
            Some((_, names)) => names.push(name),
            None => groups.push((why, vec![name])),
        }
    }
    let more = |count: usize| {
        if count > LISTED {
            format!(", and {} more", count - LISTED)
        } else {
            String::new()
        }
    };
    let mut lines: Vec<String> = groups
        .iter()
        .take(LISTED)
        .map(|(why, names)| {
            let shown: Vec<&str> = names.iter().take(LISTED).copied().collect();
            format!("{}{}: {why}", shown.join(", "), more(names.len()))
        })
        .collect();
    if groups.len() > LISTED {
        lines.push(format!("and {} more reasons", groups.len() - LISTED));
    }
    lines.join("; ")
}

/// How many part names, and reasons, a history reason lists before counting the rest.
const LISTED: usize = 3;

/// What became of the parts' histories, as one outcome for the design. Each check comes with
/// the part's name, so a design that is not wholly verified says which parts and why.
fn outcome(histories: &[(String, Check)], features: Vec<FeatureOutcome>) -> Outcome {
    let written: Vec<&(String, Check)> = histories
        .iter()
        .filter(|(_, check)| matches!(check, Check::Verified | Check::Unverified(_)))
        .collect();
    let partial = parts_by_reason(histories.iter().filter_map(|(name, check)| match check {
        Check::Partial(why) => Some((name, why)),
        Check::Flattened(why) if !written.is_empty() => Some((name, why)),
        _ => None,
    }));
    let flattened = parts_by_reason(histories.iter().filter_map(|(name, check)| match check {
        Check::Flattened(why) => Some((name, why)),
        _ => None,
    }));
    let some_partial = !partial.is_empty();
    let check = if some_partial {
        Check::Partial(partial)
    } else if written.is_empty() && !flattened.is_empty() {
        // Parts with source features whose history could not be rebuilt: that is a stop,
        // not an assembly with no history to write.
        Check::Flattened(format!(
            "no part's history could be rebuilt; the parts are placed as geometry: {flattened}"
        ))
    } else if written.is_empty() {
        let sketches = histories.iter().any(
            |(_, check)| matches!(check, Check::NotApplicable(why) if why == SKETCHES_AT_OPENING),
        );
        Check::NotApplicable(if sketches {
            "no part's history was written; the parts are placed as geometry, and the design's \
             own sketches are kept: the final check that the design opens replays them"
                .to_owned()
        } else {
            "no part's history was written; the parts are placed as geometry".to_owned()
        })
    } else if written.iter().all(|(_, check)| *check == Check::Verified) {
        Check::Verified
    } else {
        let unchecked = parts_by_reason(written.iter().filter_map(|(name, check)| match check {
            Check::Unverified(why) => Some((name, why)),
            _ => None,
        }));
        Check::Unverified(format!(
            "not every part's history was checked in SolidCraft: {unchecked}"
        ))
    };
    Outcome {
        mode: if some_partial {
            Mode::PartialHistory
        } else if written.is_empty() {
            Mode::Import
        } else {
            Mode::History
        },
        check,
        features,
    }
}

/// What became of a part's history in its component.
#[derive(Clone, PartialEq, Eq)]
enum Replay {
    /// No history is live: the part's geometry is its live Import.
    None,
    /// The history is live, a Remove takes away the bodies it makes, and the Import of the
    /// rest of the design follows it under this name.
    Rest(String),
    /// The history is live, and the original geometry follows it, suppressed.
    BesideOriginal,
    /// The history is live and is the original geometry itself.
    IsOriginal,
}

/// Owned work for one leaf part. IDs, names, and all shared state belong to Builder.
struct PreparedPart {
    step: Option<String>,
    report: Report,
    history: Option<PreparedHistory>,
    references: Option<(history::History, Report)>,
    /// The history of a part that has no geometry of its own.
    own: Option<crate::bridged::Own>,
}

struct PreparedHistory {
    unmapped: Option<usize>,
    mapping: history::Mapping,
    report: Report,
    checked: Option<verify::Outcome>,
    partial_check: Option<Check>,
    /// What SolidCraft answered while the history was mapped and checked.
    evaluator: Option<std::sync::Arc<dyn crate::SolidCraftEvaluator>>,
}

/// The decode losses the source reported for `part`'s own design. cadmpeg prefixes a loss from
/// a referenced design with `xref <design name>: `; another design's loss is never evidence here.
fn own_losses(name: &str, losses: &[dutchman_core::Loss]) -> Vec<dutchman_core::Loss> {
    let prefix = format!("xref {name}: ");
    losses
        .iter()
        .filter(|loss| loss.detail.starts_with(&prefix))
        .cloned()
        .collect()
}

/// A part's history with the result of each step that can't be rebuilt imported, as the last
/// resort ([`history::bridge`]).
// The result is named because the predicate borrowing `own` has to be dropped before it.
#[allow(clippy::let_and_return)]
fn prepare_history(
    writer: &SolidCraftWriter,
    design: &DesignStates<'_>,
    part: &Model,
    step: &str,
    source_losses: &[dutchman_core::Loss],
    progress: Option<&dutchman_core::Progress<'_>>,
) -> Result<PreparedHistory, Error> {
    let (writer, replays) = writer.remembering();
    let losses = own_losses(&part.name, source_losses);
    let own;
    let stored = if part.ir.fragment {
        design
    } else {
        own = DesignStates::new(part, source_losses, false);
        &own
    };
    if writer.surveyed(part, step, &losses, stored, progress)? {
        return Ok(PreparedHistory {
            unmapped: None,
            mapping: history::Mapping::none("the history was only surveyed"),
            report: Report::default(),
            checked: None,
            partial_check: None,
            evaluator: writer.evaluator.clone(),
        });
    }
    let first = prepare_rebuilt(&writer, design, part, step, source_losses, progress)?;
    let recorded = history::bridge::recorded(part, stored);
    let kept = history::bridge::run(
        &recorded,
        &replays,
        first,
        |retries| {
            let writer = writer.retrying(retries);
            prepare_rebuilt(&writer, design, part, step, source_losses, progress)
        },
        |retries| {
            writer
                .retrying(retries)
                .bridge_probe(part, step, &losses, stored, progress)
        },
    );
    kept
}

impl history::bridge::Attempt for PreparedHistory {
    fn mapping(&self) -> &history::Mapping {
        &self.mapping
    }

    fn unmapped(&self) -> Option<usize> {
        self.unmapped
    }
}

/// Maps and checks a part's history. Where the recorded bodies contradict a feature whose
/// profile the source gives, or SolidCraft refuses to build it, the part is mapped again with
/// that profile read from them, for as long as that rebuilds more of it.
fn prepare_rebuilt(
    writer: &SolidCraftWriter,
    design: &DesignStates<'_>,
    part: &Model,
    step: &str,
    source_losses: &[dutchman_core::Loss],
    progress: Option<&dutchman_core::Progress<'_>>,
) -> Result<PreparedHistory, Error> {
    let mut writer = writer.clone();
    let mut best = map_and_check(&writer, design, part, step, source_losses, progress)?;
    while let Some(id) = contradicted(&best.mapping) {
        if !writer.contradicted.insert(id) {
            break;
        }
        let next = map_and_check(&writer, design, part, step, source_losses, progress)?;
        if rebuilt(&next.mapping) <= rebuilt(&best.mapping) {
            break;
        }
        best = next;
    }
    Ok(best)
}

/// The source feature the history stops at because the recorded bodies contradict it, or
/// because SolidCraft can't build it.
fn contradicted(mapping: &history::Mapping) -> Option<String> {
    mapping.result.as_ref().ok()?.stop.as_ref()?;
    let first = mapping
        .features
        .iter()
        .find(|feature| feature.status == FeatureStatus::Blocked)?;
    let why = first.reason.as_deref()?;
    profile_failed(&first.kind, first.name.as_deref(), why)
        .then(|| first.source_id.clone())
        .flatten()
}

/// Whether `why` says that the step `name` itself builds another body than the recorded one, or
/// is an extrude SolidCraft refuses to build.
fn profile_failed(kind: &str, name: Option<&str>, why: &str) -> bool {
    let Some(name) = name else {
        return why.starts_with(history::CONTRADICTED);
    };
    if kind == "extrude" && why.starts_with(&format!("feature \"{name}\" failed:")) {
        return true;
    }
    // The comparison step by step puts the name of the step that differs first: another name
    // than this one's says that the steps between were not compared.
    why.strip_prefix(name)
        .and_then(|rest| rest.strip_prefix(": "))
        .unwrap_or(why)
        .starts_with(history::CONTRADICTED)
}

fn rebuilt(mapping: &history::Mapping) -> usize {
    mapping.result.as_ref().map_or(0, |history| history.mapped)
}

fn map_and_check(
    writer: &SolidCraftWriter,
    design: &DesignStates<'_>,
    part: &Model,
    step: &str,
    source_losses: &[dutchman_core::Loss],
    progress: Option<&dutchman_core::Progress<'_>>,
) -> Result<PreparedHistory, Error> {
    let mut part_report = Report::default();
    // A slice of the design shares the design's states with every other slice. A part read from
    // a file of its own has its own.
    let own;
    let stored = if part.ir.fragment {
        design
    } else {
        own = DesignStates::new(part, source_losses, false);
        &own
    };
    let mut mapping = history::map_with_source_profile_check(
        part,
        &mut part_report,
        writer.resolved_version(),
        writer.sketches,
        &mut crate::Measuring {
            writer,
            model: part,
            step,
            progress,
            stored,
            known: BTreeMap::new(),
            recorded: BTreeMap::new(),
            refusal: None,
        },
        progress,
        &own_losses(&part.name, source_losses),
    );
    if let Ok(history) = &mut mapping.result {
        if let Err(why) = history::base::restate(history, part) {
            mapping.result = Err(why);
        }
    }
    let unmapped = history::bridge::unmapped(&mapping);
    writer.prove_blends(part, &mut mapping, step, progress)?;
    part_report.append(std::mem::take(&mut mapping.notes));
    let mut checked = if let Ok(history) = &mapping.result {
        if history.stop.is_some() {
            None
        } else {
            let written = writer.history_design(part, history, step, Live::History, false)?;
            Some(writer.check(part, history, step, &written, progress, &mut part_report)?)
        }
    } else {
        None
    };
    // The final shape says nothing about the steps on the way: those the source recorded bodies
    // after are held to them, as in a history that ends early.
    if matches!(checked, Some(verify::Outcome::Matches))
        && writer.confirm_recovered(part, &mut mapping, step, &mut part_report, progress)
    {
        checked = None;
    }
    if checked.is_none() || matches!(&checked, Some(verify::Outcome::Differs(_))) {
        if let Some((confirmed, notes)) = writer.confirm_historical_profile(
            part,
            step,
            progress,
            &own_losses(&part.name, source_losses),
        ) {
            mapping = confirmed;
            part_report = notes;
            checked = Some(verify::Outcome::Matches);
        }
    }
    writer.measure_states(&mut mapping, checked.as_ref(), stored, part);
    let partial_check = if let Some(verify::Outcome::Differs(why)) = &checked {
        Some(writer.partial(
            part,
            &mut mapping,
            step,
            Some(format!("replay differs ({why})")),
            &mut part_report,
            progress,
        )?)
    } else if mapping.result.as_ref().is_ok_and(|h| h.stop.is_some()) {
        Some(writer.partial(part, &mut mapping, step, None, &mut part_report, progress)?)
    } else {
        None
    };

    crate::report_sketches(&mapping.features, &mut part_report);
    if let Ok(history) = &mapping.result {
        if history.stop.is_some() {
            let original = writer.history_design(part, history, step, Live::Original, false)?;
            writer.check_import(part, &original, &mut part_report, progress, None);
        }
    }
    Ok(PreparedHistory {
        unmapped,
        mapping,
        report: part_report,
        checked,
        partial_check,
        evaluator: writer.evaluator.clone(),
    })
}

/// Maps and checks the history of a part that has no geometry of its own, with every retry it
/// gets.
fn prepare_own(
    writer: &SolidCraftWriter,
    design: &DesignStates<'_>,
    part: &Model,
    source_losses: &[dutchman_core::Loss],
    progress: Option<&dutchman_core::Progress<'_>>,
) -> Result<crate::bridged::Own, Error> {
    let own;
    let stored = if part.ir.fragment {
        design
    } else {
        own = DesignStates::new(part, source_losses, false);
        &own
    };
    let (writer, replays) = writer.remembering();
    let losses = own_losses(&part.name, source_losses);
    if writer.surveyed(part, "", &losses, stored, progress)? {
        return Ok(crate::bridged::Own {
            mapping: history::Mapping::none("the history was only surveyed"),
            report: Report::default(),
            check: None,
            unmapped: None,
        });
    }
    let first = writer.own_attempt(part, &losses, stored, progress)?;
    let kept = history::bridge::run(
        &history::bridge::recorded(part, stored),
        &replays,
        first,
        |retries| {
            writer
                .retrying(retries)
                .own_attempt(part, &losses, stored, progress)
        },
        |retries| {
            writer
                .retrying(retries)
                .bridge_probe(part, "", &losses, stored, progress)
        },
    );
    kept
}

/// Whether the history of a part without geometry is mapped and checked by [`prepare_own`]: the
/// bodies it makes have to be removed again.
fn prepares_own_history(writer: &SolidCraftWriter, part: &Model) -> bool {
    !writer.import_only
        && faceless_history(part)
        && crate::VersionGate::RemoveBody.supported(writer.resolved_version())
}

fn prepare_part(
    writer: &SolidCraftWriter,
    design: &DesignStates<'_>,
    part: &Model,
    source_losses: &[dutchman_core::Loss],
    progress: Option<&dutchman_core::Progress<'_>>,
) -> Result<PreparedPart, Error> {
    let _preparing = progress.map(|p| p.preparing_part(part));
    #[cfg(all(debug_assertions, not(target_family = "wasm")))]
    crate::slow_part(&part.name);
    let mut report = Report::default();
    // An assembly places the bodies of its parts: only its own history is prepared here.
    let step = if part.assembly.is_some() || part.ir.geometry.bodies.is_empty() {
        None
    } else {
        Some(step::restate_for_imports(part, &mut report)?)
    };
    let history = match &step {
        Some(step) if !writer.import_only => Some(prepare_history(
            writer,
            design,
            part,
            step,
            source_losses,
            progress,
        )?),
        _ => None,
    };
    let references = if step.is_some() && writer.import_only && writer.sketches {
        let mut notes = Report::default();
        let (references, _) = history::sketches(part, &mut notes);
        Some((references, notes))
    } else {
        None
    };
    let own = if step.is_none() && prepares_own_history(writer, part) {
        Some(prepare_own(writer, design, part, source_losses, progress)?)
    } else {
        None
    };
    Ok(PreparedPart {
        step,
        report,
        history,
        references,
        own,
    })
}

fn prepare_parts(
    writer: &SolidCraftWriter,
    design: &DesignStates<'_>,
    assembly: &Assembly,
    repeats: &BTreeMap<PartPath, PartPath>,
    source_losses: &[dutchman_core::Loss],
    report: &mut Report,
    progress: Option<&dutchman_core::Progress<'_>>,
) -> Vec<Option<PreparedPart>> {
    if writer.threads == 1 {
        report.set_threads(1, 1);
        return Vec::new();
    }
    let mut parts = Vec::new();
    repeats::with_parents(
        assembly,
        repeats,
        &|part| prepares_own_history(writer, part),
        &mut Vec::new(),
        &mut parts,
    );
    // Include geometry density, not just bodies: preparing one detailed body can keep
    // STEP, history and a replay child alive together. Prepared results stay resident
    // until the coordinator writes them, so also budget the whole retained queue.
    let peaks: Vec<_> = parts
        .iter()
        .map(|part| {
            dutchman_core::parallel::part_peak_bytes(
                dutchman_core::parts::entity_count(part),
                part.ir.geometry.bodies.len(),
            )
        })
        .collect();
    let estimate = peaks.iter().copied().max().unwrap_or(256 << 20).max(
        if writer.history_check_skipped().is_none() {
            writer.memory_budget.unwrap_or(0)
        } else {
            0
        },
    );
    // The process floor belongs to a live worker, not to every queued result.
    let retained = parts.iter().fold(0u64, |total, part| {
        total.saturating_add(dutchman_core::parts::entity_count(part).saturating_mul(4 << 10))
    });
    // Small imported parts do not repay thread overhead. In a 256-cube benchmark,
    // 16 workers used about 14 MiB more than serial preparation without saving time.
    let light_imports = parts.iter().zip(&peaks).all(|(part, peak)| {
        *peak == (256 << 20)
            && part.ir.geometry.bodies.len() <= 1
            && (writer.import_only || part.ir.design.features.is_empty())
            && (!writer.sketches || part.ir.design.sketches.is_empty())
    });
    let available = writer.preparation_memory();
    let workers = if (writer.threads == 0 && light_imports)
        || available.is_some_and(|free| retained > free / 2)
    {
        1
    } else {
        dutchman_core::parallel::workers_with_memory(
            writer.threads,
            parts.len(),
            estimate,
            available,
        )
    };
    report.set_threads(writer.threads, workers);
    if workers == 1 {
        return Vec::new();
    }
    if !writer.import_only {
        // Initialize version detection on the coordinator; workers only read the cache.
        writer.resolved_version();
    }
    // The longest history first: one left for the end would be waited for alone.
    let mut order: Vec<usize> = (0..parts.len()).collect();
    order.sort_by_key(|at| {
        std::cmp::Reverse(
            parts
                .get(*at)
                .map_or(0, |part| part.ir.design.features.len()),
        )
    });
    let results = dutchman_core::parallel::prepare_ordered(&order, workers, |at| {
        let part = *parts
            .get(*at)
            .ok_or_else(|| Error::Encode("no such part".to_owned()))?;
        #[cfg(test)]
        if let Some(hook) = writer.prepare_hook {
            hook(part);
        }
        let result = prepare_part(writer, design, part, source_losses, progress);
        // An assembly is finished once its parts are written too.
        if result.is_ok() && part.assembly.is_none() {
            if let Some(p) = progress {
                p.finish_work_for(part, (part.ir.design.features.len() as u64).max(1));
            }
        }
        result
    });
    let mut prepared: Vec<_> = order.into_iter().zip(results).collect();
    prepared.sort_by_key(|(at, _)| *at);
    prepared.into_iter().map(|(_, result)| result).collect()
}

/// Where `component` stands in the design, when it and each component it is in are placed
/// exactly once; the root component is 0.
fn world_frame(
    placements: &BTreeMap<u64, (u64, [[f64; 4]; 3])>,
    occurrences: &[Value],
    component: u64,
) -> Option<[[f64; 4]; 3]> {
    let mut frame = IDENTITY;
    let mut at = component;
    // No component is deeper than there are placements.
    for _ in 0..=placements.len() {
        if at == 0 {
            return Some(frame);
        }
        let mut placed = placements.iter().filter(|(_, (held, _))| *held == at);
        let (Some((id, (_, transform))), None) = (placed.next(), placed.next()) else {
            return None;
        };
        frame = compose(transform, &frame);
        at = occurrences
            .iter()
            .find(|row| row.get("id").and_then(Value::as_u64) == Some(*id))?
            .get("parent")?
            .as_u64()?;
    }
    None
}

/// The design's components, occurrences and Import features as they are built.
struct Builder<'r> {
    progress: Option<&'r dutchman_core::Progress<'r>>,
    /// The source's decode losses: evidence for each part's history, never written.
    source_losses: Vec<dutchman_core::Loss>,
    prepared: std::vec::IntoIter<Option<PreparedPart>>,
    writer: &'r SolidCraftWriter,
    /// The states the design stores, which describe all of its components.
    design: &'r DesignStates<'r>,
    container: Container,
    report: &'r mut Report,
    next_id: u64,
    components: Vec<Value>,
    occurrences: Vec<Value>,
    features: Vec<Value>,
    /// The design's parameters, from every part whose history is written.
    params: Vec<Value>,
    /// The sheet rules the parts' histories use, each once by name.
    sheet_rules: Vec<Value>,
    /// Parameter names given so far.
    taken: BTreeSet<String>,
    /// The parameters written so far, which two parts of one design may share.
    written_params: history::WrittenParams,
    /// Looks of the bodies the parts' histories make, by body name.
    looks: BTreeMap<String, Value>,
    /// Looks of those bodies' faces, each by a point in its part's own frame, which SolidCraft
    /// applies to every occurrence of the part.
    face_looks: Vec<Value>,
    /// Name every imported body when looks are shared across the design.
    has_appearances: bool,
    /// Body names the parts' histories use so far, kept unique across parts.
    bodies: history::BodyNames,
    /// What became of each part's history.
    histories: Vec<(String, Check)>,
    /// Every part's features, for the outcome.
    outcomes: Vec<FeatureOutcome>,
    /// Component names given so far, kept unique.
    names: Vec<String>,
    /// Occurrences made so far under each component name, for naming the next.
    placed: BTreeMap<String, usize>,
    /// The parts that repeat a part before them, with where that one is.
    repeats: BTreeMap<PartPath, PartPath>,
    /// The component each part became (`None` for a part left out), by where the part is.
    written: BTreeMap<PartPath, Option<(u64, String)>>,
    /// Where the part being written is.
    path: PartPath,
    /// The occurrence each placement of a sub-assembly's became, by the sub-assembly's
    /// component (`None` for a part left out).
    inner: BTreeMap<u64, Vec<Option<u64>>>,
    /// Each occurrence's component and placement in its parent.
    placements: BTreeMap<u64, (u64, [[f64; 4]; 3])>,
    /// Each root design's contiguous feature range, including its nested components.
    groups: Vec<(String, std::ops::Range<usize>)>,
    own_group: Option<usize>,
    /// The occurrences to hide, including retained partial history.
    /// The written features of each source feature.
    written_from: BTreeMap<String, Vec<u64>>,
    /// The bodies the written histories make for other components: (CADIR body id, name).
    written_elsewhere: Vec<(String, String)>,
    hidden: BTreeSet<u64>,
    /// Retained-history occurrences, distinguished from source-hidden placements in notes.
    partial_hidden: BTreeSet<u64>,
    reference_sketches: Vec<Value>,
    emitted_sketches: BTreeMap<String, Vec<u64>>,
    /// The component of the first part whose slice of the source holds each sketch (by its
    /// CADIR id): where a sketch no part wrote itself belongs.
    slice_sketches: BTreeMap<String, u64>,
    /// The component written for each component definition (CADIR product definition id), the
    /// outermost one where a sub-assembly and its own bodies share a definition.
    definition_components: BTreeMap<String, u64>,
    /// The CADIR ids of the sketches some part wrote under its own component.
    written_sketches: BTreeSet<String>,
    /// Sketches of written histories that no feature is built on or the source hides: they
    /// start hidden.
    unused_sketches: Vec<Value>,
    /// Bodies written histories rebuild that the source hides: (component, body name).
    hidden_bodies: Vec<(u64, String)>,
    /// Projected sketches whose source another part's history builds ([`history::crosslink`]).
    unlinked: Vec<history::crosslink::Unlinked>,
}

impl Builder<'_> {
    fn id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    /// Adds `assembly`'s parts as components beneath component `parent` (0: the root), and its
    /// placements as occurrences inside it; returns the occurrence each placement became.
    fn assembly(&mut self, assembly: &Assembly, parent: u64) -> Result<Vec<Option<u64>>, Error> {
        let mut components = Vec::with_capacity(assembly.parts.len());
        let mut level = BTreeSet::new();
        for (index, part) in assembly.parts.iter().enumerate() {
            let start = self.features.len();
            self.path.push(index);
            let component = match self.repeats.get(&self.path) {
                Some(first) => {
                    let first = self.written.get(first).cloned().flatten();
                    first.map(|(id, _)| (id, self.unique(component_name(&part.name))))
                }
                None => {
                    let component = self.part(part, parent)?;
                    if let Some(p) = self.progress {
                        p.finish_work_for(part, (part.ir.design.features.len() as u64).max(1));
                    }
                    self.written.insert(self.path.clone(), component.clone());
                    component
                }
            };
            if let Some(p) = self.progress {
                p.finish_assembly_part(part);
            }
            self.path.pop();
            if let (Some((id, _)), Some(Some(definition))) =
                (&component, assembly.definitions.get(index))
            {
                if level.insert(definition.clone()) {
                    self.definition_components.insert(definition.clone(), *id);
                }
            }
            if parent == 0 {
                if let Some((_, name)) = &component {
                    if assembly.own_part == Some(index) {
                        self.own_group = Some(self.groups.len());
                    }
                    self.groups.push((name.clone(), start..self.features.len()));
                }
            }
            components.push(component);
        }
        let mut occurrences = Vec::with_capacity(assembly.placements.len());
        for (index, placement) in assembly.placements.iter().enumerate() {
            let transform = if self.writer.joints {
                &placement.transform
            } else {
                assembly
                    .stored_placements
                    .get(index)
                    .unwrap_or(&placement.transform)
            };
            let mut transform = match rigid(transform) {
                Ok((rotation, false)) => rotation,
                result => {
                    let kind = result.err().unwrap_or("unresolved reflected placement");
                    self.report.push_at(Stage::Write, Severity::Dropped, "placements", format!(
                        "Occurrence index {index} ({}) is left out: {kind}; check its source placement and convert again",
                        placement.name.as_deref().unwrap_or("unnamed")
                    ));
                    occurrences.push(None);
                    continue;
                }
            };
            if parent == 0 && self.writer.should_stand_up() {
                transform = compose(&dutchman_core::placement::STAND_UP_Y_TO_Z, &transform);
            }
            let Some(Some((component, name))) = components.get(placement.part).cloned() else {
                occurrences.push(None);
                continue;
            };
            let count = self.placed.entry(name.clone()).or_insert(0);
            *count += 1;
            let label = placement
                .name
                .clone()
                .unwrap_or_else(|| format!("{name}:{count}"));
            let id = self.id();
            self.occurrences.push(json!({
                "id": id,
                "name": label,
                "component": component,
                "parent": parent,
                "grounded": false,
                "transform": column_major(&transform),
            }));
            self.placements.insert(id, (component, transform));
            if placement.hidden {
                self.hidden.insert(id);
            }
            occurrences.push(Some(id));
        }
        Ok(occurrences)
    }

    fn timeline_groups(&mut self) -> Vec<Value> {
        if self.groups.len() < 2 {
            return Vec::new();
        }
        let mut groups = Vec::new();
        for (name, range) in std::mem::take(&mut self.groups) {
            let features: Vec<Value> = self
                .features
                .get(range)
                .unwrap_or_default()
                .iter()
                .filter_map(|feature| feature.get("id").cloned())
                .collect();
            if features.is_empty() {
                continue;
            }
            let id = self.id();
            self.report.push(
                Severity::Info,
                "timeline folders",
                format!(
                    "\"{name}\": {} {word_feature} grouped",
                    features.len(),
                    word_feature = if features.len() == 1 {
                        "feature"
                    } else {
                        "features"
                    }
                ),
            );
            groups.push(json!({"id": id, "name": name, "features": features, "parent": null}));
        }
        groups
    }

    /// Writes each import of another component's body as a copy of that body where the
    /// history of its component builds it ([`history::foreign_copy`]).
    fn link_foreign_copies(&mut self) {
        let supported = crate::VersionGate::BodyTransfer.supported(self.writer.resolved_version());
        let frame = |component: u64| world_frame(&self.placements, &self.occurrences, component);
        let outcomes = history::foreign_copy::link(
            &mut self.features,
            &self.written_from,
            &self.written_elsewhere,
            &|source, taker| {
                if !supported {
                    Err("the targeted SolidCraft cannot carry a body into another component")
                } else if frame(source).is_none() || frame(source) != frame(taker) {
                    Err("the two components don't share their coordinates")
                } else {
                    Ok(())
                }
            },
            &mut self.next_id,
        );
        for (import, outcome) in outcomes {
            if let Some(line) = history::foreign_copy::note(&import, &outcome) {
                self.report.push(Severity::Degraded, HISTORY, line);
            }
        }
    }

    /// Joints in the frames the core places their parts by. Source offsets are already
    /// folded into those frames; write both snaps and the frame sense unchanged so the
    /// SolidCraft solver closes A * motion * facing = B at those placements.
    fn joints(
        &mut self,
        joints: &[Joint],
        links: &[MotionLink],
        top: &[Option<u64>],
    ) -> (Vec<Value>, Vec<Value>) {
        let mut out = Vec::new();
        // The joints the source suppresses. They hold nothing.
        let mut off = BTreeSet::new();
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        let mut written: Vec<Option<(u64, f64)>> = Vec::with_capacity(joints.len());
        for joint in joints {
            let (Some((a, _)), Some((b, _))) =
                (self.resolve(&joint.a, top), self.resolve(&joint.b, top))
            else {
                self.report.push(
                    Severity::Dropped,
                    "joints",
                    "a joint is left out: a part it joins was left out".to_owned(),
                );
                written.push(None);
                continue;
            };
            // Each frame is in its own part, and the parts are placed where the joint puts
            // them (B's frame facing A's, moved by the joint's value), so solving moves nothing.
            let (kind, values, limits, value) = match &joint.motion {
                Motion::Rigid => ("rigid", json!([]), json!([]), 0.0),
                Motion::Revolute { angle, limits } => (
                    "revolute",
                    json!([angle]),
                    json!([limits.map(|(min, max)| [min, max])]),
                    *angle,
                ),
                Motion::Slider { distance, limits } => (
                    "slider",
                    json!([distance]),
                    json!([limits.map(|(min, max)| [min, max])]),
                    *distance,
                ),
            };
            let (a_frame, b_frame) = (joint.frame_a, joint.frame_b);
            let id = self.id();
            *counts.entry(kind).or_insert(0) += 1;
            let mut row = json!({
                "id": id,
                "name": format!("{} {}", title(kind), counts.get(kind).copied().unwrap_or(1)),
                "kind": kind,
                "a": {"occurrence": a, "snap": snap(&a_frame)},
                "b": {"occurrence": b, "snap": snap(&b_frame)},
                "values": values,
                "limits": limits,
                "flip": joint.flip,
                "offset": 0.0,
                "angle": 0.0,
            });
            if let (true, Some(fields)) = (joint.suppressed, row.as_object_mut()) {
                fields.insert("suppressed".to_owned(), json!(true));
            }
            if joint.suppressed && !joint.conflicting {
                off.insert(written.len());
            }
            written.push(Some((id, value)));
            out.push(row);
        }
        let mut out_links = Vec::new();
        for link in links {
            match (
                written.get(link.a).copied().flatten(),
                written.get(link.b).copied().flatten(),
            ) {
                (Some((id_a, val_a)), Some((id_b, val_b))) => {
                    let offset = val_b - link.ratio * val_a;
                    out_links.push(json!({
                        "a": id_a,
                        "ia": 0,
                        "b": id_b,
                        "ib": 0,
                        "ratio": link.ratio,
                        "offset": offset,
                    }));
                }
                _ => {
                    self.report.push(
                        Severity::Dropped,
                        "joints",
                        "a motion link is left out: a joint it couples was left out".to_owned(),
                    );
                }
            }
        }
        self.report.set_joints(
            counts
                .iter()
                .map(|(kind, n)| ((*kind).to_owned(), u64::try_from(*n).unwrap_or(u64::MAX)))
                .collect(),
        );
        let holding: Vec<&Value> = out
            .iter()
            .enumerate()
            .filter(|(index, _)| !off.contains(index))
            .map(|(_, row)| row)
            .collect();
        self.ground(&holding);
        if !out.is_empty() {
            let kinds: Vec<String> = counts
                .iter()
                .map(|(kind, n)| format!("{n} {kind}"))
                .collect();
            self.report.push(
                Severity::Info,
                "joints",
                format!(
                    "{} {word_joint} written as built ({}), holding their parts as placed{}",
                    out.len(),
                    kinds.join(", "),
                    if off.is_empty() {
                        String::new()
                    } else {
                        format!(
                            "; {} suppressed in the original file, holding nothing",
                            off.len()
                        )
                    },
                    word_joint = if out.len() == 1 { "joint" } else { "joints" }
                ),
            );
        }
        if !out_links.is_empty() {
            self.report.push(
                Severity::Info,
                "joints",
                format!("{} motion link(s) written", out_links.len()),
            );
        }
        (out, out_links)
    }

    /// Grounds each held placement: held where it is in what holds it, as a design's root
    /// component is held by the document, or by the occurrence that inserts the design.
    fn hold(&mut self, held: &[Vec<usize>], top: &[Option<u64>]) {
        for path in held {
            let Some((id, _)) = self.resolve(path, top) else {
                continue;
            };
            if let Some(occurrence) = self
                .occurrences
                .iter_mut()
                .find(|occurrence| occurrence.get("id").and_then(Value::as_u64) == Some(id))
            {
                occurrence["grounded"] = json!(true);
            }
        }
    }

    /// Grounds one occurrence in each set of occurrences the joints tie together but none
    /// ties to the design and none of which is held already: the second side of the set's
    /// first joint, the side a joint moves the other towards. A source that grounds nothing
    /// leaves SolidCraft's solver free to move the whole set; holding that side keeps every
    /// part where the source places it. `joints` leaves out those the source suppresses,
    /// which tie nothing together.
    fn ground(&mut self, joints: &[&Value]) {
        let side = |row: &Value, key: &str| row.pointer(&format!("/{key}/occurrence"))?.as_u64();
        // Union-find over the occurrences the joints name, 0 being the design.
        let mut parent: BTreeMap<u64, u64> = BTreeMap::new();
        fn root(parent: &BTreeMap<u64, u64>, mut at: u64) -> u64 {
            let mut steps = 0;
            while let Some(&up) = parent.get(&at) {
                if up == at || steps > parent.len() {
                    break;
                }
                at = up;
                steps += 1;
            }
            at
        }
        for row in joints {
            let (Some(a), Some(b)) = (side(row, "a"), side(row, "b")) else {
                continue;
            };
            parent.entry(a).or_insert(a);
            parent.entry(b).or_insert(b);
            let (ra, rb) = (root(&parent, a), root(&parent, b));
            if ra != rb {
                // The design's own set keeps 0 as its root, so it is never grounded again.
                let (keep, join) = if rb == 0 { (rb, ra) } else { (ra, rb) };
                parent.insert(join, keep);
            }
        }
        // A set the source holds a part of already is held.
        let mut grounded: BTreeSet<u64> = self
            .occurrences
            .iter()
            .filter(|row| row.get("grounded").and_then(Value::as_bool) == Some(true))
            .filter_map(|row| row.get("id").and_then(Value::as_u64))
            .filter(|id| parent.contains_key(id))
            .map(|id| root(&parent, id))
            .collect();
        for row in joints {
            let (Some(a), Some(b)) = (side(row, "a"), side(row, "b")) else {
                continue;
            };
            let set = root(&parent, a);
            if set == 0 || root(&parent, 0) == set || !grounded.insert(set) {
                continue;
            }
            let joint = row.get("name").and_then(Value::as_str).unwrap_or("a joint");
            if let Some(occurrence) = self
                .occurrences
                .iter_mut()
                .find(|occurrence| occurrence.get("id").and_then(Value::as_u64) == Some(b))
            {
                occurrence["grounded"] = json!(true);
                let name = occurrence
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("an occurrence")
                    .to_owned();
                self.report.push(
                    Severity::Info,
                    "joints",
                    format!(
                        "\"{name}\" is grounded, inferred: the source grounds none of the parts \
                         its joints tie together, so the fixed side of \"{joint}\" holds them"
                    ),
                );
            }
        }
    }

    /// The occurrence a placement path leads to (0, the design itself, for an empty path) and
    /// its placement in the world.
    fn resolve(&self, path: &[usize], top: &[Option<u64>]) -> Option<(u64, [[f64; 4]; 3])> {
        let mut occurrence = 0;
        let mut world = IDENTITY;
        let mut level = top;
        for (depth, index) in path.iter().enumerate() {
            occurrence = (*level.get(*index)?)?;
            let (component, placement) = self.placements.get(&occurrence)?;
            world = compose(&world, placement);
            if depth + 1 < path.len() {
                level = self.inner.get(component)?;
            }
        }
        Some((occurrence, world))
    }

    /// The component a part or sub-assembly becomes, with its name; `None` when it has
    /// geometry SolidCraft cannot show and is left out. A part with no bodies at all, as a
    /// component empty in its source, becomes an empty component, so joints to it still hold.
    fn part(&mut self, part: &Model, parent: u64) -> Result<Option<(u64, String)>, Error> {
        let _preparing = self.progress.map(|p| {
            p.step(
                dutchman_core::StepKind::Preparing,
                Some(&part.name),
                None,
                None,
            )
        });
        // In the order of [`repeats::with_parents`].
        let prepared = if part.assembly.is_none() || prepares_own_history(self.writer, part) {
            self.prepared.next().flatten()
        } else {
            None
        };
        #[cfg(all(debug_assertions, not(target_family = "wasm")))]
        if prepared.is_none() && part.assembly.is_none() {
            crate::slow_part(&part.name);
        }
        let mut prepared_history = None;
        let mut prepared_references = None;
        let mut prepared_own = None;
        let step = match prepared {
            Some(prepared) => {
                self.report.append(prepared.report);
                prepared_history = prepared.history;
                prepared_references = prepared.references;
                prepared_own = prepared.own;
                prepared.step
            }
            None => match &part.assembly {
                Some(_) => None,
                None if part.ir.geometry.bodies.is_empty() => None,
                None => match step::restate_for_imports(part, self.report) {
                    Ok(step) => Some(step),
                    Err(_) if self.keeps_own_history(part) => {
                        // A faceless wire is no geometry to write, but the history that made
                        // it still can be.
                        crate::missing::left_out(part, self.report);
                        None
                    }
                    Err(err) => {
                        let file = part.source_file.as_deref().unwrap_or(&part.name);
                        self.report
                            .push(Severity::Dropped, file, format!("left out: {err}"));
                        crate::missing::left_out(part, self.report);
                        unwritten_appearances(part, self.report);
                        return Ok(None);
                    }
                },
            },
        };
        let component = self.id();
        let name = self.unique(component_name(&part.name));
        self.components
            .push(json!({"id": component, "name": name, "parent": parent}));
        match (&part.assembly, step) {
            (Some(sub), _) => {
                if let Some(p) = self.progress {
                    p.begin_assembly_for(
                        std::ptr::from_ref(part) as usize,
                        &part.name,
                        sub.parts.len() as u64,
                    );
                }
                let occurrences = self.assembly(sub, component)?;
                if let Some(p) = self.progress {
                    p.end_assembly();
                }
                self.inner.insert(component, occurrences);
                if self.keeps_own_history(part) {
                    self.own_history(part, component, &name, prepared_own)?;
                }
            }
            (None, Some(step)) => {
                let replayed = self.history(
                    part,
                    &step,
                    component,
                    &name,
                    prepared_history,
                    prepared_references,
                )?;
                if replayed == Replay::IsOriginal {
                    return Ok(Some((component, name)));
                }
                let payloads = self
                    .container
                    .add_imports(part, &step, step::MAX_STEP_BYTES)?;
                let first = payloads
                    .first()
                    .map(|payload| payload.0.clone())
                    .ok_or_else(|| Error::Encode("the STEP import has no payload".into()))?;
                let id = self.id();
                let (label, suppressed) = match &replayed {
                    Replay::BesideOriginal => (ORIGINAL.to_owned(), true),
                    Replay::Rest(label) => (label.clone(), false),
                    _ => (feature_name(part), false),
                };
                let mut imported =
                    import_feature(part, id, &label, Some(component), suppressed, &first);
                if matches!(replayed, Replay::None | Replay::Rest(_)) {
                    let mut looks =
                        history::imported_restated(part, &step, self.report, self.has_appearances)?;
                    looks.rename_bodies(&name, &mut self.bodies, false);
                    if let (Some(names), Some(fields)) =
                        (looks.import_body_names(), imported.as_object_mut())
                    {
                        fields.insert("body_names".to_owned(), names.clone());
                    }
                    self.hidden_bodies.extend(
                        looks
                            .hidden_bodies
                            .iter()
                            .map(|body| (component, body.clone())),
                    );
                    self.looks.append(&mut looks.looks);
                    self.face_looks.append(&mut looks.face_looks);
                }
                let pieces = if part.merge_bodies && replayed == Replay::None {
                    body_names_of(&imported)
                } else {
                    Vec::new()
                };
                if payloads.len() > 1 {
                    let split = split_import(&imported, &payloads, || Ok(self.id()))?;
                    self.features.extend(split);
                } else {
                    self.features.push(imported);
                }
                if let Some((target, tools)) = pieces.split_first().filter(|(_, t)| !t.is_empty()) {
                    // The pieces share no face, so SolidCraft keeps them in the first one's body.
                    let id = self.id();
                    let label = self.unique(format!("{name} (one body)"));
                    self.features.push(json!({
                        "id": id,
                        "type": "combine",
                        "name": label,
                        "suppressed": false,
                        "target": target,
                        "tools": tools,
                        "operation": "join",
                        "keep_tools": false,
                    }));
                    // The joined pieces are no bodies of their own: they keep no look.
                    for tool in tools {
                        self.looks.remove(tool);
                    }
                }
            }
            (None, None) => {
                if !(self.keeps_own_history(part)
                    && self.own_history(part, component, &name, prepared_own)?)
                {
                    unwritten_appearances(part, self.report);
                }
            }
        }
        Ok(Some((component, name)))
    }

    /// Adds `part`'s feature history to component `component` when it maps and its replay
    /// checks out (or cannot be checked), as for a single part; says whether it did.
    fn history(
        &mut self,
        part: &Model,
        step: &str,
        component: u64,
        name: &str,
        prepared: Option<PreparedHistory>,
        references: Option<(history::History, Report)>,
    ) -> Result<Replay, Error> {
        let file = part.source_file.as_deref().unwrap_or(&part.name).to_owned();
        for sketch in &part.ir.design.sketches {
            self.slice_sketches
                .entry(sketch.id.to_string())
                .or_insert(component);
        }
        if self.writer.import_only {
            if self.writer.sketches {
                self.mark_written(part);
                let mut references = match references {
                    Some((references, report)) => {
                        self.report.append(report);
                        references
                    }
                    None => history::sketches(part, self.report).0,
                };
                self.remember_sketch_outputs(&references);
                references.relocate(self.next_id - 1, component, &prefix(name), &mut self.taken);
                self.next_id = references.next_id;
                self.reference_sketches.extend(
                    references
                        .features
                        .iter()
                        .filter_map(|f| f.get("id").cloned()),
                );
                self.features.append(&mut references.features);
                self.params.append(&mut references.params);
            }
            return Ok(Replay::None);
        }
        let PreparedHistory {
            mut mapping,
            report: mut part_report,
            mut checked,
            mut partial_check,
            evaluator,
            unmapped: _,
        } = match prepared {
            Some(prepared) => prepared,
            None => prepare_history(
                self.writer,
                self.design,
                part,
                step,
                &self.source_losses,
                self.progress,
            )?,
        };
        let mut writer = self.writer.clone();
        writer.evaluator = evaluator;
        let as_written = self.names_as_written(
            &writer,
            part,
            step,
            name,
            &self.bodies,
            &mut mapping,
            &mut part_report,
            &mut |mapping, report| {
                checked = None;
                partial_check =
                    Some(writer.partial(part, mapping, step, None, report, self.progress)?);
                Ok(())
            },
        )?;
        history::bridge::note(&mapping, &mut part_report);
        let outcome_start = self.outcomes.len();
        self.outcomes
            .extend(mapping.features.iter().cloned().map(|mut feature| {
                feature.name = Some(format!("{file}: {}", feature.name.unwrap_or_default()));
                feature.output = Default::default();
                feature
            }));
        let mut history = match mapping.result {
            Ok(history) => history,
            Err(reason) => {
                if !mapping.features.is_empty() {
                    self.report.push(
                        Severity::Info,
                        HISTORY,
                        format!("{file}: flattened: {reason}"),
                    );
                }
                let mut references = mapping.references;
                if !self.writer.sketches {
                    references.features.clear();
                }
                let kept = references.features.len();
                let left_out = part.ir.design.sketches.len().saturating_sub(kept);
                if kept > 0 {
                    self.mark_written(part);
                    if let Some(rows) = self.outcomes.get_mut(outcome_start..) {
                        for (row, source) in rows.iter_mut().zip(&mapping.features) {
                            row.output = source.output.clone();
                        }
                        crate::output_links::retain(rows, &references.features, self.next_id - 1);
                    }
                    self.remember_sketch_outputs(&references);
                    references.relocate_part(
                        self.next_id - 1,
                        component,
                        &prefix(name),
                        &mut self.taken,
                        part.source_file.as_deref(),
                        &mut self.written_params,
                    );
                    self.next_id = references.next_id;
                    self.reference_sketches.extend(
                        references
                            .features
                            .iter()
                            .filter_map(|f| f.get("id").cloned()),
                    );
                    self.features.append(&mut references.features);
                    self.params.append(&mut references.params);
                } else {
                    let ids = std::mem::take(&mut references.param_ids);
                    self.keep_parameters(part, &mut references.params, ids, &mut Vec::new());
                }
                if self.writer.sketches && (kept > 0 || left_out > 0) {
                    let noun = if kept == 1 { "sketch" } else { "sketches" };
                    let detail = if left_out > 0 {
                        format!("kept {kept} {noun} for reference; {left_out} left out")
                    } else {
                        format!("kept {kept} {noun} for reference")
                    };
                    part_report.push(Severity::Info, "sketches", detail);
                }
                self.report.append_prefixed(part_report, &file);
                let left_out = self.report.history_left_out(Some(&file)).map(str::to_owned);
                let check = unwritten(part, &mapping.features, reason, left_out.as_deref());
                if matches!(check, Check::Flattened(_)) {
                    self.histories.push((part.name.clone(), check.clone()));
                }
                self.report
                    .push_part(part_history(part, &mapping.features, check));
                return Ok(Replay::None);
            }
        };
        let summary = self.writer.history_summary(&history);
        // A history that could not be checked, written for a writer that keeps such a history
        // hidden: the original stays the part's visible model, as for a single part.
        let mut unverified_hidden = false;
        let check = if let Some(check) = partial_check {
            if let Check::Partial(why) = &check {
                self.report
                    .push(Severity::Degraded, HISTORY, format!("{file}: {why}"));
            }
            check
        } else {
            match checked.unwrap_or(verify::Outcome::Unverified("not checked".to_owned())) {
                verify::Outcome::Matches => {
                    self.report.push(
                        Severity::Info,
                        HISTORY,
                        format!("{file}: {summary}; verified against the original in SolidCraft"),
                    );
                    Check::Verified
                }
                verify::Outcome::Unverified(why)
                    if self.writer.keep_unverified_history_hidden(&history) =>
                {
                    self.report.push_at(
                        Stage::SolidCraft,
                        Severity::Degraded,
                        HISTORY,
                        format!(
                            "{file}: {summary}; unverified: {why}; kept hidden beside the original, which stays the visible model"
                        ),
                    );
                    unverified_hidden = true;
                    Check::Unverified(why)
                }
                verify::Outcome::Unverified(why) => {
                    self.report.push_at(
                        Stage::SolidCraft,
                        Severity::Info,
                        HISTORY,
                        format!("{file}: {summary}; unverified: {why}"),
                    );
                    Check::Unverified(why)
                }
                verify::Outcome::Differs(why) => {
                    self.report
                        .append_prefixed(history::helper_notes(&part_report), &file);
                    let reason = format!("replay differs ({why})");
                    self.report.push(
                        Severity::Info,
                        HISTORY,
                        format!("{file}: flattened: {reason}"),
                    );
                    self.report.push_part(part_history(
                        part,
                        &mapping.features,
                        Check::Flattened(reason.clone()),
                    ));
                    self.histories
                        .push((part.name.clone(), Check::Flattened(reason)));
                    let ids = std::mem::take(&mut history.param_ids);
                    self.keep_parameters(part, &mut history.params, ids, &mut Vec::new());
                    return Ok(Replay::None);
                }
            }
        };
        let partial = history.stop.is_some();
        self.report.append_prefixed(part_report, &file);
        if partial && history::base::only_stored(&history) {
            // Nothing in it could be edited: the visible Import already is the part.
            self.report.push(
                Severity::Info,
                HISTORY,
                format!("{file}: the kept history is only stored bodies; no hidden copy written"),
            );
            self.report
                .push_part(part_history(part, &mapping.features, check.clone()));
            self.histories.push((part.name.clone(), check));
            let ids = std::mem::take(&mut history.param_ids);
            self.keep_parameters(part, &mut history.params, ids, &mut Vec::new());
            return Ok(Replay::None);
        }
        let remeasure = history.rename_bodies(name, &mut self.bodies, partial);
        if !as_written.apply(&mut history) && remeasure && partial {
            let names = match self.writer.selected_evaluator(&self.writer.verification) {
                Ok(cli) => {
                    let design =
                        self.writer
                            .history_design(part, &history, step, Live::History, false)?;
                    let (outcome, _, names) =
                        verify::replay_named(cli.as_ref(), self.writer.timeout, &design);
                    matches!(outcome, verify::Outcome::Matches)
                        .then_some(names)
                        .flatten()
                }
                Err(_) => None,
            };
            if names.is_none() {
                self.report.push(Severity::Degraded, HISTORY, format!(
                    "{file}: cleanup body names after assembly renaming could not be verified; editable history kept hidden beside the original"
                ));
            }
            history.replayed_bodies = names;
        }
        let rest = partial && self.writer.writes_rest_visibly(&history);
        let hidden = (partial && !rest) || unverified_hidden;
        let whole = !hidden && !rest && history::base::whole(&history, part);
        let component = if hidden {
            let child = self.id();
            let occurrence = self.id();
            let label = if partial {
                "Editable history (partial)"
            } else {
                "Editable history (unverified)"
            };
            self.components
                .push(crate::document::editable_history_component(
                    child,
                    label,
                    component,
                    self.writer.resolved_version(),
                ));
            self.occurrences.push(json!({"id": occurrence, "name": format!("{label}:1"), "component": child, "parent": component, "grounded": true, "transform": column_major(&IDENTITY)}));
            // The prefix belongs to the part definition; each placement inherits its hide.
            self.placements.insert(occurrence, (child, IDENTITY));
            self.hidden.insert(occurrence);
            self.partial_hidden.insert(occurrence);
            child
        } else {
            component
        };
        if let Some(rows) = self.outcomes.get_mut(outcome_start..) {
            for (row, source) in rows.iter_mut().zip(&mapping.features) {
                row.output = source.output.clone();
            }
            crate::output_links::history(rows, &history, self.next_id - 1);
        }
        self.remember_sketch_outputs(&history);
        history.relocate_part(
            self.next_id - 1,
            component,
            &prefix(name),
            &mut self.taken,
            part.source_file.as_deref(),
            &mut self.written_params,
        );
        if rest {
            // The bodies it made are removed before the import, which takes their names.
            history.looks.clear();
            history.face_looks.clear();
            history.hidden_bodies.clear();
        } else if hidden {
            // The visible Import already is the part: the hidden copy builds no second body.
            history::suppress_bodies(&mut history.features);
        }
        self.mark_written(part);
        self.unused_sketches.extend(history.hidden_sketches());
        self.hidden_bodies.extend(
            history
                .hidden_bodies
                .iter()
                .map(|body| (component, body.clone())),
        );
        self.next_id = history.next_id;
        if !hidden {
            self.remember_written(&history);
        }
        for mut sketch in history.unlinked.drain(..) {
            sketch.name = format!("{file}: {}", sketch.name);
            self.unlinked.push(sketch);
        }
        self.features.append(&mut history.features);
        if let Some(bodies) = history
            .replayed_bodies
            .take()
            .filter(|bodies| rest && !bodies.is_empty())
        {
            let id = self.id();
            self.features.push(json!({
                "id": id,
                "name": crate::document::REMOVE,
                "type": "remove",
                "suppressed": false,
                "component": component,
                "bodies": bodies,
            }));
        }
        self.params.append(&mut history.params);
        for rule in history.sheet_rules.drain(..) {
            if !self
                .sheet_rules
                .iter()
                .any(|known| known.get("name") == rule.get("name"))
            {
                self.sheet_rules.push(rule);
            }
        }
        self.looks.append(&mut history.looks);
        self.face_looks.append(&mut history.face_looks);
        self.report
            .push_part(part_history(part, &mapping.features, check.clone()));
        self.histories.push((part.name.clone(), check));
        Ok(match (hidden, whole) {
            (true, _) => Replay::None,
            (false, _) if rest => {
                Replay::Rest(crate::document::rest_name(history.rest_from.as_deref()))
            }
            (false, true) => Replay::IsOriginal,
            (false, false) => Replay::BesideOriginal,
        })
    }

    /// Whether `part` has feature history to write although it has no geometry to restate:
    /// its bodies were moved to another component or consumed, or are wires without faces.
    fn keeps_own_history(&self, part: &Model) -> bool {
        !self.writer.import_only && faceless_history(part)
    }

    /// The names of a history's bodies once it stands in the assembly. A history that would
    /// not repeat there stops before the first feature that differs, and `check` runs again on
    /// what is left of it.
    #[allow(clippy::too_many_arguments)]
    fn names_as_written(
        &self,
        writer: &SolidCraftWriter,
        part: &Model,
        step: &str,
        name: &str,
        bodies: &history::BodyNames,
        mapping: &mut history::Mapping,
        report: &mut Report,
        check: &mut dyn FnMut(&mut history::Mapping, &mut Report) -> Result<(), Error>,
    ) -> Result<history::as_written::AsWritten, Error> {
        let offset = self.next_id - 1;
        while let Ok(history) = &mapping.result {
            let renamed = |written: &mut history::History| {
                written.rename_bodies(name, &mut bodies.clone(), false);
                written.relocate(offset, 0, &prefix(name), &mut self.taken.clone());
                for feature in &mut written.features {
                    if let Some(fields) = feature.as_object_mut() {
                        fields.remove("component");
                    }
                }
            };
            let mut measure = |history: &history::History| writer.steps(part, history, step);
            let (code, source, why) = match history.lost_body(name, bodies) {
                Some((source, why)) => ("history/body-name-lost", source, why),
                None => match history.as_written(renamed, &mut measure) {
                    Ok(names) => return Ok(names),
                    Err((source, why)) => ("history/assembly-differs", source, why),
                },
            };
            let kept = history.features.len();
            report.push_coded(Severity::Degraded, HISTORY, code, &why);
            history::shorten(mapping, source, why.clone());
            if mapping.result.is_ok() {
                check(mapping, report)?;
            }
            // Every round has to drop a feature.
            if mapping
                .result
                .as_ref()
                .is_ok_and(|history| history.features.len() >= kept)
            {
                mapping.result = Err(why);
            }
        }
        Ok(history::as_written::AsWritten::default())
    }

    /// Writes the history of `part`, which has no geometry of its own to compare it with, as
    /// far as the bodies the source stored after each feature confirm the rebuilt ones. The
    /// bodies the features make are removed again, so the part adds no geometry. Its
    /// parameters are written whenever its history maps, also for the features the history
    /// stops before, as for any other part; a parameter another component owns is left to
    /// that component. Says whether it wrote anything.
    fn own_history(
        &mut self,
        part: &Model,
        component: u64,
        name: &str,
        prepared: Option<crate::bridged::Own>,
    ) -> Result<bool, Error> {
        use crate::VersionGate;
        let version = self.writer.resolved_version();
        if !VersionGate::RemoveBody.supported(version) {
            return Ok(false);
        }
        let file = part.source_file.as_deref().unwrap_or(&part.name).to_owned();
        let own;
        let stored = if part.ir.fragment {
            self.design
        } else {
            own = DesignStates::new(part, &self.source_losses, false);
            &own
        };
        let prepared = match prepared {
            Some(prepared) => prepared,
            None => prepare_own(
                self.writer,
                self.design,
                part,
                &self.source_losses,
                self.progress,
            )?,
        };
        let crate::bridged::Own {
            mut mapping,
            report: mut part_report,
            check,
            ..
        } = prepared;
        let mut as_written = history::as_written::AsWritten::default();
        let check = if let Some(mut check) = check {
            let bodies = match &mapping.result {
                Ok(history) => self.bodies.with_bodies_of(history),
                Err(_) => self.bodies.clone(),
            };
            as_written = self.names_as_written(
                self.writer,
                part,
                "",
                name,
                &bodies,
                &mut mapping,
                &mut part_report,
                &mut |mapping, report| {
                    check = self.writer.check_own_history(part, mapping, stored, report);
                    Ok(())
                },
            )?;
            check
        } else {
            Check::NotApplicable("the part keeps only sketches: no bodies to compare".to_owned())
        };
        history::bridge::note(&mapping, &mut part_report);
        let features = mapping.features.clone();
        let mut history = match mapping.result {
            Ok(history) => history,
            Err(reason) => {
                return self.keep_unmapped_parameters(part, &file, &features, reason, part_report)
            }
        };
        let builds = history
            .features
            .iter()
            .any(|feature| feature.get("type").and_then(Value::as_str) != Some("sketch"));
        if !builds {
            // Nothing of it survives the check but sketches the owners write: its parameters
            // are all it adds.
            self.report.append_prefixed(part_report, &file);
            self.report.push(
                Severity::Info,
                HISTORY,
                format!("{file}: no rebuilt feature of it is confirmed; its parameters are kept"),
            );
            let mut params = std::mem::take(&mut history.params);
            let ids = std::mem::take(&mut history.param_ids);
            self.keep_parameters(part, &mut params, ids, &mut history.sheet_rules);
            self.report
                .push_part(part_history(part, &features, check.clone()));
            self.histories.push((part.name.clone(), check));
            return Ok(false);
        }
        // Renaming follows the cleanup names too, so it runs while the history holds them.
        let mut bodies = self.bodies.with_bodies_of(&history);
        let remeasure = history.rename_bodies(name, &mut bodies, true);
        let measured = as_written.apply(&mut history);
        let mut names = history.replayed_bodies.take();
        if remeasure && !measured {
            let design = self
                .writer
                .history_design(part, &history, "", Live::History, false)?;
            names = match self.writer.selected_evaluator(&self.writer.verification) {
                Ok(cli) => {
                    let (outcome, _, names) =
                        verify::replay_named(cli.as_ref(), self.writer.timeout, &design);
                    matches!(outcome, verify::Outcome::Matches)
                        .then_some(names)
                        .flatten()
                }
                Err(_) => None,
            };
        }
        let Some(names) = names else {
            self.report.push(
                Severity::Degraded,
                HISTORY,
                format!("{file}: the bodies of its history could not be named after assembly renaming; not written"),
            );
            return Ok(false);
        };
        for sketch in &part.ir.design.sketches {
            self.slice_sketches
                .entry(sketch.id.to_string())
                .or_insert(component);
        }
        let outcome_start = self.outcomes.len();
        self.outcomes
            .extend(features.iter().cloned().map(|mut feature| {
                feature.name = Some(format!("{file}: {}", feature.name.unwrap_or_default()));
                feature
            }));
        if let Some(rows) = self.outcomes.get_mut(outcome_start..) {
            for (row, source) in rows.iter_mut().zip(&features) {
                row.output = source.output.clone();
            }
            crate::output_links::history(rows, &history, self.next_id - 1);
        }
        self.remember_sketch_outputs(&history);
        history.relocate_part(
            self.next_id - 1,
            component,
            &prefix(name),
            &mut self.taken,
            part.source_file.as_deref(),
            &mut self.written_params,
        );
        // The bodies it makes are removed again below.
        history.looks.clear();
        history.face_looks.clear();
        history.hidden_bodies.clear();
        self.mark_written(part);
        self.unused_sketches.extend(history.hidden_sketches());
        self.next_id = history.next_id;
        self.remember_written(&history);
        for mut sketch in history.unlinked.drain(..) {
            sketch.name = format!("{file}: {}", sketch.name);
            self.unlinked.push(sketch);
        }
        self.features.append(&mut history.features);
        if !names.is_empty() {
            let id = self.id();
            self.features.push(json!({
                "id": id,
                "name": crate::document::REMOVE,
                "type": "remove",
                "suppressed": false,
                "component": component,
                "bodies": names,
            }));
        }
        self.params.append(&mut history.params);
        for rule in history.sheet_rules.drain(..) {
            if !self
                .sheet_rules
                .iter()
                .any(|known| known.get("name") == rule.get("name"))
            {
                self.sheet_rules.push(rule);
            }
        }
        self.report.append_prefixed(part_report, &file);
        if let Check::Partial(why) = &check {
            self.report
                .push(Severity::Info, HISTORY, format!("{file}: {why}"));
        }
        self.report
            .push_part(part_history(part, &features, check.clone()));
        self.histories.push((part.name.clone(), check));
        Ok(true)
    }

    /// Adds `params`, renamed where their name is taken, to the design's parameters.
    /// A part none of whose features can be rebuilt still states its parameters, as the
    /// features the history stops before do for any other part. They are written without
    /// features; the reason the history is not written stays in the report.
    fn keep_unmapped_parameters(
        &mut self,
        part: &Model,
        file: &str,
        features: &[FeatureOutcome],
        reason: String,
        part_report: Report,
    ) -> Result<bool, Error> {
        let mut notes = Report::default();
        let (mut params, ids) = history::params::map(part, &mut notes);
        if params.is_empty() {
            return Ok(false);
        }
        self.report.append_prefixed(part_report, file);
        self.report.push(
            Severity::Info,
            HISTORY,
            format!(
                "{file}: no feature of {:?} is rebuilt ({reason}); its parameters are kept",
                part.name
            ),
        );
        self.keep_parameters(part, &mut params, ids, &mut Vec::new());
        let check = Check::Flattened(reason);
        self.report
            .push_part(part_history(part, features, check.clone()));
        self.histories.push((part.name.clone(), check));
        Ok(false)
    }

    fn keep_parameters(
        &mut self,
        part: &Model,
        params: &mut Vec<Value>,
        param_ids: BTreeMap<String, String>,
        sheet_rules: &mut Vec<Value>,
    ) {
        let mut kept = history::History {
            params: std::mem::take(params),
            sheet_rules: std::mem::take(sheet_rules),
            param_ids,
            next_id: self.next_id,
            ..history::History::default()
        };
        kept.relocate_part(
            self.next_id - 1,
            0,
            "",
            &mut self.taken,
            part.source_file.as_deref(),
            &mut self.written_params,
        );
        self.params.append(&mut kept.params);
    }

    /// Remembers which written features each source feature of a relocated history has.
    fn remember_written(&mut self, history: &history::History) {
        self.written_elsewhere
            .extend(history.elsewhere.iter().cloned());
        for (id, source) in &history.source_ids {
            self.written_from
                .entry(source.clone())
                .or_default()
                .push(*id);
        }
    }

    fn remember_sketch_outputs(&mut self, history: &history::History) {
        let offset = self.next_id.saturating_sub(1);
        for feature in &history.features {
            let Some(id) = feature.get("id").and_then(Value::as_u64) else {
                continue;
            };
            if let (Some(source), Some(output)) =
                (history.sketch_sources.get(&id), id.checked_add(offset))
            {
                let ids = self.emitted_sketches.entry(source.clone()).or_default();
                if !ids.contains(&output) {
                    ids.push(output);
                }
            }
        }
    }

    /// Records that `part` wrote its slice's sketches under its own component.
    fn mark_written(&mut self, part: &Model) {
        self.written_sketches
            .extend(part.ir.design.sketches.iter().map(|s| s.id.to_string()));
    }

    /// Adds the sketches of the assembly's own file that no part wrote, those that map, hidden
    /// for reference as a flattened part's are, and returns their ids. A sketch in a part's
    /// slice of the source (the sketches its component owns) goes under that part's
    /// component, so a component's sketches sit with it; one that no part holds, such as a
    /// sketch of the design's own root component, goes to the design itself (SolidCraft's root
    /// component). The sketch is written once for the component, whatever number of times the
    /// component is placed.
    fn sketches(&mut self, model: &Model) -> Vec<Value> {
        if !self.writer.sketches {
            return Vec::new();
        }
        let owners = sketch_owners(model);
        let definitions =
            serde_json::to_value(&model.ir.model.product_definitions).unwrap_or_default();
        let component_owner = |owner: &str| {
            definitions.as_array().into_iter().flatten().any(|row| {
                row.get("id").and_then(Value::as_str) == Some(owner)
                    && row.pointer("/storage/kind").and_then(Value::as_str) != Some("file")
            })
        };
        let mut groups: BTreeMap<u64, BTreeSet<String>> = BTreeMap::new();
        let mut unplaced_owner = 0;
        for sketch in &model.ir.design.sketches {
            let id = sketch.id.to_string();
            if self.written_sketches.contains(&id) {
                continue;
            }
            let owner = owners.get(&id);
            let component = match owner.and_then(|d| self.definition_components.get(d)) {
                Some(component) => *component,
                None => {
                    let home = self.slice_sketches.get(&id).copied().unwrap_or(0);
                    unplaced_owner +=
                        usize::from(owner.is_some_and(|id| component_owner(id)) && home == 0);
                    home
                }
            };
            groups.entry(component).or_default().insert(id);
        }
        let mut hidden = Vec::new();
        let (mut homed, mut homed_left_out) = (0, 0);
        let wire = history::SketchWire::new();
        for (component, ids) in groups {
            let (mut kept, left_out) =
                history::sketches_where(model, &wire, self.report, &|id| ids.contains(id));
            let count = kept.features.len();
            if component == 0 {
                if count > 0 || left_out > 0 {
                    let noun = if count == 1 { "sketch" } else { "sketches" };
                    let mut detail =
                        format!("kept {count} {noun} in the design itself, for reference");
                    if unplaced_owner > 0 {
                        detail.push_str(&format!(
                            "; {unplaced_owner} owned by a component the design does not write"
                        ));
                    }
                    if left_out > 0 {
                        detail.push_str(&format!("; {left_out} left out"));
                    }
                    self.report.push(Severity::Info, "sketches", detail);
                }
            } else {
                homed += count;
                homed_left_out += left_out;
            }
            if count == 0 {
                continue;
            }
            let offset = self.next_id.saturating_sub(1);
            self.remember_sketch_outputs(&kept);
            kept.relocate(offset, component, &prefix(&model.name), &mut self.taken);
            self.next_id = kept.next_id;
            hidden.extend(
                kept.features
                    .iter()
                    .filter_map(|feature| feature.get("id").cloned()),
            );
            self.features.append(&mut kept.features);
            self.params.append(&mut kept.params);
        }
        if homed > 0 || homed_left_out > 0 {
            let noun = if homed == 1 { "sketch" } else { "sketches" };
            let detail = if homed_left_out > 0 {
                format!(
                    "kept {homed} {noun} under the component that holds them, for reference; \
                     {homed_left_out} left out"
                )
            } else {
                format!("kept {homed} {noun} under the component that holds them, for reference")
            };
            self.report.push(Severity::Info, "sketches", detail);
        }
        if !self.writer.import_only {
            let rows = independent_sketch_outcomes(model, &self.emitted_sketches, &self.outcomes);
            if !rows.is_empty() {
                let check = sketches_check(self.writer);
                let mut part = part_history(model, &rows, check.clone());
                part.name = format!("{} independent sketches", model.name);
                let name = part.name.clone();
                self.report.push_part(part);
                self.histories.push((name, check));
                self.outcomes.extend(rows);
            }
        }
        hidden
    }

    fn unique(&mut self, base: String) -> String {
        let mut name = base.clone();
        let mut n = 2;
        while self.names.contains(&name) {
            name = format!("{base} ({n})");
            n += 1;
        }
        self.names.push(name.clone());
        name
    }
}

/// A joint kind's name for the joints' own names.
fn title(kind: &str) -> &'static str {
    match kind {
        "revolute" => "Revolute",
        "slider" => "Slider",
        _ => "Rigid",
    }
}

/// A SolidCraft joint origin at a placement: its origin, and its z and x axes.
fn snap(frame: &[[f64; 4]; 3]) -> Value {
    let column = |c: usize| -> [f64; 3] {
        [0, 1, 2].map(|r| {
            frame
                .get(r)
                .and_then(|row| row.get(c))
                .copied()
                .unwrap_or(0.0)
        })
    };
    json!({"type": "frame", "origin": column(3), "z": column(2), "x": column(0)})
}

/// A source sketch emitted outside a body's timeline is still an editable source feature.
/// Associate it with the ids recorded during emission, without inferring a link from a name.
fn independent_sketch_outcomes(
    model: &Model,
    emitted: &BTreeMap<String, Vec<u64>>,
    reported: &[FeatureOutcome],
) -> Vec<FeatureOutcome> {
    let file = model.source_file.as_deref().unwrap_or(&model.name);
    let Some((rows, _)) = dutchman_core::design_history::project(&model.ir, &mut Report::default())
    else {
        return Vec::new();
    };
    rows.get("features")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|source| {
            if source.get("suppressed").and_then(Value::as_bool) == Some(true) {
                return None;
            }
            let sketch = source
                .pointer("/definition/value/value/sketch/sketch")
                .and_then(Value::as_str)?;
            if source
                .pointer("/definition/value/kind")
                .and_then(Value::as_str)
                != Some("sketch")
            {
                return None;
            }
            let ids = emitted.get(sketch)?;
            if ids.is_empty() {
                return None;
            }
            let ordinal = source.get("ordinal").and_then(Value::as_u64)?;
            let name = format!(
                "{file}: {}",
                source
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
            );
            if reported.iter().any(|row| {
                row.kind == "sketch"
                    && row.ordinal == Some(ordinal)
                    && row.name.as_deref() == Some(name.as_str())
            }) {
                return None;
            }
            Some(FeatureOutcome {
                source_id: source.get("id").and_then(Value::as_str).map(str::to_owned),
                selected_face_ids: Vec::new(),
                fillet_order_evidence: None,
                blend_diagnostics: Vec::new(),
                output: dutchman_core::FeatureOutput {
                    ids: ids.clone(),
                    method: dutchman_core::OutputMatch::Emitted,
                },
                name: Some(name),
                kind: "sketch".to_owned(),
                status: FeatureStatus::Mapped,
                reason: None,
                ordinal: Some(ordinal),
                variant: None,
                profile_unverified: false,
                body_unchecked: false,
                reapplied: false,
                imported: false,
                final_body: false,
                inferred: None,
            })
        })
        .collect()
}

/// The component definition that owns each sketch of `model`, by sketch id: the one listing
/// it, else the one that owns the feature building it.
fn sketch_owners(model: &Model) -> BTreeMap<String, String> {
    if !model.ir.scope_violations().is_empty() {
        return BTreeMap::new();
    }
    dutchman_core::design_history::sketch_owners(&model.ir)
}

#[cfg(test)]
#[test]
fn an_extrude_solidcraft_refuses_is_read_again_from_the_record_like_a_contradicted_one() {
    let refused = "feature \"Extrude1\" failed: the operation failed";
    assert!(profile_failed("extrude", Some("Extrude1"), refused));
    // Another step's refusal says nothing about this one, and only an extrude is read again.
    assert!(!profile_failed("extrude", Some("Extrude2"), refused));
    assert!(!profile_failed("fillet", Some("Extrude1"), refused));
    let differs = format!("{}1 mm", history::CONTRADICTED);
    assert!(profile_failed("extrude", None, &differs));
    assert!(profile_failed(
        "extrude",
        Some("Extrude1"),
        &format!("Extrude1: {differs}")
    ));
    assert!(!profile_failed(
        "extrude",
        Some("Extrude1"),
        &format!("Extrude2: {differs}")
    ));
}

#[cfg(test)]
#[test]
fn a_part_keeps_only_the_decode_losses_of_its_own_design() {
    let mut report = Report::default();
    for design in ["Panel", "Panel Copy", "Other"] {
        report.push_coded(
            Severity::Degraded,
            "source",
            "f3d/feature.extrude-profile-sketch-absent",
            format!("xref {design}: Extrude scope record 950 names an absent Sketch"),
        );
    }
    let own = own_losses("Panel", report.losses());
    assert_eq!(own.len(), 1);
    assert!(own[0].detail.starts_with("xref Panel: "));
    assert!(own_losses("Missing", report.losses()).is_empty());
}

#[cfg(test)]
#[test]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
fn a_sketch_belongs_to_the_scope_whose_timeline_holds_its_owning_feature() {
    // The design layer is the only owner of a sketch: the scope whose timeline holds the feature
    // that owns it. (A component's own list of sketches, which used to override this, is gone.)
    let mut wire = serde_json::to_value(cadmpeg_ir::CadIr::empty()).unwrap();
    let (owner_a, owner_b) = ("test:design:component#a", "test:design:component#b");
    let (timeline_a, timeline_b) = ("test:design:container#a", "test:design:container#b");
    let (feature_a, feature_b) = ("test:design:feature#a", "test:design:feature#b");
    let (first, second, stray) = (
        "test:design:sketch#first",
        "test:design:sketch#second",
        "test:design:sketch#stray",
    );
    let native = json!({"kind": "native", "value": {"kind": "test:Sketch", "native_options": {}, "source_settings": {}}});
    let sketch = |id: &str, owner: &str| {
        json!({"id": id, "owner": owner, "plane": {"kind": "placed", "inputs": [], "after": [], "resolved_in": {}},
            "solve": {"status": "current"}, "loops": [], "native_options": {}, "source_settings": {}})
    };
    let design = &mut wire["design"];
    design["scopes"] = json!([
        {"definition": owner_a, "roots": [timeline_a], "active_arrangements": [], "occurrences": {}, "current": [], "unproduced": []},
        {"definition": owner_b, "roots": [timeline_b], "active_arrangements": [], "occurrences": {}, "current": [], "unproduced": []},
    ]);
    design["containers"] = json!([
        {"kind": "ordered", "value": {"id": timeline_a, "kind": "timeline", "members": [{"kind": "feature", "value": feature_a}], "folders": [], "rollback": {"kind": "end"}}},
        {"kind": "ordered", "value": {"id": timeline_b, "kind": "timeline", "members": [{"kind": "feature", "value": feature_b}], "folders": [], "rollback": {"kind": "end"}}},
    ]);
    design["features"] = json!([
        {"id": feature_a, "name": "A", "definition": {"operation": native}},
        {"id": feature_b, "name": "B", "definition": {"operation": native}},
    ]);
    design["sketches"] = json!([
        sketch(first, feature_a),
        sketch(second, feature_b),
        sketch(stray, "test:design:feature#elsewhere"),
    ]);
    let model = Model {
        ir: dutchman_core::ir_wire::from_str(&wire.to_string()).unwrap(),
        fidelity: None,
        name: "synthetic".to_owned(),
        source_file: None,
        assembly: None,
        source_step: None,
        configuration_geometry: Default::default(),
        merge_bodies: false,
        openscad: None,
    };
    assert_eq!(
        sketch_owners(&model),
        BTreeMap::from([
            (first.to_owned(), owner_a.to_owned()),
            (second.to_owned(), owner_b.to_owned()),
        ])
    );
}

/// A component name as a parameter-name prefix: letters, digits and underscores.
fn prefix(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if cleaned.starts_with(|c: char| c.is_ascii_alphabetic()) {
        cleaned
    } else {
        format!("c_{cleaned}")
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod hidden_tests {
    use super::*;

    #[test]
    fn a_hidden_rebuilt_body_is_hidden_at_every_placement_by_its_world_name() {
        // Component 10 is placed twice at the root and holds one placement of component 20.
        let occurrences = vec![
            json!({"id": 1, "parent": 0, "component": 10, "name": "A:1"}),
            json!({"id": 2, "parent": 0, "component": 10, "name": "A:2"}),
            json!({"id": 3, "parent": 10, "component": 20, "name": "B:1"}),
        ];
        let bodies = [(10, "Peg".to_owned()), (20, "Pin".to_owned())];
        assert_eq!(
            placed_body_names(&occurrences, &bodies, 10),
            ["Peg", "Peg (A:2)", "Pin", "Pin (A:2/B:1)"]
        );
        // A body of a component nothing places keeps its own name.
        assert_eq!(
            placed_body_names(&occurrences, &[(30, "Loose".to_owned())], 10),
            ["Loose"]
        );
        // The cap bounds the names per body.
        assert_eq!(placed_body_names(&occurrences, &bodies[..1], 1), ["Peg"]);
    }

    #[test]
    fn a_wide_fan_out_of_placements_stays_within_the_cap() {
        // Components 10, 20 and 30, each placed 60 times inside the one before: 216000 paths
        // to a body of 30, of which only the first few are named.
        let mut occurrences = Vec::new();
        let mut id = 0;
        for (component, parent) in [(10, 0), (20, 10), (30, 20)] {
            for n in 1..=60 {
                id += 1;
                occurrences.push(json!({"id": id, "parent": parent, "component": component,
                    "name": format!("C{component}:{n}")}));
            }
        }
        let names = placed_body_names(&occurrences, &[(30, "Deep".to_owned())], 5);
        assert_eq!(names.len(), 5, "{names:?}");
        assert_eq!(names[0], "Deep");
    }

    #[test]
    fn hidden_paths_past_the_cap_are_counted_as_left_shown() {
        // Component 10 is placed by occurrences 1 and 2 at the root, and holds hidden 3.
        let occurrences = vec![
            json!({"id": 1, "parent": 0, "component": 10}),
            json!({"id": 2, "parent": 0, "component": 10}),
            json!({"id": 3, "parent": 10, "component": 20}),
        ];
        let identity = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ];
        let placements: BTreeMap<u64, (u64, [[f64; 4]; 3])> = [
            (1, (10, identity)),
            (2, (10, identity)),
            (3, (20, identity)),
        ]
        .into();
        let hidden = BTreeSet::from([3]);
        let (paths, left) = hidden_paths(&occurrences, &placements, &hidden, 8);
        assert_eq!(paths, [vec![1, 3], vec![2, 3]]);
        assert_eq!(left, 0);
        let (paths, left) = hidden_paths(&occurrences, &placements, &hidden, 1);
        assert_eq!(paths.len(), 1);
        assert_eq!(left, 1);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod prepare_tests {
    use super::*;
    use dutchman_core::{Format, Writer};

    #[test]
    fn a_worker_panic_retries_the_part_serially_without_changing_the_design() {
        let part = dutchman_core::read(
            Format::InventorPart,
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../dutchman-core/tests/fixtures/synthetic_cube.ipt"),
            &mut Report::default(),
        )
        .unwrap();
        let mut model = part.clone();
        let mut second = part.clone();
        second.name = "Forced panic".to_owned();
        model.assembly = Some(Assembly {
            parts: vec![part, second],
            placements: vec![
                dutchman_core::Placement {
                    unproven: false,
                    hidden: false,
                    name: None,
                    part: 0,
                    transform: IDENTITY,
                },
                dutchman_core::Placement {
                    unproven: false,
                    hidden: false,
                    name: None,
                    part: 1,
                    transform: IDENTITY,
                },
            ],
            own_part: None,
            joints: Vec::new(),
            links: Vec::new(),
            left_out: Vec::new(),
            held: Vec::new(),
            joint_notes: Vec::new(),
            stored_placements: Vec::new(),
            identities: Vec::new(),
            definitions: Vec::new(),
        });
        let serial = SolidCraftWriter::new()
            .verification(crate::Verification::Off)
            .threads(1);
        let mut parallel = serial.clone().threads(4);
        // Exercise actual workers even when the surrounding test suite has little free memory.
        parallel.prepare_available = Some(8 << 30);
        parallel.prepare_hook = Some(|part| {
            if part.name == "Forced panic" {
                panic!("forced part preparation panic");
            }
        });
        let mut expected = Vec::new();
        let mut expected_report = Report::default();
        serial
            .write(&model, &mut expected, &mut expected_report)
            .unwrap();
        let mut actual = Vec::new();
        let mut actual_report = Report::default();
        let events = std::sync::Mutex::new(Vec::new());
        let callback = |event| events.lock().unwrap().push(event);
        let progress = dutchman_core::Progress::new(&callback);
        parallel
            .write_with_progress(&model, &mut actual, &mut actual_report, Some(&progress))
            .unwrap();
        let events = events.into_inner().unwrap();
        assert!(events
            .iter()
            .any(|event| event
                .running
                .as_ref()
                .is_some_and(|step| step.name.as_deref() == Some("Forced panic")
                    && step.kind == dutchman_core::StepKind::Preparing)));
        assert!(events
            .last()
            .unwrap()
            .running
            .as_ref()
            .unwrap()
            .name
            .is_none());
        assert_eq!(expected, actual);
        assert_eq!(actual_report.threads(), Some((4, 2)));
        let mut automatic = Vec::new();
        let mut automatic_report = Report::default();
        serial
            .clone()
            .threads(0)
            .write(&model, &mut automatic, &mut automatic_report)
            .unwrap();
        assert_eq!(automatic, expected);
        assert_eq!(automatic_report.threads(), Some((0, 1)));
        actual_report.set_threads(1, 1);
        assert_eq!(format!("{expected_report:?}"), format!("{actual_report:?}"));
    }

    #[test]
    fn nested_assembly_progress_reaches_all_planned_work() {
        let part = dutchman_core::read(
            Format::InventorPart,
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../dutchman-core/tests/fixtures/synthetic_cube.ipt"),
            &mut Report::default(),
        )
        .unwrap();
        let mut model = part.clone();
        let mut second = part.clone();
        second.name = "Right".to_owned();
        model.assembly = Some(Assembly {
            parts: vec![part, second],
            placements: vec![
                dutchman_core::Placement {
                    unproven: false,
                    hidden: false,
                    name: None,
                    part: 0,
                    transform: IDENTITY,
                },
                dutchman_core::Placement {
                    unproven: false,
                    hidden: false,
                    name: None,
                    part: 1,
                    transform: IDENTITY,
                },
            ],
            own_part: None,
            joints: Vec::new(),
            links: Vec::new(),
            left_out: Vec::new(),
            held: Vec::new(),
            joint_notes: Vec::new(),
            stored_placements: Vec::new(),
            identities: Vec::new(),
            definitions: Vec::new(),
        });

        model.name = "Box".into();
        let mut nested = model.clone();
        nested.name = "Frame".into();
        model.assembly.as_mut().unwrap().parts = vec![nested];
        model.assembly.as_mut().unwrap().placements.truncate(1);
        for threads in [1, 4] {
            let events = std::sync::Mutex::new(Vec::new());
            let callback = |event| events.lock().unwrap().push(event);
            let progress = dutchman_core::Progress::new(&callback);
            let mut writer = SolidCraftWriter::new()
                .verification(crate::Verification::Off)
                .threads(threads);
            writer.prepare_available = Some(8 << 30);
            let mut report = Report::default();
            writer
                .write_with_progress(&model, &mut Vec::new(), &mut report, Some(&progress))
                .unwrap();
            assert_eq!(
                report.threads(),
                Some((threads, if threads == 1 { 1 } else { 2 }))
            );
            let events = events.into_inner().unwrap();
            let jobs: Vec<_> = events.iter().filter_map(|e| e.job.as_ref()).collect();
            assert!(jobs
                .windows(2)
                .all(|p| p[0].done <= p[1].done && p[0].work_done <= p[1].work_done));
            let last = jobs.last().unwrap();
            assert_eq!(last.total, 4);
            assert_eq!(last.done, last.total);
            assert_eq!(last.work_done, last.work_total);
            for name in ["Box", "Frame"] {
                let levels: Vec<_> = events
                    .iter()
                    .filter_map(|e| e.assembly.as_ref())
                    .filter(|a| a.name == name)
                    .collect();
                assert!(!levels.is_empty());
                assert!(levels.windows(2).all(|p| p[0].done <= p[1].done));
                assert_eq!(levels.last().unwrap().done, levels.last().unwrap().total);
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::panic)]
mod outcome_tests {
    use super::*;

    fn named(name: &str, check: Check) -> (String, Check) {
        (name.to_owned(), check)
    }

    #[test]
    fn an_assembly_says_which_parts_were_not_checked_and_why() {
        let check = outcome(
            &[
                named("Bracket", Check::Verified),
                named(
                    "Plate",
                    Check::Unverified("timed out after 300 s".to_owned()),
                ),
            ],
            Vec::new(),
        )
        .check;
        let Check::Unverified(why) = check else {
            panic!("{check:?}")
        };
        assert!(why.contains("Plate: timed out after 300 s"), "{why}");
        assert!(!why.contains("Bracket"), "{why}");
    }

    #[test]
    fn sketches_with_no_bodies_do_not_stop_a_verified_assembly() {
        let sketches = Check::NotApplicable("no bodies to compare".to_owned());
        assert_eq!(
            outcome(
                &[
                    named("Bracket", Check::Verified),
                    named("Design independent sketches", sketches)
                ],
                Vec::new(),
            )
            .check,
            Check::Verified
        );
    }

    #[test]
    fn parts_whose_history_could_not_be_rebuilt_are_a_stop_not_an_absence_of_history() {
        let check = outcome(
            &[
                named(
                    "Bracket",
                    Check::Flattened("native is not mapped yet".to_owned()),
                ),
                named(
                    "Screw",
                    Check::NotApplicable("no feature history".to_owned()),
                ),
            ],
            Vec::new(),
        )
        .check;
        let Check::Flattened(why) = check else {
            panic!("{check:?}")
        };
        assert!(why.contains("Bracket: native is not mapped yet"), "{why}");

        let none = outcome(
            &[named(
                "Screw",
                Check::NotApplicable("no feature history".to_owned()),
            )],
            Vec::new(),
        );
        assert!(
            matches!(none.check, Check::NotApplicable(_)),
            "{:?}",
            none.check
        );
    }
    #[test]
    fn many_unchecked_parts_are_grouped_by_reason_and_counted() {
        let mut histories: Vec<(String, Check)> = (0..500)
            .map(|n| named(&format!("P{n}"), Check::Unverified("timed out".to_owned())))
            .collect();
        histories.push(named("Q", Check::Unverified("no SolidCraft".to_owned())));
        let Check::Unverified(why) = outcome(&histories, Vec::new()).check else {
            panic!("not unverified")
        };
        assert!(why.contains("P0, P1, P2, and 497 more: timed out"), "{why}");
        assert!(why.contains("Q: no SolidCraft"), "{why}");
        assert!(why.len() < 200, "{why}");
    }
}
