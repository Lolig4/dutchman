//! The model's geometry restated as STEP text, the form a SolidCraft Import keeps.

mod bounds;
mod split;
pub(crate) use split::split_sheet_edges;

use cadmpeg_ir::codec::write::target::TargetRequest;
use cadmpeg_ir::codec::write::EncodeInput;
use cadmpeg_registry::{build_encoder, Format};
use dutchman_core::{Error, Model, Report, Severity, Stage};
use std::io::{self, Write};

/// The STEP schema written: AP214, which SolidCraft writes and reads natively.
const SCHEMA: &str = "ap214";

/// The name cadmpeg's STEP writer gives a product it has no name for.
const PLACEHOLDER: &str = "'cadmpeg_model'";

/// cadmpeg's code for procedural surfaces its STEP writer had no form for.
const PROCEDURAL_NOT_WRITTEN: &str = "step/geometry.procedural-definition-not-written";

/// The largest STEP text SolidCraft's reader accepts.
pub(crate) const MAX_STEP_BYTES: usize = 512 << 20;

/// Holds a restatement up to the import limit. Past it the bytes are dropped and only
/// counted, so a refusal can state the size without keeping an oversized STEP in memory.
struct StepBuffer {
    bytes: Vec<u8>,
    limit: usize,
    len: usize,
}

impl StepBuffer {
    fn new(limit: usize) -> Self {
        Self {
            bytes: Vec::new(),
            limit,
            len: 0,
        }
    }

    fn exceeded(&self) -> bool {
        self.len > self.limit
    }
}

impl Write for StepBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.len = self.len.saturating_add(bytes.len());
        if self.exceeded() {
            self.bytes = Vec::new();
        } else {
            self.bytes.extend_from_slice(bytes);
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn step_too_large(model: &Model, bytes: usize, limit: usize) -> Error {
    if let [body] = model.ir.geometry.bodies.as_slice() {
        let id = body.id.to_string();
        return Error::Encode(format!(
            "body {} needs {bytes} bytes of STEP, over SolidCraft's {limit} byte import limit; simplify it in the source application and convert again",
            body.name.as_deref().unwrap_or(&id)
        ));
    }
    Error::Encode(
        "the design's STEP restatement is over SolidCraft's 512 MB import limit; convert parts separately with `dutchman convert FILE --part N` (use `dutchman diagnose FILE` to find part numbers), or export fewer components from the source application and convert again".to_owned(),
    )
}

/// Restates the model as STEP AP214 text, recording what the restatement drops.
///
/// cadmpeg is third-party code run on models decoded from hostile input, so a panic inside it
/// is caught and returned as [`Error::Encode`] instead of taking the process down.
pub(crate) fn restate(model: &Model, report: &mut Report) -> Result<String, Error> {
    guarded(model, report, MAX_STEP_BYTES, false)
}

/// [`restate`] for text that is stored with [`Container::add_imports`]: a design over the
/// import limit is restated whole when each of its bodies fits an import of its own.
///
/// [`Container::add_imports`]: crate::container::Container::add_imports
pub(crate) fn restate_for_imports(model: &Model, report: &mut Report) -> Result<String, Error> {
    guarded(model, report, MAX_STEP_BYTES, true)
}

fn guarded(model: &Model, report: &mut Report, limit: usize, split: bool) -> Result<String, Error> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        restate_with_limit(model, report, limit, split)
    }))
    .unwrap_or_else(|_| {
        Err(Error::Restate(
            "cadmpeg's STEP writer failed unexpectedly on this model".to_owned(),
        ))
    })
}

/// Whether the model has geometry a STEP restatement can carry, found by planning the
/// restatement without writing it; `Err` with what conversion would say otherwise.
pub(crate) fn restatable(model: &Model) -> Result<(), Error> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| plan(model).map(|_| ())))
        .unwrap_or_else(|_| {
            Err(Error::Restate(
                "cadmpeg's STEP writer failed unexpectedly on this model".to_owned(),
            ))
        })
}

/// cadmpeg's plan for restating the model as STEP, refused when it carries no geometry.
fn plan(model: &Model) -> Result<cadmpeg_ir::codec::write::ExportPlan, Error> {
    if crate::sketches_only(model) {
        let subject = if model
            .source_file
            .as_deref()
            .is_some_and(|name| name.ends_with(".onshape-bundle"))
        {
            "the Part Studio"
        } else {
            "the design"
        };
        return Err(Error::NoGeometry(format!(
            "{subject} has only sketches, no bodies"
        )));
    }
    geometry_plan(model)
}

/// Check geometry alone, without consulting sketch-only history classification.
pub(crate) fn geometry_restatable(model: &Model) -> Result<(), Error> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        geometry_plan(model).map(|_| ())
    }))
    .unwrap_or_else(|_| {
        Err(Error::Restate(
            "cadmpeg's STEP writer failed unexpectedly on this model".to_owned(),
        ))
    })
}

fn geometry_plan(model: &Model) -> Result<cadmpeg_ir::codec::write::ExportPlan, Error> {
    // With no bodies at all, cadmpeg plans an empty file rather than saying so. Without a face,
    // cadmpeg writes what is left (wire edges, points), none of it a solid or a surface.
    if model.ir.geometry.bodies.is_empty() || model.ir.geometry.faces.is_empty() {
        return Err(no_geometry());
    }
    let input = EncodeInput::new(&model.ir, model.fidelity.as_ref())
        .with_target(TargetRequest::Explicit(SCHEMA));
    let plan = build_encoder(Format::Step)
        .plan(input)
        .map_err(|err| Error::Restate(format!("cannot restate the model as STEP: {err}")))?;
    let losses = &plan.report().losses;
    if losses
        .iter()
        .any(|loss| loss.code.to_string() == "step/export.no-exportable-solids")
    {
        return Err(no_geometry());
    }
    // cadmpeg keeps what survives of a body whose faces cannot be bounded (its edges as wires,
    // its vertices as points) and says so once per face: when that is every face, nothing it
    // writes is a solid or a surface.
    let unbounded = losses
        .iter()
        .filter(|loss| loss.code.to_string() == "step/topology.face-no-writable-bounds")
        .count();
    if unbounded >= model.ir.geometry.faces.len() {
        return Err(no_geometry());
    }
    // Native SolidWorks regions can include cavity shells. cadmpeg writes a region of one outer
    // shell and closed void shells as one BREP_WITH_VOIDS, which SolidCraft imports as a single
    // solid with its cavities. When it cannot (a shell with no writable faces, or open shells
    // written as a surface model), the shells would import separately and lose the solid/void
    // relationship; refuse before writing a wrong shape.
    if is_solidworks_part(model)
        && has_multi_shell_solid_region(model)
        && losses
            .iter()
            .any(|loss| loses_void_relationship(&loss.code.to_string()))
    {
        return Err(Error::Restate(
            "SolidWorks solid regions with voids that STEP cannot write as closed shells are not supported yet: STEP fallback cannot preserve their solid/void relationship; export STEP from the source application and convert that instead".to_owned(),
        ));
    }
    Ok(plan)
}

fn is_solidworks_part(model: &Model) -> bool {
    model.source_file.as_deref().is_some_and(|path| {
        std::path::Path::new(path)
            .extension()
            .and_then(std::ffi::OsStr::to_str)
            .is_some_and(|ext| ext.eq_ignore_ascii_case("sldprt"))
    })
}

fn has_multi_shell_solid_region(model: &Model) -> bool {
    model.ir.geometry.regions.iter().any(|region| {
        region.stated_shells().count() > 1
            && model.ir.geometry.bodies.iter().any(|body| {
                body.id == region.body && body.kind == cadmpeg_ir::topology::BodyKind::Solid
            })
    })
}

/// The cadmpeg STEP losses after which a region's void shells no longer import as voids.
fn loses_void_relationship(code: &str) -> bool {
    matches!(
        code,
        "step/topology.region-omitted-void-shell"
            | "step/topology.region-no-writable-outer-shell"
            | "step/topology.region-solid-reduced-to-sheet"
    )
}

fn no_geometry() -> Error {
    Error::NoGeometry("the model has no solids or surfaces SolidCraft can import".to_owned())
}

fn restate_with_limit(
    model: &Model,
    report: &mut Report,
    limit: usize,
    split: bool,
) -> Result<String, Error> {
    let plan = plan(model)?;
    let endpoints_unstated = dutchman_core::ir_wire::to_value(&model.ir)
        .ok()
        .and_then(|wire| bounds::endpoints_unstated(&wire))
        .unwrap_or(0);
    if endpoints_unstated > 0 {
        report.push_at(
            Stage::Write,
            Severity::Info,
            "geometry",
            format!(
                "{} face bound(s) use an edge with no stated end vertices: their coedge order is kept as decoded, because endpoints are not evaluated from the edge's curve",
                endpoints_unstated
            ),
        );
    }
    report.extend_from_cadmpeg_export(&plan.report().losses);
    let reduced = plan
        .report()
        .losses
        .iter()
        .filter(|loss| loss.code.to_string() == "step/topology.region-solid-reduced-to-sheet")
        .count();
    if reduced > 0 {
        let what = if reduced == 1 {
            "solid region converted to an open sheet"
        } else {
            "solid regions converted to open sheets"
        };
        report.push_at(
            Stage::Write,
            Severity::Degraded,
            "geometry",
            format!("{reduced} {what}: solid shells are incomplete or open; check the source geometry and convert again"),
        );
    }
    if plan
        .report()
        .losses
        .iter()
        .any(|loss| loss.code.to_string() == PROCEDURAL_NOT_WRITTEN)
    {
        if let Some(detail) = unwritten_surfaces(model) {
            report.push(Severity::Degraded, "geometry", detail);
        }
    }

    // A design of several bodies can be stored as one import per body, so only a single
    // import is bounded while it is written.
    let splittable = split && model.ir.geometry.bodies.len() > 1;
    let mut output = StepBuffer::new(if splittable { usize::MAX } else { limit });
    plan.write_to(&mut output)
        .map_err(|err| Error::Restate(format!("cannot write STEP: {err}")))?;
    if output.exceeded() {
        return Err(step_too_large(model, output.len, limit));
    }
    let text = String::from_utf8(output.bytes)
        .map_err(|_| Error::Restate("cadmpeg wrote STEP that is not UTF-8".to_owned()))?;
    let (shells, edges) = open_closed_shells(&text);
    if shells > 0 {
        report.push_at(
            Stage::Write,
            Severity::Degraded,
            "geometry",
            format!(
                "{shells} closed shell(s) in the STEP restatement leave {edges} edge(s) bounding one face or more than two, so they import open or as separate bodies; check the source geometry and convert again"
            ),
        );
    }
    let text = name_unnamed_product(text, &model.name);
    if text.len() > limit {
        if !splittable {
            return Err(step_too_large(model, text.len(), limit));
        }
        // Refuse a body that is too large on its own before any further work is done.
        imports(model, &text, limit)?;
    }
    Ok(text)
}

/// The closed shells of written STEP text in which some edge is not used by exactly two
/// oriented edges of the shell's faces, and how many edges that is in all.
fn open_closed_shells(text: &str) -> (usize, usize) {
    use std::collections::HashMap;
    fn refs(args: &str) -> impl Iterator<Item = u64> + '_ {
        args.split('#').skip(1).filter_map(|part| {
            let end = part
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(part.len());
            part.get(..end)?.parse().ok()
        })
    }
    let mut rows: HashMap<u64, (&str, &str)> = HashMap::new();
    for line in text.lines() {
        let Some((id, rest)) = line.split_once('=') else {
            continue;
        };
        let (Some(id), Some((kind, args))) = (
            id.trim().strip_prefix('#').and_then(|id| id.parse().ok()),
            rest.trim_start().split_once('('),
        ) else {
            continue;
        };
        rows.insert(id, (kind.trim(), args));
    }
    let of_kind = |id: u64, kinds: &[&str]| {
        rows.get(&id)
            .filter(|(kind, _)| kinds.contains(kind))
            .map(|(_, args)| *args)
    };
    let (mut shells, mut edges) = (0, 0);
    for (kind, args) in rows.values() {
        if *kind != "CLOSED_SHELL" {
            continue;
        }
        let mut uses: HashMap<u64, usize> = HashMap::new();
        for face in refs(args) {
            let Some(face) = of_kind(face, &["ADVANCED_FACE"]) else {
                continue;
            };
            for bound in
                refs(face).filter_map(|id| of_kind(id, &["FACE_BOUND", "FACE_OUTER_BOUND"]))
            {
                for lp in refs(bound).filter_map(|id| of_kind(id, &["EDGE_LOOP"])) {
                    for oriented in refs(lp).filter_map(|id| of_kind(id, &["ORIENTED_EDGE"])) {
                        for edge in refs(oriented) {
                            *uses.entry(edge).or_default() += 1;
                        }
                    }
                }
            }
        }
        let bad = uses.values().filter(|&&n| n != 2).count();
        if bad > 0 {
            shells += 1;
            edges += bad;
        }
    }
    (shells, edges)
}

/// Split only oversized restatements, at whole-body boundaries. The original text is
/// retained verbatim on the common path, including STEP inputs supplied by the caller.
pub(crate) fn imports(model: &Model, text: &str, limit: usize) -> Result<Vec<String>, Error> {
    if text.len() <= limit {
        return Ok(vec![text.to_owned()]);
    }
    let mut parts = Vec::new();
    for body in &model.ir.geometry.bodies {
        let id = body.id.to_string();
        let part = dutchman_core::with_bodies(model, &[id.as_str()], model.name.clone())
            .map_err(Error::Restate)?;
        match guarded(&part, &mut Report::default(), limit, false) {
            Ok(text) => parts.push(text),
            Err(Error::NoGeometry(_)) => {}
            Err(err) => return Err(err),
        }
    }
    if parts.is_empty() {
        return Err(no_geometry());
    }
    Ok(parts)
}

/// What the procedural surfaces cadmpeg could not restate are, said plainly: a coil's helix
/// surface is left out of the STEP, so the solid it bounds opens with no volume.
fn unwritten_surfaces(model: &Model) -> Option<String> {
    let surfaces = serde_json::to_value(&model.ir.geometry.procedural_surfaces).ok()?;
    let surfaces = surfaces.as_array()?;
    let helices = surfaces
        .iter()
        .filter(|surface| {
            surface
                .get("definition")
                .and_then(|definition| definition.get("kind"))
                .and_then(serde_json::Value::as_str)
                == Some("helix")
        })
        .count();
    match helices {
        0 => None,
        1 => Some(
            "a helix surface (the swept face of a coil or thread) has no form cadmpeg writes \
             to STEP and is left out: the solid it bounds opens without it, with no volume"
                .to_owned(),
        ),
        n => Some(format!(
            "{n} helix surfaces (the swept faces of coils or threads) have no form cadmpeg \
             writes to STEP and are left out: the solids they bound open without them, with \
             no volume"
        )),
    }
}

/// Names the product cadmpeg left unnamed after the design, as SolidCraft does for files it
/// restates through cadmpeg. The name is reduced to plain STEP string characters.
fn name_unnamed_product(step: String, design: &str) -> String {
    let name: String = design
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
        .collect();
    if name.trim().is_empty() || !step.contains(PLACEHOLDER) {
        step
    } else {
        step.replace(PLACEHOLDER, &format!("'{name}'"))
    }
}

/// The product name of our single-part STEP restatement, used by SolidCraft
/// when an Import has no explicit body names. STEP escapes a quote by doubling it.
pub(crate) fn import_name(step: &str) -> Option<String> {
    let product = step.lines().find_map(|line| {
        let (_, definition) = line.split_once('=')?;
        definition.trim_start().strip_prefix("PRODUCT(")
    })?;
    let mut chars = product.trim_start().strip_prefix('\'')?.chars().peekable();
    let mut name = String::new();
    while let Some(c) = chars.next() {
        if c == '\'' {
            if chars.peek() == Some(&'\'') {
                chars.next();
            } else {
                return Some(name);
            }
        }
        name.push(c);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_imports_preserve_small_text_and_refuse_a_large_body() {
        let model = crate::testing::cube();
        let text = restate(&model, &mut Report::default()).unwrap();
        assert_eq!(
            imports(&model, &text, text.len()).unwrap(),
            vec![text.clone()]
        );
        let err = imports(&model, &text, 1).unwrap_err().to_string();
        assert!(err.contains("body "));
        assert!(err.contains("bytes of STEP"));
        assert!(err.contains("simplify"));
    }

    #[test]
    fn oversized_restatement_splits_at_body_boundaries() {
        let model = two_cubes();
        let text = restate(&model, &mut Report::default()).unwrap();
        let chunks = imports(&model, &text, text.len() - 1).unwrap();
        assert_eq!(chunks.len(), 2);
        assert!(chunks.iter().all(|chunk| chunk.len() < text.len()));
        assert!(chunks.iter().all(|chunk| import_name(chunk).is_some()));
    }

    #[test]
    fn oversized_design_of_several_bodies_is_restated_for_splitting() {
        let model = two_cubes();
        let text = restate(&model, &mut Report::default()).unwrap();
        let limit = text.len() - 1;
        assert_eq!(
            restate_with_limit(&model, &mut Report::default(), limit, true).unwrap(),
            text
        );
        // A caller that stores one import still refuses the whole design.
        let err = restate_with_limit(&model, &mut Report::default(), limit, false).unwrap_err();
        assert!(err.to_string().contains("dutchman convert FILE --part N"));
        // One body over the limit on its own cannot be split further.
        let err = restate_with_limit(&model, &mut Report::default(), 32, true).unwrap_err();
        assert!(matches!(err, Error::Encode(_)));
        assert!(err
            .to_string()
            .contains("simplify it in the source application"));
    }

    fn two_cubes() -> Model {
        fn renumber(value: &mut serde_json::Value) {
            match value {
                serde_json::Value::String(text) => {
                    if let Some((prefix, number)) = text.rsplit_once('#') {
                        if let Ok(number) = number.parse::<u64>() {
                            *text = format!("{prefix}#{}", number + 100000);
                        }
                    }
                }
                serde_json::Value::Array(values) => values.iter_mut().for_each(renumber),
                serde_json::Value::Object(values) => values.values_mut().for_each(renumber),
                _ => {}
            }
        }
        let mut model = crate::testing::cube();
        let mut wire = dutchman_core::ir_wire::to_value(&model.ir).unwrap();
        let mut second = wire["geometry"].clone();
        renumber(&mut second);
        for (key, values) in second.as_object().unwrap() {
            if let (Some(target), Some(extra)) =
                (wire["geometry"][key].as_array_mut(), values.as_array())
            {
                target.extend(extra.iter().cloned());
            }
        }
        model.ir = dutchman_core::ir_wire::from_str(&wire.to_string()).unwrap();
        model
    }

    #[test]
    fn bounded_step_buffer_counts_but_drops_an_oversized_payload() {
        let mut output = StepBuffer::new(4);
        output.write_all(b"STEP").unwrap();
        assert_eq!(output.bytes, b"STEP");
        assert!(!output.exceeded());
        output.write_all(b"!").unwrap();
        output.write_all(b"more").unwrap();
        assert!(output.exceeded());
        assert_eq!(output.len, 9);
        assert!(output.bytes.is_empty());
    }

    #[test]
    fn restatement_limit_preserves_bytes_and_refuses_one_large_body() {
        let mut model = crate::testing::cube();
        model.name = "Synthetic design with a longer product name".into();
        let mut bytes = Vec::new();
        plan(&model).unwrap().write_to(&mut bytes).unwrap();
        let raw_len = bytes.len();
        let expected = name_unnamed_product(String::from_utf8(bytes).unwrap(), &model.name);
        assert!(expected.len() > raw_len);
        for split in [false, true] {
            // Naming the product must not push an otherwise accepted stream over the limit.
            assert!(matches!(
                restate_with_limit(&model, &mut Report::default(), raw_len, split),
                Err(Error::Encode(_))
            ));
            let actual =
                restate_with_limit(&model, &mut Report::default(), expected.len(), split).unwrap();
            assert_eq!(actual, expected);
            let err = restate_with_limit(&model, &mut Report::default(), 32, split).unwrap_err();
            assert!(matches!(err, Error::Encode(_)));
            let message = err.to_string();
            assert!(message.contains(&format!("needs {raw_len} bytes of STEP")));
            assert!(message.contains("simplify it in the source application"));
        }
    }

    #[test]
    fn solidworks_multiple_shell_regions_are_refused_before_export() {
        let mut model = crate::testing::cube();
        model.source_file = Some("synthetic.SLDPRT".into());
        let mut wire = dutchman_core::ir_wire::to_value(&model.ir).unwrap();
        let shell = wire["geometry"]["regions"][0]["shells"][0].clone();
        let mut extra = wire["geometry"]["shells"][0].clone();
        extra["id"] = serde_json::json!("f3d:brep:shell#999999");
        extra["members"] = serde_json::json!([]);
        wire["geometry"]["shells"]
            .as_array_mut()
            .unwrap()
            .push(extra);
        wire["geometry"]["regions"][0]["shells"] =
            serde_json::json!([shell, "f3d:brep:shell#999999"]);
        model.ir = dutchman_core::ir_wire::from_str(&wire.to_string()).unwrap();
        let err = restate(&model, &mut Report::default()).unwrap_err();
        assert!(err.to_string().contains("solid/void relationship"));
        assert!(restatable(&model).is_err());
        model.ir.geometry.bodies[0].kind = cadmpeg_ir::topology::BodyKind::Sheet;
        assert!(geometry_restatable(&model).is_ok());
    }

    #[test]
    fn only_losses_that_break_a_void_refuse_a_multi_shell_region() {
        assert!(loses_void_relationship(
            "step/topology.region-omitted-void-shell"
        ));
        assert!(loses_void_relationship(
            "step/topology.region-solid-reduced-to-sheet"
        ));
        assert!(!loses_void_relationship(
            "step/topology.face-no-writable-bounds"
        ));
    }

    #[test]
    fn default_import_names_read_the_written_product_and_escaped_quotes() {
        assert_eq!(
            import_name("#1 = PRODUCT('Bracket','id','',());"),
            Some("Bracket".into())
        );
        assert_eq!(
            import_name("#1=PRODUCT('Ray''s bracket','id','',());"),
            Some("Ray's bracket".into())
        );
        assert_eq!(import_name("#1=PRODUCT('unfinished"), None);
        assert_eq!(import_name("#1=MANIFOLD_SOLID_BREP('',#2);"), None);
    }

    /// A tetrahedron's STEP faces: `drop` leaves the named face out of the closed shell.
    fn tetrahedron(drop: Option<usize>) -> String {
        let faces = [(10, 20), (11, 21), (12, 22), (13, 23)];
        let mut text = String::new();
        // Edges 1..=6; each face is a loop of three oriented edges.
        let loops = [[1, 2, 3], [1, 4, 5], [2, 5, 6], [3, 4, 6]];
        for (i, (face, lp)) in faces.iter().enumerate() {
            text += &format!("#{} = ADVANCED_FACE('',(#{}),#90,.T.);\n", face, lp + 100);
            text += &format!("#{} = FACE_OUTER_BOUND('',#{},.T.);\n", lp + 100, lp);
            let edges: Vec<String> = loops[i]
                .iter()
                .enumerate()
                .map(|(k, e)| {
                    text += &format!(
                        "#{} = ORIENTED_EDGE('',*,*,#{},.T.);\n",
                        lp * 10 + k as i32,
                        e
                    );
                    format!("#{}", lp * 10 + k as i32)
                })
                .collect();
            text += &format!("#{} = EDGE_LOOP('',({}));\n", lp, edges.join(","));
        }
        let listed: Vec<String> = faces
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != drop)
            .map(|(_, (face, _))| format!("#{face}"))
            .collect();
        text + &format!("#99 = CLOSED_SHELL('',({}));\n", listed.join(","))
    }

    #[test]
    fn a_closed_shell_missing_a_face_is_counted_by_its_unpaired_edges() {
        assert_eq!(open_closed_shells(&tetrahedron(None)), (0, 0));
        assert_eq!(open_closed_shells(&tetrahedron(Some(3))), (1, 3));
    }

    #[test]
    fn an_incomplete_shell_report_does_not_change_the_written_geometry() {
        let mut ir = cadmpeg_ir::examples::unit_cube().unwrap();
        // Leave the shell's face list alone: one referenced face is absent.
        // cadmpeg writes the surviving faces as an open sheet and reports the
        // reduction; diagnostics must preserve that output exactly.
        ir.geometry.faces.pop();
        let model = Model {
            ir,
            fidelity: None,
            name: "Synthetic incomplete cube".into(),
            source_file: None,
            source_step: None,
            configuration_geometry: Default::default(),
            merge_bodies: false,
            openscad: None,
            assembly: None,
        };
        let mut original = Vec::new();
        plan(&model).unwrap().write_to(&mut original).unwrap();
        let original = name_unnamed_product(String::from_utf8(original).unwrap(), &model.name);
        let mut report = Report::default();
        let written = restate(&model, &mut report).unwrap();
        assert_eq!(written, original);
        assert!(written.contains("SHELL_BASED_SURFACE_MODEL"));
        assert_eq!(open_closed_shells(&written), (0, 0));
        assert!(report.losses().iter().any(|loss| {
            loss.stage == Stage::Write
                && loss.severity == Severity::Degraded
                && loss.subject == "geometry"
                && loss
                    .detail
                    .starts_with("1 solid region converted to an open sheet")
        }));
        assert!(!report.losses().iter().any(|loss| loss
            .detail
            .contains("closed shell(s) in the STEP restatement")));
    }

    #[test]
    fn a_solid_reduced_to_a_sheet_gets_a_counted_degraded_loss() {
        let mut ir = cadmpeg_ir::examples::unit_cube().unwrap();
        let removed = ir.geometry.edges[0].curve().unwrap().clone();
        ir.geometry.edges[0].carrier = cadmpeg_ir::topology::EdgeCarrier::Free;
        ir.geometry.curves.retain(|curve| curve.id != removed);
        let model = Model {
            ir,
            fidelity: None,
            name: "Synthetic open cube".into(),
            source_file: None,
            source_step: None,
            configuration_geometry: Default::default(),
            merge_bodies: false,
            openscad: None,
            assembly: None,
        };
        let mut report = Report::default();
        let step = restate(&model, &mut report).unwrap();
        assert!(step.contains("SHELL_BASED_SURFACE_MODEL"));
        assert!(report
            .losses()
            .iter()
            .any(|loss| loss.severity == Severity::Degraded
                && loss.stage == Stage::Write
                && loss.subject == "geometry"
                && loss
                    .detail
                    .starts_with("1 solid region converted to an open sheet")));
        let mut sheet = model;
        sheet.ir.geometry.bodies[0].kind = cadmpeg_ir::topology::BodyKind::Sheet;
        let mut report = Report::default();
        restate(&sheet, &mut report).unwrap();
        assert!(!report
            .losses()
            .iter()
            .any(|loss| loss.detail.contains("solid region converted")));
    }

    #[test]
    fn names_the_placeholder_product_after_the_design() {
        let step =
            "FILE_NAME('cadmpeg_model');\n#1=PRODUCT('cadmpeg_model','cadmpeg_model','',(#2));";
        assert_eq!(
            name_unnamed_product(step.to_owned(), "Bracket v2"),
            "FILE_NAME('Bracket v2');\n#1=PRODUCT('Bracket v2','Bracket v2','',(#2));"
        );
    }

    #[test]
    fn keeps_the_placeholder_when_the_name_has_no_plain_characters() {
        let step = "PRODUCT('cadmpeg_model')";
        assert_eq!(name_unnamed_product(step.to_owned(), "'''"), step);
    }

    #[test]
    fn strips_quotes_from_the_design_name() {
        let step = "PRODUCT('cadmpeg_model')";
        assert_eq!(
            name_unnamed_product(step.to_owned(), "it's"),
            "PRODUCT('its')"
        );
    }
}
