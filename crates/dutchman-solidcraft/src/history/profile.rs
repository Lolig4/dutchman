//! Which closed profiles of a sketch a feature uses, as a SolidCraft profile selection.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use super::sketch::{Curve, Mapped, Shape, P2};
use super::Context;

/// V11 operations use either PlanarProfileRef directly or ProfileRef's planar arm.
/// Spatial arms stay intact so the mapper names the unsupported profile form.
pub(super) fn planar(reference: &Value) -> &Value {
    if reference.get("kind").and_then(Value::as_str) == Some("planar") {
        reference.get("value").unwrap_or(&Value::Null)
    } else {
        reference
    }
}

/// A Feature profile takes the complete curve result, rather than an opaque native pick.
/// Resolve only an earlier, active planar sketch operation. Normalize the mapping copy so
/// region selection, cap proving, and sketch-curve classification see the same reference.
pub(super) fn resolve_sketch_features(model: &mut Value, target: crate::SolidCraftVersion) {
    if target < crate::SolidCraftVersion::V0_45_0 {
        return;
    }
    let profile_sketches: BTreeSet<String> = model
        .get("sketch_entities")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|entity| profile_curve(entity))
        .filter_map(|entity| entity.get("sketch").and_then(Value::as_str))
        .map(str::to_owned)
        .collect();
    let Some(features) = model.get_mut("features").and_then(Value::as_array_mut) else {
        return;
    };
    let sketches: BTreeMap<String, (u64, String)> = features
        .iter()
        .filter_map(|feature| {
            if feature.pointer("/definition/kind").and_then(Value::as_str) != Some("operation")
                || super::operation_kind(feature) != Some("sketch")
                || feature.get("suppressed").and_then(Value::as_bool) != Some(false)
            {
                return None;
            }
            let binding = super::operation(feature).get("sketch")?;
            if binding.get("kind").and_then(Value::as_str) != Some("planar") {
                return None;
            }
            Some((
                feature.get("id")?.as_str()?.to_owned(),
                (
                    feature.get("ordinal")?.as_u64()?,
                    binding.get("sketch")?.as_str()?.to_owned(),
                ),
            ))
        })
        .collect();
    for feature in features {
        let Some(ordinal) = feature.get("ordinal").and_then(Value::as_u64) else {
            continue;
        };
        let path = match super::operation_kind(feature) {
            Some("extrude") => "/definition/value/value/profile",
            Some("revolve")
                if super::operation(feature)
                    .pointer("/construction/kind")
                    .and_then(Value::as_str)
                    == Some("resolved") =>
            {
                "/definition/value/value/construction/value/profile"
            }
            _ => continue,
        };
        let Some(reference) = feature.pointer_mut(path) else {
            continue;
        };
        let reference = if reference.get("kind").and_then(Value::as_str) == Some("planar") {
            let Some(value) = reference.get_mut("value") else {
                continue;
            };
            value
        } else {
            reference
        };
        if reference.get("kind").and_then(Value::as_str) != Some("feature") {
            continue;
        }
        let Some((source_ordinal, sketch)) = reference
            .get("value")
            .and_then(Value::as_str)
            .and_then(|id| sketches.get(id))
        else {
            continue;
        };
        if *source_ordinal < ordinal && profile_sketches.contains(sketch) {
            *reference = json!({"kind": "sketch", "value": sketch});
        }
    }
}

/// Points and infinite reference axes cannot bound a profile, even when a sketch has a
/// resolved frame. Unknown curve kinds still reach the sketch mapper's existing refusal.
fn profile_curve(entity: &Value) -> bool {
    entity.get("construction").and_then(Value::as_bool) != Some(true)
        && entity
            .pointer("/geometry/kind")
            .and_then(Value::as_str)
            .is_some_and(|kind| !matches!(kind, "point" | "reference_line"))
}

/// Prove that all stated solid curves form exactly one simple line region.
/// This replaces no ambiguous selection: several rings and incomplete proofs fail.
fn only_line_region(entities: &[&Value]) -> bool {
    super::infer::line_rings::recover(entities).is_some_and(|source| {
        super::crossing::loop_regions(&source, entities)
            .is_some_and(|regions| regions == vec![vec![0]])
    })
}

/// The sketch a profile reference uses, and the SolidCraft profile selection for it.
pub(super) fn profile(profile: Option<&Value>, ctx: &Context) -> Result<(String, Value), String> {
    let profile = planar(profile.ok_or("it has no profile")?);
    let kind = profile
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let value = profile.get("value").unwrap_or(&Value::Null);
    if let Some(why) = profile.get("refused").and_then(Value::as_str) {
        return Err(why.to_owned());
    }
    if kind == "feature" {
        if ctx.target_version < crate::SolidCraftVersion::V0_45_0 {
            return Err(
                "profiles from sketch features require SolidCraft 0.45 or newer; choose a newer target to keep this feature editable"
                    .to_owned(),
            );
        }
        if let Some(producer) = value.as_str().and_then(|id| ctx.row("features", id)) {
            if super::operation_kind(producer) == Some("sketch") {
                if let Some(sketch) = super::operation(producer)
                    .pointer("/sketch/sketch")
                    .and_then(Value::as_str)
                {
                    if !sketch_entities(ctx, sketch).into_iter().any(profile_curve) {
                        return Err(
                            "its sketch feature has no resolved non-construction profile curves; this is not supported yet"
                                .to_owned(),
                        );
                    }
                }
            }
        }
        return Err(
            "its feature profile has no earlier active resolved planar sketch mapping; this is not supported yet"
                .to_owned(),
        );
    }
    if kind == "sketch" {
        let sketch = value.as_str().ok_or("its profile sketch is malformed")?;
        if !sketch_entities(ctx, sketch).into_iter().any(profile_curve) {
            return Err(
                "its profile sketch has no resolved non-construction curves; the source must state its profile geometry before this feature can be mapped"
                    .to_owned(),
            );
        }
        // Every loop of the sketch, as the extrude takes them: loops inside loops are holes.
        if let Some(mapped) = ctx.sketches.get(sketch) {
            let every: Vec<usize> = (0..profile_count(ctx, sketch)).collect();
            if let Some(selection) = nested(ctx, sketch, &every, mapped) {
                return Ok((sketch.to_owned(), selection));
            }
        }
        return Ok((sketch.to_owned(), json!({"type": "all"})));
    }
    let sketch = value
        .get("sketch")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{kind} profiles are not mapped yet"))?;
    let mapped = ctx
        .sketches
        .get(sketch)
        .ok_or("its sketch is not an earlier mapped sketch")?;
    let selection = match kind {
        "sketch_profiles" => {
            let indices = value
                .get("profiles")
                .and_then(Value::as_array)
                .ok_or("its profile selection is malformed")?;
            let loops = indices
                .iter()
                .map(|index| source_loop(ctx, sketch, index, mapped))
                .collect::<Result<Vec<_>, _>>()?;
            let wanted: Option<Vec<usize>> = indices
                .iter()
                .map(|index| index.as_u64().and_then(|i| usize::try_from(i).ok()))
                .collect();
            if let Some(selection) = wanted.and_then(|wanted| nested(ctx, sketch, &wanted, mapped))
            {
                return Ok((sketch.to_owned(), selection));
            }
            // The one loop of a one-loop sketch whose other curves bound no profile: they
            // are written as construction, so the loop's curves are all the sketch has and
            // every profile is exactly the pick. A sketch without such curves keeps its
            // listed loop, so a written design does not change.
            if let ([only], [ring]) = (indices.as_slice(), loops.as_slice()) {
                if only.as_u64() == Some(0)
                    && profile_count(ctx, sketch) == 1
                    && !needs_split(ctx, sketch, only, ring)
                {
                    if let Some(source) = ctx.row("sketches", sketch) {
                        let entities = sketch_entities(ctx, sketch);
                        // Every release in the supported window reads pinched regions, so
                        // the curves written as construction are the ones it would demote.
                        let demoted = super::crossing::demoted(
                            source,
                            &entities,
                            ctx.arena("features"),
                            true,
                        );
                        if (!demoted.stray.is_empty() || !demoted.crossing.is_empty())
                            && !others_stay(
                                source_members(ctx, sketch, only)?,
                                &entities,
                                &demoted,
                                mapped,
                            )
                        {
                            return Ok((sketch.to_owned(), json!({"type": "all"})));
                        }
                    }
                }
            }
            // The design layer states a whole, hole-free loop selection as profile indices,
            // whether the source listed loops or picked regions. Loops that share an edge or
            // cross bound their regions by points, as region picks do; any other selection
            // keeps its listed loops, so a written design does not change.
            if indices
                .iter()
                .zip(&loops)
                .all(|(index, ring)| !needs_split(ctx, sketch, index, ring))
            {
                let picked: Vec<Value> = indices
                    .iter()
                    .map(|index| json!({"kind": "loops", "outer": index, "holes": []}))
                    .collect();
                if shares_an_edge(&picked, ctx, sketch)
                    || loops_cross(&picked, ctx, sketch)
                    || picked_loops_touch(&picked, ctx, sketch)
                {
                    if let Some(points) = region_points(&picked, ctx, sketch, mapped) {
                        return Ok((
                            sketch.to_owned(),
                            json!({"type": "points", "points": points}),
                        ));
                    }
                }
            }
            let mut selected = Vec::new();
            for (index, ring) in indices.iter().zip(loops) {
                if needs_split(ctx, sketch, index, &ring) {
                    match split_loop(ctx, sketch, index, mapped) {
                        Ok(rings) => selected.extend(rings),
                        // Preserve the existing whole-sketch mapping when every source
                        // loop is taken, including arrangements we cannot split yet.
                        Err(_) if takes_every_loop(ctx, sketch, indices) => {
                            return Ok((sketch.to_owned(), json!({"type": "all"})));
                        }
                        Err(reason) => return Err(reason),
                    }
                } else {
                    selected.push(ring);
                }
            }
            curves(selected)?
        }
        "sketch_regions" => regions(value.get("regions"), ctx, sketch, mapped)?,
        "sketch_entities" => entities(value.get("entities"), mapped)?,
        // Native picks carry no neutral point or index. Infer only a single material
        // region, including a surrounding loop with holes under even-odd nesting.
        "sketch_selection" => {
            let count = profile_count(ctx, sketch);
            let source = ctx
                .row("sketches", sketch)
                .ok_or("its sketch has no profiles")?;
            let entities = sketch_entities(ctx, sketch);
            if count == 0 && only_line_region(&entities) {
                // A recovered boundary is still an inferred source selection.
                // Let infer::map confirm it against the feature's source body.
                return Err("its native profile region needs a source body check".into());
            } else if count == 1 {
                // Other curves of the sketch can divide its one stored loop into several
                // regions, and the source picked one of them: cutting the whole sketch would
                // take them all.
                if split_loop(ctx, sketch, &json!(0), mapped).is_ok_and(|rings| rings.len() > 1) {
                    return Err(
                        "a profile cadmpeg does not resolve, in a sketch whose curves \
                                divide its one profile into several regions, is not mapped yet"
                            .to_owned(),
                    );
                }
                // A stored loop is not a count of the regions SolidCraft will find.
                // Curves needed by a later trimmed consumer remain solid, including
                // curved arrangements split_loop cannot enumerate. Taking `all` would
                // revolve or extrude those extra regions without proving the native pick.
                let members = source_members(ctx, sketch, &json!(0))?;
                let demoted = super::crossing::demoted(
                    source,
                    &entities,
                    ctx.arena("features"),
                    crate::VersionGate::PinchedRegion.supported(ctx.target_version),
                );
                if others_stay(members, &entities, &demoted, mapped) {
                    return Err(
                        "its unresolved profile region cannot be proven from the sketch's one \
                         stored loop yet: other solid curves remain"
                            .to_owned(),
                    );
                }
                json!({"type": "all"})
            } else if let Some(outer) = super::crossing::single_region(source, &entities) {
                let boundary = source_loop(ctx, sketch, &json!(outer), mapped)?;
                let holes = (0..count)
                    .filter(|index| *index != outer)
                    .map(|index| source_loop(ctx, sketch, &json!(index), mapped))
                    .collect::<Result<Vec<_>, _>>()?;
                let holes: Vec<_> = holes
                    .into_iter()
                    .map(|hole| canonical_loop(hole, mapped))
                    .collect();
                sorted_whole(json!({"type": "whole_boundaries", "profiles": [{
                    "outer": canonical_loop(boundary, mapped),
                    "holes": holes,
                }]}))?
            } else {
                return Err(format!(
                    "a profile cadmpeg does not resolve, in a sketch of {count} profiles, is not \
                     mapped yet"
                ));
            }
        }
        other => return Err(format!("{other} profiles are not mapped yet")),
    };
    Ok((sketch.to_owned(), selection))
}

/// Whether the sketch keeps a solid curve besides the `members` of one loop: every profile of it
/// is then more than that loop.
fn others_stay(
    members: &[Value],
    entities: &[&Value],
    demoted: &super::crossing::Demoted,
    mapped: &Mapped,
) -> bool {
    let own: BTreeSet<&str> = members
        .iter()
        .filter_map(|member| member.get("entity").and_then(Value::as_str))
        .collect();
    entities.iter().any(|entity| {
        entity.get("construction").and_then(Value::as_bool) != Some(true)
            && entity.pointer("/geometry/kind").and_then(Value::as_str) != Some("reference_line")
            && entity.get("id").and_then(Value::as_str).is_some_and(|id| {
                !own.contains(id)
                    && !demoted.crossing.contains(id)
                    && !demoted.stray.contains(id)
                    && matches!(mapped.shapes.get(id), Some(Shape::Curve(_)))
            })
    })
}

/// A whole source region may span subdivisions needed by another feature's trimmed picks:
/// lines across it, or unused curves (a notch drawn from its edge, say) that touch or enter
/// it. Give that whole-loop consumer, or a native pick read as the loops' one region, a copy
/// with its unused curves construction,
/// while the shared sketch retains every trimmed boundary. Geometry, constraints, and curve ids
/// are copied unchanged; SolidCraft still has to match the selected boundaries uniquely.
///
/// Where the unused curves divide none of the picked loops, there is no copy: the pick is
/// written into `profiles` by its curves, on the sketch itself. A changed dimension can then
/// open a picked loop, and the sketch's other curves still close the region.
pub(super) fn whole_region_sketch(
    feature: &Value,
    sketch: &str,
    profiles: &mut Value,
    ctx: &mut Context,
    preceding: &[Value],
) -> Option<u64> {
    let reference = planar(super::operation(feature).get("profile")?);
    match reference.get("kind")?.as_str()? {
        // A native pick of a several-loop sketch is read as the one region its loops bound,
        // with curves that cross them taken as construction: its copy must agree. (A one-loop
        // pick maps as `all` or is refused, and then needs no copy.)
        "sketch_profiles" | "sketch_selection" => {}
        "sketch_regions"
            if reference
                .pointer("/value/regions")?
                .as_array()?
                .iter()
                .all(|region| region.get("kind").and_then(Value::as_str) == Some("loops")) => {}
        _ => return None,
    }
    let source = ctx.row("sketches", sketch)?;
    let entities = sketch_entities(ctx, sketch);
    let pinch = crate::VersionGate::PinchedRegion.supported(ctx.target_version);
    let demoted = super::crossing::demoted(source, &entities, std::slice::from_ref(feature), pinch);
    let mapped = ctx.sketches.get(sketch)?;
    let dividing = super::crossing::dividing(source, &entities, feature, &demoted.stray, pinch);
    let splitting_ids: BTreeSet<String> = demoted
        .crossing
        .iter()
        .chain(&dividing)
        .filter_map(|entity| mapped.curve(entity))
        .flat_map(Curve::ids)
        .collect();
    let demoted: BTreeSet<String> = demoted.crossing.into_iter().chain(demoted.stray).collect();
    let ids: BTreeSet<String> = demoted
        .iter()
        .filter_map(|entity| mapped.curve(entity))
        .flat_map(Curve::ids)
        .collect();
    let original_id = mapped.feature;
    let original = preceding
        .iter()
        .find(|row| row.get("id").and_then(Value::as_u64) == Some(original_id))?;
    let curves = original.pointer("/sketch/curves")?.as_array()?;
    if !curves.iter().any(|curve| {
        curve.get("construction").and_then(Value::as_bool) != Some(true)
            && curve
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| splitting_ids.contains(id))
    }) {
        return None;
    }
    if let Some(kept) = picked_by_curves(profiles).filter(|_| {
        let solid: BTreeSet<&str> = curves
            .iter()
            .filter(|curve| curve.get("construction").and_then(Value::as_bool) != Some(true))
            .filter_map(|curve| curve.get("id")?.as_str())
            .collect();
        undivided(reference, ctx, sketch, mapped, &solid) == Some(true)
    }) {
        *profiles = kept;
        return None;
    }
    let mut copy = original.clone();
    for curve in copy.pointer_mut("/sketch/curves")?.as_array_mut()? {
        if curve
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| ids.contains(id))
        {
            curve
                .as_object_mut()?
                .insert("construction".to_owned(), json!(true));
        }
    }
    let id = ctx.id();
    let fields = copy.as_object_mut()?;
    fields.insert("id".to_owned(), json!(id));
    fields.insert(
        "name".to_owned(),
        json!(format!(
            "{} profile",
            super::name(feature).unwrap_or("Extrude")
        )),
    );
    ctx.projects_like(original_id, id);
    ctx.extra.push(copy);
    Some(id)
}

/// A selection of loops without holes, by the curves of each loop: the form SolidCraft can still
/// follow when an edit merges the region with the one beside it.
fn picked_by_curves(profiles: &Value) -> Option<Value> {
    match profiles.get("type")?.as_str()? {
        "curves" => Some(profiles.clone()),
        "whole_boundaries" => {
            let loops = profiles.get("profiles")?.as_array()?.iter().map(|region| {
                let whole = region.get("holes")?.as_array()?.is_empty();
                region.get("outer").filter(|_| whole).cloned()
            });
            let loops = loops.collect::<Option<Vec<_>>>()?;
            Some(json!({"type": "curves", "loops": loops}))
        }
        _ => None,
    }
}

/// Whether every loop `reference` picks whole is one region of the sketch with all its `solid`
/// curves. `None` where that can't be told: a hole, or a curve that is no line, arc or circle.
fn undivided(
    reference: &Value,
    ctx: &Context,
    sketch: &str,
    mapped: &Mapped,
    solid: &BTreeSet<&str>,
) -> Option<bool> {
    let picked: Vec<&Value> = match reference.get("kind")?.as_str()? {
        "sketch_profiles" => reference
            .pointer("/value/profiles")?
            .as_array()?
            .iter()
            .collect(),
        "sketch_regions" => reference
            .pointer("/value/regions")?
            .as_array()?
            .iter()
            .map(|region| {
                let holes = region.get("holes").and_then(Value::as_array);
                region
                    .get("outer")
                    .filter(|_| holes.is_none_or(Vec::is_empty))
            })
            .collect::<Option<_>>()?,
        _ => return None,
    };
    let entities = sketch_entities(ctx, sketch);
    let drawn: Vec<(&str, super::crossing::Piece)> = entities
        .iter()
        .filter_map(|entity| {
            let id = entity.get("id")?.as_str()?;
            let written = mapped.curve(id)?.ids();
            written
                .iter()
                .any(|id| solid.contains(id.as_str()))
                .then(|| super::crossing::Piece::of(entity).map(|piece| (id, piece)))
        })
        .collect::<Option<_>>()?;
    for index in picked {
        let members = source_members(ctx, sketch, index).ok()?;
        super::crossing::loop_ring(members, &entities)?;
        let own: BTreeSet<&str> = members
            .iter()
            .map(|member| member.get("entity")?.as_str())
            .collect::<Option<_>>()?;
        let (outline, others): (Vec<_>, Vec<_>) =
            drawn.iter().partition(|(id, _)| own.contains(id));
        let pieces = |of: Vec<&(&str, super::crossing::Piece)>| -> Vec<super::crossing::Piece> {
            of.into_iter().map(|(_, piece)| *piece).collect()
        };
        if outline.len() != own.len()
            || !super::region_points::undivided(&pieces(outline), &pieces(others))
        {
            return Some(false);
        }
    }
    Some(true)
}

/// The area (mm squared) of the sketch region a profile reference selects, from the source's
/// own loops, or `None` when the reference is not a whole sketch or a list of its profiles, or
/// the loops cannot be followed.
pub(super) fn swept_area(profile: Option<&Value>, ctx: &Context) -> Option<f64> {
    let profile = profile?;
    let value = profile.get("value")?;
    let (sketch, wanted): (&str, Vec<usize>) = match profile.get("kind")?.as_str()? {
        "sketch" => {
            let sketch = value.as_str()?;
            (sketch, (0..profile_count(ctx, sketch)).collect())
        }
        "sketch_profiles" => (
            value.get("sketch")?.as_str()?,
            value
                .get("profiles")?
                .as_array()?
                .iter()
                .map(|index| index.as_u64().and_then(|i| usize::try_from(i).ok()))
                .collect::<Option<Vec<_>>>()?,
        ),
        _ => return None,
    };
    let row = ctx.row("sketches", sketch)?;
    let entities = sketch_entities(ctx, sketch);
    super::crossing::selected_area(row, &entities, &wanted)
}

/// Selected boundary samples in the source sketch's resolved model-space frame.
pub(super) fn sweep_samples(
    profile: Option<&Value>,
    ctx: &Context,
) -> Option<Vec<super::sketch::V3>> {
    let profile = profile?;
    let value = profile.get("value")?;
    let (sketch, wanted): (&str, Vec<usize>) = match profile.get("kind")?.as_str()? {
        "sketch" => {
            let sketch = value.as_str()?;
            let count = profile_count(ctx, sketch);
            if count > LOOP_LIMIT {
                return None;
            }
            (sketch, (0..count).collect())
        }
        "sketch_profiles" => (
            value.get("sketch")?.as_str()?,
            value
                .get("profiles")?
                .as_array()
                .filter(|profiles| profiles.len() <= LOOP_LIMIT)?
                .iter()
                .map(|index| index.as_u64().and_then(|i| usize::try_from(i).ok()))
                .collect::<Option<Vec<_>>>()?,
        ),
        _ => return None,
    };
    let row = ctx.row("sketches", sketch)?;
    let entities = sketch_entities(ctx, sketch);
    let points = super::crossing::selected_samples(row, &entities, &wanted)?;
    super::sketch::source_points(row, &points)
}

/// An enclosure of every primitive curve in the source sketch. Whole carriers
/// deliberately overbound selected or trimmed regions; they never underbound an
/// arc bulge between samples. The caller uses this only as a conservative proof.
pub(super) fn sweep_enclosure(
    profile: Option<&Value>,
    ctx: &Context,
) -> Option<Vec<super::sketch::V3>> {
    let profile = profile?;
    let value = profile.get("value")?;
    let sketch = match profile.get("kind")?.as_str()? {
        "sketch" => value.as_str()?,
        // The enclosure covers every primitive curve of the carrier, so it
        // also encloses a selected region (including trimmed boundaries).
        "sketch_profiles" | "sketch_regions" => value.get("sketch")?.as_str()?,
        _ => return None,
    };
    let row = ctx.row("sketches", sketch)?;
    let entities = sketch_entities(ctx, sketch);
    if entities.is_empty() || entities.len() > 10_000 {
        return None;
    }
    let (mut low_u, mut low_v) = (f64::INFINITY, f64::INFINITY);
    let (mut high_u, mut high_v) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    let mut include = |[u, v]: P2| {
        if !u.is_finite() || !v.is_finite() {
            return None;
        }
        low_u = low_u.min(u);
        low_v = low_v.min(v);
        high_u = high_u.max(u);
        high_v = high_v.max(v);
        Some(())
    };
    for entity in entities {
        let geometry = entity.get("geometry")?;
        match geometry.get("kind")?.as_str()? {
            "line" => {
                include(super::sketch::p2(geometry.get("start"))?)?;
                include(super::sketch::p2(geometry.get("end"))?)?;
            }
            kind @ ("arc" | "circle" | "ellipse") => {
                let [u, v] = super::sketch::p2(geometry.get("center"))?;
                let radius = if kind == "ellipse" {
                    let major = super::sketch::number(geometry.get("major_radius"))?;
                    let minor = super::sketch::number(geometry.get("minor_radius"))?;
                    if major <= 0.0 || minor <= 0.0 {
                        return None;
                    }
                    major.max(minor)
                } else {
                    super::sketch::number(geometry.get("radius"))?
                };
                if radius <= 0.0 {
                    return None;
                }
                include([u - radius, v - radius])?;
                include([u + radius, v + radius])?;
            }
            _ => return None,
        }
    }
    let points = [
        [low_u, low_v],
        [high_u, low_v],
        [high_u, high_v],
        [low_u, high_v],
    ];
    super::sketch::source_points(row, &points)
}

/// The selected source loops as whole boundaries when some lie inside others: a loop inside
/// one selected loop is its hole, as Fusion's even-odd profile nesting has it, so concentric
/// circles are a ring, not a disc. `None` when nothing nests, a loop is not followed whole, or
/// the loops touch or cross.
fn nested(ctx: &Context, sketch: &str, wanted: &[usize], mapped: &Mapped) -> Option<Value> {
    let row = ctx.row("sketches", sketch)?;
    let entities = sketch_entities(ctx, sketch);
    let nesting = super::crossing::nesting(row, &entities, wanted)?;
    let mut whole = Vec::with_capacity(nesting.len());
    for (outer, holes) in nesting {
        let outer = source_loop(ctx, sketch, &json!(outer), mapped).ok()?;
        let holes = holes
            .into_iter()
            .map(|hole| {
                source_loop(ctx, sketch, &json!(hole), mapped).map(|h| canonical_loop(h, mapped))
            })
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        whole.push(json!({"outer": canonical_loop(outer, mapped), "holes": holes}));
    }
    // `crossing::nesting` takes at most `MAX_LINES` (128) loops, none repeated, so this pick is
    // always within what SolidCraft loads.
    sorted_whole(json!({"type": "whole_boundaries", "profiles": whole})).ok()
}

/// What an outside cut takes from its region sketch: the enclosing rectangle and the profile's
/// loops under even-odd nesting, so the rectangle's ring and the holes inside the profile go and
/// the profile's own material stays. SolidCraft's `all` takes every region of the sketch, the
/// profile's island too, so the whole boundaries are stated. `entities` are the region's rows,
/// the profile's then the enclosure's `outside-boundary-` lines; `source` is the profile sketch's
/// row, whose loops those entities keep. `None` when no unique nesting is found.
pub(super) fn outside_selection(
    source: &Value,
    entities: &[Value],
    mapped: &Mapped,
) -> Option<Value> {
    let named: BTreeSet<&str> = entities
        .iter()
        .filter_map(|entity| entity.get("id").and_then(Value::as_str))
        .collect();
    let mut table: Vec<Vec<Value>> = super::crossing::loops(source)
        .into_iter()
        .filter(|members| {
            !members.is_empty()
                && members.iter().all(|member| {
                    member
                        .get("entity")
                        .and_then(Value::as_str)
                        .is_some_and(|id| named.contains(id))
                })
        })
        .map(<[Value]>::to_vec)
        .collect();
    let enclosure: Vec<Value> = entities
        .iter()
        .filter_map(|entity| entity.get("id").and_then(Value::as_str))
        .filter(|id| id.starts_with("outside-boundary-"))
        .map(|id| json!({"entity": id, "reversed": false}))
        .collect();
    if enclosure.is_empty() || table.len() + 1 > MAX_WHOLE_PROFILES {
        return None;
    }
    table.push(enclosure);
    let row = json!({"profiles": table});
    let refs: Vec<&Value> = entities.iter().collect();
    let wanted: Vec<usize> = (0..table.len()).collect();
    let nesting = super::crossing::nesting(&row, &refs, &wanted)?;
    let ring = |index: usize| -> Option<Vec<String>> {
        let ids = table
            .get(index)?
            .iter()
            .map(|uses| {
                curve_ids(
                    uses.get("entity"),
                    mapped,
                    uses.get("reversed").and_then(Value::as_bool) == Some(true),
                )
            })
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        Some(canonical_loop(ids.into_iter().flatten().collect(), mapped))
    };
    let mut whole = Vec::with_capacity(nesting.len());
    for (outer, holes) in nesting {
        let holes = holes.into_iter().map(ring).collect::<Option<Vec<_>>>()?;
        whole.push(json!({"outer": ring(outer)?, "holes": holes}));
    }
    sorted_whole(json!({"type": "whole_boundaries", "profiles": whole})).ok()
}

/// SolidCraft refuses to load a whole-boundary pick of more than this many profiles, or a
/// profile with more than this many holes (`format_offsets.rs`, every release since 0.2).
const MAX_WHOLE_PROFILES: usize = 128;

/// A whole-boundary selection in the form every SolidCraft release validates when it loads a
/// design: each boundary's curve ids in ascending order, and its holes in ascending order. The
/// identity SolidCraft matches is the set of curves in each loop, so sorting changes no match;
/// a hole list out of order (`c10` sorts before `c2`) is refused as damaged by 0.18.2 to 0.22.1.
pub(super) fn sorted_whole(mut selection: Value) -> Result<Value, String> {
    let sort = |boundary: &mut Value| {
        if let Some(ids) = boundary.as_array_mut() {
            ids.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
        }
    };
    let profiles = selection
        .get_mut("profiles")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten();
    for profile in profiles {
        if let Some(outer) = profile.get_mut("outer") {
            sort(outer);
        }
        if let Some(holes) = profile.get_mut("holes").and_then(Value::as_array_mut) {
            holes.iter_mut().for_each(sort);
            holes.sort_by(|a, b| {
                let ids = |v: &Value| -> Vec<String> {
                    v.as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                };
                ids(a).cmp(&ids(b))
            });
            // SolidCraft names a hole by its set of curves, so a repeat is the same hole.
            holes.dedup();
        }
    }
    // The same region picked twice is one region to SolidCraft, which refuses the repeat.
    if let Some(profiles) = selection.get_mut("profiles").and_then(Value::as_array_mut) {
        let mut seen = std::collections::BTreeSet::new();
        profiles.retain(|profile| seen.insert(profile.to_string()));
        if profiles.len() > MAX_WHOLE_PROFILES {
            return Err(format!(
                "its profile picks {} regions, more than the {MAX_WHOLE_PROFILES} SolidCraft takes \
                 in one feature; split it into features of at most {MAX_WHOLE_PROFILES} regions",
                profiles.len()
            ));
        }
        let most_holes = profiles
            .iter()
            .filter_map(|profile| profile.get("holes").and_then(Value::as_array))
            .map(Vec::len)
            .max()
            .unwrap_or(0);
        if most_holes > MAX_WHOLE_PROFILES {
            return Err(format!(
                "a region of its profile has {most_holes} holes, more than the \
                 {MAX_WHOLE_PROFILES} SolidCraft takes in one region; split the profile so no \
                 region has more than {MAX_WHOLE_PROFILES}"
            ));
        }
    }
    Ok(selection)
}

/// A whole boundary as SolidCraft lists the loops it finds itself, which is the only order it
/// matches: counter-clockwise, holes included, starting at the curve through the loop's leftmost
/// point, or at the curve leaving it when that point is a vertex. Of vertices equally far left,
/// the one with the lowest sketch point index starts the loop.
/// A loop of curves other than lines and arcs, or one that does not close, is left as it is.
pub(super) fn canonical_loop(ring: Vec<String>, mapped: &Mapped) -> Vec<String> {
    let Some(curves) = ring
        .iter()
        .map(|id| {
            mapped.shapes.values().find_map(|shape| match shape {
                Shape::Curve(curve) => {
                    if curve.pieces.is_empty() {
                        (curve.id == *id).then_some(curve)
                    } else {
                        curve.pieces.iter().find(|piece| piece.id == *id)
                    }
                }
                _ => None,
            })
        })
        .collect::<Option<Vec<&Curve>>>()
    else {
        return ring;
    };
    if curves.len() < 2 || ring.len() > LOOP_LIMIT {
        return ring;
    }
    let Some(mut steps) = chain(&curves) else {
        return ring;
    };
    let Some(mut samples) = steps
        .iter()
        .map(|&(index, forward)| run_points(curves.get(index).copied(), forward, mapped))
        .collect::<Option<Vec<_>>>()
    else {
        return ring;
    };
    if signed_area(&samples) < 0.0 {
        steps.reverse();
        for step in &mut steps {
            step.1 = !step.1;
        }
        samples = match steps
            .iter()
            .map(|&(index, forward)| run_points(curves.get(index).copied(), forward, mapped))
            .collect::<Option<Vec<_>>>()
        {
            Some(samples) => samples,
            None => return ring,
        };
    }
    let mut first = 0;
    let mut best: Option<(f64, usize)> = None;
    for (position, points) in samples.iter().enumerate() {
        for (point, vertex) in points {
            // A point inside an arc ranks after every vertex at the same x.
            let rank = vertex.unwrap_or(usize::MAX);
            let left = match best {
                None => true,
                Some((x, best_rank)) => {
                    point[0] < x - EPSILON || ((point[0] - x).abs() <= EPSILON && rank < best_rank)
                }
            };
            if left {
                best = Some((point[0], rank));
                first = position;
            }
        }
    }
    steps.rotate_left(first);
    steps
        .iter()
        .filter_map(|&(index, _)| ring.get(index).cloned())
        .collect()
}

/// More curves than this in one loop are left in their source order.
const LOOP_LIMIT: usize = 10_000;

/// Positions within this (mm) are the same for the leftmost-point test.
const EPSILON: f64 = 1e-9;

/// The loop's curves in order, each with whether it runs from its start to its end.
fn chain(curves: &[&Curve]) -> Option<Vec<(usize, bool)>> {
    let ends = |curve: &Curve, forward: bool| -> Option<(usize, usize)> {
        let (start, end) = (curve.start?, curve.end?);
        Some(if forward { (start, end) } else { (end, start) })
    };
    if curves
        .iter()
        .any(|curve| !matches!(curve.kind, "line" | "arc"))
    {
        return None;
    }
    let first = *curves.first()?;
    let second = *curves.get(1)?;
    let (start, end) = ends(first, true)?;
    let (next_start, next_end) = ends(second, true)?;
    let forward = if end == next_start || end == next_end {
        true
    } else if start == next_start || start == next_end {
        false
    } else {
        return None;
    };
    let mut steps = vec![(0, forward)];
    let mut at = ends(first, forward)?.1;
    for (index, curve) in curves.iter().enumerate().skip(1) {
        let (start, end) = ends(curve, true)?;
        let forward = if start == at {
            true
        } else if end == at {
            false
        } else {
            return None;
        };
        steps.push((index, forward));
        at = if forward { end } else { start };
    }
    (at == ends(first, forward)?.0).then_some(steps)
}

/// Points along a curve as the loop runs it, from its start and leaving out its end, each with
/// its sketch point index when it is a vertex. An arc's run includes its leftmost point when the
/// arc passes it.
fn run_points(
    curve: Option<&Curve>,
    forward: bool,
    mapped: &Mapped,
) -> Option<Vec<(P2, Option<usize>)>> {
    let curve = curve?;
    let at = |index: Option<usize>| mapped.points.get(index?).map(|(_, position)| *position);
    let (start, end) = (at(curve.start)?, at(curve.end)?);
    let first = if forward {
        (start, curve.start)
    } else {
        (end, curve.end)
    };
    if curve.kind == "line" {
        return Some(vec![first]);
    }
    // SolidCraft arcs run counter-clockwise from their start to their end about their center.
    let center = at(curve.center)?;
    let radius = ((start[0] - center[0]).powi(2) + (start[1] - center[1]).powi(2)).sqrt();
    let from = (start[1] - center[1]).atan2(start[0] - center[0]);
    let to = (end[1] - center[1]).atan2(end[0] - center[0]);
    let tau = std::f64::consts::TAU;
    let mut sweep = (to - from).rem_euclid(tau);
    if sweep <= EPSILON {
        sweep = tau;
    }
    let point = |angle: f64| {
        [
            center[0] + radius * angle.cos(),
            center[1] + radius * angle.sin(),
        ]
    };
    let mut angles: Vec<f64> = (0..16)
        .map(|step| from + sweep * f64::from(step) / 16.0)
        .collect();
    let leftmost = (std::f64::consts::PI - from).rem_euclid(tau);
    if leftmost > EPSILON && leftmost < sweep - EPSILON {
        angles.push(from + leftmost);
        angles.sort_by(f64::total_cmp);
    }
    // Interior points only: the stored ends are exact.
    let interior: Vec<(P2, Option<usize>)> = angles
        .into_iter()
        .skip(1)
        .map(|angle| (point(angle), None))
        .collect();
    Some(if forward {
        std::iter::once(first).chain(interior).collect()
    } else {
        // Run backwards: from the end, leaving out the start.
        std::iter::once(first)
            .chain(interior.into_iter().rev())
            .collect()
    })
}

/// Twice the signed area enclosed by the samples, positive counter-clockwise.
fn signed_area(samples: &[Vec<(P2, Option<usize>)>]) -> f64 {
    let points: Vec<P2> = samples.iter().flatten().map(|(point, _)| *point).collect();
    points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .map(|(a, b)| a[0] * b[1] - b[0] * a[1])
        .sum()
}

/// Whether a loop runs along one of its curves more than once.
fn crossed(curves: &[String]) -> bool {
    curves
        .iter()
        .enumerate()
        .any(|(index, curve)| curves.iter().skip(index + 1).any(|other| other == curve))
}

/// How many profile loops the source sketch has.
pub(super) fn profile_count(ctx: &Context, sketch: &str) -> usize {
    ctx.row("sketches", sketch)
        .and_then(|row| row.get("profiles"))
        .and_then(Value::as_array)
        .map_or(0, Vec::len)
}

fn takes_every_loop(ctx: &Context, sketch: &str, indices: &[Value]) -> bool {
    (0..profile_count(ctx, sketch)).all(|wanted| {
        indices
            .iter()
            .any(|index| index.as_u64().and_then(|i| usize::try_from(i).ok()) == Some(wanted))
    })
}

fn needs_split(ctx: &Context, sketch: &str, index: &Value, ring: &[String]) -> bool {
    if crossed(ring) {
        return true;
    }
    source_members(ctx, sketch, index)
        .is_ok_and(|members| super::crossing::crossed_loop(members, &sketch_entities(ctx, sketch)))
}

/// Source entities belonging to this sketch.
pub(super) fn sketch_entities<'a>(ctx: &'a Context, sketch: &str) -> Vec<&'a Value> {
    ctx.arena("sketch_entities")
        .iter()
        .filter(|entity| entity.get("sketch").and_then(Value::as_str) == Some(sketch))
        .collect()
}

fn split_loop(
    ctx: &Context,
    sketch: &str,
    index: &Value,
    mapped: &Mapped,
) -> Result<Vec<Vec<String>>, String> {
    let members = source_members(ctx, sketch, index)?;
    let source = sketch_entities(ctx, sketch);
    let sketch = ctx
        .row("sketches", sketch)
        .ok_or("its sketch has no profiles")?;
    let mut construction = super::crossing::crossing(sketch, &source);
    construction.extend(super::crossing::region_lines(
        sketch,
        &source,
        ctx.arena("features"),
        crate::VersionGate::PinchedRegion.supported(ctx.target_version),
    ));
    construction.extend(super::crossing::stray_curves(
        sketch,
        &source,
        ctx.arena("features"),
        crate::VersionGate::PinchedRegion.supported(ctx.target_version),
    ));
    let entities: Vec<&Value> = source
        .into_iter()
        .filter(|entity| {
            !entity
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| construction.contains(id))
        })
        .collect();
    let rings = super::crossing::split(members, &entities)
        .ok_or_else(|| crossed_message(members, &entities))?;
    mapped.boundaries(rings)
}

/// Why a crossed profile is refused: its own loop crosses itself, or other curves cross it.
fn crossed_message(members: &[Value], entities: &[&Value]) -> String {
    if std::env::var_os("DUTCHMAN_REGION_COUNTS").is_some() {
        eprintln!(
            "REGION_COUNTS refused=split_loop merged={}",
            super::crossing::merged_regions(members, entities)
        );
    }
    if super::crossing::merged_regions(members, entities) {
        "its profile is several selected regions merged into one self-crossing loop; this is not mapped yet"
    } else {
        "a profile crossed by its own sketch's curves is not mapped yet"
    }
    .to_owned()
}

/// Profiles whose outer loops are these curve loops.
fn curves(loops: Vec<Vec<String>>) -> Result<Value, String> {
    if loops.is_empty() {
        return Err("it selects no profile".to_owned());
    }
    Ok(json!({"type": "curves", "loops": loops}))
}

/// Loop `index` of the source sketch's profile loops, as SolidCraft curve ids.
fn source_loop(
    ctx: &Context,
    sketch: &str,
    index: &Value,
    mapped: &Mapped,
) -> Result<Vec<String>, String> {
    source_members(ctx, sketch, index)?
        .iter()
        .map(|uses| {
            curve_ids(
                uses.get("entity"),
                mapped,
                uses.get("reversed").and_then(Value::as_bool) == Some(true),
            )
        })
        .collect::<Result<Vec<_>, _>>()
        .map(|chains| chains.into_iter().flatten().collect())
}

fn source_members<'a>(
    ctx: &'a Context,
    sketch: &str,
    index: &Value,
) -> Result<&'a [Value], String> {
    let loops = ctx
        .row("sketches", sketch)
        .and_then(|row| row.get("profiles"))
        .and_then(Value::as_array)
        .ok_or("its sketch has no profiles")?;
    index
        .as_u64()
        .and_then(|i| usize::try_from(i).ok())
        .and_then(|i| loops.get(i))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or_else(|| "it selects a sketch profile that does not exist".to_owned())
}

/// The SolidCraft curve id of a source entity.
fn curve_ids(
    entity: Option<&Value>,
    mapped: &Mapped,
    reversed: bool,
) -> Result<Vec<String>, String> {
    let entity = entity.and_then(Value::as_str);
    entity
        .and_then(|entity| mapped.curve(entity))
        .map(|curve| {
            let mut ids = curve.ids();
            if reversed {
                ids.reverse();
            }
            ids
        })
        .ok_or_else(|| {
            entity
                .and_then(|entity| mapped.cannot_pick(entity))
                .unwrap_or_else(|| "its profile uses a curve the sketch does not carry".to_owned())
        })
}

/// Opt-in categorical diagnostics; never emit source identifiers or coordinates.
fn region_counts(regions: &[Value], ctx: &Context, sketch: &str) {
    if std::env::var_os("DUTCHMAN_REGION_COUNTS").is_none() {
        return;
    }
    if std::env::var("DUTCHMAN_REGION_COUNTS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .is_some_and(|count| count != regions.len())
    {
        return;
    }
    let entities = sketch_entities(ctx, sketch);
    eprintln!("REGION_COUNTS selected={}", regions.len());
    let mut seen = std::collections::BTreeSet::new();
    let mut vertices: Vec<Value> = Vec::new();
    for region in regions {
        let whole = region.get("kind").and_then(Value::as_str) == Some("loops");
        let rings: Vec<&[Value]> = if whole {
            region
                .get("outer")
                .into_iter()
                .chain(
                    region
                        .get("holes")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten(),
                )
                .filter_map(|index| source_members(ctx, sketch, index).ok())
                .collect()
        } else {
            region
                .get("outer_boundary")
                .into_iter()
                .chain(
                    region
                        .get("hole_boundaries")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten(),
                )
                .filter_map(Value::as_array)
                .map(Vec::as_slice)
                .collect()
        };
        eprintln!("REGION_COUNTS whole={} rings={}", whole, rings.len());
        for ring in rings {
            let mut kinds = std::collections::BTreeMap::<&str, usize>::new();
            let mut shared = false;
            let mut shared_vertex = false;
            let mut ring_vertices: Vec<Value> = Vec::new();
            for edge in ring {
                if let Some(id) = edge.get("entity").and_then(Value::as_str) {
                    shared |= !seen.insert(id.to_owned());
                    if let Some(geometry) = entities
                        .iter()
                        .find(|e| e.get("id").and_then(Value::as_str) == Some(id))
                        .and_then(|e| e.get("geometry"))
                    {
                        for point in [geometry.get("start"), geometry.get("end")]
                            .into_iter()
                            .flatten()
                        {
                            shared_vertex |= vertices.contains(point);
                            if !ring_vertices.contains(point) {
                                ring_vertices.push(point.clone());
                            }
                        }
                    }
                    let kind = entities
                        .iter()
                        .find(|e| e.get("id").and_then(Value::as_str) == Some(id))
                        .and_then(|e| e.pointer("/geometry/kind"))
                        .and_then(Value::as_str)
                        .unwrap_or("unstated");
                    *kinds.entry(kind).or_default() += 1;
                }
            }
            vertices.extend(ring_vertices);
            eprintln!(
                "REGION_COUNTS carriers={:?} shared_carrier={} shared_stated_vertex={} reversed={}",
                kinds,
                shared,
                shared_vertex,
                ring.iter()
                    .any(|e| e.get("reversed").and_then(Value::as_bool) == Some(true))
            );
        }
    }
}

fn regions(
    regions: Option<&Value>,
    ctx: &Context,
    sketch: &str,
    mapped: &Mapped,
) -> Result<Value, String> {
    let regions = regions
        .and_then(Value::as_array)
        .filter(|regions| !regions.is_empty())
        .ok_or("its profile regions are malformed")?;
    region_counts(regions, ctx, sketch);
    // The one loop of a one-loop sketch, whole: every profile, which needs no boundary order.
    if let [region] = regions.as_slice() {
        let holes = region
            .get("holes")
            .and_then(Value::as_array)
            .is_some_and(|holes| !holes.is_empty());
        if region.get("kind").and_then(Value::as_str) == Some("loops")
            && region.get("outer").and_then(Value::as_u64) == Some(0)
            && !holes
            && profile_count(ctx, sketch) == 1
            && !source_loop(ctx, sketch, &json!(0), mapped)
                .is_ok_and(|ring| needs_split(ctx, sketch, &json!(0), &ring))
        {
            return Ok(json!({"type": "all"}));
        }
    }
    let expanded = expand_enclosing_loops(regions, ctx, sketch);
    let regions = expanded.as_deref().unwrap_or(regions);
    let mut whole = Vec::with_capacity(regions.len());
    let mut outers = Vec::with_capacity(regions.len());
    let mut trimmed = false;
    for region in regions {
        match region.get("kind").and_then(Value::as_str) {
            Some("loops") => {
                let outer = source_loop(
                    ctx,
                    sketch,
                    region.get("outer").unwrap_or(&Value::Null),
                    mapped,
                )?;
                let holes = region
                    .get("holes")
                    .and_then(Value::as_array)
                    .map(|holes| {
                        holes
                            .iter()
                            .map(|hole| source_loop(ctx, sketch, hole, mapped))
                            .collect::<Result<Vec<_>, _>>()
                    })
                    .transpose()?
                    .unwrap_or_default();
                let index = region.get("outer").unwrap_or(&Value::Null);
                if needs_split(ctx, sketch, index, &outer) {
                    if !holes.is_empty() {
                        return Err(source_members(ctx, sketch, index).map_or_else(
                            |_| {
                                "a profile crossed by its own sketch's curves is not mapped yet"
                                    .to_owned()
                            },
                            |members| crossed_message(members, &sketch_entities(ctx, sketch)),
                        ));
                    }
                    trimmed = true;
                    outers.extend(split_loop(ctx, sketch, index, mapped)?);
                } else {
                    outers.push(outer.clone());
                    whole.push(json!({
                        "outer": canonical_loop(outer, mapped),
                        "holes": holes
                            .into_iter()
                            .map(|hole| canonical_loop(hole, mapped))
                            .collect::<Vec<_>>(),
                    }));
                }
            }
            Some("trimmed") => {
                trimmed = true;
                let mut outer: Vec<String> = Vec::new();
                for boundary in region
                    .get("outer_boundary")
                    .and_then(Value::as_array)
                    .ok_or("its trimmed region is malformed")?
                {
                    for id in curve_ids(
                        boundary.get("entity"),
                        mapped,
                        boundary.get("reversed").and_then(Value::as_bool) == Some(true),
                    )? {
                        if !outer.contains(&id) {
                            outer.push(id);
                        }
                    }
                }
                outers.push(outer);
            }
            Some("unresolved") => {
                return Err(region
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("its selected region is not supported yet")
                    .to_owned())
            }
            _ => return Err("its profile regions are malformed".to_owned()),
        }
    }
    if trimmed {
        if regions
            .iter()
            .any(|region| region.get("kind").and_then(Value::as_str) == Some("trimmed"))
        {
            let points = region_points(regions, ctx, sketch, mapped).ok_or(
                "its trimmed profile boundary does not close unambiguously or has no unambiguous interior point",
            )?;
            return Ok(json!({"type": "points", "points": points}));
        }
        curves(outers)
    } else {
        // A loop that runs along part of another solid line is split there in SolidCraft, and
        // loops of one region that cross bound it by their union: either way its own curves
        // bound none of SolidCraft's profiles, so name each region by a point.
        if shares_an_edge(regions, ctx, sketch) || loops_cross(regions, ctx, sketch) {
            if let Some(points) = region_points(regions, ctx, sketch, mapped) {
                return Ok(json!({"type": "points", "points": points}));
            }
        }
        sorted_whole(json!({"type": "whole_boundaries", "profiles": whole}))
    }
}

/// A selection of whole-loop regions where a hole-less region encloses another loop the
/// selection names: the enclosing loop alone is not a region of the sketch (the loop inside
/// divides it into a ring and that loop's own disc), and SolidCraft refuses it as an unknown
/// profile. It is the ring around the loops directly inside it plus the disc of each, which
/// take the same material. `None` when nothing needs that, or a region is not a whole loop.
fn expand_enclosing_loops(regions: &[Value], ctx: &Context, sketch: &str) -> Option<Vec<Value>> {
    let index = |value: Option<&Value>| value?.as_u64().and_then(|i| usize::try_from(i).ok());
    let mut wanted: Vec<(usize, Vec<usize>)> = Vec::with_capacity(regions.len());
    for region in regions {
        if region.get("kind").and_then(Value::as_str) != Some("loops") {
            return None;
        }
        let holes = match region.get("holes").and_then(Value::as_array) {
            Some(holes) => holes
                .iter()
                .map(|hole| index(Some(hole)))
                .collect::<Option<Vec<_>>>()?,
            None => Vec::new(),
        };
        wanted.push((index(region.get("outer"))?, holes));
    }
    let row = ctx.row("sketches", sketch)?;
    let entities = sketch_entities(ctx, sketch);
    let mut loops: Vec<usize> = wanted
        .iter()
        .flat_map(|(outer, holes)| std::iter::once(*outer).chain(holes.iter().copied()))
        .collect();
    loops.sort_unstable();
    loops.dedup();
    if loops.len() < 2 {
        return None;
    }
    // Which selected loops lie directly inside each loop.
    let inside = |outer: usize| -> Vec<usize> {
        let within: Vec<usize> = loops
            .iter()
            .copied()
            .filter(|&other| {
                other != outer
                    && super::crossing::nesting(row, &entities, &[outer, other])
                        .is_some_and(|nest| nest.contains(&(outer, vec![other])))
            })
            .collect();
        within
            .iter()
            .copied()
            .filter(|&child| {
                !within.iter().any(|&between| {
                    between != child
                        && super::crossing::nesting(row, &entities, &[between, child])
                            .is_some_and(|nest| nest.contains(&(between, vec![child])))
                })
            })
            .collect()
    };
    let mut out: Vec<(usize, Vec<usize>)> = Vec::with_capacity(wanted.len());
    let mut changed = false;
    let mut pending = wanted;
    // Each step moves to loops strictly inside the one before, so this ends.
    while let Some((outer, holes)) = pending.pop() {
        let children = if holes.is_empty() {
            inside(outer)
        } else {
            Vec::new()
        };
        if children.is_empty() {
            if !out.contains(&(outer, holes.clone())) {
                out.push((outer, holes));
            }
            continue;
        }
        changed = true;
        pending.extend(children.iter().map(|&child| (child, Vec::new())));
        let ring = (outer, children);
        if !out.contains(&ring) {
            out.push(ring);
        }
    }
    if !changed {
        return None;
    }
    out.reverse();
    Some(
        out.into_iter()
            .map(|(outer, holes)| json!({"kind": "loops", "outer": outer, "holes": holes}))
            .collect(),
    )
}

/// Whether a loop of these whole-loop regions (outer or hole) runs along part of a line of the
/// sketch that is written solid.
fn shares_an_edge(regions: &[Value], ctx: &Context, sketch: &str) -> bool {
    let Some(row) = ctx.row("sketches", sketch) else {
        return false;
    };
    let entities = sketch_entities(ctx, sketch);
    let demoted = super::crossing::demoted(
        row,
        &entities,
        ctx.arena("features"),
        crate::VersionGate::PinchedRegion.supported(ctx.target_version),
    );
    let demoted: BTreeSet<String> = demoted.crossing.into_iter().chain(demoted.stray).collect();
    regions.iter().any(|region| {
        let holes = region
            .get("holes")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        region
            .get("outer")
            .into_iter()
            .chain(holes)
            .filter_map(|index| source_members(ctx, sketch, index).ok())
            .any(|members| super::crossing::shares_an_edge(members, &entities, &demoted))
    })
}

/// Whether two loops of one whole-loop region (outer or holes) cross each other. SolidCraft
/// then bounds the region by their union, which no single loop of the source is.
fn loops_cross(regions: &[Value], ctx: &Context, sketch: &str) -> bool {
    let entities = sketch_entities(ctx, sketch);
    regions.iter().any(|region| {
        let holes = region
            .get("holes")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let rings: Vec<Vec<P2>> = region
            .get("outer")
            .into_iter()
            .chain(holes)
            .filter_map(|index| source_members(ctx, sketch, index).ok())
            .filter_map(|members| super::crossing::loop_ring(members, &entities))
            .collect();
        rings.iter().enumerate().any(|(i, a)| {
            rings
                .iter()
                .skip(i + 1)
                .any(|b| super::crossing::rings_cross(a, b))
        })
    })
}

/// Whether two different loops among the picked whole-loop regions use one curve or cross each
/// other. SolidCraft then splits them where they meet, so the regions are named by points.
fn picked_loops_touch(regions: &[Value], ctx: &Context, sketch: &str) -> bool {
    let entities = sketch_entities(ctx, sketch);
    let loops: Vec<&Value> = regions
        .iter()
        .filter_map(|region| region.get("outer"))
        .collect();
    let members: Vec<Option<&[Value]>> = loops
        .iter()
        .map(|index| source_members(ctx, sketch, index).ok())
        .collect();
    let ids = |members: &[Value]| -> BTreeSet<String> {
        members
            .iter()
            .filter_map(|member| member.get("entity").and_then(Value::as_str))
            .map(str::to_owned)
            .collect()
    };
    for (i, a) in members.iter().enumerate() {
        let Some(a) = *a else { continue };
        for (j, b) in members.iter().enumerate().skip(i + 1) {
            let Some(b) = *b else { continue };
            if loops.get(i) == loops.get(j) {
                continue;
            }
            if !ids(a).is_disjoint(&ids(b)) {
                return true;
            }
            if let (Some(ra), Some(rb)) = (
                super::crossing::loop_ring(a, &entities),
                super::crossing::loop_ring(b, &entities),
            ) {
                if super::crossing::rings_cross(&ra, &rb) {
                    return true;
                }
            }
        }
    }
    false
}

/// Each region named by a point in every part of it that SolidCraft tells apart: a curve of the
/// sketch that crosses the region divides it there, while the source takes it whole.
fn region_points(
    regions: &[Value],
    ctx: &Context,
    sketch: &str,
    mapped: &Mapped,
) -> Option<Vec<P2>> {
    let points = one_point_each(regions, ctx, sketch, mapped)?;
    let entities = sketch_entities(ctx, sketch);
    let curves: Option<Vec<super::crossing::Piece>> = entities
        .iter()
        .filter(|entity| profile_curve(entity))
        .filter(|entity| entity.pointer("/geometry/kind").and_then(Value::as_str) != Some("point"))
        .map(|entity| super::crossing::Piece::of(entity))
        .collect();
    let frame = ctx
        .row("sketches", sketch)
        .and_then(|sketch| sketch_to_mapped(sketch, mapped));
    let (Some(curves), Some(frame)) = (curves, frame) else {
        return Some(points);
    };
    // Each region's outer ring, then its holes.
    let rings: Vec<Option<Vec<Vec<super::crossing::Piece>>>> = regions
        .iter()
        .map(|region| {
            let of = |key: &str| region.get(key).and_then(Value::as_array);
            match region.get("kind")?.as_str()? {
                "trimmed" => std::iter::once(region.get("outer_boundary")?)
                    .chain(of("hole_boundaries").into_iter().flatten())
                    .map(|ring| super::crossing::boundary_pieces(ring.as_array()?, &entities))
                    .collect(),
                "loops" => std::iter::once(region.get("outer")?)
                    .chain(of("holes").into_iter().flatten())
                    .map(|index| {
                        let members = source_members(ctx, sketch, index).ok()?;
                        let whole = |member: &Value| {
                            let id = member.get("entity")?.as_str()?;
                            let mut named = entities.iter();
                            let is = |entity: &&&Value| {
                                entity.get("id").and_then(Value::as_str) == Some(id)
                            };
                            super::crossing::Piece::of(named.find(is)?)
                        };
                        members.iter().map(whole).collect::<Option<Vec<_>>>()
                    })
                    .collect(),
                _ => None,
            }
        })
        .collect();
    let parts: Vec<Vec<P2>> = rings
        .iter()
        .map(|rings| {
            let parts = || {
                let rings = rings.as_ref()?;
                // A source that states one hole of a region states them all.
                let all_holes = rings.len() > 1;
                let parts = super::region_points::divided(&rings.concat(), &curves, all_holes)?;
                // Where two holes overlap, the rings taken together enclose what both take out.
                let kept = parts.into_iter().filter_map(|p| {
                    match super::region_points::within(rings, p) {
                        Some(false) => None,
                        Some(true) => Some(Some(p)),
                        None => Some(None),
                    }
                });
                kept.collect::<Option<Vec<P2>>>()
            };
            parts().unwrap_or_default()
        })
        .collect();
    // Regions that only a curve written as construction divides are one, named once.
    let inner = ctx.row("sketches", sketch).map(|row| {
        let pinch = crate::VersionGate::PinchedRegion.supported(ctx.target_version);
        super::crossing::demoted(row, &entities, ctx.arena("features"), pinch).inner
    });
    let merged = inner
        .filter(|inner| !inner.is_empty())
        .and_then(|inner| super::crossing::merged_with(regions, &entities, &inner));
    let mut all = Vec::with_capacity(points.len());
    for (index, (point, parts)) in points.iter().zip(&parts).enumerate() {
        if merged
            .as_ref()
            .and_then(|merged| merged.get(index))
            .is_some_and(|first| *first != index)
        {
            continue;
        }
        // Where regions overlap, a part of both would be named twice.
        let others = || {
            let rest = rings.iter().enumerate();
            rest.filter(move |(other, _)| *other != index)
                .filter_map(|(_, rings)| rings.as_ref())
        };
        let shared =
            |p: &P2| others().any(|other| super::region_points::within(other, *p) == Some(true));
        if parts.len() < 2 || parts.iter().any(shared) {
            all.push(*point);
        } else {
            all.extend(parts.iter().map(|p| frame(*p)));
        }
    }
    Some(all)
}

/// Each region named by a point strictly inside its trimmed boundary, clear of holes
/// and of the possible chord error. A boundary that does not resolve is refused.
fn one_point_each(
    regions: &[Value],
    ctx: &Context,
    sketch: &str,
    mapped: &Mapped,
) -> Option<Vec<P2>> {
    let original = region_points_at(regions, ctx, sketch, mapped, false);
    if let Some(points) = &original {
        if let Some(points) = points.iter().copied().collect::<Option<Vec<_>>>() {
            return Some(points);
        }
    }
    let refined = region_points_at(regions, ctx, sketch, mapped, true)?;
    refined
        .into_iter()
        .enumerate()
        .map(|(index, point)| {
            original
                .as_ref()
                .and_then(|points| points.get(index).copied().flatten())
                .or(point)
        })
        .collect()
}

fn region_points_at(
    regions: &[Value],
    ctx: &Context,
    sketch: &str,
    mapped: &Mapped,
    refined: bool,
) -> Option<Vec<Option<P2>>> {
    let entities = sketch_entities(ctx, sketch);
    fn boundary(region: &Value) -> Option<&[Value]> {
        region
            .get("outer_boundary")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
    }
    let boundaries = regions
        .iter()
        .filter(|region| region.get("kind").and_then(Value::as_str) == Some("trimmed"))
        .map(|region| {
            let holes = region
                .get("hole_boundaries")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|hole| hole.as_array().map(Vec::as_slice));
            std::iter::once(boundary(region))
                .chain(holes)
                .collect::<Option<Vec<_>>>()
        })
        .collect::<Option<Vec<_>>>()?;
    // Only a region's outer boundary may be pinched where a hole touches it from inside.
    let gate = crate::VersionGate::PinchedRegion.supported(ctx.target_version);
    let pinched: Vec<bool> = boundaries
        .iter()
        .flat_map(|rings| (0..rings.len()).map(|index| gate && index == 0))
        .collect();
    let boundaries: Vec<&[Value]> = boundaries.into_iter().flatten().collect();
    let mut used: BTreeSet<&str> = boundaries
        .iter()
        .flat_map(|uses| uses.iter())
        .filter_map(|use_| use_.get("entity").and_then(Value::as_str))
        .collect();
    for region in regions
        .iter()
        .filter(|region| region.get("kind").and_then(Value::as_str) == Some("loops"))
    {
        for index in region.get("outer").into_iter().chain(
            region
                .get("holes")
                .and_then(Value::as_array)
                .into_iter()
                .flatten(),
        ) {
            for member in source_members(ctx, sketch, index).ok()? {
                used.insert(member.get("entity")?.as_str()?);
            }
        }
    }
    let used_entities: Vec<&Value> = entities
        .iter()
        .copied()
        .filter(|entity| {
            entity
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| used.contains(id))
        })
        .collect();
    let (resolved, mut error) = if boundaries.is_empty() {
        (Vec::new(), 0.0)
    } else {
        super::crossing::sampled_trimmed_rings(&boundaries, &entities, refined, &pinched)?
    };
    if !refined {
        error = super::crossing::boundary_error(&used_entities)?;
    }
    let mut resolved = resolved.into_iter();
    let mut rings = Vec::with_capacity(regions.len());
    let mut holes = Vec::with_capacity(regions.len());
    for region in regions {
        match region.get("kind").and_then(Value::as_str) {
            Some("trimmed") => {
                rings.push(resolved.next()?);
                holes.push(
                    region
                        .get("hole_boundaries")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .map(|_| resolved.next())
                        .collect::<Option<Vec<_>>>()?,
                );
            }
            Some("loops") => {
                let members = source_members(ctx, sketch, region.get("outer")?).ok()?;
                let (ring, bound) =
                    super::crossing::sampled_loop_ring(members, &entities, refined)?;
                if refined {
                    error = error.max(bound);
                }
                rings.push(ring);
                holes.push(
                    region
                        .get("holes")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .map(|hole| {
                            let members = source_members(ctx, sketch, hole).ok()?;
                            let (ring, bound) =
                                super::crossing::sampled_loop_ring(members, &entities, refined)?;
                            if refined {
                                error = error.max(bound);
                            }
                            Some(ring)
                        })
                        .collect::<Option<Vec<_>>>()?,
                );
            }
            _ => return None,
        }
    }
    // These sampled rings contain only lines, circles and arcs. A line moves by at
    // most the largest defining-point displacement; a circle by its center's.
    // An arc's center moves by d and its radius by at most 2d (both its center
    // and endpoint can move). Thus 3d bounds the emitted boundary displacement,
    // including endpoint-reference merges farther apart than the position tolerance.
    // Add this to sampling/closure error, rather than taking their maximum.
    if refined {
        let displacement = mapped.point_displacement * 3.0;
        if !displacement.is_finite() || displacement < 0.0 {
            return None;
        }
        error += displacement;
    }
    let frame = sketch_to_mapped(ctx.row("sketches", sketch)?, mapped)?;
    let mut points = Vec::with_capacity(rings.len());
    for (ring, holes) in rings.iter().zip(&holes) {
        // Design regions can state a touching hole separately from the outer ring.
        // That has the same pinched topology as a single perimeter traversing the
        // junction twice, and needs the same writer version gate.
        if !gate
            && holes
                .iter()
                .any(|hole| super::crossing::rings_cross(ring, hole))
        {
            return None;
        }
        // Regions can overlap: one stored with no hole can cover a smaller one selected beside
        // it. Its point stays out of the smaller one, which has its own.
        let area = super::crossing::ring_area(ring);
        let mut others: Vec<&[P2]> = holes.iter().map(Vec::as_slice).collect();
        others.extend(
            rings
                .iter()
                .filter(|other| super::crossing::ring_area(other) < area)
                .map(Vec::as_slice),
        );
        let point = if refined {
            super::crossing::narrow_interior_point(ring, &others, error)
        } else {
            super::crossing::interior_point(ring, &others, error)
        };
        points.push(point.map(&frame));
    }
    Some(points)
}

/// Bounds of the selected trimmed exteriors in a coordinate of the written sketch.
/// Whole carriers cannot prove the side of a revolve whose region trims across its axis.
pub(super) fn trimmed_bounds(
    reference: Option<&Value>,
    ctx: &Context,
    mapped: &Mapped,
    at: impl Fn(P2) -> f64,
) -> Option<(f64, f64)> {
    let reference = reference?;
    if reference.get("kind")?.as_str()? != "sketch_regions" {
        return None;
    }
    let value = reference.get("value")?;
    let sketch = value.get("sketch")?.as_str()?;
    let entities = sketch_entities(ctx, sketch);
    let frame = sketch_to_mapped(ctx.row("sketches", sketch)?, mapped)?;
    let mut low = f64::INFINITY;
    let mut high = f64::NEG_INFINITY;
    for region in value.get("regions")?.as_array()? {
        if region.get("kind")?.as_str()? != "trimmed" {
            return None;
        }
        let (a, b) = super::crossing::trimmed_bounds(
            region.get("outer_boundary")?.as_array()?,
            &entities,
            |p| at(frame(p)),
        )?;
        low = low.min(a);
        high = high.max(b);
    }
    (low.is_finite() && high.is_finite()).then_some((low, high))
}

/// Sketch coordinates as the source stores them, in the written sketch's coordinates: the same,
/// unless the written sketch's plane was turned or moved. Without a stored frame, the same.
fn sketch_to_mapped<'a>(sketch: &Value, mapped: &'a Mapped) -> Option<impl Fn(P2) -> P2 + 'a> {
    let frame = sketch.pointer("/placement/frame");
    let v3 = |name: &str| {
        let row = frame?.get(name)?;
        Some([
            row.get("x")?.as_f64()?,
            row.get("y")?.as_f64()?,
            row.get("z")?.as_f64()?,
        ])
    };
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let source = match (v3("origin"), v3("normal"), v3("u_axis")) {
        (Some(origin), Some(n), Some(u)) => {
            let length = dot(u, u).sqrt();
            let u = [u[0] / length, u[1] / length, u[2] / length];
            let scale = dot(n, n).sqrt();
            let n = [n[0] / scale, n[1] / scale, n[2] / scale];
            let v = [
                n[1] * u[2] - n[2] * u[1],
                n[2] * u[0] - n[0] * u[2],
                n[0] * u[1] - n[1] * u[0],
            ];
            Some((origin, u, v))
        }
        _ => None,
    };
    Some(move |point: P2| {
        let Some((origin, u, v)) = source else {
            return point;
        };
        let world = [
            origin[0] + point[0] * u[0] + point[1] * v[0],
            origin[1] + point[0] * u[1] + point[1] * v[1],
            origin[2] + point[0] * u[2] + point[1] * v[2],
        ];
        let from = [
            world[0] - mapped.origin[0],
            world[1] - mapped.origin[1],
            world[2] - mapped.origin[2],
        ];
        [
            from[0] * mapped.x_dir[0] + from[1] * mapped.x_dir[1] + from[2] * mapped.x_dir[2],
            from[0] * mapped.y_dir[0] + from[1] * mapped.y_dir[1] + from[2] * mapped.y_dir[2],
        ]
    })
}

/// Profiles bounded by the selected curves: each connected group of them is one loop.
fn entities(entities: Option<&Value>, mapped: &Mapped) -> Result<Value, String> {
    curves(
        groups(entities, mapped)?
            .into_iter()
            .map(|(_, curves)| curves)
            .collect(),
    )
}

/// The open curve chains a surface feature's profile picks, as SolidCraft curve ids, when it
/// picks sketch entities that form only open chains; `None` when it picks a closed profile or
/// anything else. A pick mixing open chains and closed loops is refused.
pub(super) fn open_chains(
    profile: Option<&Value>,
    ctx: &Context,
) -> Result<Option<(String, Vec<String>)>, String> {
    let Some(profile) = profile.map(planar) else {
        return Ok(None);
    };
    if profile.get("kind").and_then(Value::as_str) != Some("sketch_entities") {
        return Ok(None);
    }
    let value = profile.get("value").unwrap_or(&Value::Null);
    let sketch = value
        .get("sketch")
        .and_then(Value::as_str)
        .ok_or("its profile sketch is malformed")?;
    let mapped = ctx
        .sketches
        .get(sketch)
        .ok_or("its sketch is not an earlier mapped sketch")?;
    let groups = groups(value.get("entities"), mapped)?;
    // A chain is closed when each of its end points joins two of its curves; a closed curve
    // (a circle) has no end points.
    let closed = |points: &[usize]| {
        points
            .iter()
            .all(|p| points.iter().filter(|q| *q == p).count() == 2)
    };
    let open = groups.iter().filter(|(points, _)| !closed(points)).count();
    if open == 0 {
        return Ok(None);
    }
    if open < groups.len() {
        return Err(
            "a profile mixing open curve chains and closed loops is not mapped yet".to_owned(),
        );
    }
    let curves = groups.into_iter().flat_map(|(_, curves)| curves).collect();
    Ok(Some((sketch.to_owned(), curves)))
}

/// A chain of picked curves: its end point indices (one per curve end) and its SolidCraft
/// curve ids, in selection order.
type Chain = (Vec<usize>, Vec<String>);

/// The picked entities, joined into chains where they share end points.
fn groups(entities: Option<&Value>, mapped: &Mapped) -> Result<Vec<Chain>, String> {
    let entities = entities
        .and_then(Value::as_array)
        .ok_or("its profile entities are malformed")?;
    let mut groups: Vec<Chain> = Vec::new();
    for entity in entities {
        let id = entity
            .as_str()
            .ok_or("its profile entities are malformed")?;
        let curve = mapped.curve(id).ok_or_else(|| {
            mapped
                .cannot_pick(id)
                .unwrap_or_else(|| "its profile uses a curve the sketch does not carry".to_owned())
        })?;
        let points: Vec<usize> = [curve.start, curve.end].into_iter().flatten().collect();
        // The curve joins the first group it touches; any other group it touches joins that
        // one too. Curves keep their selection order.
        let touching: Vec<usize> = groups
            .iter()
            .enumerate()
            .filter(|(_, (group, _))| points.iter().any(|p| group.contains(p)))
            .map(|(index, _)| index)
            .collect();
        match touching.split_first() {
            None => groups.push((points, curve.ids())),
            Some((&first, others)) => {
                for &other in others.iter().rev() {
                    if other < groups.len() {
                        let (other_points, other_curves) = groups.remove(other);
                        if let Some(group) = groups.get_mut(first) {
                            group.0.extend(other_points);
                            group.1.extend(other_curves);
                        }
                    }
                }
                if let Some(group) = groups.get_mut(first) {
                    group.0.extend(points);
                    group.1.extend(curve.ids());
                }
            }
        }
    }
    Ok(groups)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::history::sketch::{Curve, Shape};

    fn line(index: usize, a: usize, b: usize) -> Shape {
        Shape::Curve(Curve {
            pieces: Vec::new(),
            index,
            id: format!("l{}", index + 1),
            kind: "line",
            start: Some(a),
            end: Some(b),
            center: None,
        })
    }

    #[test]
    fn sketch_spline_chain_selection_reverses_piece_order() {
        let mut mapped = mapped();
        let Shape::Curve(mut whole) = line(0, 1, 3) else {
            return;
        };
        let Shape::Curve(a) = line(0, 1, 2) else {
            return;
        };
        let Shape::Curve(b) = line(1, 2, 3) else {
            return;
        };
        whole.kind = "compound_spline";
        whole.pieces = vec![a, b];
        mapped
            .shapes
            .insert("chain".to_owned(), Shape::Curve(whole));
        assert_eq!(
            curve_ids(Some(&json!("chain")), &mapped, false).unwrap(),
            vec!["l1", "l2"]
        );
        assert_eq!(
            curve_ids(Some(&json!("chain")), &mapped, true).unwrap(),
            vec!["l2", "l1"]
        );
        assert_eq!(
            mapped.boundaries(vec![vec!["chain".to_owned()]]).unwrap(),
            vec![vec!["l1", "l2"]]
        );
    }

    /// Two separate triangles (curves l1–l3 and l4–l6) and a circle c1.
    fn mapped() -> Mapped {
        let mut shapes = BTreeMap::new();
        for (i, (a, b)) in [(1, 2), (2, 3), (3, 1), (4, 5), (5, 6), (6, 4)]
            .into_iter()
            .enumerate()
        {
            shapes.insert(format!("e{i}"), line(i, a, b));
        }
        shapes.insert(
            "circle".to_owned(),
            Shape::Curve(Curve {
                pieces: Vec::new(),
                index: 6,
                id: "c1".to_owned(),
                kind: "circle",
                start: None,
                end: None,
                center: Some(7),
            }),
        );
        Mapped {
            feature: 1,
            normal: [0.0, 0.0, 1.0],
            origin: [0.0; 3],
            x_dir: [1.0, 0.0, 0.0],
            y_dir: [0.0, 1.0, 0.0],
            point_displacement: 0.0,
            points: Vec::new(),
            shapes,
        }
    }

    fn model() -> Value {
        json!({"sketches": [{"id": "s", "profiles": [
            [{"entity": "e0", "reversed": false}, {"entity": "e1", "reversed": false}, {"entity": "e2", "reversed": false}],
            [{"entity": "circle", "reversed": false}],
        ]}]})
    }

    fn select(model: &Value, profile: Value) -> Result<Value, String> {
        let mut ctx = Context::testing(model);
        ctx.sketches.insert("s".to_owned(), mapped());
        super::profile(Some(&profile), &ctx).map(|(_, selection)| selection)
    }

    #[test]
    fn a_whole_pick_names_each_region_once_and_stays_within_what_solidcraft_loads() {
        let ring = json!({"outer": ["l2", "l1"], "holes": [["c1"], ["c1"]]});
        let picked = sorted_whole(json!({"type": "whole_boundaries", "profiles": [
            ring, {"outer": ["c1"], "holes": []}, ring,
        ]}))
        .unwrap();
        assert_eq!(
            picked,
            json!({"type": "whole_boundaries", "profiles": [
                {"outer": ["l1", "l2"], "holes": [["c1"]]},
                {"outer": ["c1"], "holes": []},
            ]})
        );

        let regions = |count: usize| -> Vec<Value> {
            (0..count)
                .map(|index| json!({"outer": [format!("c{index}")], "holes": []}))
                .collect()
        };
        assert!(sorted_whole(
            json!({"type": "whole_boundaries", "profiles": regions(MAX_WHOLE_PROFILES)})
        )
        .is_ok());
        let why = sorted_whole(
            json!({"type": "whole_boundaries", "profiles": regions(MAX_WHOLE_PROFILES + 1)}),
        )
        .unwrap_err();
        assert!(why.contains("129 regions"), "{why}");

        let holes: Vec<Value> = (0..=MAX_WHOLE_PROFILES)
            .map(|index| json!([format!("c{index}")]))
            .collect();
        let why = sorted_whole(json!({"type": "whole_boundaries", "profiles": [
            {"outer": ["l1", "l2"], "holes": holes},
        ]}))
        .unwrap_err();
        assert!(why.contains("129 holes"), "{why}");
    }

    #[test]
    fn whole_loop_regions_keep_their_holes() {
        let model = model();
        let selection = select(
            &model,
            json!({"kind": "sketch_regions", "value": {"sketch": "s",
            "regions": [{"kind": "loops", "outer": 0, "holes": [1]}]}}),
        );
        assert_eq!(
            selection.unwrap(),
            json!({"type": "whole_boundaries", "profiles": [
                {"outer": ["l1", "l2", "l3"], "holes": [["c1"]]}
            ]})
        );
    }

    #[test]
    fn a_region_picked_twice_is_written_once() {
        let model = model();
        let selection = select(
            &model,
            json!({"kind": "sketch_regions", "value": {"sketch": "s",
            "regions": [{"kind": "loops", "outer": 0, "holes": [1]},
                        {"kind": "loops", "outer": 0, "holes": [1]}]}}),
        );
        assert_eq!(
            selection.unwrap(),
            json!({"type": "whole_boundaries", "profiles": [
                {"outer": ["l1", "l2", "l3"], "holes": [["c1"]]}
            ]})
        );
    }

    const BIG: f64 = 20.0;
    const SMALL: f64 = 1.0;
    const PIN: f64 = 7.0;

    /// A large circle and a small one crossing at its top. A stored parameter can run against
    /// the sketch's angle, so taken at face value the small arc would lie outside the large
    /// circle, a bump.
    fn crossing_circles() -> (Value, Mapped) {
        let circle = |id: &str, center: [f64; 2], radius: f64| {
            json!({"id": id, "sketch": "s", "geometry": {"kind": "circle",
                "center": {"u": center[0], "v": center[1]}, "radius": radius}, "endpoint_refs": [], "construction": false})
        };
        let model = json!({
            "sketches": [{"id": "s", "profiles": [], "placement": {"kind": "resolved", "frame": {
                "origin": {"x": 0.0, "y": 0.0, "z": 0.0}, "normal": {"x": 0.0, "y": 0.0, "z": 1.0},
                "u_axis": {"x": 1.0, "y": 0.0, "z": 0.0}}}}],
            "sketch_entities": [circle("big", [0.0, 0.0], BIG), circle("small", [0.0, BIG], SMALL),
                circle("pin", [0.0, 0.0], PIN)],
        });
        let mut shapes = BTreeMap::new();
        for (index, (entity, id)) in [("big", "c1"), ("small", "c2"), ("pin", "c3")]
            .into_iter()
            .enumerate()
        {
            shapes.insert(
                entity.to_owned(),
                Shape::Curve(Curve {
                    pieces: Vec::new(),
                    index,
                    id: id.to_owned(),
                    kind: "circle",
                    start: None,
                    end: None,
                    center: None,
                }),
            );
        }
        let mut mapped = mapped();
        mapped.shapes = shapes;
        mapped.origin = [0.0, 0.0, 0.0];
        mapped.x_dir = [1.0, 0.0, 0.0];
        mapped.y_dir = [0.0, 1.0, 0.0];
        (model, mapped)
    }

    fn notch_region() -> Value {
        // Where the circles cross, by geometry: the big circle's top is cut away, closed by the
        // small circle's lower half. The parameters are minus the sketch's angle.
        let (big, small, centre) = (BIG, SMALL, BIG);
        let along = (centre * centre + big * big - small * small) / (2.0 * centre);
        let height = (big * big - along * along).sqrt();
        let delta = height.atan2(along);
        let epsilon = (centre - along).atan2(height);
        let half_pi = std::f64::consts::FRAC_PI_2;
        let pi = std::f64::consts::PI;
        json!({"kind": "trimmed", "outer_boundary": [
            {"entity": "big", "parameter_range": [delta - half_pi, 3.0 * half_pi - delta], "reversed": false},
            {"entity": "small", "parameter_range": [epsilon, pi - epsilon], "reversed": true}], "hole_boundaries": []})
    }

    fn selected(model: &Value, mapped: Mapped, regions: Value) -> Value {
        let mut ctx = Context::testing(model);
        ctx.sketches.insert("s".to_owned(), mapped);
        super::profile(
            Some(&json!({"kind": "sketch_regions", "value": {"sketch": "s", "regions": regions}})),
            &ctx,
        )
        .unwrap()
        .1
    }

    #[test]
    fn a_notch_is_named_by_a_point_in_the_notched_region_and_not_the_bump() {
        let (model, mapped) = crossing_circles();
        let selection = selected(&model, mapped, json!([notch_region()]));
        assert_eq!(selection["type"], "points", "{selection}");
        let point = &selection["points"][0];
        let (x, y) = (point[0].as_f64().unwrap(), point[1].as_f64().unwrap());
        assert!(x.hypot(y) < BIG, "inside the big circle: {selection}");
        assert!(
            x.hypot(y - BIG) > SMALL,
            "outside the small one: {selection}"
        );
    }

    #[test]
    fn a_shared_circle_chart_does_not_mirror_an_unrelated_directed_semicircle() {
        let (mut model, mut mapped) = crossing_circles();
        model["sketch_entities"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id": "diameter", "sketch": "s", "geometry": {"kind": "line",
                "start": {"u": -BIG, "v": 0.0}, "end": {"u": BIG, "v": 0.0}}, "endpoint_refs": [], "construction": false}));
        mapped.shapes.insert(
            "diameter".to_owned(),
            Shape::Curve(Curve {
                pieces: Vec::new(),
                index: 3,
                id: "l1".to_owned(),
                kind: "line",
                start: None,
                end: None,
                center: None,
            }),
        );
        let half = json!({"kind": "trimmed", "outer_boundary": [
            {"entity": "diameter", "parameter_range": [0.0, 1.0], "reversed": false},
            {"entity": "big", "parameter_range": [0.0, std::f64::consts::PI], "reversed": false}], "hole_boundaries": []});
        // The diameter alone closes against either semicircle. The notch fixes the reading
        // of their shared circle, so both selected regions have one resolved shape.
        let picked = selected(&model, mapped, json!([notch_region(), half]));
        assert_eq!(picked["type"], "points", "{picked}");
        assert!(picked["points"][1][1].as_f64().unwrap() < 0.0, "{picked}");

        let (mut model, mut mapped) = crossing_circles();
        model["sketch_entities"].as_array_mut().unwrap().extend([
            json!({"id": "diameter", "sketch": "s", "geometry": {"kind": "line",
                "start": {"u": -PIN, "v": 0.0}, "end": {"u": PIN, "v": 0.0}}, "endpoint_refs": [], "construction": false}),
        ]);
        mapped.shapes.insert(
            "diameter".to_owned(),
            Shape::Curve(Curve {
                pieces: Vec::new(),
                index: 3,
                id: "l1".to_owned(),
                kind: "line",
                start: None,
                end: None,
                center: None,
            }),
        );
        let unrelated = json!({"kind": "trimmed", "outer_boundary": [
            {"entity": "diameter", "parameter_range": [0.0, 1.0], "reversed": false},
            {"entity": "pin", "parameter_range": [0.0, std::f64::consts::PI], "reversed": false}], "hole_boundaries": []});
        let picked = selected(&model, mapped, json!([notch_region(), unrelated]));
        assert_eq!(picked["type"], "points", "{picked}");
        assert!(picked["points"][1][1].as_f64().unwrap() > 0.0, "{picked}");
    }

    #[test]
    fn a_legacy_chart_with_two_different_closed_half_discs_is_refused() {
        let (mut model, mut mapped) = crossing_circles();
        model["sketch_entities"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id": "diameter", "sketch": "s", "geometry": {"kind": "line",
                    "start": {"u": 0.0, "v": -PIN}, "end": {"u": 0.0, "v": PIN}}, "endpoint_refs": [], "construction": false}));
        mapped.shapes.insert(
            "diameter".to_owned(),
            Shape::Curve(Curve {
                pieces: Vec::new(),
                index: 3,
                id: "l1".to_owned(),
                kind: "line",
                start: None,
                end: None,
                center: None,
            }),
        );
        let reference = json!({"kind": "sketch_regions", "value": {"sketch": "s",
            "regions": [{"kind": "trimmed", "outer_boundary": [
                {"entity": "diameter", "parameter_range": [0.0, 1.0], "reversed": false},
                {"entity": "pin", "parameter_range": [-std::f64::consts::FRAC_PI_2, std::f64::consts::FRAC_PI_2], "reversed": false}], "hole_boundaries": []}]}});
        let mut ctx = Context::testing(&model);
        ctx.sketches.insert("s".to_owned(), mapped);
        assert!(super::profile(Some(&reference), &ctx)
            .unwrap_err()
            .contains("does not close unambiguously"));
    }

    #[test]
    fn overlapping_regions_each_get_a_point_of_their_own() {
        // A region stored with no hole covers the disc selected beside it.
        let (model, mapped) = crossing_circles();
        let half = |from: f64, to: f64| json!({"entity": "pin", "parameter_range": [from, to], "reversed": false});
        let pi = std::f64::consts::PI;
        let selection = selected(
            &model,
            mapped,
            json!([notch_region(), {"kind": "trimmed", "outer_boundary": [
                half(0.0, pi), half(pi, 2.0 * pi)], "hole_boundaries": []}]),
        );
        let at = |n: usize| {
            let p = &selection["points"][n];
            (p[0].as_f64().unwrap(), p[1].as_f64().unwrap())
        };
        assert!(
            at(0).0.hypot(at(0).1) > PIN,
            "the ring, not the disc: {selection}"
        );
        assert!(at(1).0.hypot(at(1).1) < PIN, "the disc: {selection}");
    }

    /// A square of 10 cut across by a circle around its corner, and `more` circles.
    fn crossed_square(more: &[([f64; 2], f64)]) -> Value {
        holed_square(more, json!([]))
    }

    /// [`crossed_square`] with the holes the source states.
    fn holed_square(more: &[([f64; 2], f64)], holes: Value) -> Value {
        let corners = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let (mut model, mut mapped) = crossing_circles();
        let mut entities: Vec<Value> = (0..4)
            .map(|k| {
                let ([a, b], [c, d]) = (corners[k], corners[(k + 1) % 4]);
                json!({"id": format!("side{k}"), "sketch": "s", "geometry": {"kind": "line",
                    "start": {"u": a, "v": b}, "end": {"u": c, "v": d}}, "endpoint_refs": [], "construction": false})
            })
            .collect();
        for (k, (center, radius)) in [([10.0, 10.0], 4.0)].iter().chain(more).enumerate() {
            entities.push(json!({"id": format!("round{k}"), "sketch": "s", "geometry": {"kind": "circle",
                "center": {"u": center[0], "v": center[1]}, "radius": radius}, "endpoint_refs": [], "construction": false}));
        }
        mapped.shapes = entities
            .iter()
            .enumerate()
            .map(|(index, entity)| {
                let curve = Curve {
                    pieces: Vec::new(),
                    index,
                    id: format!("n{index}"),
                    kind: "line",
                    start: None,
                    end: None,
                    center: None,
                };
                (
                    entity["id"].as_str().unwrap().to_owned(),
                    Shape::Curve(curve),
                )
            })
            .collect();
        model["sketch_entities"] = json!(entities);
        let outer: Vec<Value> = (0..4)
            .map(|k| json!({"entity": format!("side{k}"), "parameter_range": [0.0, 1.0], "reversed": false}))
            .collect();
        selected(
            &model,
            mapped,
            json!([{"kind": "trimmed", "outer_boundary": outer, "hole_boundaries": holes}]),
        )
    }

    /// What an extrude of a square of side 10 takes in a sketch with one `more` line, which no
    /// loop uses: the selection written, and how many copies of the sketch were made for it.
    fn square_beside(more: [[f64; 2]; 2], profile: Value, mut written: Value) -> (Value, usize) {
        let corners = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let mut lines: Vec<[[f64; 2]; 2]> =
            (0..4).map(|k| [corners[k], corners[(k + 1) % 4]]).collect();
        lines.push(more);
        let entities: Vec<Value> = lines
            .iter()
            .enumerate()
            .map(|(k, [a, b])| {
                json!({"id": format!("e{k}"), "sketch": "s", "geometry": {"kind": "line",
                "start": {"u": a[0], "v": a[1]}, "end": {"u": b[0], "v": b[1]}},
                "endpoint_refs": [], "construction": false})
            })
            .collect();
        let outer: Vec<Value> = (0..4)
            .map(|k| json!({"entity": format!("e{k}"), "reversed": false}))
            .collect();
        let feature = json!({"id": "f", "name": "Pad", "definition": {"kind": "operation",
            "value": {"kind": "extrude", "value": {"profile": {"kind": "planar", "value": profile}}}}});
        let model = json!({
            "sketches": [{"id": "s", "profiles": [outer]}],
            "sketch_entities": entities,
            "features": [feature],
        });
        let ids = ["l1", "l2", "l3", "l4", "l5"];
        let mut ctx = Context::testing(&model);
        let points: Vec<[f64; 2]> = corners.into_iter().chain(more).collect();
        let curves: Vec<_> = (0..4)
            .map(|k| (ids[k], "line", k, (k + 1) % 4, None))
            .chain([(ids[4], "line", 4, 5, None)])
            .collect();
        ctx.sketches.insert("s".to_owned(), drawn(&points, &curves));
        let row = json!({"id": 1, "type": "sketch", "name": "Sketch", "sketch": {"curves":
            ids.map(|id| json!({"id": id, "type": "line", "construction": false}))}});
        let copy = whole_region_sketch(&feature, "s", &mut written, &mut ctx, &[row]);
        assert_eq!(copy.is_some(), !ctx.extra.is_empty());
        (written, ctx.extra.len())
    }

    #[test]
    fn a_loop_is_every_profile_only_where_no_other_curve_stays_solid() {
        // A circle, and two lines beside it: no profile of the source's.
        let members = [json!({"entity": "e2", "reversed": false})];
        let points = [[0.0, 0.0], [5.0, 0.0], [9.0, 0.0], [5.0, 3.0], [9.0, 3.0]];
        let mapped = drawn(
            &points,
            &[
                ("l1", "line", 1, 2, None),
                ("l2", "line", 3, 4, None),
                ("c1", "circle", 0, 0, Some(0)),
            ],
        );
        let stays = |demoted: &[&str], construction: bool| {
            let entities = [("e0", false), ("e1", construction), ("e2", false)]
                .map(|(id, c)| json!({"id": id, "construction": c, "geometry": {"kind": "line"}}));
            let demoted = super::super::crossing::Demoted {
                crossing: BTreeSet::new(),
                stray: demoted.iter().map(|id| (*id).to_owned()).collect(),
                inner: BTreeSet::new(),
            };
            others_stay(&members, &entities.each_ref(), &demoted, &mapped)
        };
        assert!(stays(&["e0"], false));
        assert!(!stays(&["e0", "e1"], false));
        assert!(!stays(&["e0"], true));
    }

    #[test]
    fn a_region_the_other_curves_only_touch_is_picked_on_the_sketch_itself() {
        let loops = json!({"type": "curves", "loops": [["l1", "l2", "l3", "l4"]]});
        let whole = json!({"type": "whole_boundaries", "profiles": [
            {"outer": ["l1", "l2", "l3", "l4"], "holes": []}]});
        let listed = json!({"kind": "sketch_profiles",
            "value": {"sketch": "s", "profiles": [0]}});
        let region = json!({"kind": "sketch_regions", "value": {"sketch": "s",
            "regions": [{"kind": "loops", "outer": 0, "holes": []}]}});
        // A line on from a corner closes the region again once an edit opens the square.
        let beside = [[10.0, 0.0], [10.0, -5.0]];
        assert_eq!(
            square_beside(beside, listed.clone(), loops.clone()),
            (loops.clone(), 0)
        );
        assert_eq!(
            square_beside(beside, region.clone(), whole.clone()),
            (loops.clone(), 0)
        );
        // One that ends free in the square leaves it whole; one across divides it.
        let within = [[15.0, 5.0], [6.0, 5.0]];
        assert_eq!(
            square_beside(within, listed.clone(), loops.clone()),
            (loops.clone(), 0)
        );
        let across = [[-5.0, 5.0], [15.0, 5.0]];
        assert_eq!(
            square_beside(across, listed.clone(), loops.clone()),
            (loops, 1)
        );
        assert_eq!(square_beside(across, region, whole.clone()), (whole, 1));
        // A pick by points or with holes keeps its form and its copy.
        let points = json!({"type": "points", "points": [[5.0, 5.0]]});
        assert_eq!(square_beside(beside, listed, points.clone()), (points, 1));
    }

    #[test]
    fn a_region_a_curve_of_the_sketch_crosses_is_named_in_each_part() {
        let selection = crossed_square(&[]);
        let points: Vec<[f64; 2]> = serde_json::from_value(selection["points"].clone()).unwrap();
        assert_eq!(points.len(), 2, "{selection}");
        assert!(points
            .iter()
            .all(|p| p.iter().all(|x| (0.0..10.0).contains(x))));
        let round = |p: &[f64; 2]| (p[0] - 10.0).hypot(p[1] - 10.0) < 4.0;
        assert_ne!(round(&points[0]), round(&points[1]), "{selection}");
    }

    #[test]
    fn a_loose_loop_in_a_region_adds_no_part() {
        // The circle inside may be a hole the source leaves out of the region.
        let selection = crossed_square(&[([3.0, 3.0], 1.0)]);
        assert_eq!(
            selection["points"].as_array().unwrap().len(),
            1,
            "{selection}"
        );
    }

    #[test]
    fn a_loose_loop_beside_a_stated_hole_is_part_of_the_region() {
        // The source states one hole, so the other circle was drawn into the region later.
        let hole = json!([[{"entity": "round2", "reversed": true,
            "parameter_range": [0.0, std::f64::consts::TAU]}]]);
        let circles = [([3.0, 3.0], 1.0), ([3.0, 7.0], 1.0)];
        let selection = holed_square(&circles, hole);
        let points: Vec<[f64; 2]> = serde_json::from_value(selection["points"].clone()).unwrap();
        let within = |c: [f64; 2]| {
            let near = points
                .iter()
                .filter(|p| (p[0] - c[0]).hypot(p[1] - c[1]) < 1.0);
            near.count()
        };
        assert_eq!(points.len(), 3, "{selection}");
        assert_eq!((within([3.0, 3.0]), within([3.0, 7.0])), (1, 0));
    }

    #[test]
    fn an_unclosed_or_unplaced_trimmed_boundary_is_refused() {
        let (model, mapped) = crossing_circles();
        let mut ctx = Context::testing(&model);
        ctx.sketches.insert("s".to_owned(), mapped);
        let profile = json!({"kind": "sketch_regions", "value": {"sketch": "s",
            "regions": [{"kind": "trimmed", "outer_boundary": [
                {"entity": "big", "parameter_range": [0.0, 1.0], "reversed": false},
                {"entity": "small", "parameter_range": [0.0, 1.0], "reversed": false}], "hole_boundaries": []}]}});
        assert!(super::profile(Some(&profile), &ctx)
            .unwrap_err()
            .contains("does not close unambiguously"));
        let boundary =
            |e: &str| json!({"entity": e, "parameter_range": [0.0, 1.0], "reversed": false});
        let selection = select(
            &self::model(),
            json!({"kind": "sketch_regions", "value": {"sketch": "s",
            "regions": [{"kind": "trimmed", "outer_boundary": [
                boundary("e0"), boundary("e1"), boundary("e2"), boundary("e0")], "hole_boundaries": []}]}}),
        );
        assert!(selection
            .unwrap_err()
            .contains("does not close unambiguously"));
    }

    #[test]
    fn selected_entities_group_into_connected_loops() {
        let model = model();
        let selection = select(
            &model,
            json!({"kind": "sketch_entities", "value": {"sketch": "s",
            "entities": ["e0", "e3", "e1", "e4", "e2", "e5", "circle"]}}),
        )
        .unwrap();
        assert_eq!(
            selection,
            json!({"type": "curves", "loops": [["l1", "l2", "l3"], ["l4", "l5", "l6"], ["c1"]]})
        );
    }

    #[test]
    fn a_crossed_profile_without_solved_geometry_is_refused() {
        // The first triangle with a curve inside it, which its loop runs along both ways (as a
        // rectangle with its diagonals drawn comes from Fusion), and the circle.
        let model = json!({"sketches": [{"id": "s", "profiles": [
            [{"entity": "e0", "reversed": false}, {"entity": "e3", "reversed": false}, {"entity": "e1", "reversed": false},
             {"entity": "e3", "reversed": true}, {"entity": "e2", "reversed": false}],
            [{"entity": "circle", "reversed": false}],
        ]}]});
        let every = select(
            &model,
            json!({"kind": "sketch_profiles", "value": {"sketch": "s", "profiles": [1, 0]}}),
        );
        assert_eq!(every.unwrap(), json!({"type": "all"}));
        let some = select(
            &model,
            json!({"kind": "sketch_profiles", "value": {"sketch": "s", "profiles": [0]}}),
        );
        assert_eq!(
            some.unwrap_err(),
            "a profile crossed by its own sketch's curves is not mapped yet"
        );
        // A loop that uses each curve once is selected by its curves, as before.
        let plain = select(
            &model,
            json!({"kind": "sketch_profiles", "value": {"sketch": "s", "profiles": [1]}}),
        );
        assert_eq!(plain.unwrap(), json!({"type": "curves", "loops": [["c1"]]}));
    }

    #[test]
    fn a_missing_profile_table_needs_one_complete_simple_line_region() {
        let square = |offset: f64| {
            let points = [
                [offset, 0.0],
                [offset + 1.0, 0.0],
                [offset + 1.0, 1.0],
                [offset, 1.0],
            ];
            (0..4)
                .map(|i| {
                    let a = points[i];
                    let b = points[(i + 1) % 4];
                    json!({"id":format!("line-{offset}-{i}"),"geometry":{"kind":"line",
                        "start":{"u":a[0],"v":a[1]},"end":{"u":b[0],"v":b[1]}}})
                })
                .collect::<Vec<_>>()
        };
        let mut entities = square(0.0);
        assert!(super::only_line_region(
            &entities.iter().collect::<Vec<_>>()
        ));
        entities.extend(square(3.0));
        assert!(!super::only_line_region(
            &entities.iter().collect::<Vec<_>>()
        ));
        let _ = entities.pop();
        assert!(!super::only_line_region(
            &entities.iter().collect::<Vec<_>>()
        ));
        entities.clear();
        entities.push(json!({"id":"opaque","geometry":{"kind":"native"}}));
        assert!(!super::only_line_region(
            &entities.iter().collect::<Vec<_>>()
        ));
    }

    #[test]
    fn a_selection_cadmpeg_keeps_native_is_the_profile_of_a_one_profile_sketch() {
        let one = json!({"sketches": [{"id": "s", "profiles": [
            [{"entity": "e0", "reversed": false}, {"entity": "e1", "reversed": false}, {"entity": "e2", "reversed": false}],
        ]}]});
        let native = json!({"kind": "sketch_selection",
            "value": {"sketch": "s", "selections": ["native#1"]}});
        assert_eq!(
            select(&one, native.clone()).unwrap(),
            json!({"type": "all"})
        );
        assert_eq!(
            select(&model(), native).unwrap_err(),
            "a profile cadmpeg does not resolve, in a sketch of 2 profiles, is not mapped yet"
        );
    }

    #[test]
    fn a_native_selection_in_a_one_profile_sketch_divided_by_a_chain_is_refused() {
        // One line across the loop is written as construction (`crossing`); a chain of two,
        // each ending inside the loop, stays solid and divides it in SolidCraft.
        let line = |id: &str, a: [f64; 2], b: [f64; 2]| {
            json!({"id": id, "sketch": "s", "geometry": {"kind": "line",
                "start": {"u": a[0], "v": a[1]}, "end": {"u": b[0], "v": b[1]}}, "endpoint_refs": [], "construction": false})
        };
        let corners = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let square = |chain: bool| {
            let mut entities: Vec<Value> = (0..4)
                .map(|i| line(&format!("e{i}"), corners[i], corners[(i + 1) % 4]))
                .collect();
            if chain {
                entities.push(line("e4", [4.0, 0.0], [5.0, 8.0]));
                entities.push(line("e5", [5.0, 8.0], [6.0, 10.0]));
            }
            json!({
                "sketches": [{"id": "s", "profiles": [
                    [{"entity": "e0", "reversed": false}, {"entity": "e1", "reversed": false}, {"entity": "e2", "reversed": false}, {"entity": "e3", "reversed": false}],
                ], "placement": {"kind": "resolved", "frame": {
                    "origin": {"x": 0.0, "y": 0.0, "z": 0.0},
                    "normal": {"x": 0.0, "y": 0.0, "z": 1.0},
                    "u_axis": {"x": 1.0, "y": 0.0, "z": 0.0}}}}],
                "sketch_entities": entities,
            })
        };
        let mut points = corners.to_vec();
        points.extend([[4.0, 0.0], [6.0, 10.0], [5.0, 8.0]]);
        let drawing = || {
            drawn(
                &points,
                &[
                    ("s1", "line", 0, 1, None),
                    ("s2", "line", 1, 2, None),
                    ("s3", "line", 2, 3, None),
                    ("s4", "line", 3, 0, None),
                    ("s5", "line", 4, 6, None),
                    ("s6", "line", 6, 5, None),
                ],
            )
        };
        let pick = |model: &Value| {
            let mut ctx = Context::testing(model);
            ctx.sketches.insert("s".to_owned(), drawing());
            let native = json!({"kind": "sketch_selection",
                "value": {"sketch": "s", "selections": ["native#1"]}});
            super::profile(Some(&native), &ctx).map(|(_, selection)| selection)
        };
        assert_eq!(pick(&square(false)).unwrap(), json!({"type": "all"}));
        assert_eq!(
            pick(&square(true)).unwrap_err(),
            "a profile cadmpeg does not resolve, in a sketch whose curves divide its one \
             profile into several regions, is not mapped yet"
        );
    }

    #[test]
    fn unknown_or_missing_references_stop_the_history() {
        let model = model();
        assert!(select(&model, json!({"kind": "native", "value": "x"})).is_err());
        assert!(select(
            &model,
            json!({"kind": "sketch_entities",
            "value": {"sketch": "s", "entities": ["nope"]}})
        )
        .is_err());
        assert!(select(
            &model,
            json!({"kind": "sketch_profiles",
            "value": {"sketch": "s", "profiles": [7]}})
        )
        .is_err());
    }

    /// A mapped sketch from point positions and curves (id, kind, start, end, center).
    fn drawn(
        points: &[[f64; 2]],
        curves: &[(&str, &'static str, usize, usize, Option<usize>)],
    ) -> Mapped {
        let mut mapped = mapped();
        mapped.points = points
            .iter()
            .enumerate()
            .map(|(i, at)| (format!("p{i}"), *at))
            .collect();
        mapped.shapes = curves
            .iter()
            .enumerate()
            .map(|(index, (id, kind, start, end, center))| {
                (
                    format!("e{index}"),
                    Shape::Curve(Curve {
                        pieces: Vec::new(),
                        index,
                        id: (*id).to_owned(),
                        kind,
                        start: Some(*start),
                        end: Some(*end),
                        center: *center,
                    }),
                )
            })
            .collect();
        mapped
    }

    fn ring(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    // Each case is one SolidCraft opens; every other order of the same loop it refuses as a
    // damaged design ("invalid analytic offset topology or boundary reference").
    #[test]
    fn whole_boundaries_run_counter_clockwise_from_the_leftmost_point() {
        // A half disc right of its diameter: the arc runs up from (0, -10).
        let d = drawn(
            &[[0.0, 0.0], [0.0, -10.0], [0.0, 10.0]],
            &[("l1", "line", 1, 2, None), ("a1", "arc", 1, 2, Some(0))],
        );
        assert_eq!(canonical_loop(ring(&["l1", "a1"]), &d), ring(&["a1", "l1"]));
        assert_eq!(canonical_loop(ring(&["a1", "l1"]), &d), ring(&["a1", "l1"]));
        // Mirrored: the arc's own middle is the leftmost point.
        let mirrored = drawn(
            &[[0.0, 0.0], [0.0, -5.0], [0.0, 5.0]],
            &[("l1", "line", 1, 2, None), ("a1", "arc", 2, 1, Some(0))],
        );
        assert_eq!(
            canonical_loop(ring(&["l1", "a1"]), &mirrored),
            ring(&["a1", "l1"])
        );
        // A square, from any curve and in either direction, starts at its lower left corner.
        let square = drawn(
            &[[-20.0, -20.0], [20.0, -20.0], [20.0, 20.0], [-20.0, 20.0]],
            &[
                ("s1", "line", 0, 1, None),
                ("s2", "line", 1, 2, None),
                ("s3", "line", 2, 3, None),
                ("s4", "line", 3, 0, None),
            ],
        );
        for order in [
            ["s3", "s4", "s1", "s2"],
            ["s4", "s3", "s2", "s1"],
            ["s2", "s1", "s4", "s3"],
        ] {
            assert_eq!(
                canonical_loop(ring(&order), &square),
                ring(&["s1", "s2", "s3", "s4"])
            );
        }
        // The leftmost vertex, not the lowest one, starts a triangle.
        let triangle = drawn(
            &[[0.0, 0.0], [10.0, -5.0], [5.0, 10.0]],
            &[
                ("e2", "line", 1, 2, None),
                ("e3", "line", 2, 0, None),
                ("e1", "line", 0, 1, None),
            ],
        );
        assert_eq!(
            canonical_loop(ring(&["e3", "e2", "e1"]), &triangle),
            ring(&["e1", "e2", "e3"])
        );
    }

    #[test]
    fn whole_boundaries_order_their_holes_the_same_way() {
        let mut points = vec![[0.0, 0.0], [0.0, -5.0], [0.0, 5.0]];
        points.extend([[-20.0, -20.0], [20.0, -20.0], [20.0, 20.0], [-20.0, 20.0]]);
        let mut mapped = drawn(
            &points,
            &[
                ("l1", "line", 1, 2, None),
                ("a1", "arc", 1, 2, Some(0)),
                ("s1", "line", 3, 4, None),
                ("s2", "line", 4, 5, None),
                ("s3", "line", 5, 6, None),
                ("s4", "line", 6, 3, None),
            ],
        );
        assert_eq!(
            canonical_loop(ring(&["l1", "a1"]), &mapped),
            ring(&["a1", "l1"])
        );
        // Curves it cannot place, or a loop that does not close, keep their source order.
        mapped.points.clear();
        assert_eq!(
            canonical_loop(ring(&["l1", "a1"]), &mapped),
            ring(&["l1", "a1"])
        );
        let open = drawn(
            &points,
            &[("s1", "line", 3, 4, None), ("s3", "line", 5, 6, None)],
        );
        assert_eq!(
            canonical_loop(ring(&["s3", "s1"]), &open),
            ring(&["s3", "s1"])
        );
    }

    #[test]
    fn the_whole_loop_of_a_one_loop_sketch_is_every_profile() {
        let one_loop = json!({"sketches": [{"id": "s", "profiles": [
            [{"entity": "e0", "reversed": false}, {"entity": "e1", "reversed": false}, {"entity": "e2", "reversed": false}],
        ]}]});
        let whole = json!({"kind": "sketch_regions", "value": {"sketch": "s",
            "regions": [{"kind": "loops", "outer": 0, "holes": []}]}});
        assert_eq!(select(&one_loop, whole).unwrap(), json!({"type": "all"}));
        // With two loops in the sketch, the region names its boundary.
        let two = select(
            &model(),
            json!({"kind": "sketch_regions", "value": {"sketch": "s",
                "regions": [{"kind": "loops", "outer": 0, "holes": []}]}}),
        );
        assert_eq!(two.unwrap()["type"], "whole_boundaries");
    }

    #[test]
    fn whole_boundaries_break_a_leftmost_tie_by_point_index() {
        // Left corners at the same x: the top one has the lower point index.
        let rectangle = drawn(
            &[[7.5, -2.5], [7.5, -7.5], [12.5, -7.5], [12.5, -2.5]],
            &[
                ("l1", "line", 0, 1, None),
                ("l4", "line", 1, 2, None),
                ("l5", "line", 2, 3, None),
                ("l6", "line", 3, 0, None),
            ],
        );
        assert_eq!(
            canonical_loop(ring(&["l4", "l5", "l6", "l1"]), &rectangle),
            ring(&["l1", "l4", "l5", "l6"])
        );
    }

    /// Concentric circles c1 (radius 3) and c2 (radius 6) as the sketch of a shim.
    fn rings() -> (Value, Mapped) {
        let mut mapped = mapped();
        mapped.shapes.insert(
            "outer".to_owned(),
            Shape::Curve(Curve {
                pieces: Vec::new(),
                index: 7,
                id: "c2".to_owned(),
                kind: "circle",
                start: None,
                end: None,
                center: Some(7),
            }),
        );
        let circle = |id: &str, radius: f64| {
            json!({"id": id, "sketch": "s", "geometry": {"kind": "circle",
                "center": {"u": 0.0, "v": 0.0}, "radius": radius}, "endpoint_refs": [], "construction": false})
        };
        let model = json!({
            "sketches": [{"id": "s", "profiles": [
                [{"entity": "outer", "reversed": false}], [{"entity": "circle", "reversed": false}],
            ]}],
            "sketch_entities": [circle("outer", 6.0), circle("circle", 3.0)],
        });
        (model, mapped)
    }

    #[test]
    fn concentric_loops_taken_together_are_a_ring() {
        let (model, mapped) = rings();
        let mut ctx = Context::testing(&model);
        ctx.sketches.insert("s".to_owned(), mapped);
        let by_index =
            json!({"kind": "sketch_profiles", "value": {"sketch": "s", "profiles": [1, 0]}});
        let whole = super::profile(Some(&by_index), &ctx).unwrap().1;
        assert_eq!(
            whole,
            json!({"type": "whole_boundaries", "profiles": [
                {"outer": ["c2"], "holes": [["c1"]]}
            ]})
        );
        // The whole sketch is the same two loops.
        let sketch = json!({"kind": "sketch", "value": "s"});
        assert_eq!(super::profile(Some(&sketch), &ctx).unwrap().1, whole);
        // The inner loop alone, or loops that do not nest, are not a ring.
        let inner = json!({"kind": "sketch_profiles", "value": {"sketch": "s", "profiles": [1]}});
        assert_eq!(
            super::profile(Some(&inner), &ctx).unwrap().1,
            json!({"type": "curves", "loops": [["c1"]]})
        );
    }
}
