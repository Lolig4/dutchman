//! Extrudes, as SolidCraft extrude features.

use serde_json::{json, Map, Value};

use super::profile::profile;
use super::sketch::{dot, number, unit, v3};
use super::{name, Context};

/// How close to the sketch normal (as a cosine) an explicit direction must be.
const ALONG_NORMAL: f64 = 1.0 - 1e-9;

/// A reduced body/face-set termination needs its own positive source-result replay.
pub(super) const OUTSIDE_RESULT: &str = "_outside_result";
/// The outline of an estimated outside-cut region, in its sketch's frame.
pub(crate) const OUTSIDE_BOUNDS: &str = "_outside_bounds";
/// The names of the bodies an outside cut states it changes.
pub(crate) const OUTSIDE_TARGETS: &str = "_outside_targets";
/// The profile pick of an outside cut's region sketch, taken off the sketch by the cut.
const OUTSIDE_PROFILES: &str = "_outside_profiles";

pub(super) const SHAPE_RESULT: &str = "_shape_result";

/// A face on an imported base needs a result proof as well as an input-face proof.
pub(super) const BASE_FACE_RESULT: &str = "_base_face_result";

/// A work plane or point end after earlier geometry, until the start height turns it into a
/// blind distance. Never written.
const PLANE_END: &str = "_plane_end";

/// Maps an extrude feature whose operation is `definition`.
pub(crate) fn map(
    feature: &Value,
    definition: &Value,
    ctx: &mut Context,
    preceding: &[Value],
) -> Result<Value, String> {
    let surface = definition.get("solid").and_then(Value::as_bool) == Some(false);
    if surface && ctx.target_version < crate::SolidCraftVersion::V0_52_0 {
        return Err("sheet extrudes require SolidCraft 0.52 or newer; choose a newer target to keep this feature editable".to_owned());
    }
    // A gone body has to be shown gone by the replay, against the bodies listed after it.
    match super::new_piece::gone(feature, ctx) {
        None => {
            return Err(
                "the source records a result without faces for it and still lists that body"
                    .to_owned(),
            )
        }
        Some(true) if super::stored_body_centers(feature).is_none() => {
            return Err(
                "the source records a body it removed, and no body list after it to show that \
                 against"
                    .to_owned(),
            )
        }
        _ => {}
    }
    // Starting on the very face used as the profile is exactly the profile plane.
    // Keep the boundary/outward-normal replay proof; no independent object pick is needed.
    let mut normalized = definition.clone();
    // A piece that touches nothing is a body of its own in the source, not part of the target.
    if super::new_piece::separate(feature, ctx)?.is_some() {
        if let Some(fields) = normalized.as_object_mut() {
            fields.insert("op".to_owned(), json!("new_body"));
        }
    }
    if ctx.target_version >= crate::SolidCraftVersion::V0_52_0 && coincident_face_start(definition)
    {
        if let Some(fields) = normalized.as_object_mut() {
            fields.insert("start".to_owned(), json!({"kind":"profile_plane"}));
        }
    }
    // A typed thin extrusion states its own profile, span, direction and Boolean; the
    // model-history row of the same feature is not read for them.
    let thin = super::thin::map(feature, ctx)?;
    let definition = thin.as_ref().map_or(&normalized, |thin| &thin.definition);
    let reference = definition.get("profile").map(super::profile::planar);
    let face_profile = reference
        .and_then(|profile| profile.get("kind"))
        .and_then(Value::as_str)
        == Some("historical_faces");
    if face_profile
        && feature
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| ctx.reapplied.contains(id))
    {
        // Its body was imported as the design ends, so the face's outward side there is not
        // the side it had when the extrude was made; finding it would point the extrude the
        // wrong way.
        return Err(
            "an extrude of a face, re-applied to a base body stored only as the design ends, \
             is not mapped yet: the face's side is known only on the body before it"
                .to_owned(),
        );
    }
    let spatial_profile = reference
        .and_then(|r| r.get("kind"))
        .and_then(Value::as_str)
        .is_some_and(super::spatial::profile::takes)
        && ctx.target_version >= crate::SolidCraftVersion::V0_44_0;
    let (sketch_id, mut profiles) = if let Some(thin) = &thin {
        (thin.sketch.clone(), json!({"type":"all"}))
    } else if let Some(found) = super::source_region::selection(feature) {
        found
    } else if feature.get(super::new_piece::RECOVER).is_some() {
        super::recovered_profile::map(feature, definition, ctx)?
    } else if spatial_profile {
        super::spatial::profile::map(reference.ok_or("it has no profile")?, ctx)?
    } else if let Some(group) = reference
        .filter(|r| r.get("kind").and_then(Value::as_str) == Some("native"))
        .map(|_| super::profile_group::map(feature, ctx))
        .transpose()?
        .flatten()
    {
        group
    } else if face_profile {
        // The sketch of the face's boundary runs along the face's outward normal; mapping
        // assumes that side and the replay corrects it, so nothing here may depend on the
        // side beyond traveling along or against the profile normal.
        if !matches!(
            definition
                .pointer("/direction/kind")
                .and_then(Value::as_str),
            None | Some("profile_normal" | "reversed_profile_normal")
        ) {
            return Err(
                "an extrude of a face in a direction of its own is not mapped yet".to_owned(),
            );
        }
        let faces = reference
            .and_then(|profile| profile.get("value"))
            .unwrap_or(&Value::Null);
        match super::face_profile::map(feature, faces, ctx, None) {
            Ok(mapped) => mapped,
            // The wall of a cylinder has no plane: its profile is the flat region the wall
            // closes round its axis.
            Err(why) if why.starts_with("its face boundary is not planar") => {
                let length = number(definition.pointer("/extent/side/termination/length"));
                let blind = definition
                    .pointer("/extent/side/termination/kind")
                    .and_then(Value::as_str)
                    == Some("blind")
                    && definition.pointer("/extent/kind").and_then(Value::as_str)
                        == Some("one_sided");
                match length.filter(|_| blind) {
                    Some(length) => {
                        let mapped = super::face_profile::map_wall(
                            feature,
                            faces,
                            ctx,
                            definition
                                .pointer("/direction/kind")
                                .and_then(Value::as_str)
                                == Some("reversed_profile_normal"),
                            length,
                        )
                        .map_err(|wall| format!("{why}; {wall}"))?;
                        // Nothing in the body is this region: the body the source recorded
                        // after the extrude is the only proof, and without it the extrude is
                        // refused.
                        ctx.measured = Some(super::WALL_KIND);
                        mapped
                    }
                    None => return Err(why),
                }
            }
            Err(why) => return Err(why),
        }
    } else if reference
        .and_then(|profile| profile.get("kind"))
        .and_then(Value::as_str)
        == Some("native")
        && !surface
        && super::recovered_profile::has_body(feature, ctx)
    {
        super::recovered_profile::map(feature, definition, ctx)?
    } else {
        profile(reference, ctx).map_err(|why| {
            if surface {
                format!("sheet extrude profile is not supported yet: {why}")
            } else {
                why
            }
        })?
    };
    let profile_sketch = if surface || face_profile || thin.is_some() {
        None
    } else if super::source_region::selection(feature).is_some() {
        super::source_region::copy(feature, ctx, preceding)
    } else {
        super::profile::whole_region_sketch(feature, &sketch_id, &mut profiles, ctx, preceding)
    };
    let sketch = ctx
        .sketches
        .get(&sketch_id)
        .cloned()
        .ok_or("its sketch is not an earlier mapped sketch")?;
    let mut sketch_feature = profile_sketch.unwrap_or(sketch.feature);
    let mut outside_proof = false;
    let mut outside_bounds = None;
    if definition.get("outside").is_some_and(|value| {
        !value.is_null()
            && value != &json!(false)
            && value != &json!({"kind":"literal","value":false})
    }) {
        if definition.get("outside") != Some(&json!(true))
            && definition.get("outside") != Some(&json!({"kind":"literal","value":true}))
        {
            return Err(
                "an outside cut with an unresolved outside setting is not supported yet".to_owned(),
            );
        }
        if definition.get("op").and_then(Value::as_str) != Some("cut")
            || surface
            || thin.is_some()
            || face_profile
            || spatial_profile
        {
            return Err(
                "an outside cut needs a planar solid profile; not supported yet for this profile"
                    .to_owned(),
            );
        }
        let (region, proof) = outside_region(feature, &sketch_id, &profiles, ctx)?;
        sketch_feature = region;
        outside_proof = proof;
        let fields = ctx
            .extra
            .iter_mut()
            .find(|row| row.get("id").and_then(Value::as_u64) == Some(region))
            .and_then(Value::as_object_mut);
        let (bounds, selection) = match fields {
            Some(fields) => (
                fields.remove(OUTSIDE_BOUNDS),
                fields.remove(OUTSIDE_PROFILES),
            ),
            None => (None, None),
        };
        outside_bounds = bounds;
        // `all` would take the profile's own islands too; the nesting keeps them.
        profiles = selection.unwrap_or_else(|| json!({"type":"all"}));
    }
    let forward = forward(definition.get("direction"), sketch.normal)?;
    if split_extent(definition, forward)
        && crate::VersionGate::SplitTwoSidedExtrude.supported(ctx.target_version)
    {
        return map_split(feature, definition, ctx, preceding);
    }
    let mut reduced_definition = definition.clone();
    let mut reduced = false;
    let through_next = definition
        .pointer("/extent/side/termination/kind")
        .and_then(Value::as_str)
        == Some("through_next");
    if through_next {
        if ctx.target_version < crate::SolidCraftVersion::V0_52_0 {
            return Err("through-next extrudes require SolidCraft 0.52 or newer; choose a newer target to keep this feature editable".to_owned());
        }
        // A final body cannot identify the first face in the feature's input. Use only
        // the uniquely owned historical input state, then run the same face and
        // source-result proofs as a reduced to-shape sweep below.
        let states = ctx.arena("feature_input_topologies");
        if states.len() > 10_000 {
            return Err("through-next input topology exceeds the resolution limit".to_owned());
        }
        let mut states = states
            .iter()
            .filter(|state| state.get("input_of") == feature.get("id"));
        let state = states.next().ok_or("through-next extrude is not supported yet without stored input face geometry; cadmpeg must supply the feature's input topology")?;
        if states.next().is_some() {
            return Err("through-next extrude input topology is not uniquely resolved".to_owned());
        }
        let faces = state
            .get("faces")
            .and_then(Value::as_array)
            .filter(|faces| faces.len() > 1 && faces.len() <= 64)
            .ok_or(
                "through-next extrude is not supported yet without an input set of 2 to 64 faces",
            )?;
        if let Some(termination) = reduced_definition.pointer_mut("/extent/side/termination") {
            *termination = json!({"kind":"to_shape", "target":{"kind":"historical", "value":{
                "state":state.get("id"), "faces":faces, "native":"through-next input faces"
            }}});
        }
    }
    let next_definition = reduced_definition.clone();
    let definition = &next_definition;
    if let Some(target) = definition
        .pointer("/extent/side/termination/target")
        .filter(|_| {
            definition
                .pointer("/extent/side/termination/kind")
                .and_then(Value::as_str)
                == Some("to_shape")
        })
    {
        if target.get("kind").and_then(Value::as_str) == Some("historical")
            && target
                .pointer("/value/faces")
                .and_then(Value::as_array)
                .is_some_and(|faces| faces.len() > 1)
        {
            if face_profile
                || number(definition.pointer("/extent/side/draft"))
                    .is_some_and(|draft| draft != 0.0)
                || thin.is_some()
                || definition.pointer("/extent/kind").and_then(Value::as_str) != Some("one_sided")
                || !matches!(
                    definition.pointer("/start/kind").and_then(Value::as_str),
                    None | Some("profile_plane" | "offset_profile_plane")
                )
            {
                return Err(
                    "a to-shape sweep from this profile or start is not supported yet".to_owned(),
                );
            }
            let samples = if through_next {
                super::profile::sweep_enclosure(reference, ctx).ok_or("through-next extrude is not supported yet without a finite enclosure of its stored primitive sketch curves")?
            } else {
                super::profile::sweep_samples(reference, ctx)
                    .ok_or("a to-shape sweep needs resolved profile boundary samples")?
            };
            let offset = start_offset(definition.get("start"))?.unwrap_or(0.0);
            let origins = samples
                .into_iter()
                .map(|mut point| {
                    for (coordinate, normal) in point.iter_mut().zip(sketch.normal) {
                        *coordinate += normal * offset;
                    }
                    point
                })
                .collect::<Vec<_>>();
            let travel = if forward {
                sketch.normal
            } else {
                sketch.normal.map(|v| -v)
            };
            let (one, proof) = super::face_profile::sweep_target(
                feature,
                target.get("value").unwrap_or(&Value::Null),
                ctx,
                &origins,
                travel,
                through_next,
            )?;
            if let Some(fields) = reduced_definition
                .pointer_mut("/extent/side/termination")
                .and_then(Value::as_object_mut)
            {
                fields.insert(
                    "target".to_owned(),
                    json!({"kind":"historical", "value":one}),
                );
            }
            ctx.blends.push(proof.existing());
            reduced = true;
        }
    }
    let definition = &reduced_definition;
    let mut extent = extent(
        feature,
        definition.get("extent"),
        forward,
        ctx,
        sketch.normal,
    )?;
    // To Object runs to the side its point lies on, whichever way the sketch of the face faces,
    // so the replay can still turn that sketch.
    if face_profile
        && (extent.contains_key(PLANE_END)
            || extent.contains_key("from")
            || definition.pointer("/start/kind").and_then(Value::as_str) == Some("from_face"))
    {
        return Err(
            "an extrude of a face from an object or to a plane is not mapped yet".to_owned(),
        );
    }
    // The blind distance of the first side keeps the parameter that sets it, so editing the
    // parameter lengthens that side.
    let same_side = same_side_span(definition.get("extent"), forward)?;
    if same_side.is_none()
        && !extent.contains_key("through_all")
        && !extent.contains_key("to")
        && !extent.contains_key(PLANE_END)
    {
        let first = ["/extent/side", "/extent/first"]
            .iter()
            .find_map(|path| number(definition.pointer(path)?.pointer("/termination/length")));
        // A symmetric extent holds its total distance, so only a parameter the source states
        // as the total (`TotalDistance`) drives it; a per-side distance would halve it.
        let symmetric = extent.get("direction").and_then(Value::as_str) == Some("symmetric");
        let kind = if symmetric {
            "TotalDistance"
        } else {
            "AlongDistance"
        };
        let total_parameter = feature
            .pointer("/source_properties/symmetric_distance_parameter")
            .and_then(Value::as_str)
            == Some("total");
        if let Some(expression) = first.and_then(|length| {
            ctx.bound_parameter(feature, length)
                .or_else(|| ctx.owned_parameter(feature, kind, length))
                .or_else(|| {
                    (symmetric && total_parameter)
                        .then(|| ctx.owned_parameter(feature, "AlongDistance", length))
                        .flatten()
                })
        }) {
            // `distance` runs along the sketch normal, so a two-sided extrude against it
            // holds its first side in `distance2`.
            let swapped = !forward && extent.contains_key("distance2");
            let field = if swapped { "distance2" } else { "distance" };
            extent.insert(field.to_owned(), json!(expression));
        }
    }
    if let Some(expression) = thin
        .as_ref()
        .and_then(|thin| thin.distance_expression.as_ref())
        .filter(|_| extent.contains_key("distance"))
    {
        extent.insert("distance".to_owned(), json!(expression));
    }
    let base = same_side.map_or(0.0, |(low, _)| low);
    let mut start_height = base;
    if same_side.is_some()
        && definition.pointer("/start/kind").and_then(Value::as_str) == Some("from_face")
    {
        return Err(
            "a two-sided extrude with both ends on one side of the sketch plane, starting from a face, is not mapped yet"
                .to_owned(),
        );
    }
    if let Some(offset) = start_offset(definition.get("start"))? {
        let offset = offset + base;
        start_height = offset;
        // Both offsets are measured along the profile normal, regardless of travel.
        extent.insert("start_offset".to_owned(), json!(mm(offset)));
        // A typed start amount bound to a parameter keeps the parameter.
        if let Some(expression) = thin
            .as_ref()
            .and_then(|thin| thin.start_expression.as_ref())
        {
            extent.insert("start_offset".to_owned(), json!(expression));
        }
    }
    if definition.pointer("/start/kind").and_then(Value::as_str) == Some("from_plane") {
        // A start plane parallel to the sketch is a start offset along the sketch normal.
        let plane = definition
            .pointer("/start/plane")
            .ok_or("its starting plane is missing")?;
        let plane_normal = v3(plane.get("normal"))
            .and_then(unit)
            .ok_or("its starting plane normal is malformed")?;
        if dot(plane_normal, sketch.normal).abs() < ALONG_NORMAL {
            return Err(
                "a starting plane not parallel to the extrude sketch is not supported yet"
                    .to_owned(),
            );
        }
        let origin = v3(plane.get("origin")).ok_or("its starting plane origin is malformed")?;
        let offset: f64 = origin
            .iter()
            .zip(sketch.origin)
            .zip(sketch.normal)
            .map(|((coordinate, origin), normal)| (coordinate - origin) * normal)
            .sum();
        let offset = offset + base;
        if offset.abs() > 1e-9 || same_side.is_some() {
            start_height = offset;
            extent.insert("start_offset".to_owned(), json!(mm(offset)));
        }
    }
    let mut slanted_start = false;
    if definition.pointer("/start/kind").and_then(Value::as_str) == Some("from_face") {
        let start = definition.get("start").ok_or("its start is malformed")?;
        let slanted = crate::VersionGate::SlantedFaceExtent.supported(ctx.target_version);
        let (point, tilted) =
            super::faces::pick(ctx, feature, start.get("face"), sketch.normal, slanted).or_else(
                |reason| {
                    let (point, normal) =
                        super::faces::start_plane(ctx, feature, start.get("face"))
                            .map_err(|_| reason.clone())?;
                    if dot(normal, sketch.normal).abs() < ALONG_NORMAL {
                        return Err(reason);
                    }
                    Ok((point, false))
                },
            )?;
        // A slanted start has no single height: no flat-cap proof applies to its far end.
        slanted_start = tilted;
        start_height = point
            .iter()
            .zip(sketch.origin)
            .zip(sketch.normal)
            .map(|((coordinate, origin), normal)| (coordinate - origin) * normal)
            .sum();
        extent.insert("from".to_owned(), json!(point));
        if let Some(offset) = number(start.get("offset")) {
            let offset = if forward { offset } else { -offset };
            start_height += offset;
            extent.insert("start_offset".to_owned(), json!(mm(offset)));
        }
    }
    if let Some(plane) = extent.remove(PLANE_END) {
        // SolidCraft has no construction plane to end at, and a To Object point could
        // become a pick of an existing face. The plane is parallel to the sketch, so the
        // end is the same at a blind distance from the start.
        if slanted_start {
            return Err(
                "a to-plane extrude ending at a work plane or point and starting from a slanted face is not supported yet"
                    .to_owned(),
            );
        }
        let origin = v3(Some(&plane)).ok_or("its terminating plane origin is malformed")?;
        let height: f64 = origin
            .iter()
            .zip(sketch.origin)
            .zip(sketch.normal)
            .map(|((coordinate, origin), normal)| (coordinate - origin) * normal)
            .sum();
        let sign = if extent.get("direction").and_then(Value::as_str) == Some("negative") {
            -1.0
        } else {
            1.0
        };
        let length = (height - start_height) * sign;
        if !length.is_finite() || length <= 1e-9 {
            return Err("its terminating plane is not along the selected extrude side".to_owned());
        }
        extent.insert("distance".to_owned(), json!(mm(length)));
    }
    if let Some(target) = extent.get("to") {
        // SolidCraft's To Object chooses a side from the point, whereas CADIR's
        // side is explicit. Do not silently reverse travel to reach the target.
        let height = |pick: &Value| -> Option<f64> {
            let coordinates = pick.as_array()?;
            if coordinates.len() != 3 {
                return None;
            }
            coordinates
                .iter()
                .zip(sketch.origin)
                .zip(sketch.normal)
                .try_fold(0.0, |sum, ((coordinate, origin), normal)| {
                    Some(sum + (coordinate.as_f64()? - origin) * normal)
                })
        };
        let travel =
            height(target).ok_or("its terminating object point is malformed")? - start_height;
        let sign = if extent.get("direction").and_then(Value::as_str) == Some("negative") {
            -1.0
        } else {
            1.0
        };
        if travel * sign <= 0.0 {
            return Err("its terminating object is not along the selected extrude side".to_owned());
        }
    }
    if extent.contains_key("taper")
        && definition.get("inner_wire_taper").and_then(Value::as_str) == Some("same_as_outer")
    {
        return Err(
            "extrude draft with inner wires tapering as the outer wire is not supported yet"
                .to_owned(),
        );
    }
    if surface && (thin.is_some() || extent.contains_key("taper") || face_profile) {
        return Err(
            "sheet extrudes with thin walls, draft, or a body-face profile are not supported yet"
                .to_owned(),
        );
    }
    let operation = match operation(definition.get("op"))? {
        // A join before any feature built a body has nothing to join: it makes the first body,
        // which is then named like any other new body.
        "join" if !ctx.builds => "new_body",
        operation => operation,
    };
    if operation == "cut"
        && extent.get("through_all").and_then(Value::as_bool) == Some(true)
        && ctx.named_bodies.is_empty()
        && (ctx.target_version < crate::SolidCraftVersion::V0_50_0
            || ctx.generated_bodies.is_empty())
    {
        // Keep the generated-body gate above independent of the newer exception:
        // a sole unnamed seed has no captured result identity to bind. Stored result
        // bodies that did not resolve to one generated body (for example two bodies
        // from the seed) leave the target ambiguous, so the refusal stays.
        if !(ctx.target_version >= crate::SolidCraftVersion::V0_52_0
            && ctx.arena("feature_result_topologies").is_empty()
            && sole_unnamed_seed(preceding))
        {
            return Err("its through-all cut has no earlier named body; resolve its body-producing feature first".to_owned());
        }
    }
    let end = end_of_sweep(definition, &extent, &sketch, start_height, forward)
        .filter(|_| !slanted_start);
    if surface && operation != "new_body" {
        return Err("sheet extrude boolean operations are not supported yet".to_owned());
    }
    let body_names = body_names(feature, ctx, operation);
    if !surface && !face_profile && thin.is_none() {
        let proven = match (operation, end) {
            ("new_body", Some(end)) if ctx.sole_builder => {
                match super::cap::check(reference, ctx, &end) {
                    Ok(proven) => proven,
                    Err(reason) => {
                        ctx.profile_mismatch = true;
                        return Err(reason);
                    }
                }
            }
            _ => false,
        };
        ctx.profile_unverified = !proven;
    }

    let id = ctx.id();
    ctx.builds = true;
    let mut out = json!({
        "id": id,
        "name": name(feature).map(str::to_owned).unwrap_or_else(|| format!("Extrude{id}")),
        "type": if surface { "surface_extrude" } else { "extrude" },
        "suppressed": false,
        "sketch": sketch_feature,
        "profiles": profiles,
        "extent": extent,
        "operation": operation,
    });
    if surface {
        if let Some(fields) = out.as_object_mut() {
            fields.remove("operation");
        }
    }
    if surface
        && (reference
            .and_then(|r| r.get("kind"))
            .and_then(Value::as_str)
            == Some("sketch")
            || super::profile::profile_count(ctx, &sketch_id) == 0)
    {
        if reference
            .and_then(|r| r.get("kind"))
            .and_then(Value::as_str)
            != Some("sketch")
        {
            return Err("sheet extrudes of selected open curves are not supported yet; the decoded profile must identify the whole sketch".to_owned());
        }
        let curves: Vec<String> = ctx
            .arena("sketch_entities")
            .iter()
            .filter(|row| row.get("sketch").and_then(Value::as_str) == Some(sketch_id.as_str()))
            .filter(|row| row.get("construction").and_then(Value::as_bool) != Some(true))
            .filter_map(|row| row.get("id").and_then(Value::as_str))
            .filter_map(|id| sketch.curve(id))
            .flat_map(|curve| curve.ids())
            .collect();
        if curves.is_empty() {
            return Err("sheet extrude has no decoded drawable profile curves; reading its source curves is not supported yet".to_owned());
        }
        if let Some(fields) = out.as_object_mut() {
            fields.remove("profiles");
            fields.insert("curves".to_owned(), json!(curves));
        }
    }
    if outside_proof {
        let targets = definition
            .get("targets")
            .filter(|selection| !selection.is_null())
            // Unnamed targets cannot show that the cut takes every body; other proofs still can.
            .map(|selection| {
                super::modify::body_names(feature, selection, ctx).unwrap_or_default()
            });
        if let Some(fields) = out.as_object_mut() {
            fields.insert(OUTSIDE_RESULT.to_owned(), Value::Bool(true));
            if let Some(targets) = targets {
                fields.insert(OUTSIDE_TARGETS.to_owned(), json!(targets));
            }
            if let Some(bounds) = outside_bounds {
                fields.insert(OUTSIDE_BOUNDS.to_owned(), bounds);
            }
            fields.insert(SHAPE_RESULT.to_owned(), Value::Bool(true));
        }
        ctx.blends.push(super::blend::Pending {
            feature: 0,
            outcome: 0,
            subject: String::new(),
            edges: Vec::new(),
            named_edges: Vec::new(),
            carriers: Vec::new(),
            angle_chamfer: false,
            curvature: false,
            square_faces: false,
            unequal: None,
            face: None,
            extra: None,
            trimmed: false,
            path: false,
            chain: false,
            radius: None,
        });
    }
    if reduced {
        if let Some(fields) = out.as_object_mut() {
            fields.insert(SHAPE_RESULT.to_owned(), Value::Bool(true));
        }
    }
    if face_profile
        && preceding
            .iter()
            .any(|feature| feature.get("type").and_then(Value::as_str) == Some("import"))
    {
        if let Some(fields) = out.as_object_mut() {
            fields.insert(BASE_FACE_RESULT.to_owned(), Value::Bool(true));
        }
    }
    if let Some(thin) = thin {
        if let Some(fields) = out.as_object_mut() {
            fields.insert("thin".to_owned(), thin.thin);
        }
    }
    if let (Some(names), Some(fields)) = (body_names, out.as_object_mut()) {
        fields.insert("body_names".to_owned(), json!(names));
    }
    Ok(out)
}

/// Only split cases the single-feature writer previously refused. Keep all existing
/// one-feature extents byte-for-byte unchanged.
fn split_extent(definition: &Value, forward: bool) -> bool {
    if definition.pointer("/extent/kind").and_then(Value::as_str) != Some("two_sided") {
        return false;
    }
    let first = definition
        .pointer("/extent/first/termination/kind")
        .and_then(Value::as_str);
    let second = definition
        .pointer("/extent/second/termination/kind")
        .and_then(Value::as_str);
    (first != Some("blind") && second != Some("blind"))
        || (if forward { second } else { first }) == Some("through_all")
}

/// A union of opposite sweeps distributes over join and cut, but not intersection:
/// successive intersections would retain only their common sketch plane.
fn map_split(
    feature: &Value,
    definition: &Value,
    ctx: &mut Context,
    preceding: &[Value],
) -> Result<Value, String> {
    let op = operation(definition.get("op"))?;
    if op == "intersect" {
        return Err("a two-sided non-blind intersection is not supported yet: successive intersections cannot retain the union of both sides".to_owned());
    }
    if definition.get("solid").and_then(Value::as_bool) == Some(false) {
        return Err("a two-sided non-blind sheet extrude is not supported yet: its two sheets cannot be joined as a solid".to_owned());
    }
    let mut first = definition.clone();
    let mut second = definition.clone();
    let first_fields = first
        .as_object_mut()
        .ok_or("its extrude definition is malformed")?;
    first_fields.insert(
        "extent".to_owned(),
        json!({"kind":"one_sided", "side":definition.pointer("/extent/first")}),
    );
    let second_fields = second
        .as_object_mut()
        .ok_or("its extrude definition is malformed")?;
    second_fields.insert(
        "extent".to_owned(),
        json!({"kind":"one_sided", "side":definition.pointer("/extent/second")}),
    );
    // Resolve explicit vectors too, using the same normal as the ordinary mapper.
    let direction = definition
        .get("direction")
        .cloned()
        .unwrap_or(json!({"kind":"profile_normal"}));
    let opposite = match direction.get("kind").and_then(Value::as_str) {
        None | Some("profile_normal") => json!({"kind":"reversed_profile_normal"}),
        Some("reversed_profile_normal") => json!({"kind":"profile_normal"}),
        Some("explicit") => {
            let vector = v3(direction.get("vector")).ok_or("its direction is malformed")?;
            let [x, y, z] = vector.map(|v| -v);
            json!({"kind":"explicit", "vector":{"x":x,"y":y,"z":z}})
        }
        _ => return Err("its extrude direction is not supported yet".to_owned()),
    };
    second_fields.insert("direction".to_owned(), opposite);
    if definition.pointer("/start/kind").and_then(Value::as_str) == Some("from_face") {
        if let Some(offset) = number(definition.pointer("/start/offset")) {
            if let Some(value) = second.pointer_mut("/start/offset") {
                *value = json!(-offset);
            }
        }
    }
    // SplitTwoSidedExtrude targets all have scoped body selection.
    let earlier_bodies = ctx.builds;
    let mut a = map(feature, &first, ctx, preceding)?;
    if op == "new_body" && earlier_bodies && a.get("body_names").is_none() {
        return Err("a two-sided non-blind new-body extrude cannot resolve its first side's body for the second side to join".to_owned());
    }
    if a.get("operation").and_then(Value::as_str) == Some("new_body") {
        second
            .as_object_mut()
            .ok_or("its extrude definition is malformed")?
            .insert("op".to_owned(), json!("join"));
    }
    let mut b = map(feature, &second, ctx, preceding)?;
    if let Some(fields) = b.as_object_mut() {
        for key in ["sketch", "profiles"] {
            if let Some(value) = a.get(key) {
                fields.insert(key.to_owned(), value.clone());
            }
        }
    }
    if a.get("operation").and_then(Value::as_str) == Some("new_body") {
        if let Some(names) = a.get("body_names") {
            if let Some(fields) = b.as_object_mut() {
                fields.insert("targets".to_owned(), names.clone());
            }
        }
    }
    if let Some(fields) = a.as_object_mut() {
        let label = name(feature).unwrap_or("Extrude");
        fields.insert("name".to_owned(), json!(format!("{label} (first side)")));
    }
    // The final feature keeps the source name and body identity. Face selections use
    // geometric points on that body, so both halves remain available to later picks.
    ctx.extra.push(a);
    Ok(b)
}

/// With just one body producer and no intervening operation, Through All cuts that
/// body's geometry regardless of whether the source supplied a persistent body name.
fn sole_unnamed_seed(preceding: &[Value]) -> bool {
    let mut producers = preceding
        .iter()
        .filter(|feature| feature.get("type").and_then(Value::as_str) != Some("sketch"));
    let Some(seed) = producers.next() else {
        return false;
    };
    producers.next().is_none()
        && seed.get("type").and_then(Value::as_str) == Some("extrude")
        && seed.get("operation").and_then(Value::as_str) == Some("new_body")
}

fn coincident_face_start(definition: &Value) -> bool {
    if definition.pointer("/start/kind").and_then(Value::as_str) != Some("from_face")
        || definition
            .pointer("/start/offset")
            .is_some_and(|offset| number(Some(offset)) != Some(0.0))
    {
        return false;
    }
    let profile = definition.get("profile").map(super::profile::planar);
    let Some(profile) = profile
        .filter(|profile| profile.get("kind").and_then(Value::as_str) == Some("historical_faces"))
    else {
        return false;
    };
    let Some(start) = definition
        .pointer("/start/face")
        .filter(|face| face.get("kind").and_then(Value::as_str) == Some("historical"))
    else {
        return false;
    };
    let same = |key: &str| {
        profile
            .get("value")
            .and_then(|value| value.get(key))
            .is_some_and(|value| Some(value) == start.get("value").and_then(|value| value.get(key)))
    };
    same("state") && same("faces")
}

/// Where a one-sided blind sweep of `definition` ends, for the cap proof. `None` for every
/// other extent (drafted, symmetric, two-sided, to an object, through all).
fn end_of_sweep(
    definition: &Value,
    extent: &Map<String, Value>,
    sketch: &super::sketch::Mapped,
    start_height: f64,
    forward: bool,
) -> Option<super::cap::End> {
    if extent.contains_key("taper") || extent.contains_key("draft") {
        return None;
    }
    let side = definition.pointer("/extent/side")?;
    if definition.pointer("/extent/kind")?.as_str()? != "one_sided"
        || side.pointer("/termination/kind")?.as_str()? != "blind"
        || number(side.get("draft")).is_some_and(|draft| draft != 0.0)
    {
        return None;
    }
    let length = number(side.pointer("/termination/length"))?;
    if length <= 0.0 {
        return None;
    }
    let travel = if forward { 1.0 } else { -1.0 };
    Some(super::cap::End {
        origin: sketch.origin,
        normal: sketch.normal,
        x: sketch.x_dir,
        y: sketch.y_dir,
        height: start_height + travel * length,
        travel,
    })
}

/// Whether the extrude runs along the sketch normal (`false`: against it).
fn forward(direction: Option<&Value>, normal: [f64; 3]) -> Result<bool, String> {
    let direction = direction.unwrap_or(&Value::Null);
    match direction.get("kind").and_then(Value::as_str) {
        None | Some("profile_normal") => Ok(true),
        Some("reversed_profile_normal") => Ok(false),
        Some("explicit") => {
            let vector = v3(direction.get("vector"))
                .and_then(unit)
                .ok_or("its direction is malformed")?;
            let cos = dot(vector, normal);
            if cos >= ALONG_NORMAL {
                Ok(true)
            } else if cos <= -ALONG_NORMAL {
                Ok(false)
            } else {
                Err("an extrude oblique to its sketch is not mapped yet".to_owned())
            }
        }
        Some(other) => Err(format!("its direction is {other}")),
    }
}

/// The SolidCraft extent, with `forward` saying which way the first side runs.
fn extent(
    feature: &Value,
    extent: Option<&Value>,
    forward: bool,
    ctx: &mut Context,
    normal: [f64; 3],
) -> Result<Map<String, Value>, String> {
    let extent = extent.ok_or("it has no extent")?;
    let way = if forward { "positive" } else { "negative" };
    let mut out = Map::new();
    let travel = if forward { normal } else { normal.map(|v| -v) };
    match extent.get("kind").and_then(Value::as_str) {
        Some("one_sided") => {
            let side = side(feature, extent.get("side"), ctx, normal, travel)?;
            out.insert("direction".to_owned(), json!(way));
            put(&mut out, side, "distance");
        }
        Some("symmetric") => {
            let side = side(feature, extent.get("side"), ctx, normal, travel)?;
            if matches!(side, Side::ToObject(..) | Side::ToPlane(_)) {
                return Err("a symmetric extrude to an object is not supported yet".to_owned());
            }
            out.insert("direction".to_owned(), json!("symmetric"));
            out.insert("convention".to_owned(), json!("total_distance"));
            put(&mut out, side, "distance");
        }
        Some("two_sided") if same_side_span(Some(extent), forward)?.is_some() => {
            let (low, high) = same_side_span(Some(extent), forward)?.unwrap_or_default();
            // Both ends lie on one side of the sketch plane, so there is no slab on the other
            // side for `distance2` to describe (SolidCraft keeps it a positive length against
            // the normal). The solid is the slab between the two ends: start it at the near
            // end with a start offset along the normal, and sweep one way to the far end.
            out.insert("direction".to_owned(), json!("positive"));
            out.insert("start_offset".to_owned(), json!(mm(low)));
            out.insert("distance".to_owned(), json!(mm(high - low)));
        }
        Some("two_sided") => {
            let first = side(feature, extent.get("first"), ctx, normal, travel)?;
            let second = side(
                feature,
                extent.get("second"),
                ctx,
                normal,
                travel.map(|v| -v),
            )?;
            // SolidCraft stores distance2 against the normal, regardless of direction.
            let (positive, negative) = if forward {
                (first, second)
            } else {
                (second, first)
            };
            // SolidCraft has one non-blind end. A To Object end sets the side of the first
            // travel, and `distance2` runs the other way, so an object end against the normal
            // becomes the first side, run negative.
            match (positive, negative) {
                (positive, Side::Blind(negative)) => {
                    out.insert("direction".to_owned(), json!("positive"));
                    put(&mut out, positive, "distance");
                    out.insert("distance2".to_owned(), json!(mm(negative)));
                }
                (Side::Blind(_), Side::ThroughAll) => {
                    return Err(
                        "a two-sided extrude running through all against the sketch normal is \
                         not supported yet"
                            .to_owned(),
                    )
                }
                (Side::Blind(positive), negative) => {
                    out.insert("direction".to_owned(), json!("negative"));
                    put(&mut out, negative, "distance");
                    out.insert("distance2".to_owned(), json!(mm(positive)));
                }
                _ => {
                    return Err(
                        "a two-sided extrude whose ends both reach an object or run through all \
                         is not supported yet: SolidCraft gives only one side a non-blind end"
                            .to_owned(),
                    )
                }
            }
        }
        Some(other) => return Err(format!("its extent is {other}")),
        None => return Err("its extent is malformed".to_owned()),
    }
    let draft = |key: &str| {
        extent
            .get(key)
            .and_then(|side| number(side.get("draft")))
            .unwrap_or(0.0)
    };
    let kind = extent.get("kind").and_then(Value::as_str);
    let (first, second) = if kind == Some("two_sided") {
        (draft("first"), draft("second"))
    } else {
        (draft("side"), 0.0)
    };
    if first != 0.0 || second != 0.0 {
        if kind != Some("one_sided")
            && (!crate::VersionGate::MultiSideTaper.supported(ctx.target_version)
                || same_side_span(Some(extent), forward)?.is_some())
        {
            return Err(
                "draft on a symmetric or two-sided extrude is not supported yet".to_owned(),
            );
        }
        // Both angles are outward along their own travel, even against the normal.
        // A missing source draft is zero; write taper2 explicitly so SolidCraft's
        // default (the first taper) cannot introduce draft on an undrafted side.
        let (first, second) = if kind == Some("two_sided")
            && ((out.get("direction").and_then(Value::as_str) == Some("positive")) != forward)
        {
            (second, first)
        } else {
            (first, second)
        };
        out.insert(
            "taper".to_owned(),
            json!(format!("{} deg", first.to_degrees())),
        );
        if kind == Some("two_sided") {
            out.insert(
                "taper2".to_owned(),
                json!(format!("{} deg", second.to_degrees())),
            );
        }
    }
    Ok(out)
}

/// The heights along the sketch normal, `(low, high)`, of a two-sided blind extrude whose
/// second extent is negative. The second extent is a signed distance from the sketch plane,
/// against the first side's travel; a negative one puts both ends on the same side of the plane.
/// `None` when the second extent is not a negative blind length.
fn same_side_span(extent: Option<&Value>, forward: bool) -> Result<Option<(f64, f64)>, String> {
    let Some(extent) =
        extent.filter(|e| e.get("kind").and_then(Value::as_str) == Some("two_sided"))
    else {
        return Ok(None);
    };
    let blind_length = |side: &str| -> Option<f64> {
        let termination = extent.get(side)?.get("termination")?;
        (termination.get("kind")?.as_str()? == "blind")
            .then(|| number(termination.get("length")))
            .flatten()
            .filter(|length| length.is_finite())
    };
    let Some(second) = blind_length("second").filter(|length| *length < 0.0) else {
        return Ok(None);
    };
    let first = blind_length("first")
        .filter(|length| *length > 0.0)
        .ok_or("a two-sided extrude with a negative second extent needs a blind first extent")?;
    // Heights of the first and second ends along the sketch normal.
    let (a, b) = if forward {
        (first, -second)
    } else {
        (-first, second)
    };
    let (low, high) = if a < b { (a, b) } else { (b, a) };
    if high - low <= 1e-9 {
        return Err(
            "its two extents cancel, leaving no thickness between the first and second end"
                .to_owned(),
        );
    }
    Ok(Some((low, high)))
}

/// One side's travel, as far as SolidCraft can follow it.
#[derive(Clone, Copy)]
enum Side {
    Blind(f64),
    ThroughAll,
    ToObject([f64; 3], Option<f64>),
    /// A parallel work plane or point after earlier geometry, through this point.
    ToPlane([f64; 3]),
}

fn side(
    feature: &Value,
    side: Option<&Value>,
    ctx: &mut Context,
    normal: [f64; 3],
    travel: [f64; 3],
) -> Result<Side, String> {
    let side = side.ok_or("its extent has no side")?;
    let termination = side.get("termination").unwrap_or(&Value::Null);
    match termination.get("kind").and_then(Value::as_str) {
        Some("blind") => number(termination.get("length"))
            .filter(|length| *length > 0.0)
            .map(Side::Blind)
            .ok_or_else(|| "its blind length is malformed".to_owned()),
        Some("through_all") => Ok(Side::ThroughAll),
        Some("to_face" | "to_shape") => {
            let shape = termination.get("kind").and_then(Value::as_str) == Some("to_shape");
            let selection = termination.get(if shape { "target" } else { "face" });
            if termination.get("offset_along").and_then(Value::as_str) == Some("face_normals")
                && super::faces::square_end(ctx, feature, selection, normal).is_none()
            {
                return Err(
                    "an offset along the normals of an end face that is not a plane square to the extrude is not supported yet"
                        .to_owned(),
                );
            }
            if shape {
                let faces = selection.and_then(|selection| {
                    match selection.get("kind").and_then(Value::as_str) {
                        Some("faces") => selection.get("value"),
                        Some("resolved" | "historical") => selection.pointer("/value/faces"),
                        _ => None,
                    }
                    .and_then(Value::as_array)
                });
                if faces.is_some_and(|faces| faces.len() > 1) {
                    return Err(
                        "a to-shape target with multiple faces is not supported yet: SolidCraft To Object needs one face; a body or face-set termination has no matching extent"
                            .to_owned(),
                    );
                }
            }
            let point = match super::faces::end_pick(
                ctx,
                feature,
                selection,
                normal,
                crate::VersionGate::SlantedFaceExtent.supported(ctx.target_version),
            ) {
                Ok(point) => point,
                Err(why) => {
                    let historical = selection
                        .filter(|s| s.get("kind").and_then(Value::as_str) == Some("historical"))
                        .and_then(|s| s.get("value"));
                    // A face of the feature's own input state, on a carrier the source states
                    // as curved: say so, rather than only that it is not planar.
                    let historical_surface = historical
                        .and_then(|value| super::faces::historical_surface(ctx, feature, Some(value)))
                        .filter(|kind| *kind != "plane");
                    let why = match historical_surface {
                        Some(kind) => format!(
                            "an extrude ending on a curved ({kind}) face is not supported yet: \
                             only a whole cylinder there can be proven against SolidCraft's \
                             rebuild ({why})"
                        ),
                        None => why,
                    };
                    let why = if shape {
                        format!("its to-shape face target is not supported yet: {why}")
                    } else {
                        why
                    };
                    let Some(value) = historical
                        .filter(|value| super::face_profile::is_cylinder_end(feature, value, ctx))
                    else {
                        ctx.curved_end = if historical.is_some() {
                            historical_surface.is_some()
                        } else {
                            super::faces::curved(ctx, feature, selection)
                        };
                        return Err(why);
                    };
                    super::face_profile::cylinder_end(feature, value, ctx, travel).inspect_err(
                        |_| {
                            ctx.curved_end = true;
                        },
                    )?
                }
            };
            // ToShape carries only a face selection in CADIR; it has no offset or flip.
            // Keep the same face proof and replay checks as a ToFace termination.
            Ok(Side::ToObject(point, number(termination.get("offset"))))
        }
        Some("to_plane") => {
            let plane = termination.get("plane").ok_or("its terminating plane is missing")?;
            let plane_normal = v3(plane.get("normal"))
                .and_then(unit)
                .ok_or("its terminating plane normal is malformed")?;
            if dot(plane_normal, normal).abs() < ALONG_NORMAL {
                return Err(
                    "a terminating plane not parallel to the extrude sketch is not supported yet"
                        .to_owned(),
                );
            }
            // A free point works before any body exists. Later, SolidCraft may
            // reinterpret it as a face pick. Final-body faces cannot prove that
            // the same face exists at this point of the timeline, unless the plane is
            // itself a face's surface: then a pick of that face ends at the same plane.
            let on_face = termination.get("source").and_then(Value::as_str) == Some("face_surface");
            let point = v3(plane.get("origin"))
                .ok_or("its terminating plane origin is malformed")?;
            if ctx.builds && !on_face {
                // Other plane ends become a blind distance from the start to the plane.
                if !crate::VersionGate::WorkPlaneExtent.supported(ctx.target_version) {
                    return Err(
                        "a to-plane extrude ending at a work plane or point after earlier geometry requires SolidCraft 0.46 or newer; choose a newer target to keep this feature editable"
                            .to_owned(),
                    );
                }
                return Ok(Side::ToPlane(point));
            }
            Ok(Side::ToObject(point, None))
        }
        Some("to_vertex") => Err(
            "a to-vertex extrude needs a resolved input vertex position; native, generated, and historical vertex selections are not mapped yet"
                .to_owned(),
        ),
        Some(other) => Err(format!("{other} extrude ends are not mapped yet")),
        None => Err("its extent is malformed".to_owned()),
    }
}

fn put(out: &mut Map<String, Value>, side: Side, key: &str) {
    match side {
        Side::Blind(length) => {
            out.insert(key.to_owned(), json!(mm(length)));
        }
        Side::ToObject(point, offset) => {
            out.insert(key.to_owned(), json!("0 mm"));
            out.insert("to".to_owned(), json!(point));
            if let Some(offset) = offset {
                out.insert("to_offset".to_owned(), json!(mm(offset)));
            }
        }
        Side::ThroughAll => {
            out.insert(key.to_owned(), json!("0 mm"));
            out.insert("through_all".to_owned(), json!(true));
        }
        Side::ToPlane(point) => {
            out.insert(key.to_owned(), json!("0 mm"));
            out.insert(
                PLANE_END.to_owned(),
                json!({"x": point[0], "y": point[1], "z": point[2]}),
            );
        }
    }
}

/// The start offset from the sketch plane, if any.
fn start_offset(start: Option<&Value>) -> Result<Option<f64>, String> {
    let start = start.unwrap_or(&Value::Null);
    match start.get("kind").and_then(Value::as_str) {
        None | Some("profile_plane") | Some("from_face") | Some("from_plane") => Ok(None),
        Some("offset_profile_plane") => number(start.get("offset"))
            .map(|offset| (offset != 0.0).then_some(offset))
            .ok_or_else(|| "its start offset is malformed".to_owned()),
        Some(other) => Err(format!("{other} extrude starts are not mapped yet")),
    }
}

/// SolidCraft's operation for a CADIR boolean.
pub(super) fn operation(op: Option<&Value>) -> Result<&'static str, String> {
    match op.and_then(Value::as_str) {
        Some("new_body") => Ok("new_body"),
        Some("join") => Ok("join"),
        Some("cut") => Ok("cut"),
        Some("intersect") => Ok("intersect"),
        Some(other) => Err(format!("its boolean is {other}")),
        None => Err("its boolean is malformed".to_owned()),
    }
}

/// The name of the one body a new-body extrude makes when the final model leaves it out and
/// cadmpeg lists it in the extrude's result state, so a later feature can select it.
fn generated_body_name(feature: &Value, ctx: &mut Context) -> Option<Vec<String>> {
    let id = feature.get("id").and_then(Value::as_str)?;
    let states: Vec<&Value> = ctx
        .arena("feature_result_topologies")
        .iter()
        .filter(|state| state.get("output_of").and_then(Value::as_str) == Some(id))
        .collect();
    let [state] = states.as_slice() else {
        return None;
    };
    let bodies: Vec<&str> = state
        .get("members")
        .and_then(Value::as_array)?
        .iter()
        .filter(|member| member.get("kind").and_then(Value::as_str) == Some("body"))
        .filter_map(|member| member.get("id").and_then(Value::as_str))
        .collect();
    let [local] = bodies.as_slice() else {
        return None;
    };
    let name = (1..)
        .map(|next| format!("Body {next}"))
        .find(|candidate| !ctx.body_name_taken(candidate))?;
    ctx.generated_bodies
        .push(((id.to_owned(), (*local).to_owned()), name.clone()));
    Some(vec![name])
}

/// The names of the bodies a new-body extrude makes. A body the source leaves unnamed gets
/// "Body N", the first number not yet taken, so later features can still target it.
/// Captured historical identity/name bindings take precedence over final output names.
/// Without final outputs, a sole generated result can instead be named by its producer.
///
/// Each named body's color is recorded in `ctx.looks` under its name, so the replayed body
/// keeps the color the source gave it.
pub(super) fn body_names(
    feature: &Value,
    ctx: &mut Context,
    operation: &str,
) -> Option<Vec<String>> {
    if operation != "new_body" {
        return None;
    }
    let names = new_body_names(feature, ctx);
    if names.is_none() {
        ctx.unnamed_bodies = true;
    }
    names
}

/// Names for the several bodies of a new-body extrude that later features take in. Which name
/// SolidCraft gives which body is not known here, so each is kept without a body.
fn piece_names(feature: &Value, ctx: &mut Context) -> Option<Vec<String>> {
    if !crate::VersionGate::ScopedBodies.supported(ctx.target_version) {
        return None;
    }
    let made = ctx.states()?.made_by(feature.get("id")?.as_str()?);
    let outputs = feature.get("outputs").and_then(Value::as_array);
    let unknown = |id: &Value| {
        made.iter()
            .filter(|body| Some(body.id.as_str()) == id.as_str())
            .count()
            != 1
    };
    if made.len() < 2 || outputs.is_some_and(|outputs| outputs.iter().any(unknown)) {
        return None;
    }
    let mut names = Vec::new();
    for _ in &made {
        let name = (1..)
            .map(|next| format!("Body {next}"))
            .find(|candidate| !ctx.body_name_taken(candidate))?;
        ctx.named_bodies.push((String::new(), name.clone()));
        names.push(name);
    }
    Some(names)
}

fn new_body_names(feature: &Value, ctx: &mut Context) -> Option<Vec<String>> {
    if feature
        .pointer("/source_properties/historical_bodies")
        .is_some()
    {
        let bindings = super::reference::body_bindings(feature).ok().flatten()?;
        if bindings.is_empty()
            || bindings
                .iter()
                .any(|(_, name)| ctx.named_bodies.iter().any(|(_, taken)| taken == name))
        {
            return None;
        }
        let names = bindings.iter().map(|(_, name)| name.clone()).collect();
        ctx.named_bodies.extend(bindings);
        return Some(names);
    }
    let Some(outputs) = feature
        .get("outputs")
        .and_then(Value::as_array)
        .filter(|outputs| !outputs.is_empty())
    else {
        return generated_body_name(feature, ctx).or_else(|| piece_names(feature, ctx));
    };
    // The outputs hold only what the final model keeps: the record can show more bodies made.
    // Bodies of several records may be the same one held twice, so one record has to hold all.
    let more = ctx
        .states()
        .zip(feature.get("id").and_then(Value::as_str))
        .is_some_and(|(states, id)| {
            let made = states.made_by(id);
            made.len() > outputs.len()
                && made
                    .iter()
                    .zip(made.iter().skip(1))
                    .all(|(one, next)| one.evaluation == next.evaluation)
        });
    if more {
        if let Some(names) = piece_names(feature, ctx) {
            return Some(names);
        }
    }
    let rows: Vec<Option<Value>> = outputs
        .iter()
        .map(|id| Some(ctx.output_body(feature, id.as_str()?)))
        .collect::<Option<_>>()?;
    // An output ID alone cannot prove a consumed body's identity. A single output
    // and a single history body from this producer establish the correspondence;
    // multiple historical bodies would leave it ambiguous. An isolated replay trial
    // may defer proof to the complete source check. Older targets retain the original
    // all-or-nothing naming.
    if rows.iter().any(Option::is_none) {
        if !crate::VersionGate::ScopedBodies.supported(ctx.target_version) || outputs.len() != 1 {
            return piece_names(feature, ctx);
        }
        if !ctx.confirming_consumed_bodies {
            let producer = feature.get("id")?.as_str()?;
            let made = ctx.states()?.made_by(producer);
            if made.len() != 1 {
                return None;
            }
        }
    }
    let mut taken: std::collections::BTreeSet<String> = ctx
        .named_bodies
        .iter()
        .map(|(_, name)| name)
        .chain(ctx.generated_bodies.iter().map(|(_, name)| name))
        .cloned()
        .collect();
    let given: Vec<Option<String>> = rows
        .iter()
        .map(|row| {
            row.as_ref()
                .and_then(|row| row.get("name"))
                .and_then(Value::as_str)
                .filter(|name| !name.trim().is_empty())
                .map(str::to_owned)
        })
        .collect();
    taken.extend(given.iter().flatten().cloned());
    let mut next = 1;
    let names: Vec<String> = given
        .into_iter()
        .map(|name| {
            name.unwrap_or_else(|| loop {
                let candidate = format!("Body {next}");
                next += 1;
                if taken.insert(candidate.clone()) {
                    break candidate;
                }
            })
        })
        .collect();
    for ((row, output), name) in rows.iter().zip(outputs).zip(&names) {
        if let Some(look) = row.as_ref().and_then(|row| row.get("color")).and_then(look) {
            ctx.looks.insert(name.clone(), look);
        }
        if let Some(id) = output.as_str() {
            ctx.named_bodies.push((id.to_owned(), name.clone()));
        }
    }
    Some(names)
}

/// A CADIR color (`{r, g, b, a}`, 0 to 1) as a SolidCraft look.
pub(super) fn look(color: &Value) -> Option<Value> {
    let channel = |key: &str| number(color.get(key)).filter(|c| (0.0..=1.0).contains(c));
    let rgb = [channel("r")?, channel("g")?, channel("b")?].map(|c| (c * 255.0).round() as u8);
    let opacity = channel("a").unwrap_or(1.0);
    Some(json!({
        "name": format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]),
        "color": rgb,
        "opacity": opacity,
    }))
}

/// A length as a SolidCraft expression.
pub(super) fn mm(length: f64) -> String {
    format!("{} mm", super::helpers::clean(length))
}

#[cfg(test)]
mod piece_name_tests {
    use super::*;

    /// A step whose recorded result is two bodies, one of them its output.
    #[test]
    fn an_extrude_with_one_body_left_at_the_end_names_every_body_it_made() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../dutchman-core/tests/fixtures/generated_unit_cube.f3d");
        let mut source = dutchman_core::read(
            dutchman_core::Format::FusionArchive,
            &path,
            &mut dutchman_core::Report::default(),
        )
        .unwrap();
        let mut wire = dutchman_core::ir_wire::to_value(&source.ir).unwrap();
        let (id, scope) = ("test:design:feature#1", "test:design:part#1");
        wire["model"]["product_definitions"]
            .as_array_mut()
            .unwrap()
            .push(
                json!({"id": scope, "storage": {"kind": "embedded"}, "bom_properties": {},
                "bodies": [], "occurrences": [], "instance_bodies": []}),
            );
        wire["design"]["scopes"] = json!([{"definition": scope, "roots": ["test:design:timeline#1"],
            "active_arrangements": [], "occurrences": {}, "current": [], "unproduced": []}]);
        wire["design"]["containers"] = json!([{"kind": "ordered", "value": {
            "id": "test:design:timeline#1", "kind": "timeline", "folders": [],
            "members": [{"kind": "feature", "value": id}], "rollback": {"kind": "end"}}}]);
        // Which operation made the bodies does not matter to the record of them.
        wire["design"]["features"] = json!([{"id": id, "name": "Step", "definition": {
            "operation": {"kind": "delete_bodies", "value": {"retain": "delete_selected",
                "bodies": {"at": {"kind": "input"}, "picks": {"kind": "unread"}},
                "native_options": {}, "source_settings": {}}}}}]);
        // The bodies the state after the extrude holds: the cube under each of `marks`.
        let state = |marks: &[&str], wire: &Value| {
            let geometry = wire["geometry"].to_string();
            let mut records = serde_json::Map::new();
            for mark in marks {
                let held: Value =
                    serde_json::from_str(&geometry.replace("f3d:brep:", mark)).unwrap();
                for (arena, rows) in held.as_object().unwrap() {
                    let all = records.entry(arena.clone()).or_insert_with(|| json!([]));
                    let all = all.as_array_mut().unwrap();
                    all.extend(rows.as_array().unwrap().iter().cloned());
                }
            }
            json!([{"id": "test:design:evaluation#1", "scope": scope, "status": "current",
                "of": {"kind": "state", "value": {"kind": "after",
                    "value": {"kind": "feature", "value": id}}},
                "content": {"base": {"kind": "empty"}, "delta": {"records": records,
                    "removed": [], "names": [], "owners": {}, "members": {},
                    "instance_bodies": [], "poses": []}}}])
        };
        let plain = wire.clone();
        for (marks, named) in [
            (&["test:one:", "test:two:"][..], vec!["Body 1", "Body 2"]),
            (&["test:one:"][..], vec!["unit cube"]),
        ] {
            wire["design"]["evaluations"] = state(marks, &plain);
            source.ir = dutchman_core::ir_wire::from_str(&wire.to_string()).unwrap();
            let model = json!({});
            let mut ctx = Context::testing(&model);
            ctx.set_source(&source);
            let made = ctx.states().unwrap().made_by(id);
            assert_eq!(made.len(), marks.len());
            let feature = json!({"id": id, "outputs": [made[0].id]});
            assert_eq!(body_names(&feature, &mut ctx, "new_body").unwrap(), named);
            // Which of several names is whose is left open.
            let open = ctx.named_bodies.iter().filter(|(id, _)| id.is_empty());
            assert_eq!(open.count(), if marks.len() > 1 { marks.len() } else { 0 });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extent(extent: Option<&Value>, forward: bool) -> Result<Map<String, Value>, String> {
        super::extent(
            &Value::Null,
            extent,
            forward,
            &mut Context::testing(&Value::Null),
            [0.0, 0.0, 1.0],
        )
    }

    fn blind(length: f64) -> Value {
        json!({"termination": {"kind": "blind", "length": length}})
    }

    /// The extent `map` writes for a 10 x 10 square extruded as `reversed` and `extent` say. The
    /// extrude owns the parameter `Depth` of `value` mm, which `source_kind` says sets it.
    fn mapped_with_depth(reversed: bool, extent: Value, value: f64, source_kind: &str) -> Value {
        let line = |id: &str, a: [f64; 2], b: [f64; 2]| {
            json!({"id": id, "sketch": "sketch", "construction": false, "geometry": {
                "kind": "line", "start": {"u": a[0], "v": a[1]}, "end": {"u": b[0], "v": b[1]}}})
        };
        let entities = [
            line("a", [0.0, 0.0], [10.0, 0.0]),
            line("b", [10.0, 0.0], [10.0, 10.0]),
            line("c", [10.0, 10.0], [0.0, 10.0]),
            line("d", [0.0, 10.0], [0.0, 0.0]),
        ];
        let model = json!({
            "sketches": [{"id": "sketch"}],
            "sketch_entities": entities,
            "parameters": [{"id": "depth", "owner": "block", "name": "Depth",
                "value": {"kind": "length", "value": value},
                "properties": {"source_kind": source_kind}}],
        });
        let mut ctx = Context::testing(&model);
        ctx.params.insert("depth".to_owned(), "Depth".to_owned());
        let frame = ([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        let (_, sketch) = super::super::sketch::synthesized(1, "Base", frame, &entities).unwrap();
        ctx.sketches.insert("sketch".to_owned(), sketch);
        let direction = if reversed {
            "reversed_profile_normal"
        } else {
            "profile_normal"
        };
        let definition = json!({
            "profile": {"kind": "planar", "value": {"kind": "sketch", "value": "sketch"}},
            "direction": {"kind": direction}, "extent": extent, "op": "new_body",
        });
        map(&json!({"id": "block"}), &definition, &mut ctx, &[]).unwrap()["extent"].clone()
    }

    #[test]
    fn the_first_sides_parameter_stays_with_the_first_side() {
        // Unequal sides, then equal ones: those look right until the parameter is edited.
        for second in [2.0, 7.0] {
            let extent = json!({"kind": "two_sided", "first": blind(7.0), "second": blind(second)});
            let plain = format!("{second} mm");
            assert_eq!(
                mapped_with_depth(false, extent.clone(), 7.0, "AlongDistance"),
                json!({"direction": "positive", "distance": "Depth", "distance2": plain})
            );
            // Against the normal the first side is in `distance2`.
            assert_eq!(
                mapped_with_depth(true, extent.clone(), 7.0, "AlongDistance"),
                json!({"direction": "positive", "distance": plain, "distance2": "Depth"})
            );
            assert_eq!(
                mapped_with_depth(true, extent, -7.0, "AlongDistance"),
                json!({"direction": "positive", "distance": plain, "distance2": "abs(Depth)"})
            );
        }
    }

    #[test]
    fn one_length_keeps_its_parameter_in_either_direction() {
        for (reversed, direction) in [(false, "positive"), (true, "negative")] {
            let one = json!({"kind": "one_sided", "side": blind(7.0)});
            assert_eq!(
                mapped_with_depth(reversed, one, 7.0, "AlongDistance"),
                json!({"direction": direction, "distance": "Depth"})
            );
            let symmetric = json!({"kind": "symmetric", "side": blind(7.0)});
            assert_eq!(
                mapped_with_depth(reversed, symmetric, 7.0, "TotalDistance"),
                json!({"direction": "symmetric", "convention": "total_distance",
                       "distance": "Depth"})
            );
        }
    }

    /// A quarter of a cylinder wall of radius 4 about (10, 20), between z = 1 and z = 4, as the
    /// input topology of an extrude of that face.
    fn wall_model() -> Value {
        let h = std::f64::consts::FRAC_1_SQRT_2;
        let arc = |name: &str, z: f64| {
            json!({"edge": name, "faces": ["wall"],
                "start": {"x": 14.0, "y": 20.0, "z": z}, "end": {"x": 10.0, "y": 24.0, "z": z},
                "interior": {"x": 10.0 + 4.0 * h, "y": 20.0 + 4.0 * h, "z": z},
                "tangent": {"x": -h, "y": h, "z": 0.0}})
        };
        let seam = |name: &str, x: f64, y: f64| {
            json!({"edge": name, "faces": ["wall"],
                "start": {"x": x, "y": y, "z": 1.0}, "end": {"x": x, "y": y, "z": 4.0},
                "interior": {"x": x, "y": y, "z": 2.5},
                "tangent": {"x": 0.0, "y": 0.0, "z": 1.0}})
        };
        json!({"feature_input_topologies": [{"id": "state", "input_of": "extrude",
            "faces": ["wall"], "edge_geometry": [
                arc("low", 1.0), arc("high", 4.0), seam("a", 14.0, 20.0), seam("b", 10.0, 24.0)]}]})
    }

    fn wall_extrude(length: f64) -> Value {
        json!({"profile": {"kind": "planar", "value": {"kind": "historical_faces",
                "value": {"state": "state", "faces": ["wall"], "native": ["group"]}}},
            "direction": {"kind": "reversed_profile_normal"}, "start": {"kind": "profile_plane"},
            "extent": {"kind": "one_sided", "side": {"termination": {"kind": "blind",
                "length": length}}},
            "op": "cut", "solid": true})
    }

    #[test]
    fn an_extrude_of_a_cylinder_wall_is_marked_for_the_body_recorded_after_it() {
        let model = wall_model();
        let feature = json!({"id": "extrude"});
        let mut ctx = Context::testing(&model);
        map(&feature, &wall_extrude(3.0), &mut ctx, &[]).unwrap();
        // Its region is no face of the body: only the recorded body after it can confirm it.
        assert_eq!(ctx.measured, Some(crate::history::WALL_KIND));
        let mut ctx = Context::testing(&model);
        let reason = map(&feature, &wall_extrude(2.0), &mut ctx, &[]).unwrap_err();
        assert!(reason.contains("which end of the wall"), "{reason}");
        assert_eq!(ctx.measured, None);
    }

    #[test]
    fn unnamed_seed_requires_one_unmodified_body_producer() {
        let seed = json!({"type":"extrude", "operation":"new_body"});
        let sketch = json!({"type":"sketch"});
        assert!(sole_unnamed_seed(&[sketch.clone(), seed.clone(), sketch]));
        assert!(!sole_unnamed_seed(&[]));
        assert!(!sole_unnamed_seed(&[seed.clone(), seed.clone()]));
        assert!(!sole_unnamed_seed(&[seed, json!({"type":"remove"})]));
    }

    #[test]
    fn directions_follow_or_oppose_the_sketch_normal() {
        let n = [0.0, 0.0, 1.0];
        assert_eq!(forward(None, n), Ok(true));
        assert_eq!(
            forward(Some(&json!({"kind": "profile_normal"})), n),
            Ok(true)
        );
        assert_eq!(
            forward(Some(&json!({"kind": "reversed_profile_normal"})), n),
            Ok(false)
        );
        let explicit =
            |z: f64, x: f64| json!({"kind": "explicit", "vector": {"x": x, "y": 0.0, "z": z}});
        assert_eq!(forward(Some(&explicit(-2.0, 0.0)), n), Ok(false));
        assert!(forward(Some(&explicit(1.0, 1.0)), n).is_err());
        assert!(forward(Some(&json!({"kind": "unresolved"})), n).is_err());
    }

    #[test]
    fn extents_map_to_solidcraft_extents() {
        let one = json!({"kind": "one_sided", "side": blind(5.0)});
        assert_eq!(
            Value::Object(extent(Some(&one), false).unwrap()),
            json!({"direction": "negative", "distance": "5 mm"})
        );
        let symmetric = json!({"kind": "symmetric", "side": blind(8.0)});
        assert_eq!(
            Value::Object(extent(Some(&symmetric), true).unwrap()),
            json!({"direction": "symmetric", "convention": "total_distance", "distance": "8 mm"})
        );
        let two = json!({"kind": "two_sided", "first": blind(3.0), "second": blind(2.0)});
        assert_eq!(
            Value::Object(extent(Some(&two), true).unwrap()),
            json!({"direction": "positive", "distance": "3 mm", "distance2": "2 mm"})
        );
    }

    #[test]
    fn unsupported_extents_stop_the_history() {
        let drafted = json!({"kind": "one_sided",
            "side": {"termination": {"kind": "blind", "length": 5.0}, "draft": 0.1}});
        assert!(extent(Some(&drafted), true).unwrap().contains_key("taper"));
        let to_face = json!({"kind": "one_sided", "side": {"termination": {"kind": "to_face"}}});
        assert!(extent(Some(&to_face), true).is_err());
        let mixed = json!({"kind": "two_sided", "first": blind(3.0),
            "second": {"termination": {"kind": "through_all"}}});
        assert!(extent(Some(&mixed), true).is_err());
    }

    #[test]
    fn split_only_the_previously_unrepresentable_extents() {
        let blind = blind(3.0);
        let all = json!({"termination":{"kind":"through_all"}});
        let object = json!({"termination":{"kind":"to_face"}});
        for (first, second, positive, negative) in [
            (&blind, &blind, false, false),
            (&all, &blind, false, true),
            (&blind, &all, true, false),
            (&object, &blind, false, false),
            (&blind, &object, false, false),
            (&all, &all, true, true),
            (&object, &all, true, true),
            (&object, &object, true, true),
        ] {
            let definition = json!({"extent":{"kind":"two_sided", "first":first, "second":second}});
            assert_eq!(split_extent(&definition, true), positive);
            assert_eq!(split_extent(&definition, false), negative);
        }
    }

    #[test]
    fn colors_become_looks() {
        assert_eq!(
            look(&json!({"r": 1.0, "g": 0.5, "b": 0.0, "a": 0.25})),
            Some(json!({"name": "#ff8000", "color": [255, 128, 0], "opacity": 0.25}))
        );
        assert_eq!(look(&json!({"r": 2.0, "g": 0.5, "b": 0.0})), None);
    }

    #[test]
    fn starts_and_booleans() {
        assert_eq!(start_offset(None), Ok(None));
        assert_eq!(
            start_offset(Some(&json!({"kind": "profile_plane"}))),
            Ok(None)
        );
        assert_eq!(
            start_offset(Some(
                &json!({"kind": "offset_profile_plane", "offset": 2.5})
            )),
            Ok(Some(2.5))
        );
        assert_eq!(start_offset(Some(&json!({"kind": "from_face"}))), Ok(None));
        for op in ["new_body", "join", "cut", "intersect"] {
            assert_eq!(operation(Some(&json!(op))), Ok(op));
        }
        assert!(operation(Some(&json!("unresolved"))).is_err());
    }
}

/// Bound all preceding additive extrusions, then invert the whole planar profile by
/// adding an enclosing loop. Unsupported builders must never yield an undersized box.
fn legacy_outside_region(
    feature: &Value,
    sketch_id: &str,
    profiles: &Value,
    ctx: &mut Context,
) -> Result<u64, String> {
    let refused = "an outside cut is not supported yet: its planar profile or target bounds cannot be resolved";
    if !matches!(
        profiles.get("type").and_then(Value::as_str),
        Some("all" | "curves")
    ) {
        return Err(refused.to_owned());
    }
    ctx.sketches.get(sketch_id).ok_or(refused)?;
    let ordinal = feature
        .get("ordinal")
        .and_then(Value::as_u64)
        .ok_or(refused)?;
    let mut points = Vec::new();
    let rows = ctx.arena("features");
    if rows.len() > 10_000 {
        return Err(refused.to_owned());
    }
    for row in rows.iter().filter(|row| {
        row.get("ordinal")
            .and_then(Value::as_u64)
            .is_some_and(|n| n < ordinal)
    }) {
        if row.get("suppressed").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        if points.len() > 100_000 {
            return Err(refused.to_owned());
        }
        let op = super::operation(row);
        match super::operation_kind(row) {
            Some("sketch" | "datum_plane" | "datum_principal_plane" | "datum_offset_plane") => {
                continue
            }
            Some("extrude") if op.get("op").and_then(Value::as_str) == Some("cut") => continue,
            Some("block") => {
                let (low, extent) = super::primitive::box_bounds(op)?;
                let [x, y, z] = low;
                let [dx, dy, dz] = extent;
                for px in [x, x + dx] {
                    for py in [y, y + dy] {
                        for pz in [z, z + dz] {
                            points.push([px, py, pz]);
                        }
                    }
                }
            }
            Some("extrude") => {
                if op.pointer("/start/kind").and_then(Value::as_str) != Some("profile_plane")
                    || op.pointer("/extent/kind").and_then(Value::as_str) != Some("one_sided")
                    || op
                        .pointer("/extent/side/termination/kind")
                        .and_then(Value::as_str)
                        != Some("blind")
                    || number(op.pointer("/extent/side/draft")).is_some_and(|v| v != 0.0)
                {
                    return Err(refused.to_owned());
                }
                let reference = op.get("profile").map(super::profile::planar);
                let (id, _) = profile(reference, ctx)?;
                let base = ctx.sketches.get(&id).ok_or(refused)?;
                let length =
                    number(op.pointer("/extent/side/termination/length")).ok_or(refused)?;
                let sign = if forward(op.get("direction"), base.normal)? {
                    1.0
                } else {
                    -1.0
                };
                for point in super::profile::sweep_enclosure(reference, ctx).ok_or(refused)? {
                    points.push(point);
                    let mut end = point;
                    for (cell, normal) in end.iter_mut().zip(base.normal) {
                        *cell += sign * length * normal;
                    }
                    points.push(end);
                }
            }
            _ => return Err(refused.to_owned()),
        }
    }
    if points.is_empty() {
        return Err(refused.to_owned());
    }
    points.extend(
        super::profile::sweep_enclosure(Some(&json!({"kind":"sketch","value":sketch_id})), ctx)
            .ok_or(refused)?,
    );
    enclose_outside(sketch_id, profiles, ctx, points, 0.01)
}

fn enclose_outside(
    sketch_id: &str,
    profiles: &Value,
    ctx: &mut Context,
    points: Vec<[f64; 3]>,
    margin: f64,
) -> Result<u64, String> {
    let refused =
        "an outside cut has no finite bounds inside SolidCraft size limits; not supported yet";
    let sketch = ctx.sketches.get(sketch_id).cloned().ok_or(refused)?;
    let mut entities: Vec<Value> = ctx
        .arena("sketch_entities")
        .iter()
        .filter(|row| row.get("sketch").and_then(Value::as_str) == Some(sketch_id))
        .cloned()
        .collect();
    if entities.len() > 10_000 {
        return Err(refused.to_owned());
    }
    if profiles.get("type").and_then(Value::as_str) == Some("curves") {
        let selected = profiles
            .get("loops")
            .and_then(Value::as_array)
            .ok_or("an outside cut profile is not resolved; not supported yet")?;
        let ids: std::collections::BTreeSet<&str> = selected
            .iter()
            .filter_map(Value::as_array)
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        entities.retain(|entity| {
            entity
                .get("id")
                .and_then(Value::as_str)
                .and_then(|id| sketch.curve(id))
                .is_some_and(|curve| curve.ids().iter().all(|id| ids.contains(id.as_str())))
        });
        if entities.is_empty() {
            return Err("an outside cut profile is not resolved; not supported yet".to_owned());
        }
    }
    let id = ctx.id();
    let source = ctx.row("sketches", sketch_id).cloned();
    let copy = enclosed_sketch(
        id,
        (sketch.origin, sketch.x_dir, sketch.y_dir),
        entities,
        points,
        margin,
        source.as_ref(),
    )?;
    ctx.extra.push(copy);
    Ok(id)
}

fn enclosed_sketch(
    id: u64,
    frame: ([f64; 3], [f64; 3], [f64; 3]),
    mut entities: Vec<Value>,
    points: Vec<[f64; 3]>,
    margin: f64,
    source: Option<&Value>,
) -> Result<Value, String> {
    let refused =
        "an outside cut has no finite bounds inside SolidCraft size limits; not supported yet";
    let (origin, x, y) = frame;
    let profile_entities = entities.clone();
    let mut low_u = f64::INFINITY;
    let mut low_v = f64::INFINITY;
    let mut high_u = f64::NEG_INFINITY;
    let mut high_v = f64::NEG_INFINITY;
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    for point in points {
        for ((lo, hi), value) in low.iter_mut().zip(&mut high).zip(point) {
            if !value.is_finite() {
                return Err(refused.to_owned());
            }
            *lo = lo.min(value);
            *hi = hi.max(value);
        }
        let [px, py, pz] = point;
        let [ox, oy, oz] = origin;
        let delta = [px - ox, py - oy, pz - oz];
        let u = dot(delta, x);
        let v = dot(delta, y);
        low_u = low_u.min(u);
        high_u = high_u.max(u);
        low_v = low_v.min(v);
        high_v = high_v.max(v);
    }
    let diagonal = low
        .iter()
        .zip(high)
        .fold(0.0_f64, |d, (lo, hi)| d.hypot(hi - lo));
    let span = if margin < 1.0 {
        (high_u - low_u).max(high_v - low_v)
    } else {
        diagonal
    };
    let pad = (span * margin).max(1.0);
    if ![low_u, low_v, high_u, high_v, pad]
        .iter()
        .all(|v| v.is_finite())
    {
        return Err(refused.to_owned());
    }
    let corners = [
        [low_u - pad, low_v - pad],
        [high_u + pad, low_v - pad],
        [high_u + pad, high_v + pad],
        [low_u - pad, high_v + pad],
    ];
    for (a, b) in corners.iter().zip(corners.iter().cycle().skip(1)).take(4) {
        let [u, v] = *a;
        let [end_u, end_v] = *b;
        entities.push(json!({"id":format!("outside-boundary-{}",entities.len()),"construction":false,"geometry":{"kind":"line","start":{"u":u,"v":v},"end":{"u":end_u,"v":end_v}}}));
    }
    if corners
        .iter()
        .flatten()
        .any(|v| !v.is_finite() || v.abs() >= 1e9)
    {
        return Err(refused.to_owned());
    }
    let (mut copy, mapped) =
        super::sketch::synthesized(id, "Outside cut region", frame, &entities)?;
    let selection =
        source.and_then(|row| super::profile::outside_selection(row, &entities, &mapped));
    if let Some(fields) = copy.as_object_mut() {
        if let Some(selection) = selection {
            fields.insert(OUTSIDE_PROFILES.to_owned(), selection);
        }
        fields.insert(
            OUTSIDE_BOUNDS.to_owned(),
            json!({
                "origin": origin, "x": x, "y": y,
                "entities": profile_entities, "margin": margin,
                "low": [low_u - pad, low_v - pad],
                "high": [high_u + pad, high_v + pad],
            }),
        );
    }
    Ok(copy)
}

/// Prefer a complete recorded polyhedral input; curved or missing caches use a
/// deliberately generous envelope and require an independent source-result proof.
fn outside_region(
    feature: &Value,
    sketch_id: &str,
    profiles: &Value,
    ctx: &mut Context,
) -> Result<(u64, bool), String> {
    if !matches!(
        profiles.get("type").and_then(Value::as_str),
        Some("all" | "curves")
    ) {
        return Err("an outside cut profile is not resolved; not supported yet".to_owned());
    }
    let points_in = |records: &Value| -> Option<Vec<[f64; 3]>> {
        let rows = records.get("points")?.as_array()?;
        if rows.is_empty() || rows.len() > 100_000 {
            return None;
        }
        rows.iter().map(|row| v3(row.get("position"))).collect()
    };
    if let Some(states) = ctx.states() {
        if let Some(id) = feature.get("id").and_then(Value::as_str) {
            let bodies = states.consumed_by(id);
            let mut points = Vec::new();
            let complete = !bodies.is_empty()
                && bodies.len() <= 256
                && bodies.iter().all(|body| {
                    let Some(records) = states
                        .records(&body.evaluation)
                        .and_then(|records| serde_json::to_value(records.as_ref()).ok())
                    else {
                        return false;
                    };
                    if super::checkpoint_centers(&records).is_none() {
                        return false;
                    }
                    let Some(part) = points_in(&records) else {
                        return false;
                    };
                    points.extend(part);
                    points.len() <= 100_000
                });
            if complete {
                let profile = json!({"kind":"sketch","value":sketch_id});
                let outline = super::profile::sweep_enclosure(Some(&profile), ctx)
                    .ok_or("an outside cut profile is not resolved; not supported yet")?;
                points.extend(outline);
                return enclose_outside(sketch_id, profiles, ctx, points, 0.01)
                    .map(|id| (id, false));
            }
        }
    }
    if let Ok(id) = legacy_outside_region(feature, sketch_id, profiles, ctx) {
        return Ok((id, false));
    }
    let mut points = points_in(ctx.geometry).unwrap_or_default();
    let mut length: f64 = 0.0;
    if ctx.arena("features").len() > 10_000 || ctx.sketches.len() > 10_000 {
        return Err("an outside cut has no bounded enclosure; not supported yet".to_owned());
    }
    for row in ctx.arena("features") {
        let op = super::operation(row);
        for side in ["side", "first", "second"] {
            if let Some(value) = number(
                op.get("extent")
                    .and_then(|v| v.get(side))
                    .and_then(|v| v.pointer("/termination/length")),
            ) {
                length = length.max(value.abs());
            }
        }
    }
    for id in ctx.sketches.keys() {
        if let Some(part) =
            super::profile::sweep_enclosure(Some(&json!({"kind":"sketch","value":id})), ctx)
        {
            points.extend(part);
        }
        if points.len() > 100_000 {
            return Err("an outside cut has no bounded enclosure; not supported yet".to_owned());
        }
    }
    if points.is_empty() {
        return Err("an outside cut has no bounds; not supported yet".to_owned());
    }
    // Stated sweep lengths contribute in every direction, independent of start mode.
    let original = points.clone();
    for point in original {
        points.push(point.map(|v| v - length));
        points.push(point.map(|v| v + length));
    }
    enclose_outside(sketch_id, profiles, ctx, points, 10.0).map(|id| (id, true))
}

#[cfg(test)]
mod outside_tests {
    use super::*;

    #[test]
    fn missing_bounds_and_unresolved_profiles_have_distinct_reasons() {
        let model = json!({"features":[], "points":[]});
        let mut ctx = Context::testing(&model);
        let feature = json!({"id":"cut", "ordinal":1});
        let missing =
            outside_region(&feature, "missing", &json!({"type":"all"}), &mut ctx).unwrap_err();
        assert!(missing.contains("no bounds"), "{missing}");
        let unresolved =
            outside_region(&feature, "missing", &json!({"type":"points"}), &mut ctx).unwrap_err();
        assert!(
            unresolved.contains("profile is not resolved"),
            "{unresolved}"
        );
    }
}

/// Rebuild only the auxiliary rectangle; preserve the selected profile and frame.
pub(crate) fn rebuild_outside(
    history: &mut super::History,
    at: usize,
    bodies: &[crate::verify::Placed],
) -> Result<(), String> {
    let refused = "the outside cut region could not be rebuilt";
    let cut = history.features.get(at).ok_or(refused)?;
    let bounds = cut.get(OUTSIDE_BOUNDS).ok_or(refused)?;
    let read = |key: &str| -> Result<[f64; 3], String> {
        serde_json::from_value(bounds.get(key).cloned().ok_or(refused)?)
            .map_err(|_| refused.to_owned())
    };
    let frame = (read("origin")?, read("x")?, read("y")?);
    let entities = serde_json::from_value(bounds.get("entities").cloned().ok_or(refused)?)
        .map_err(|_| refused.to_owned())?;
    let margin = bounds
        .get("margin")
        .and_then(Value::as_f64)
        .ok_or(refused)?;
    let sketch = cut.get("sketch").and_then(Value::as_u64).ok_or(refused)?;
    if bodies.is_empty() || bodies.len() > 10_000 {
        return Err(refused.to_owned());
    }
    let mut points = Vec::new();
    for body in bodies {
        let center = body.center.ok_or(refused)?;
        let lengths = body.lengths.ok_or(refused)?;
        for sx in [-0.5, 0.5] {
            for sy in [-0.5, 0.5] {
                for sz in [-0.5, 0.5] {
                    let mut point = center;
                    for ((value, length), sign) in point.iter_mut().zip(lengths).zip([sx, sy, sz]) {
                        *value += length * sign;
                    }
                    points.push(point);
                }
            }
        }
    }
    let mut copy = enclosed_sketch(sketch, frame, entities, points, margin, None)?;
    let bounds = copy
        .as_object_mut()
        .and_then(|fields| fields.remove(OUTSIDE_BOUNDS))
        .ok_or(refused)?;
    // Only the outline changes: the sketch keeps the unique name it was given in the history.
    let outline = copy
        .as_object_mut()
        .and_then(|fields| fields.remove("sketch"))
        .ok_or(refused)?;
    let target = history
        .features
        .iter_mut()
        .find(|feature| feature.get("id").and_then(Value::as_u64) == Some(sketch))
        .and_then(Value::as_object_mut)
        .ok_or(refused)?;
    target.insert("sketch".to_owned(), outline);
    let cut = history
        .features
        .get_mut(at)
        .and_then(Value::as_object_mut)
        .ok_or(refused)?;
    cut.insert(OUTSIDE_BOUNDS.to_owned(), bounds);
    Ok(())
}

#[cfg(test)]
mod measured_outside_tests {
    use super::*;

    #[test]
    fn rebuild_measured_rectangle_preserves_profile_and_limits() {
        let frame = ([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        let entities = vec![
            json!({"id":"island", "geometry":{"kind":"circle", "center":{"u":0.0,"v":0.0},"radius":1.0}}),
        ];
        let mut original = enclosed_sketch(
            1,
            frame,
            entities.clone(),
            vec![[-2.0; 3], [2.0; 3]],
            0.01,
            None,
        )
        .unwrap();
        original["name"] = json!("Outside cut region 2");
        let cut = json!({"id":2,"sketch":1, OUTSIDE_BOUNDS:original[OUTSIDE_BOUNDS]});
        let mut history = super::super::History {
            features: vec![original, cut],
            ..Default::default()
        };
        let body = crate::verify::Placed {
            kernel_faces: None,
            center: Some([10.0; 3]),
            lengths: Some([8.0; 3]),
            size: None,
            volume: None,
            faces: None,
        };
        assert_eq!(
            crate::verify::outside_contained(
                &history.features[1][OUTSIDE_BOUNDS],
                None,
                Some(&[body]),
                None
            ),
            Err(crate::verify::OUTSIDE_TOO_SMALL.to_owned())
        );
        let outline = history.features[0]["sketch"].clone();
        rebuild_outside(&mut history, 1, &[body]).unwrap();
        assert_eq!(history.features[0]["name"], "Outside cut region 2");
        assert_ne!(history.features[0]["sketch"], outline);
        assert!(crate::verify::outside_contained(
            &history.features[1][OUTSIDE_BOUNDS],
            None,
            Some(&[body]),
            None
        )
        .is_ok());
        assert_eq!(
            history.features[1][OUTSIDE_BOUNDS]["entities"],
            json!(entities)
        );
        let oversized = crate::verify::Placed {
            center: Some([1e10; 3]),
            ..body
        };
        let before = history.features.clone();
        assert!(rebuild_outside(&mut history, 1, &[oversized]).is_err());
        assert_eq!(history.features, before);
    }
}
