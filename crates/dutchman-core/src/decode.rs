//! The one place Dutchman calls cadmpeg's decoders.

use std::io::Cursor;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;

use cadmpeg_core::decode::{
    DecodeArena, DecodeContext, DecodeDepth, DecodePolicy, ResourceLimits, View,
};
use cadmpeg_core::CodecError;
use cadmpeg_ir::codec::{Codec, DecodeFailure, DecodeOptions};
use cadmpeg_ir::report::Severity as CadmpegSeverity;
use cadmpeg_ir::validate::validate_neutral_for_decode;
use cadmpeg_registry::{
    forced_input, InputCatalog, ResolveSourceError, ResolvedSource, DETECTION_PREFIX_LEN,
};

use crate::{Error, Format, Model, Report, Severity, Stage, FILE_DID_NOT_CONVERT, MAX_INPUT_BYTES};

/// cadmpeg states no construction role in CADIR: a Solid Edge construction body arrives as a
/// `body.construction` note, "the body of node N is a construction body". The body's id key holds
/// the node in its low 32 bits. A note that names exactly one body hides it (kept, not dropped).
/// A note that names none or several keeps every body as it is, and one counted warning says a
/// construction surface may show as a body.
/// Returns the messages of the notes it acted on.
fn hide_solid_edge_construction(
    format: Format,
    ir: &mut cadmpeg_ir::CadIr,
    notes: &[cadmpeg_ir::report::loss::LossNote],
    report: &mut Report,
) -> Vec<String> {
    if !matches!(
        format,
        Format::SolidEdgePart | Format::SolidEdgeSheetMetal | Format::SolidEdgeAssembly
    ) {
        return Vec::new();
    }
    let mut acted = Vec::new();
    let mut hidden = 0usize;
    let mut unmatched = 0usize;
    for note in notes {
        if note.code.to_string().rsplit('/').next() != Some("body.construction") {
            continue;
        }
        let Some(node) = construction_node(&note.message) else {
            unmatched = unmatched.saturating_add(1);
            continue;
        };
        let named: Vec<usize> = ir
            .geometry
            .bodies
            .iter()
            .enumerate()
            .filter(|(_, body)| solid_edge_body_node(body.id.as_str()) == Some(node))
            .map(|(at, _)| at)
            .collect();
        let [at] = named.as_slice() else {
            unmatched = unmatched.saturating_add(1);
            continue;
        };
        if let Some(body) = ir.geometry.bodies.get_mut(*at) {
            if body.visible != Some(false) {
                body.visible = Some(false);
                hidden = hidden.saturating_add(1);
            }
            if !acted.contains(&note.message) {
                acted.push(note.message.clone());
            }
        }
    }
    if hidden > 0 {
        let (noun, verb) = if hidden == 1 {
            ("body", "it")
        } else {
            ("bodies", "them")
        };
        report.push(
            Severity::Info,
            "bodies",
            format!("{hidden} construction {noun} placed hidden: Solid Edge marks {verb} as construction geometry, not part of the design; show {verb} in SolidCraft to use {verb}"),
        );
    }
    if unmatched > 0 {
        let noun = if unmatched == 1 {
            "surface"
        } else {
            "surfaces"
        };
        report.push(
            Severity::Degraded,
            "bodies",
            format!("{unmatched} construction {noun} could not be told apart from design geometry; it may show as a body"),
        );
    }
    acted
}

/// N in "the body of node N is a construction body".
fn construction_node(message: &str) -> Option<u32> {
    let rest = message.strip_prefix("the body of node ")?;
    let (number, tail) = rest.split_once(' ')?;
    tail.starts_with("is a construction body")
        .then(|| number.parse().ok())
        .flatten()
}

/// The node a Solid Edge B-rep body id was made from: the low 32 bits of its key.
fn solid_edge_body_node(id: &str) -> Option<u32> {
    let key: u64 = id.strip_prefix("solidedge:brep:body#")?.parse().ok()?;
    u32::try_from(key & u64::from(u32::MAX)).ok()
}

/// Uses cadmpeg's bounded detector to distinguish Creo and NX part files.
pub(crate) fn detect_part(path: &Path) -> Option<Format> {
    use std::io::Read;
    catch_unwind(AssertUnwindSafe(|| {
        if !std::fs::metadata(path).ok()?.is_file() {
            return None;
        }
        let file = std::fs::File::open(path).ok()?;
        let mut prefix = Vec::new();
        file.take(DETECTION_PREFIX_LEN as u64)
            .read_to_end(&mut prefix)
            .ok()?;
        let arena = DecodeArena::new();
        let policy = policy();
        let (ctx, root) = DecodeContext::from_root_bytes(&prefix, &arena, &policy).ok()?;
        let catalog = InputCatalog::with_builtins();
        let found = match catalog.resolve_source(&ctx, root, None).ok()? {
            ResolvedSource::Native { codec, .. } => Format::from_codec_id(codec.id().as_str()),
            _ => None,
        };
        ctx.finish_session().ok()?;
        found.filter(|f| matches!(f, Format::CreoPart | Format::NxPart))
    }))
    .ok()
    .flatten()
}

/// cadmpeg's desktop ceilings. With the default strictness, which refuses nothing, a successful
/// decode keeps going past a loss and reports it, rather than refusing the whole file. The input
/// cap is Dutchman's own.
pub(crate) fn policy() -> DecodePolicy {
    DecodePolicy {
        limits: ResourceLimits {
            max_input_bytes: MAX_INPUT_BYTES,
            ..ResourceLimits::desktop()
        },
    }
}

/// Keep the upstream diagnostic as detail after the recovery advice.
fn incomplete_solid_edge_part(cause: &str) -> Error {
    Error::Decode(format!(
        "This Solid Edge file looks incomplete; save it again in Solid Edge and try converting the new copy. Details: {cause}"
    ))
}

/// Preserve cadmpeg's diagnostic, including any upstream terminology, after plain recovery advice.
fn incomplete_inventor_error(cause: String) -> Error {
    Error::Decode(format!(
        "This Inventor file looks incomplete. Open the original in Inventor, save it again, and retry. {cause}"
    ))
}

/// Translate container failures reported by cadmpeg without inspecting native bytes.
fn freecad_container_error(cause: &str) -> Error {
    let message = if cause.contains("Document.xml") {
        "Document.xml is missing or could not be read from this FreeCAD document"
    } else {
        "the FreeCAD ZIP container could not be read; a .FCStd file needs a readable ZIP container"
    };
    Error::Decode(format!(
        "{message}. Open the original in FreeCAD and save a new .FCStd copy, then convert that copy"
    ))
}

/// Recovery advice when detection cannot identify a readable input.
fn incomplete_input(format: Format, cause: impl std::fmt::Display) -> Error {
    let cause = cause.to_string();
    match format {
        Format::CatiaPart => return catia_incomplete_error(),
        Format::FreeCadDocument => return freecad_container_error(&cause),
        Format::InventorPart => return incomplete_inventor_error(cause),
        Format::SolidEdgePart => return incomplete_solid_edge_part(&cause),
        Format::AlibrePart | Format::SolidWorksPart | Format::Rhino | Format::Step => {
            return decode_failure(format, CodecError::Malformed(cause).into());
        }
        _ => {}
    }
    Error::Decode(format!(
        "This file may be incomplete or not a {} file. Re-export it from {} or re-copy it, then try again. Details: {cause}",
        format.name(),
        format.family()
    ))
}

/// Decodes `bytes`, the contents of the `format` file at `path`, into the neutral model.
///
/// cadmpeg is third-party code run on hostile input, so a panic inside it is caught and
/// returned as [`Error::Decode`] instead of taking the process down.
pub(crate) fn decode_with_progress(
    format: Format,
    path: &Path,
    bytes: &[u8],
    report: &mut Report,
    progress: Option<&crate::Progress<'_>>,
) -> Result<Model, Error> {
    let codec_id = format.codec_id().ok_or(Error::NotSupportedYet { format })?;
    let original = bytes;
    let recovered = recover_fusion_archive(format, bytes);
    let bytes = recovered
        .as_ref()
        .map_or(bytes, |found| found.bytes.as_slice());
    let result = catch_unwind(AssertUnwindSafe(|| {
        decode_unguarded(
            format,
            codec_id,
            path,
            bytes,
            DecodeDepth::Design,
            policy(),
            None,
            false,
            report,
            progress,
        )
    }))
    .unwrap_or_else(|_| {
        Err(Error::Decode(format!(
            "the {} decoder failed unexpectedly on this file",
            format.name()
        )))
    });
    let result = finish_recovered(recovered.as_ref(), result, report);
    let result = explain_cut_short(format, original, result);
    let result = explain_missing_geometry(format, bytes, result);
    dump_ir(&result);
    result
}

/// Development aid: with `DUTCHMAN_DUMP_IR=<file>` set, write the decoded model as CADIR wire
/// JSON, the form the writers read, so a mapping problem can be looked at directly.
fn dump_ir(result: &Result<Model, Error>) {
    let (Some(target), Ok(model)) = (std::env::var_os("DUTCHMAN_DUMP_IR"), result) else {
        return;
    };
    match crate::ir_wire::to_value(&model.ir)
        .map_err(|error| error.to_string())
        .and_then(|wire| serde_json::to_vec(&wire).map_err(|error| error.to_string()))
        .and_then(|bytes| std::fs::write(&target, bytes).map_err(|error| error.to_string()))
    {
        Ok(()) => eprintln!("dutchman: wrote the decoded model to {}", target.to_string_lossy()),
        Err(error) => eprintln!("dutchman: could not write the decoded model: {error}"),
    }
}

/// A whole Fusion archive that cadmpeg refuses as malformed because its geometry part is missing
/// says what the export holds and what it lacks, like one with no geometry at all.
fn explain_missing_geometry(
    format: Format,
    bytes: &[u8],
    result: Result<Model, Error>,
) -> Result<Model, Error> {
    match result {
        Err(Error::Decode(_)) if format == Format::FusionArchive => {
            match crate::fusion_archive::missing_geometry(bytes) {
                Some(why) => Err(Error::EmptyExport(format!(
                    "cannot read this design: {}. {why}",
                    no_geometry_message(format)
                ))),
                None => result,
            }
        }
        other => other,
    }
}

/// A Fusion archive cut off before any whole part could be kept says so, and to export it again,
/// in place of the generic container failure.
fn explain_cut_short(
    format: Format,
    original: &[u8],
    result: Result<Model, Error>,
) -> Result<Model, Error> {
    match result {
        Err(Error::Decode(_))
            if matches!(format, Format::FusionArchive | Format::FusionMultiDocument)
                && !original.is_empty()
                && crate::fusion_archive::cut_short(original) =>
        {
            Err(Error::EmptyExport(
                crate::fusion_archive::cut_short_message(),
            ))
        }
        other => other,
    }
}

/// A Fusion archive whose end is missing, rebuilt from the members that are whole.
fn recover_fusion_archive(
    format: Format,
    bytes: &[u8],
) -> Option<crate::fusion_archive::Recovered> {
    matches!(format, Format::FusionArchive | Format::FusionMultiDocument)
        .then(|| crate::fusion_archive::recover(bytes))
        .flatten()
}

/// Says in the report that a recovered archive is incomplete, and when nothing could be read from
/// what remains, in the error.
fn finish_recovered(
    recovered: Option<&crate::fusion_archive::Recovered>,
    result: Result<Model, Error>,
    report: &mut Report,
) -> Result<Model, Error> {
    let Some(recovered) = recovered else {
        return result;
    };
    let note = crate::fusion_archive::recovered_note(recovered);
    match result {
        Ok(model) => {
            report.push_at(Stage::Decode, Severity::Degraded, "incomplete-export", note);
            Ok(model)
        }
        Err(Error::EmptyExport(message)) => Err(Error::EmptyExport(format!(
            "{message} The file also ends early: its zip end record is missing, so only the {} {word_part} before that point could be read.",
            recovered.kept,
                word_part = if recovered.kept == 1 { "part" } else { "parts" }))),
        Err(error @ Error::Decode(_)) => Err(Error::EmptyExport(format!(
            "{error}. {}",
            incomplete_sentence(&note)
        ))),
        Err(other) => Err(other),
    }
}

/// The note, capitalized for the start of a sentence.
fn incomplete_sentence(note: &str) -> String {
    let mut chars = note.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect::<String>() + ".")
        .unwrap_or_default()
}

/// Planning needs design history; this depth includes geometry but skips process data.
pub(crate) fn planned(
    format: Format,
    path: &Path,
    bytes: &[u8],
    max_bytes: u64,
    max_features: usize,
    deadline: Option<crate::time::Instant>,
    report: &mut Report,
) -> PlannedRead {
    let Some(codec_id) = format.codec_id() else {
        return PlannedRead {
            model: Err(PlanningError::Decode(Error::NotSupportedYet { format })),
            features: 0,
        };
    };
    let mut policy = policy();
    policy.limits.max_input_bytes = policy.limits.max_input_bytes.min(max_bytes);
    policy.limits.max_decompressed_bytes_total =
        policy.limits.max_decompressed_bytes_total.min(max_bytes);
    policy.limits.max_decompressed_bytes_per_expand = policy
        .limits
        .max_decompressed_bytes_per_expand
        .min(max_bytes);
    policy.limits.max_retained_bytes = policy.limits.max_retained_bytes.min(max_bytes);
    let limits = PlanningLimits {
        max_features,
        deadline,
        features: std::cell::Cell::new(0),
        stop: std::cell::Cell::new(None),
    };
    let original = bytes;
    let recovered = recover_fusion_archive(format, bytes);
    let bytes = recovered
        .as_ref()
        .map_or(bytes, |found| found.bytes.as_slice());
    let result = catch_unwind(AssertUnwindSafe(|| {
        decode_unguarded(
            format,
            codec_id,
            path,
            bytes,
            DecodeDepth::Design,
            policy,
            Some(&limits),
            false,
            report,
            None,
        )
    }))
    .unwrap_or_else(|_| {
        Err(Error::Decode(
            "the decoder failed unexpectedly during planning".to_owned(),
        ))
    });
    let result = finish_recovered(recovered.as_ref(), result, report);
    let result = explain_cut_short(format, original, result);
    let model = match limits.stop.get() {
        Some(PlanningStop::Features) => Err(PlanningError::FeatureBudget),
        Some(PlanningStop::Time) => Err(PlanningError::TimeBudget),
        None => result.map_err(PlanningError::Decode),
    };
    PlannedRead {
        model,
        features: limits.features.get(),
    }
}

pub(crate) struct PlannedRead {
    pub(crate) model: Result<Model, PlanningError>,
    pub(crate) features: usize,
}

pub(crate) enum PlanningError {
    Decode(Error),
    FeatureBudget,
    TimeBudget,
}

#[derive(Clone, Copy)]
enum PlanningStop {
    Features,
    Time,
}

struct PlanningLimits {
    max_features: usize,
    deadline: Option<crate::time::Instant>,
    features: std::cell::Cell<usize>,
    stop: std::cell::Cell<Option<PlanningStop>>,
}

impl PlanningLimits {
    fn check_time(&self) -> Result<(), Error> {
        if self
            .deadline
            .is_some_and(|deadline| crate::time::Instant::now() >= deadline)
        {
            self.stop.set(Some(PlanningStop::Time));
            return Err(Error::Decode("planning time budget reached".to_owned()));
        }
        Ok(())
    }

    fn check_features(&self, features: usize) -> Result<(), Error> {
        self.features.set(features);
        self.check_time()?;
        if features > self.max_features {
            self.stop.set(Some(PlanningStop::Features));
            return Err(Error::Decode("planning feature budget reached".to_owned()));
        }
        Ok(())
    }
}

#[cfg(feature = "onshape")]
pub(crate) fn onshape_failure(error: CodecError) -> Error {
    let message = match &error {
        CodecError::ResourceLimit(resource) => format!("{error} during {}", resource.operation),
        _ => error.to_string(),
    };
    Error::Decode(message)
}

/// Decode a bundle's STEP member in its parent's resource session and panic guard.
#[cfg(feature = "onshape")]
pub(crate) fn onshape_step(
    ctx: &DecodeContext<'_>,
    path: &Path,
    bytes: &[u8],
    report: &mut Report,
    progress: Option<&crate::Progress<'_>>,
) -> Result<Model, Error> {
    if let Some(progress) = progress {
        progress.stage(Stage::Decode);
    }
    let catalog = InputCatalog::with_builtins();
    let forced = forced_input("step").map_err(|error| Error::Decode(error.to_string()))?;
    let root = View::over_retained(bytes);
    let ResolvedSource::Native { codec, .. } = catalog
        .resolve_source(ctx, root, forced)
        .map_err(|error| Error::Decode(error.to_string()))?
    else {
        return Err(Error::Decode(
            "Onshape STEP decoder is not available".into(),
        ));
    };
    let _depth = ctx
        .enter_nested("Onshape STEP member")
        .map_err(|error| Error::Decode(error.to_string()))?;
    let decoded = codec
        .decode_with_context(
            ctx,
            root,
            &cadmpeg_ir::report::strictness::Strictness::default(),
        )
        .map_err(|error| decode_failure(Format::Step, error))?;
    let (ir, decoded_report, fidelity) = decoded.into_parts();
    if !decoded_report.geometry_transferred() {
        return Err(Error::Decode(
            "no geometry could be read from the Onshape STEP member".into(),
        ));
    }
    report.extend_from_cadmpeg(&decoded_report.losses);
    Ok(Model {
        ir,
        fidelity: Some(fidelity),
        name: design_name(path),
        source_file: path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned()),
        assembly: None,
        source_step: None,
        configuration_geometry: Default::default(),
        merge_bodies: false,
        openscad: None,
    })
}

/// Whether `format` is one of the Solid Edge document kinds read through cadmpeg.
fn solid_edge(format: Format) -> bool {
    matches!(
        format,
        Format::SolidEdgePart | Format::SolidEdgeSheetMetal | Format::SolidEdgeAssembly
    )
}

/// Says in the report that a Solid Edge document's bodies arrive as geometry only, when cadmpeg
/// reads no feature history from it.
fn solid_edge_history_note(format: Format, ir: &cadmpeg_ir::CadIr, report: &mut Report) {
    if !solid_edge(format) || !ir.model.features.is_empty() || !ir.design.features.is_empty() {
        return;
    }
    let detail = if format == Format::SolidEdgeAssembly {
        "the bodies the assembly file holds are written as geometry; Solid Edge feature history and component placements are not read yet, so neither is written"
    } else {
        "the bodies are written as geometry; Solid Edge feature history is not read yet, so no history, sketches, or parameters are written"
    };
    report.push_at(Stage::Decode, Severity::Degraded, "feature history", detail);
}

/// Says in the report that an Alibre part's body arrives as geometry only, when cadmpeg's reader
/// produced no feature rows for it. A part with history rows reports what stopped per feature.
fn alibre_history_note(format: Format, ir: &cadmpeg_ir::CadIr, report: &mut Report) {
    if format != Format::AlibrePart
        || !ir.model.features.is_empty()
        || !ir.design.features.is_empty()
    {
        return;
    }
    report.push_coded(
        Severity::Degraded,
        "feature history",
        "alibre/history.not-supported",
        "the part's ACIS body is written as geometry; the file's feature history could not be read, so no history, sketches, or parameters are written. Edit the geometry in SolidCraft or keep the original Alibre file for history edits",
    );
}

/// What to say when cadmpeg read a file but found no body in it. Creo parts keep much of their
/// geometry in features cadmpeg does not resolve yet, so they point to a STEP export.
pub(crate) fn no_geometry_message(format: Format) -> String {
    let mut message = format!("no geometry could be read from this {} file", format.name());
    if format == Format::SolidWorksPart {
        message.push_str(
            ". This SolidWorks file looks incomplete or its geometry is not supported yet. Open the original in SolidWorks, save it again, and convert the saved copy. If it still cannot be read, export a STEP file and convert that instead",
        );
    }
    if format == Format::AlibrePart {
        message.push_str(
            "; no usable ACIS body was found. Export a STEP file from Alibre Design and convert that instead",
        );
    }
    if format == Format::CreoPart {
        message.push_str(
            "; Dutchman reads only the Creo features it can resolve to a solid. Export a STEP file from Creo and convert that instead",
        );
    }
    if format == Format::SolidEdgeAssembly {
        message.push_str(
            "; an assembly holds its parts in their own files and Dutchman does not read Solid Edge component placements yet. Convert the part files (.par, .psm) instead",
        );
    } else if solid_edge(format) {
        message.push_str(
            "; Dutchman reads the bodies a Solid Edge file stores, not its feature history, which is not supported yet",
        );
    }
    message
}

/// Full drawing decode uses the same detector, limits, validation and panic guard. A
/// geometry-only retry would discard the drawing graph, so its errors are returned directly.
pub(crate) fn drawings(
    format: Format,
    path: &Path,
    bytes: &[u8],
    report: &mut Report,
) -> Result<Model, Error> {
    let codec_id = format.codec_id().ok_or(Error::NotSupportedYet { format })?;
    catch_unwind(AssertUnwindSafe(|| {
        decode_unguarded(
            format,
            codec_id,
            path,
            bytes,
            DecodeDepth::Design,
            policy(),
            None,
            true,
            report,
            None,
        )
    }))
    .unwrap_or_else(|_| {
        Err(Error::Decode(
            "the drawing decoder failed unexpectedly on this file".into(),
        ))
    })
}

/// Recheck the existing neutral model after discarding only data the retry can remove.
fn with_fallback(
    ir: &mut cadmpeg_ir::CadIr,
    report: &mut Report,
    policy: &DecodePolicy,
    input_bytes: u64,
) -> Result<(), Error> {
    let why = match validate_decoded(ir, DecodeDepth::Design, policy, input_bytes, report) {
        Ok(()) => return Ok(()),
        Err(Error::Checks { message, facts }) if facts.retry => message,
        Err(Error::Checks { message, facts }) => return Err(Error::Checks {
            message: format!("{message}; a geometry-only retry was not needed: the failing checks do not involve history, sketches, or parameters"),
            facts,
        }),
        Err(error) => return Err(error),
    };
    match validate_decoded(ir, DecodeDepth::Geometry, policy, input_bytes, report) {
        Ok(()) => {
            report.push_coded_at(Stage::Project, Severity::Degraded, "history", crate::report::HISTORY_LEFT_OUT, format!(
                "the feature history, sketches, and parameters are left out and the geometry is written alone: {why}"
            ));
            Ok(())
        }
        Err(Error::Checks { message, facts }) => Err(Error::Checks {
            message: format!("{why}; checked as geometry alone, without its history, sketches, and parameters, it still fails them {}", message.strip_prefix(CHECKS).unwrap_or(&message)),
            facts,
        }),
        Err(error) => Err(error),
    }
}

/// How a failure of cadmpeg's checks begins.
const CHECKS: &str = "cadmpeg's model of it fails its checks ";

#[allow(clippy::too_many_arguments)]
fn decode_unguarded(
    format: Format,
    codec_id: &str,
    path: &Path,
    bytes: &[u8],
    depth: DecodeDepth,
    policy: DecodePolicy,
    planning: Option<&PlanningLimits>,
    drawings: bool,
    report: &mut Report,
    progress: Option<&crate::Progress<'_>>,
) -> Result<Model, Error> {
    if let Some(planning) = planning {
        planning.check_time()?;
    }
    if bytes.is_empty() {
        return Err(Error::Decode(
            "This file is empty (0 bytes). Re-export it from the original CAD program or re-copy it, then try again.".to_owned(),
        ));
    }
    if format == Format::OpenScad {
        return crate::openscad::read(path, bytes, report);
    }
    #[cfg(feature = "onshape")]
    if !drawings && format == Format::OnshapeBundle {
        let failure = |error| {
            if planning.is_some() && matches!(&error, CodecError::ResourceLimit(_)) {
                Error::MemoryBudget(format!("planning decoder resource limit reached: {error}"))
            } else {
                onshape_failure(error)
            }
        };
        let arena = DecodeArena::new();
        let (ctx, _) = DecodeContext::from_root_bytes(bytes, &arena, &policy).map_err(failure)?;
        let result = crate::onshape::read(&ctx, path, bytes, report, progress);
        ctx.finish_session().map_err(failure)?;
        let mut model = result?;
        if let Some(planning) = planning {
            planning.check_features(
                model
                    .ir
                    .model
                    .features
                    .len()
                    .max(model.ir.design.features.len()),
            )?;
        }
        with_fallback(&mut model.ir, report, &policy, bytes.len() as u64)?;
        if let Some(planning) = planning {
            planning.check_time()?;
        }
        return Ok(model);
    }
    let catalog = InputCatalog::with_builtins();
    let selection = Phase::new(
        progress.and_then(|p| p.members.clone()),
        "codec_selection",
        bytes.len() as u64,
    );
    let codec = select_codec(&catalog, &policy, format, codec_id, bytes)?;
    drop(selection);
    if let Some(planning) = planning {
        planning.check_time()?;
    }

    if let Some(progress) = progress {
        progress.stage(Stage::Decode);
    }
    let reading_name = path.file_name().map(|name| name.to_string_lossy());
    let reading = progress.map(|p| p.stage_step(crate::StepKind::Reading, reading_name.as_deref()));
    let options = DecodeOptions {
        depth,
        policy,
        strictness: cadmpeg_ir::report::strictness::Strictness::default(),
    };
    let decode = || codec.decode(&mut Cursor::new(bytes), &options);
    let members = progress.and_then(|p| p.members.clone()).map(|sink| {
        std::rc::Rc::new(Members {
            phase: std::cell::RefCell::new(Some(Phase::new(
                Some(sink.clone()),
                "container_prepare",
                bytes.len() as u64,
            ))),
            step: Default::default(),
            sink,
            bytes: bytes.len() as u64,
            started: Default::default(),
            compose: true,
        })
    });
    let parallel = format == Format::FusionMultiDocument
        && depth == DecodeDepth::Design
        && planning.is_none()
        && !drawings
        && parallel_archive_enabled();
    let decoded = match parallel
        .then(|| decode_archive_parallel(bytes, &options, None, members.as_ref()))
        .flatten()
    {
        Some(decoded) => decoded,
        None => match &members {
            Some(observer) => cadmpeg_codec_f3d::observe_f3z_members(observer.clone(), decode),
            None => decode(),
        },
    };
    // Also closes preparation on a refusal before the first member callback.
    drop(members);
    drop(reading);
    let decoded = decoded.map_err(|err| {
        if depth == DecodeDepth::Design
            && matches!(&err, DecodeFailure::Codec(CodecError::ResourceLimit(_)))
        {
            Error::MemoryBudget(format!("planning decoder resource limit reached: {err}"))
        } else {
            decode_failure(format, err)
        }
    })?;
    let (mut ir, decode_report, fidelity) = decoded.into_parts();
    if let Some(planning) = planning {
        planning.check_features(ir.model.features.len().max(ir.design.features.len()))?;
    }
    // Permissive STEP decoding can retain only support geometry and opaque
    // topology while still setting the transfer flag. Require usable topology
    // when cadmpeg reports that the exchange ends early.
    if format == Format::Step
        && ir.geometry.bodies.is_empty()
        && ir.geometry.faces.is_empty()
        && ir.geometry.edges.is_empty()
        && decode_report
            .losses
            .iter()
            .any(|note| note.code.to_string() == "step/parse.envelope-incomplete")
    {
        return Err(Error::Decode(
            "This STEP file looks incomplete; export it again from the source application and convert the new export".to_owned(),
        ));
    }

    if format == Format::FreeCadDocument {
        crate::freecad_losses::record(&ir, report);
    }

    // A design of decoded mesh bodies alone is read: writers that keep meshes (SolidCraft)
    // write them, the others refuse it with `mesh_only_refusal`.
    let meshes_only =
        !drawings && mesh_only_error(format, &ir, decode_report.geometry_transferred()).is_some();
    if let Some(error) =
        undecoded_mesh_only_error(format, &ir, &decode_report.losses).filter(|_| !drawings)
    {
        return Err(error);
    }
    if let Some(error) = undecoded_assembly_error(
        format,
        &ir,
        &decode_report.losses,
        decode_report.geometry_transferred(),
    )
    .filter(|_| !drawings)
    {
        return Err(error);
    }
    // Assemblies may carry only placements; their geometry lives in linked designs. A Solid Edge
    // assembly counts as one only when it lists occurrences (`has_assembly_content`).
    if !drawings
        && !meshes_only
        && !decode_report.geometry_transferred()
        && (!format.is_assembly() || format == Format::SolidEdgeAssembly)
        && !has_assembly_content(&ir, &decode_report.losses)
        && !has_sketch_content(&ir)
    {
        if format == Format::Step && step_holds_no_shapes(bytes) {
            return Err(Error::EmptyExport(EMPTY_STEP_MESSAGE.to_owned()));
        }
        if format == Format::Step {
            return Err(Error::Decode(NO_STEP_SHAPES_MESSAGE.to_owned()));
        }
        if format == Format::FusionArchive {
            if let Some(why) = crate::fusion_archive::missing_geometry(bytes) {
                return Err(Error::EmptyExport(format!(
                    "cannot read this design: {}. {why}",
                    no_geometry_message(format)
                )));
            }
        }
        if format == Format::FreeCadDocument {
            let details: Vec<_> = report
                .losses()
                .iter()
                .filter(|loss| {
                    loss.code
                        .as_deref()
                        .is_some_and(|code| code.starts_with("freecad/"))
                })
                .map(|loss| loss.detail.as_str())
                .collect();
            if !details.is_empty() {
                return Err(Error::Decode(format!(
                    "{}; {}",
                    no_geometry_message(format),
                    details.join("; ")
                )));
            }
        }
        return Err(Error::Decode(no_geometry_message(format)));
    }
    let retained = hide_solid_edge_construction(format, &mut ir, &decode_report.losses, report);
    report.extend_from_cadmpeg(decode_report.losses.iter().filter(|note| {
        note.code.to_string().rsplit('/').next() != Some("body.construction")
            || !retained.contains(&note.message)
    }));
    crate::cam_note::record(&ir, report);
    solid_edge_history_note(format, &ir, report);
    alibre_history_note(format, &ir, report);
    if format == Format::FreeCadDocument {
        crate::source_errors::record(&ir, report);
    }

    if let Some(progress) = progress {
        progress.stage(Stage::Project);
    }
    let _projecting = progress.map(|p| {
        p.step(
            crate::StepKind::Projecting,
            reading_name.as_deref(),
            None,
            None,
        )
    });
    let _validation = Phase::new(
        progress.and_then(|p| p.members.clone()),
        "model_validation",
        bytes.len() as u64,
    );
    let checked = if drawings {
        validate_decoded(&mut ir, depth, &policy, bytes.len() as u64, report)
    } else {
        with_fallback(&mut ir, report, &policy, bytes.len() as u64)
    };
    if let Some(planning) = planning {
        planning.check_time()?;
    }
    drop_removed_bodies(&mut ir, report);
    let configuration_geometry = if format == Format::SolidWorksPart {
        retain_configuration_geometry(&ir)
    } else {
        Default::default()
    };
    drop_inactive_configuration_bodies(&mut ir, report);
    crate::design_history::project(&mut ir, report);

    let model = Model {
        ir,
        fidelity: Some(fidelity),
        name: design_name(path),
        source_file: path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned()),
        assembly: None,
        source_step: (format == Format::Step)
            .then(|| String::from_utf8(bytes.to_vec()).ok())
            .flatten(),
        configuration_geometry,
        merge_bodies: false,
        openscad: None,
    };
    if let Some(sink) = progress.and_then(|p| p.members.as_ref()) {
        sink.model(&model);
    }
    checked?;
    Ok(model)
}

/// The refusal of a writer that cannot keep mesh bodies, for a design whose only bodies are
/// decoded meshes; `None` for any other design.
pub fn mesh_only_refusal(ir: &cadmpeg_ir::CadIr) -> Option<Error> {
    mesh_only_error(Format::FusionArchive, ir, false)
}

/// Count mesh bodies from decoded tessellations and typed mesh selections with known members.
/// An unresolved import or an undecoded-container loss alone does not establish how many mesh
/// bodies exist.
fn mesh_only_error(
    format: Format,
    ir: &cadmpeg_ir::CadIr,
    geometry_transferred: bool,
) -> Option<Error> {
    use cadmpeg_ir::features::mesh::MeshSelection;
    use cadmpeg_ir::FeatureOperation;
    use std::collections::BTreeSet;

    if !matches!(format, Format::FusionArchive | Format::FusionMultiDocument)
        || !ir.geometry.bodies.is_empty()
        || !ir.model.occurrences.is_empty()
    {
        return None;
    }
    let mut bodies = BTreeSet::new();
    let mut suppressed = BTreeSet::new();
    for feature in &ir.model.features {
        let FeatureOperation::MeshImport { tessellations } =
            feature.evaluation.definition().operation()
        else {
            continue;
        };
        if feature.suppressed == Some(true) {
            if let MeshSelection::Tessellations(ids) = tessellations {
                suppressed.extend(ids.iter().map(|id| id.as_str()));
            }
            continue;
        }
        match tessellations {
            MeshSelection::Tessellations(ids) => {
                for id in ids {
                    bodies.insert((None, id.as_str()));
                }
            }
            MeshSelection::Native {
                native,
                members: Some(members),
            } => {
                for member in members.as_slice() {
                    bodies.insert((Some(native.as_str()), member.as_str()));
                }
            }
            _ => return None,
        }
    }
    // Every Fusion tessellation is a decoded mesh body, also one without a mesh-import feature.
    for tessellation in &ir.model.tessellations {
        let id = tessellation.id.as_str();
        if !suppressed.contains(id) {
            bodies.insert((None, id));
        }
    }
    if bodies.is_empty() {
        return None;
    }
    let message = format!(
        "it has mesh bodies ({}), which Dutchman doesn't convert yet, and no solid bodies could be read. Convert the meshes to solids in Fusion, then save a new copy",
        bodies.len()
    );
    Some(if geometry_transferred {
        Error::NoGeometry(message)
    } else {
        Error::Decode(message)
    })
}

/// Advice for a decoded STEP file without writable geometry.
pub(crate) const NO_STEP_SHAPES_MESSAGE: &str = "No solids or surfaces were found in this STEP file. Export solid bodies or surfaces from the source CAD program, then convert the new STEP file";

/// What to tell the user when a STEP file's writer exported a design with nothing in it.
pub const EMPTY_STEP_MESSAGE: &str = "This STEP file contains no shapes: it has a product but no solids, surfaces, or curves, so the program that wrote it exported an empty design. Check the design has bodies, then export it again; mesh bodies are not written to STEP, so turn a design's meshes into solid bodies before exporting (in Fusion: Mesh > Modify > Convert Mesh), or export the mesh as STL and open that in SolidCraft directly.";

/// True when `bytes` is a STEP exchange text with a product and no geometric entity at all: no
/// solid, shell, face, surface, curve, edge, vertex or tessellation. Presentation styles
/// (`SURFACE_STYLE_USAGE`, `CURVE_STYLE`) and units (`SOLID_ANGLE_UNIT`) are not geometry. A
/// file that is not STEP text, or that has no product, is not judged empty.
fn step_holds_no_shapes(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes);
    if !text.trim_start().starts_with("ISO-10303-21") {
        return false;
    }
    let mut product = false;
    let mut in_string = false;
    let mut in_comment = false;
    let mut word = String::new();
    let mut previous = '\0';
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if in_comment {
            if previous == '*' && c == '/' {
                in_comment = false;
            }
            previous = c;
            continue;
        }
        if in_string {
            // A doubled quote inside a string is an escaped quote.
            if c == '\'' {
                if chars.peek() == Some(&'\'') {
                    chars.next();
                } else {
                    in_string = false;
                }
            }
            continue;
        }
        if c.is_ascii_alphanumeric() || c == '_' {
            word.push(c.to_ascii_uppercase());
            previous = c;
            continue;
        }
        if !word.is_empty() {
            let mut next = c;
            if c.is_whitespace() {
                while let Some(&n) = chars.peek() {
                    if !n.is_whitespace() {
                        break;
                    }
                    chars.next();
                }
                next = chars.peek().copied().unwrap_or(' ');
            }
            if next == '(' {
                if word == "PRODUCT" {
                    product = true;
                } else if is_geometric_entity(&word) {
                    return false;
                }
            }
            word.clear();
        }
        if c == '\'' {
            in_string = true;
        } else if previous == '/' && c == '*' {
            in_comment = true;
        }
        previous = c;
    }
    product
}

fn is_geometric_entity(name: &str) -> bool {
    if name.contains("STYLE") || name.contains("PRESENTATION") || name.ends_with("_UNIT") {
        return false;
    }
    matches!(
        name,
        "LINE" | "CIRCLE" | "ELLIPSE" | "PARABOLA" | "HYPERBOLA" | "POLYLINE" | "POINT_CLOUD"
    ) || [
        "BREP",
        "SHELL",
        "FACE",
        "SURFACE",
        "CURVE",
        "EDGE",
        "SOLID",
        "TESSELLATED",
        "VERTEX",
    ]
    .iter()
    .any(|part| name.contains(part))
}

/// cadmpeg's loss for a Fusion part whose stored mesh bodies, its only bodies, did not decode.
const MESH_ONLY_UNTRANSFERRED: (&str, &str) = ("f3d", "design.mesh-only-untransferred");

/// Name a Fusion design whose only bodies are meshes that cadmpeg could not read. The loss
/// carries no structured count, so the message names none.
fn undecoded_mesh_only_error(
    format: Format,
    ir: &cadmpeg_ir::CadIr,
    losses: &[cadmpeg_ir::report::loss::LossNote],
) -> Option<Error> {
    if !matches!(format, Format::FusionArchive | Format::FusionMultiDocument)
        || !ir.geometry.bodies.is_empty()
        || !ir.model.occurrences.is_empty()
    {
        return None;
    }
    let (namespace, code) = MESH_ONLY_UNTRANSFERRED;
    losses
        .iter()
        .any(|note| note.code.namespace() == namespace && note.code.local_code() == code)
        .then(|| {
            Error::Decode(
                "it holds only mesh bodies, which Dutchman doesn't convert yet, and none of them could be read. Convert the meshes to solids in Fusion, then save a new copy"
                    .to_owned(),
            )
        })
}

/// cadmpeg's loss for a record it could not decode.
const RECORD_UNDECODED: (&str, &str) = ("decode", "record.undecoded");

/// Name an assembly that ends with no placed component, no body and no feature although
/// cadmpeg reported a record it could not decode: its components were lost, and writing the
/// empty design would report success for nothing.
fn undecoded_assembly_error(
    format: Format,
    ir: &cadmpeg_ir::CadIr,
    losses: &[cadmpeg_ir::report::loss::LossNote],
    geometry_transferred: bool,
) -> Option<Error> {
    if !format.is_assembly()
        || geometry_transferred
        || !ir.geometry.bodies.is_empty()
        || !ir.model.occurrences.is_empty()
        || !ir.model.features.is_empty()
        || !ir.design.features.is_empty()
        || has_assembly_content(ir, losses)
    {
        return None;
    }
    let (namespace, code) = RECORD_UNDECODED;
    let note = losses
        .iter()
        .find(|note| note.code.namespace() == namespace && note.code.local_code() == code)?;
    let reason = note.message.trim().trim_end_matches('.');
    Some(Error::Decode(format!(
        "this assembly's components could not be read: {reason}. Dutchman does not write an empty assembly. Not supported yet; please report the file"
    )))
}

/// cadmpeg's loss for a Fusion design whose components live in other files.
const COMPONENTS_EXTERNAL: (&str, &str) = ("f3d", "assembly.components-external");

/// A history of sketches and datums is design content although it builds no body. A
/// history with a body-building feature and no geometry stays refused: its bodies were lost.
fn has_sketch_content(ir: &cadmpeg_ir::CadIr) -> bool {
    use cadmpeg_ir::design::feature::FeatureOperation as DesignOperation;
    use cadmpeg_ir::features::FeatureOperation;
    let model_sketches_only = ir.model.features.iter().all(|feature| {
        feature.suppressed == Some(true)
            || matches!(
                feature.evaluation.definition().operation(),
                FeatureOperation::Sketch { .. }
                    | FeatureOperation::TreeNode { .. }
                    | FeatureOperation::DatumPrincipalPlane { .. }
                    | FeatureOperation::DatumPlane { .. }
                    | FeatureOperation::DatumOffsetPlane { .. }
            )
    });
    let design_sketches_only = ir.design.features.iter().all(|feature| {
        matches!(
            feature.definition.operation,
            DesignOperation::Sketch(_)
                | DesignOperation::SpatialSketch(_)
                | DesignOperation::Spreadsheet(_)
                | DesignOperation::Datum(_)
        )
    });
    let has_entities = ir.model.sketches.iter().any(|sketch| {
        ir.model
            .sketch_entities
            .iter()
            .any(|entity| entity.sketch.as_str() == sketch.id.as_str())
    }) || ir.design.sketches.iter().any(|sketch| {
        ir.design
            .sketch_entities
            .iter()
            .any(|entity| entity.sketch.as_str() == sketch.id.as_str())
    });
    model_sketches_only && design_sketches_only && has_entities
}

/// A decoder can identify linked components even when their designs are unavailable.
fn has_assembly_content(
    ir: &cadmpeg_ir::CadIr,
    losses: &[cadmpeg_ir::report::loss::LossNote],
) -> bool {
    let (namespace, code) = COMPONENTS_EXTERNAL;
    let has_loss = |code: &str| {
        losses
            .iter()
            .any(|note| note.code.namespace() == namespace && note.code.local_code() == code)
    };
    // Missing local body ownership is a decoder gap, not an external-only assembly.
    has_loss(code)
        || (!ir.model.occurrences.is_empty() && !has_loss("assembly.local-occurrence-unplaced"))
}

/// Visit independent F3Z members through cadmpeg's bounded session API. Models are released
/// after the callback; the caller may retain the first matching member. This is local only.
pub fn repro_members(
    input: &Path,
    visit: &mut crate::repro::MemberVisitor<'_>,
) -> Result<(), Error> {
    catch_unwind(AssertUnwindSafe(|| {
        crate::check_input(input)?;
        let bytes = std::fs::read(input).map_err(|source| Error::Io {
            path: input.into(),
            source,
        })?;
        let arena = DecodeArena::new();
        let policy = policy();
        let (ctx, root) = DecodeContext::from_root_bytes(&bytes, &arena, &policy)
            .map_err(|e| Error::Decode(e.to_string()))?;
        let session = cadmpeg_codec_f3d::F3dCodec
            .open_archive(&ctx, root)
            .map_err(|e| Error::Decode(e.to_string()))?;
        let count = session.members().len();
        for (index, member) in session.members().iter().enumerate().take(256) {
            use cadmpeg_codec_f3d::F3zMemberKind;
            if !matches!(
                member.kind(),
                F3zMemberKind::Design | F3zMemberKind::PlacementOnly
            ) {
                continue;
            }
            let result = session
                .decode_member(member.id())
                .map_err(|e| Error::Decode(e.to_string()))?;
            let model = match result.decoded() {
                Some(Ok(decoded)) => {
                    let mut ir = decoded.ir.clone();
                    // Apply the same in-memory recovery as the original conversion. A
                    // failed check still leaves its model available to the local visitor.
                    let _ =
                        with_fallback(&mut ir, &mut Report::default(), &policy, member.byte_size());
                    Ok(Model {
                        ir,
                        fidelity: None,
                        name: member.id().into(),
                        source_file: Some(member.id().into()),
                        assembly: None,
                        source_step: None,
                        configuration_geometry: Default::default(),
                        merge_bodies: false,
                        openscad: None,
                    })
                }
                Some(Err(error)) => Err(Error::Decode(error.to_string())),
                None => continue,
            };
            if visit(index + 1, count, member.id(), model) {
                break;
            }
        }
        ctx.finish_session()
            .map_err(|e| Error::Decode(e.to_string()))?;
        Ok(())
    }))
    .unwrap_or_else(|_| {
        Err(Error::Decode(
            "the archive member decoder failed unexpectedly".into(),
        ))
    })
}

/// Whether to read a Fusion archive's designs in parallel. Off by default and not yet a
/// documented setting: parallel reading holds every design's result until they are put
/// together. Those results are capped (see [`archive_retained_budget`]). On synthetic
/// archives of 16 to 255 placed designs (`tests/archive_parallel.rs`), decoding the designs
/// is under a fifth of the read, so two workers save 3 to 14% of the wall time for 2 to 10%
/// more peak memory: not yet worth turning on.
fn parallel_archive_enabled() -> bool {
    std::env::var("DUTCHMAN_PARALLEL_ARCHIVE").as_deref() == Ok("1")
}

/// Stack for each archive design worker, matching the command line's decode thread.
const ARCHIVE_WORKER_STACK: usize = 64 << 20;

/// One design's working estimate times this covers its parsed records and output.
const ARCHIVE_MEMBER_PEAK_FACTOR: u64 = 16;

/// The least memory set aside for each archive design worker.
const ARCHIVE_MEMBER_PEAK_FLOOR: u64 = 512 << 20;

/// Workers for an archive's designs: none past the CPUs, the designs, or the memory one
/// design's peak leaves free. Automatic work stays at two workers at most, as for parts.
fn archive_workers(
    members: &[cadmpeg_codec_f3d::F3zMember],
    largest_estimate: Option<u64>,
    available: Option<u64>,
) -> usize {
    // An estimate that overflows is a design too large to share memory with another.
    let Some(largest) = largest_estimate else {
        return 1;
    };
    let designs = members
        .iter()
        .filter(|member| {
            matches!(
                member.kind(),
                cadmpeg_codec_f3d::F3zMemberKind::Design
                    | cadmpeg_codec_f3d::F3zMemberKind::PlacementOnly
            )
        })
        .count();
    crate::parallel::workers_with_memory(0, designs, archive_member_peak(largest), available)
}

/// Memory set aside for one design worker whose largest design has this working estimate.
fn archive_member_peak(largest_estimate: u64) -> u64 {
    largest_estimate
        .saturating_mul(ARCHIVE_MEMBER_PEAK_FACTOR)
        .max(ARCHIVE_MEMBER_PEAK_FLOOR)
}

/// A design result's retained estimate times this covers its in-memory form until
/// composition, which builds the combined model while the results are still held.
/// Measured on synthetic archives of 16 to 255 placed designs (`tests/archive_parallel.rs`),
/// each added byte of estimate took 3.2 to 3.5 resident bytes once held and 5.5 to 6.8 at
/// composition's peak; eight leaves a margin over the peak.
const ARCHIVE_RETAINED_FACTOR: u64 = 8;

/// Memory the held design results may take: what free memory leaves after the usual
/// margin and each worker's peak. `None` when free memory is unknown, so the serial read,
/// which holds no results, takes the archive.
fn archive_retained_budget(available: Option<u64>, workers: usize, peak: u64) -> Option<u64> {
    let workers = u64::try_from(workers).unwrap_or(u64::MAX);
    available.map(|bytes| {
        crate::parallel::shared_memory(bytes).saturating_sub(workers.saturating_mul(peak))
    })
}

/// Whether the serial read would decode every design: each one is reachable from the root
/// (listed first) through readable references. A parallel read decodes every design before
/// composing, so a design the root never uses would only cost time and memory there.
fn archive_designs_all_used(members: &[cadmpeg_codec_f3d::F3zMember]) -> bool {
    use cadmpeg_codec_f3d::F3zMemberKind;
    let mut used = std::collections::BTreeSet::new();
    let mut pending: Vec<&str> = members
        .first()
        .map(cadmpeg_codec_f3d::F3zMember::id)
        .into_iter()
        .collect();
    while let Some(id) = pending.pop() {
        if !used.insert(id) {
            continue;
        }
        let Some(member) = members.iter().find(|member| member.id() == id) else {
            continue;
        };
        if member.reference_error().is_some() {
            return false;
        }
        pending.extend(member.references().iter().map(String::as_str));
    }
    members.iter().all(|member| {
        !matches!(
            member.kind(),
            F3zMemberKind::Design | F3zMemberKind::PlacementOnly
        ) || used.contains(member.id())
    })
}

/// Explicit worker count and held-result budget for a parallel archive read, in place of
/// the automatic ones.
#[derive(Debug, Clone, Copy)]
struct ArchiveLimits {
    workers: usize,
    retained: u64,
}

/// A design a worker left for the serial read: it failed, or the held results would pass
/// the budget.
struct LeftForSerial;

/// Reads a Fusion archive's designs on several workers, then puts them together on this
/// thread in the archive's own order, giving the same result as cadmpeg's serial read.
/// `None` asks for the serial read: the bytes are not an archive session, one worker is
/// all that fits, free memory is unknown, the root does not use every design, the held
/// results would pass their budget, or a design's worker failed, panicked or could not
/// start (the serial read then decides whether that design matters to the result).
/// `limits` overrides the automatic worker count and budget.
fn decode_archive_parallel(
    bytes: &[u8],
    options: &DecodeOptions,
    limits: Option<ArchiveLimits>,
    members: Option<&std::rc::Rc<Members>>,
) -> Option<Result<cadmpeg_ir::codec::DecodeResult, DecodeFailure>> {
    use cadmpeg_codec_f3d::observe_f3z_members;
    use std::sync::atomic::{AtomicBool, Ordering};
    let available = crate::available_memory();
    // Without room for two workers at the smallest peak, skip opening the archive here:
    // the serial read would only open it again.
    if limits.is_none()
        && (available.is_none()
            || crate::parallel::workers_with_memory(0, 2, ARCHIVE_MEMBER_PEAK_FLOOR, available) < 2)
    {
        return None;
    }
    let arena = DecodeArena::new();
    let (ctx, root) = DecodeContext::read_root(
        &mut Cursor::new(bytes),
        &arena,
        &options.policy,
        options.depth,
    )
    .ok()?;
    let open = || cadmpeg_codec_f3d::F3dCodec.open_archive(&ctx, root);
    let session = match members {
        Some(observer) => observe_f3z_members(observer.clone(), open),
        None => open(),
    };
    let session = match session {
        Ok(session) => session,
        Err(CodecError::WrongFormat(_)) => return None,
        Err(error) => return Some(Err(error.into())),
    };
    let ArchiveLimits { workers, retained } = match limits {
        Some(limits) => ArchiveLimits {
            workers: limits.workers.max(1),
            ..limits
        },
        None => {
            if !archive_designs_all_used(session.members()) {
                return None;
            }
            let largest = session.largest_member_working_bytes_estimate();
            let workers = archive_workers(session.members(), largest, available);
            if workers < 2 {
                return None;
            }
            ArchiveLimits {
                workers,
                retained: archive_retained_budget(
                    available,
                    workers,
                    archive_member_peak(largest?),
                )?,
            }
        }
    };
    // Each result holds at least its design's own bytes: when even those pass the budget,
    // leave the archive to the serial read before decoding anything.
    let member_bytes = session
        .members()
        .iter()
        .fold(0_u64, |sum, member| sum.saturating_add(member.byte_size()));
    if member_bytes > retained {
        return None;
    }
    let ids: Vec<&str> = session
        .members()
        .iter()
        .map(cadmpeg_codec_f3d::F3zMember::id)
        .collect();
    if let Some(observer) = members {
        observer.phase.borrow_mut().take();
    }
    let sink = members.map(|observer| observer.sink.clone());
    let source_bytes = bytes.len() as u64;
    // The held results' running total. Once it passes the budget, every worker stops
    // taking designs and the serial read, which holds none, takes the archive.
    let held = std::sync::Mutex::new(0_u64);
    let over_budget = AtomicBool::new(false);
    let decoded = crate::parallel::prepare_ordered_on_stack(
        &ids,
        workers,
        Some(ARCHIVE_WORKER_STACK),
        |id| {
            if over_budget.load(Ordering::Relaxed) {
                return Err(LeftForSerial);
            }
            let decoded = decode_archive_member(&session, id, sink.as_ref(), source_bytes)
                .map_err(|_| LeftForSerial)?;
            let cost = decoded
                .retained_bytes_estimate()
                .ok()
                .map(|bytes| bytes.saturating_mul(ARCHIVE_RETAINED_FACTOR));
            let total = cost.and_then(|cost| {
                let mut total = held.lock().ok()?;
                *total = total.saturating_add(cost);
                Some(*total)
            });
            match total {
                Some(total) if total <= retained => Ok(decoded),
                _ => {
                    over_budget.store(true, Ordering::Relaxed);
                    Err(LeftForSerial)
                }
            }
        },
    );
    let decoded = decoded.into_iter().collect::<Option<Vec<_>>>()?;
    let strictness = cadmpeg_ir::report::strictness::Strictness::default();
    let compose = || session.compose(decoded, &strictness);
    Some(match members {
        Some(observer) => {
            *observer.phase.borrow_mut() = Some(Phase::new(
                Some(observer.sink.clone()),
                "container_compose",
                source_bytes,
            ));
            observe_f3z_members(observer.clone(), compose)
        }
        None => compose(),
    })
}

/// Decodes one archive design on a worker, reporting through that worker's own member
/// observer when progress is wanted.
fn decode_archive_member(
    session: &cadmpeg_codec_f3d::F3zSession<'_>,
    id: &str,
    sink: Option<&std::sync::Arc<dyn crate::MemberObserver>>,
    source_bytes: u64,
) -> Result<cadmpeg_codec_f3d::F3zDecodedMember, CodecError> {
    let decode = || session.decode_member(id);
    match sink {
        // The member observer is per thread, so each worker reports through its own.
        Some(sink) => cadmpeg_codec_f3d::observe_f3z_members(
            std::rc::Rc::new(Members {
                phase: Default::default(),
                step: Default::default(),
                bytes: source_bytes,
                sink: sink.clone(),
                started: Default::default(),
                compose: false,
            }),
            decode,
        ),
        None => decode(),
    }
}

/// Scoped phase records survive error returns and caught decoder panics.
struct Phase {
    sink: Option<std::sync::Arc<dyn crate::MemberObserver>>,
    name: &'static str,
    bytes: u64,
    started: crate::time::Instant,
}

impl Phase {
    fn new(
        sink: Option<std::sync::Arc<dyn crate::MemberObserver>>,
        name: &'static str,
        bytes: u64,
    ) -> Self {
        if let Some(sink) = &sink {
            sink.phase_event(name, crate::MemberEvent::Start, 0, bytes);
        }
        Self {
            sink,
            name,
            bytes,
            started: crate::time::Instant::now(),
        }
    }
}

impl Drop for Phase {
    fn drop(&mut self) {
        if let Some(sink) = &self.sink {
            sink.phase_event(
                self.name,
                crate::MemberEvent::Finish,
                u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX),
                self.bytes,
            );
        }
    }
}

struct Members {
    phase: std::cell::RefCell<Option<Phase>>,
    /// The preparation step running inside `container_prepare`.
    step: std::cell::RefCell<Option<Phase>>,
    bytes: u64,
    sink: std::sync::Arc<dyn crate::MemberObserver>,
    started: std::cell::RefCell<std::collections::BTreeMap<String, crate::time::Instant>>,
    /// Whether a finished member opens the composition phase. A parallel design worker
    /// leaves composition to the thread that puts the designs together.
    compose: bool,
}

impl cadmpeg_codec_f3d::F3zMemberObserver for Members {
    fn phase_started(&self, phase: cadmpeg_codec_f3d::F3zPhase) {
        let name = match phase {
            cadmpeg_codec_f3d::F3zPhase::Scan => "archive_scan",
            cadmpeg_codec_f3d::F3zPhase::Classify => "archive_classify",
            cadmpeg_codec_f3d::F3zPhase::SessionOpen => "archive_session_open",
        };
        *self.step.borrow_mut() = Some(Phase::new(Some(self.sink.clone()), name, self.bytes));
    }

    fn phase_finished(
        &self,
        _phase: cadmpeg_codec_f3d::F3zPhase,
        _outcome: Result<(), &CodecError>,
    ) {
        self.step.borrow_mut().take();
    }

    fn member_classified(
        &self,
        path: &str,
        elapsed: std::time::Duration,
        nested_scan: std::time::Duration,
        layers: std::time::Duration,
        metadata: std::time::Duration,
    ) {
        let ms =
            |duration: std::time::Duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX);
        self.sink
            .member_classified(path, ms(elapsed), ms(nested_scan), ms(layers), ms(metadata));
    }

    fn member_started(&self, path: &str) {
        // Test builds only: a named design that never finishes, for the stuck-design limit.
        #[cfg(debug_assertions)]
        if std::env::var_os("DUTCHMAN_TEST_STUCK_DESIGN").is_some_and(|stuck| stuck == path) {
            self.sink
                .member_event(path, crate::MemberEvent::Start, 0, None);
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
        }
        self.phase.borrow_mut().take();
        let mut started = self.started.borrow_mut();
        // The decoder also caps archive members; bound diagnostics independently.
        if started.len() < 100_000 {
            started.insert(path.to_owned(), crate::time::Instant::now());
        }
        self.sink
            .member_event(path, crate::MemberEvent::Start, 0, None);
    }

    fn member_finished(&self, path: &str, outcome: Result<(), &CodecError>) {
        let ms = self.started.borrow_mut().remove(path).map_or(0, |start| {
            u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
        });
        let (event, code) = match outcome {
            Ok(()) => (crate::MemberEvent::Finish, None),
            Err(error) => (crate::MemberEvent::Fail, Some(member_error_code(error))),
        };
        self.sink.member_event(path, event, ms, code);
        if self.compose {
            *self.phase.borrow_mut() = Some(Phase::new(
                Some(self.sink.clone()),
                "container_compose",
                self.bytes,
            ));
        }
    }
}

impl Drop for Members {
    /// A parallel design worker that panicked ends its design for the stuck-design clock; the
    /// serial read that follows decides what the panic means for the file.
    fn drop(&mut self) {
        if self.compose || !std::thread::panicking() {
            return;
        }
        for (path, start) in std::mem::take(self.started.get_mut()) {
            let ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
            self.sink
                .member_event(&path, crate::MemberEvent::Fail, ms, Some("other"));
        }
    }
}

fn member_error_code(error: &CodecError) -> &'static str {
    match error {
        CodecError::WrongFormat(_) => "wrong_format",
        CodecError::Malformed(_) => "malformed",
        CodecError::InvalidInput(_) => "invalid_input",
        CodecError::Truncated { .. } => "truncated",
        CodecError::ResourceLimit(_) => "resource_limit",
        CodecError::UnsupportedDialect { .. } => "unsupported_dialect",
        CodecError::UnsupportedTarget(_) => "unsupported_target",
        CodecError::NotImplemented(_) => "not_implemented",
        CodecError::Io(_) => "io",
        _ => "other",
    }
}

/// Keep only the arenas needed to restate geometry and its assembly structure.
/// Rebuilding the model also removes the private feature-regeneration parent graph.
/// Leaves out the bodies an active Remove feature deletes. Fusion keeps a removed body in its
/// B-rep and only stops showing it, and cadmpeg still lists it among the model's bodies, so it
/// would otherwise be converted as part of the design. Only a Remove whose bodies cadmpeg
/// resolves can say which bodies those are; any other is left as it is. A stored body
/// produced again later has the same identity but is no longer the deleted state.
fn drop_removed_bodies(ir: &mut cadmpeg_ir::CadIr, report: &mut Report) {
    use cadmpeg_ir::features::operation_settings::BodyRetentionMode;
    use cadmpeg_ir::features::selections::BodySelection;
    use cadmpeg_ir::FeatureOperation;
    let mut removed: Vec<(cadmpeg_ir::ids::BodyId, String)> = Vec::new();
    for feature in &ir.model.features {
        if feature.suppressed == Some(true) {
            continue;
        }
        let FeatureOperation::DeleteBody {
            bodies,
            mode: BodyRetentionMode::DeleteSelected,
        } = feature.evaluation.definition().operation()
        else {
            continue;
        };
        let ids: Vec<&cadmpeg_ir::ids::BodyId> = match bodies {
            BodySelection::Bodies(bodies) | BodySelection::Resolved { bodies, .. } => {
                bodies.iter().collect()
            }
            _ => continue,
        };
        let name = feature
            .name
            .clone()
            .unwrap_or_else(|| "a Remove feature".to_owned());
        for id in ids {
            if ir.geometry.bodies.iter().any(|body| &body.id == id)
                && !ir.model.features.iter().any(|producer| {
                    producer.suppressed != Some(true)
                        && producer.ordinal >= feature.ordinal
                        && producer.id != feature.id
                        && producer.evaluation.outputs().contains(id)
                })
                && !removed.iter().any(|(known, _)| known == id)
            {
                removed.push((id.clone(), name.clone()));
            }
        }
    }
    if removed.is_empty() {
        return;
    }
    let gone = |id: &cadmpeg_ir::ids::BodyId| removed.iter().any(|(known, _)| known == id);
    ir.geometry.bodies.retain(|body| !gone(&body.id));
    for definition in &mut ir.model.product_definitions {
        definition.bodies.retain(|id| !gone(id));
    }
    let mut by_feature: Vec<(&str, usize)> = Vec::new();
    for (_, name) in &removed {
        match by_feature
            .iter_mut()
            .find(|(known, _)| *known == name.as_str())
        {
            Some((_, count)) => *count += 1,
            None => by_feature.push((name.as_str(), 1)),
        }
    }
    for (name, count) in by_feature {
        let bodies = if count == 1 { "body" } else { "bodies" };
        report.push(
            Severity::Info,
            format!("feature \"{name}\""),
            format!("{count} {bodies} it removes left out of the converted design"),
        );
    }
}

/// Capture only memberships that CADIR resolves; unknown membership is never guessed.
pub(crate) fn retain_configuration_geometry(
    ir: &cadmpeg_ir::CadIr,
) -> std::collections::BTreeMap<String, std::sync::Arc<cadmpeg_ir::CadIr>> {
    let mut source = None;
    ir.model
        .configurations
        .iter()
        .filter_map(|configuration| {
            let name = configuration.name.as_ref()?;
            configuration.bodies.as_ref()?;
            if ir
                .model
                .configurations
                .iter()
                .filter(|other| other.name.as_ref() == Some(name))
                .count()
                != 1
            {
                return None;
            }
            Some((
                name.clone(),
                std::sync::Arc::clone(source.get_or_insert_with(|| {
                    let mut snapshot = ir.clone();
                    snapshot.model.tessellations = Vec::new();
                    snapshot.model.appearance_bindings.retain(|binding| {
                        !matches!(
                            binding.target.entity,
                            cadmpeg_ir::appearance::AppearanceTarget::Tessellation(_)
                                | cadmpeg_ir::appearance::AppearanceTarget::TriangleGroup { .. }
                        )
                    });
                    std::sync::Arc::new(snapshot)
                })),
            ))
        })
        .collect()
}

/// Leaves out bodies known only to inactive configurations. Only one active configuration
/// with resolved bodies can say which to keep; a body no configuration lists stays because
/// unknown membership does not mean absence from the saved configuration.
fn drop_inactive_configuration_bodies(ir: &mut cadmpeg_ir::CadIr, report: &mut Report) {
    use std::collections::BTreeSet;
    let mut active = ir
        .model
        .configurations
        .iter()
        .filter(|config| config.active);
    let Some(config) = active.next() else {
        return;
    };
    if active.next().is_some() {
        return;
    }
    let Some(bodies) = &config.bodies else {
        return;
    };
    let kept: BTreeSet<_> = bodies.iter().collect();
    let removed: BTreeSet<_> = ir
        .model
        .configurations
        .iter()
        .filter(|config| !config.active)
        .filter_map(|config| config.bodies.as_ref())
        .flat_map(|bodies| bodies.iter())
        .filter(|id| !kept.contains(id))
        .cloned()
        .collect();
    let name = config.name.as_deref().unwrap_or("unnamed").to_owned();
    let before = ir.geometry.bodies.len();
    ir.geometry
        .bodies
        .retain(|body| !removed.contains(&body.id));
    for definition in &mut ir.model.product_definitions {
        definition.bodies.retain(|id| !removed.contains(id));
    }
    let count = before - ir.geometry.bodies.len();
    if count != 0 {
        let bodies = if count == 1 { "body" } else { "bodies" };
        report.push_coded(
            Severity::Info,
            "configurations",
            "dutchman/configuration.inactive-bodies-left-out",
            format!(
                "{count} {bodies} of other configurations left out; converted the saved configuration \"{name}\""
            ),
        );
    }
}

pub(crate) fn geometry_only(ir: &mut cadmpeg_ir::CadIr) {
    ir.design = Default::default();
    let mut source = std::mem::take(&mut ir.model);
    macro_rules! keep {
        ($($arena:ident),+ $(,)?) => {
            $(ir.model.$arena = std::mem::take(&mut source.$arena);)+
        };
    }
    keep!(
        assets,
        product_definitions,
        occurrences,
        assembly_joints,
        tessellations,
        appearances,
        appearance_bindings,
        attributes,
    );
    for joint in &mut ir.model.assembly_joints {
        joint.driving_parameter = None;
    }
    // The sketches are gone, so what a definition owned must not name them.
    for definition in &mut ir.model.product_definitions {
        definition.sketches.clear();
    }
}

/// Leave out failing stored states until cadmpeg can mark a derived history-body
/// tolerance through the CADIR annotation-key extension in cadmpeg/cadmpeg#2454;
/// remove this rule once history nests carry those derived vertex tolerances.
fn omit_inconsistent_history_states(
    ir: &mut cadmpeg_ir::CadIr,
    findings: &mut Vec<cadmpeg_ir::report::check::Finding>,
    report: &mut Report,
) {
    use cadmpeg_ir::report::check::Check;
    use std::collections::BTreeSet;

    let errors: Vec<_> = findings
        .iter()
        .filter(|f| f.severity >= CadmpegSeverity::Error)
        .collect();
    if errors.is_empty() {
        return;
    }
    let mut bodies = BTreeSet::new();
    for finding in errors {
        let body = finding.related.first().and_then(|id| {
            ir.model
                .history_bodies
                .iter()
                .find(|body| body.id.as_str() == id)
        });
        let Some(body) = body.filter(|_| finding.check == Check::GeometricConsistency) else {
            return;
        };
        bodies.insert(body.id.as_str().to_owned());
    }
    let steps: BTreeSet<_> = ir
        .model
        .history_bodies
        .iter()
        .filter(|body| bodies.contains(body.id.as_str()))
        .filter_map(|body| body.produced_by.as_ref().or(body.consumed_by.as_ref()))
        .map(|id| id.as_str().to_owned())
        .collect();
    for step in &steps {
        report.push_at(Stage::Project, Severity::Degraded, step.clone(), format!(
            "{} history steps' stored states left out: this step's stored states were left out because their edges don't meet their vertices within cadmpeg's tolerance; history checks that need them are skipped", steps.len()
        ));
    }
    ir.model
        .history_bodies
        .retain(|body| !bodies.contains(body.id.as_str()));
    findings.retain(|finding| {
        !(finding.severity >= CadmpegSeverity::Error
            && finding.check == Check::GeometricConsistency
            && finding
                .related
                .first()
                .is_some_and(|id| bodies.contains(id)))
    });
}

pub(crate) fn validate_decoded(
    ir: &mut cadmpeg_ir::CadIr,
    depth: DecodeDepth,
    policy: &DecodePolicy,
    input_bytes: u64,
    report: &mut Report,
) -> Result<(), Error> {
    validate_decoded_with(ir, depth, policy, input_bytes, report, true)
}

/// The same checks without leaving out bodies that fail them: the model as it is passes or
/// fails (the repro kit narrows a failure down instead).
pub(crate) fn validate_decoded_whole(
    ir: &mut cadmpeg_ir::CadIr,
    depth: DecodeDepth,
    policy: &DecodePolicy,
    input_bytes: u64,
    report: &mut Report,
) -> Result<(), Error> {
    validate_decoded_with(ir, depth, policy, input_bytes, report, false)
}

fn validate_decoded_with(
    ir: &mut cadmpeg_ir::CadIr,
    depth: DecodeDepth,
    policy: &DecodePolicy,
    input_bytes: u64,
    report: &mut Report,
    recover: bool,
) -> Result<(), Error> {
    if depth == DecodeDepth::Geometry {
        geometry_only(ir);
    }

    // Check the model the way cadmpeg's own conversion does before anything is built on it.
    let arena = DecodeArena::new();
    let decode_error = |err: &dyn std::fmt::Display| Error::Decode(err.to_string());
    let ctx = DecodeContext::for_loaded_input(&arena, policy, input_bytes)
        .map_err(|err| decode_error(&err))?;
    let mut validation =
        validate_neutral_for_decode(&ctx, ir, Vec::new()).map_err(|err| decode_error(&err))?;
    ctx.finish_session().map_err(|err| decode_error(&err))?;
    omit_inconsistent_history_states(ir, &mut validation.findings, report);
    if recover
        && !validation.is_ok()
        && (depth == DecodeDepth::Geometry || !check_facts(ir, &validation.findings).retry)
    {
        if let Some((candidate, losses)) =
            recover_checked_bodies(ir, &validation.findings, policy, input_bytes)
        {
            *ir = candidate;
            for (body, checks) in losses {
                report.saw(&body);
                report.push_coded_at(
                    Stage::Project,
                    Severity::Dropped,
                    format!("body {body}"),
                    "body.check-failed",
                    format!("left out: {checks} failed; not supported yet"),
                );
            }
            return validate_decoded(ir, depth, policy, input_bytes, report);
        }
    }
    if !validation.is_ok() {
        let first = validation
            .findings
            .iter()
            .find(|finding| finding.severity >= CadmpegSeverity::Error)
            .map(|finding| format!(": {}", finding.message))
            .unwrap_or_default();
        return Err(Error::Checks {
            message: format!("{CHECKS}({} errors){first}", validation.error_count()),
            facts: check_facts(ir, &validation.findings),
        });
    }
    for finding in &validation.findings {
        report.push_at(
            Stage::Project,
            finding.severity.into(),
            "validation",
            finding.message.clone(),
        );
    }

    Ok(())
}

/// Bounded ownership map shared by failed-check and STEP void recovery.
pub fn body_owners(
    ir: &cadmpeg_ir::CadIr,
) -> Option<std::collections::BTreeMap<String, std::collections::BTreeSet<String>>> {
    use serde_json::Value;
    use std::collections::{BTreeMap, BTreeSet};
    fn strings(value: &Value, out: &mut BTreeSet<String>, budget: &mut usize) -> Option<()> {
        let mut pending = vec![value];
        while let Some(value) = pending.pop() {
            *budget = budget.checked_sub(1)?;
            match value {
                Value::String(text) => {
                    out.insert(text.clone());
                }
                Value::Array(values) => pending.extend(values),
                Value::Object(values) => pending.extend(
                    values
                        .iter()
                        .filter(|(key, _)| key.as_str() != "id")
                        .map(|(_, value)| value),
                ),
                _ => {}
            }
        }
        Some(())
    }

    if ir.geometry.bodies.len() > 256 {
        return None;
    }
    let geometry = serde_json::to_value(&ir.geometry).ok()?;
    let mut edges = BTreeMap::new();
    let mut scan_budget = 1_000_000usize;
    for rows in geometry.as_object()?.values() {
        for row in rows.as_array()? {
            let id = row.get("id")?.as_str()?;
            let mut refs = BTreeSet::new();
            strings(row, &mut refs, &mut scan_budget)?;
            // Duplicate identities cannot be attributed safely.
            if edges.insert(id.to_owned(), refs).is_some() {
                return None;
            }
        }
    }
    // Topology refers upwards (face to shell, shell to region, region to body), so a record
    // belongs to the bodies its references reach. Carriers (surfaces, curves, edges, vertices,
    // points) reach no body; they belong to the bodies of the records that use them.
    let mut owners: BTreeMap<String, BTreeSet<String>> = ir
        .geometry
        .bodies
        .iter()
        .map(|body| (body.id.to_string(), BTreeSet::from([body.id.to_string()])))
        .collect();
    let mut budget = 20_000_000usize;
    let mut spread = |owners: &mut BTreeMap<String, BTreeSet<String>>,
                      reached: Option<&BTreeSet<String>>|
     -> Option<bool> {
        let mut changed = false;
        for (id, refs) in &edges {
            for target in refs.iter().filter(|target| edges.contains_key(*target)) {
                budget = budget.checked_sub(1)?;
                let (from, to) = match reached {
                    // Downwards: only into records that reach no body themselves.
                    Some(reached) if reached.contains(target) => continue,
                    Some(_) => (id, target),
                    None => (target, id),
                };
                let Some(bodies) = owners.get(from).cloned() else {
                    continue;
                };
                let entry = owners.entry(to.clone()).or_default();
                let before = entry.len();
                entry.extend(bodies);
                changed |= entry.len() != before;
            }
        }
        Some(changed)
    };
    let mut rounds = 0usize;
    while spread(&mut owners, None)? {
        rounds += 1;
        if rounds > 64 {
            return None;
        }
    }
    let reached: BTreeSet<String> = owners.keys().cloned().collect();
    while spread(&mut owners, Some(&reached))? {
        rounds += 1;
        if rounds > 128 {
            return None;
        }
    }
    Some(owners)
}

/// Remove exclusively omitted geometry and memberships before consumers inspect the model.
pub fn omit_bodies(
    ir: &mut cadmpeg_ir::CadIr,
    owners: &std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
    failed: &std::collections::BTreeSet<String>,
) {
    let keep = |id: &str| {
        owners
            .get(id)
            .is_none_or(|bodies| bodies.iter().any(|body| !failed.contains(body)))
    };
    crate::ir_retain::retain_geometry(&mut ir.geometry, &keep);
    for definition in &mut ir.model.product_definitions {
        definition
            .bodies
            .retain(|body| !failed.contains(body.as_str()));
    }
    for configuration in &mut ir.model.configurations {
        if let Some(bodies) = &mut configuration.bodies {
            bodies.retain(|body| !failed.contains(body.as_str()));
        }
    }
    ir.model
        .appearance_bindings
        .retain(|binding| match &binding.target.entity {
            cadmpeg_ir::appearance::AppearanceTarget::Body(id) => keep(id.as_str()),
            cadmpeg_ir::appearance::AppearanceTarget::Face(id) => keep(id.as_str()),
            cadmpeg_ir::appearance::AppearanceTarget::Edge(id) => keep(id.as_str()),
            _ => true,
        });
}

/// Try only attributed failures, then check the entire retained document again.
/// Bounds keep recovery work finite even for a document with many shared carriers.
fn recover_checked_bodies(
    ir: &cadmpeg_ir::CadIr,
    findings: &[cadmpeg_ir::report::check::Finding],
    policy: &DecodePolicy,
    input_bytes: u64,
) -> Option<(cadmpeg_ir::CadIr, Vec<(String, String)>)> {
    use std::collections::{BTreeMap, BTreeSet};

    if ir.geometry.bodies.len() < 2 {
        return None;
    }
    let owners = body_owners(ir)?;
    let mut failed: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for finding in findings
        .iter()
        .filter(|f| f.severity >= CadmpegSeverity::Error)
    {
        let bodies = owners.get(finding.entity.as_ref()?)?;
        for body in bodies {
            failed
                .entry(body.clone())
                .or_default()
                .insert(finding.check.to_string());
        }
    }
    if failed.is_empty() || failed.len() == ir.geometry.bodies.len() {
        return None;
    }
    let mut candidate = ir.clone();
    omit_bodies(&mut candidate, &owners, &failed.keys().cloned().collect());
    let arena = DecodeArena::new();
    let ctx = DecodeContext::for_loaded_input(&arena, policy, input_bytes).ok()?;
    let validation = validate_neutral_for_decode(&ctx, &candidate, Vec::new()).ok()?;
    ctx.finish_session().ok()?;
    if !validation.is_ok() {
        return None;
    }
    let losses = ir
        .geometry
        .bodies
        .iter()
        .filter_map(|body| {
            let checks = failed.get(body.id.as_str())?;
            let name = body.name.clone().unwrap_or_else(|| body.id.to_string());
            let part = ir
                .model
                .product_definitions
                .iter()
                .find(|definition| definition.bodies.contains(&body.id))
                // Name the part only by the name people see; an internal id helps no one.
                .and_then(|definition| {
                    definition
                        .label
                        .as_deref()
                        .or(definition.source_name.as_deref())
                        .filter(|name| !name.is_empty())
                        .map(str::to_owned)
                });
            Some((
                part.map_or(name.clone(), |part| format!("{name} in part {part}")),
                checks.iter().cloned().collect::<Vec<_>>().join(", "),
            ))
        })
        .collect();
    Some((candidate, losses))
}

/// Classify structured findings while the private model is still available.
pub(crate) fn check_facts(
    ir: &cadmpeg_ir::CadIr,
    findings: &[cadmpeg_ir::report::check::Finding],
) -> crate::CheckFacts {
    use cadmpeg_ir::geometry::pcurve::PcurveGeometry;
    use cadmpeg_ir::geometry::{CurveGeometry, SolvedCurveGeometry};
    use cadmpeg_ir::report::check::Check;
    use std::collections::{BTreeMap, BTreeSet};
    let mut design = BTreeSet::new();
    macro_rules! design_ids {
        ($($arena:ident),+ $(,)?) => { $(
            design.extend(ir.model.$arena.iter().map(|entity| entity.id.as_str()));
        )+ };
    }
    design_ids!(
        features,
        feature_input_topologies,
        feature_result_topologies,
        configurations,
        parameters,
        sketches,
        sketch_constraints,
        spatial_sketches,
        spatial_sketch_constraints,
        spreadsheets
    );
    design.extend(
        ir.model
            .sketch_entities
            .iter()
            .map(|entity| entity.id().as_str()),
    );
    design.extend(
        ir.model
            .spatial_sketch_entities
            .iter()
            .map(|entity| entity.id().as_str()),
    );
    let curves: BTreeMap<_, _> = ir
        .geometry
        .curves
        .iter()
        .map(|c| (c.id.as_str(), &c.geometry))
        .collect();
    let pcurves: BTreeMap<_, _> = ir
        .geometry
        .pcurves
        .iter()
        .map(|c| (c.id.as_str(), &c.geometry))
        .collect();
    let edges: BTreeMap<_, _> = ir
        .geometry
        .edges
        .iter()
        .map(|e| (e.id.as_str(), e))
        .collect();
    let coedges: BTreeMap<_, _> = ir
        .geometry
        .coedges
        .iter()
        .map(|c| (c.id.as_str(), c))
        .collect();
    let mut facts = crate::CheckFacts::default();
    for finding in findings
        .iter()
        .filter(|f| f.severity >= CadmpegSeverity::Error)
    {
        *facts.findings.entry(finding.check.to_string()).or_default() += 1;
        let ids = finding
            .entity
            .iter()
            .chain(&finding.related)
            .map(String::as_str);
        facts.retry |= ids.clone().any(|id| design.contains(id));
        if !matches!(
            finding.check,
            Check::ParameterDomain | Check::CarrierReachability | Check::GeometricConsistency
        ) {
            continue;
        }
        // Count each referenced carrier once per finding, even if reached by two references.
        let mut referenced = BTreeSet::new();
        for id in ids {
            if curves.contains_key(id) || pcurves.contains_key(id) {
                referenced.insert(id);
            }
            if let Some(edge) = edges.get(id) {
                if let Some(curve) = edge.curve() {
                    referenced.insert(curve.as_str());
                }
            }
            if let Some(coedge) = coedges.get(id) {
                referenced.extend(coedge.pcurves.iter().map(|use_| use_.pcurve.as_str()));
                if let Some(curve) = &coedge.use_curve {
                    referenced.insert(curve.curve.as_str());
                }
            }
        }
        for id in referenced {
            let kind = match curves.get(id) {
                Some(CurveGeometry::Procedural { .. }) => "procedural",
                Some(CurveGeometry::Solved(SolvedCurveGeometry::Nurbs(_))) => "nurbs",
                Some(CurveGeometry::Solved(
                    SolvedCurveGeometry::Line(_)
                    | SolvedCurveGeometry::Circle(_)
                    | SolvedCurveGeometry::Ellipse(_)
                    | SolvedCurveGeometry::Parabola(_)
                    | SolvedCurveGeometry::Hyperbola(_),
                )) => "analytic",
                Some(_) => "other",
                None => match pcurves.get(id) {
                    Some(PcurveGeometry::Nurbs { .. } | PcurveGeometry::PolarNurbs { .. }) => {
                        "nurbs"
                    }
                    Some(
                        PcurveGeometry::Transformed(_)
                        | PcurveGeometry::Trimmed(_)
                        | PcurveGeometry::Offset(_),
                    ) => "other",
                    Some(_) => "analytic",
                    None => "unavailable",
                },
            };
            *facts.curve_kinds.entry(kind.into()).or_default() += 1;
        }
    }
    facts
}

/// Keep cadmpeg's cause, and give a recovery step for unreadable containers.
fn decode_failure(format: Format, err: DecodeFailure) -> Error {
    let recovery = matches!(
        &err,
        DecodeFailure::Codec(
            CodecError::Malformed(_) | CodecError::WrongFormat(_) | CodecError::Truncated { .. }
        )
    );
    let solid_edge_input_failure =
        recovery || matches!(&err, DecodeFailure::Codec(CodecError::InvalidInput(_)));
    let cause = match &err {
        DecodeFailure::Codec(CodecError::Malformed(cause) | CodecError::WrongFormat(cause)) => {
            cause.clone()
        }
        other => other.to_string(),
    };
    if format == Format::Rhino && recovery {
        return Error::Decode(format!(
            "This Rhino file looks incomplete; open the original in Rhino and save it again. Reader detail: {cause}"
        ));
    }
    if recovery && format == Format::CatiaPart {
        return catia_incomplete_error();
    }
    if format == Format::AlibrePart && recovery {
        return Error::Decode(format!(
            "This Alibre file looks incomplete. Open the original in Alibre Design, save it again, \
             and convert the new copy. If it still cannot be read, export a STEP file from Alibre Design \
             and convert that instead. The ACIS body could not be read. Reader details: {cause}"
        ));
    }
    if format == Format::AlibrePart {
        return Error::Decode(format!(
            "{cause}. The ACIS body could not be read from this Alibre file; export a STEP file from Alibre Design and convert that instead"
        ));
    }
    if recovery && format == Format::Step {
        return Error::Decode(format!(
            "{cause}. This STEP file looks incomplete; export it again from the source application and convert the new export"
        ));
    }
    if solid_edge_input_failure && format == Format::SolidEdgePart {
        return incomplete_solid_edge_part(&cause);
    }
    if recovery && format == Format::SolidWorksPart {
        return Error::Decode(format!(
            "This SolidWorks file looks incomplete. Open the original in SolidWorks, save it again, \
             and convert the saved copy. Reader detail: {cause}"
        ));
    }
    if recovery && format == Format::InventorPart {
        return incomplete_inventor_error(cause);
    }
    if recovery && format == Format::FreeCadDocument {
        return freecad_container_error(&cause);
    }
    if recovery {
        Error::Decode(format!(
            "This file may be incomplete or not a {} file; download or copy it again, \
             check its extension, or re-export it from {}. If the original opens in {}, report it with the file's \
             anonymous report: {FILE_DID_NOT_CONVERT}. Details: {cause}",
            format.name(),
            format.family(),
            format.family()
        ))
    } else {
        Error::Decode(cause)
    }
}

/// Recovery advice for CATPart container failures reported by cadmpeg.
fn catia_incomplete_error() -> Error {
    Error::Decode(
        "The CATPart file looks incomplete. Open it in CATIA and save it again, then retry the conversion."
            .to_owned(),
    )
}

/// Picks the codec for `bytes`: the one cadmpeg recognizes from the contents, or, when the
/// contents are not conclusive, the one the extension named. Contents that clearly belong to
/// a different format are refused rather than decoded with the wrong codec.
fn select_codec<'a>(
    catalog: &'a InputCatalog,
    policy: &DecodePolicy,
    format: Format,
    codec_id: &str,
    bytes: &[u8],
) -> Result<&'a dyn Codec, Error> {
    let arena = DecodeArena::new();
    let (ctx, _) = DecodeContext::from_root_bytes(&[], &arena, policy)
        .map_err(|err| Error::Decode(err.to_string()))?;
    let prefix = bytes.get(..DETECTION_PREFIX_LEN).unwrap_or(bytes);
    let detected = catalog.resolve_seekable_source(
        &ctx,
        View::over_retained(prefix),
        &mut Cursor::new(bytes),
        None,
    );
    let resolved = match detected {
        Ok(native @ ResolvedSource::Native { .. }) => Ok(native),
        Ok(ResolvedSource::Cadir | ResolvedSource::Unrecognized)
        | Err(ResolveSourceError::Ambiguous(_)) => {
            let forced = forced_input(codec_id).map_err(|err| Error::Decode(err.to_string()))?;
            // A forced ZIP codec still needs the directory at the end of the file.
            catalog.resolve_seekable_source(
                &ctx,
                View::over_retained(prefix),
                &mut Cursor::new(bytes),
                forced,
            )
        }
        Err(err) => Err(err),
    };
    ctx.finish_session()
        .map_err(|err| Error::Decode(err.to_string()))?;
    match resolved.map_err(|err| incomplete_input(format, err))? {
        ResolvedSource::Native { codec, .. } if codec.id().as_str() == codec_id => Ok(codec),
        ResolvedSource::Native { codec, .. } => {
            let found = Format::from_codec_id(codec.id().as_str()).map_or_else(
                || format!("{} data", codec.id().as_str()),
                |found| found.name().to_owned(),
            );
            Err(Error::Decode(format!(
                "its contents are {found}, not {}; rename it to match",
                format.name()
            )))
        }
        ResolvedSource::Cadir | ResolvedSource::Unrecognized if format == Format::CatiaPart => {
            Err(catia_incomplete_error())
        }
        ResolvedSource::Cadir | ResolvedSource::Unrecognized => Err(incomplete_input(
            format,
            format!("its contents are not {}", format.name()),
        )),
    }
}

/// The design's name: the input file's stem, or `Design` when it has none.
fn design_name(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .filter(|stem| !stem.trim().is_empty())
        .unwrap_or_else(|| "Design".to_owned())
}

/// Prefix evidence only: a weak container signature never selects a format.
pub(crate) fn preflight_codec(prefix: &[u8]) -> Option<&'static str> {
    catch_unwind(AssertUnwindSafe(|| {
        let arena = DecodeArena::new();
        let mut policy = policy();
        policy.limits.max_input_bytes = prefix.len() as u64;
        policy.limits.max_retained_bytes = prefix.len() as u64;
        policy.limits.max_entities = prefix.len() as u64;
        policy.limits.max_decompressed_bytes_total = 0;
        policy.limits.max_decompressed_bytes_per_expand = 0;
        let (ctx, root) = DecodeContext::from_root_bytes(prefix, &arena, &policy).ok()?;
        let catalog = InputCatalog::with_builtins();
        let found = match catalog.detect(&ctx, root).ok()? {
            cadmpeg_registry::DetectionOutcome::Detected {
                codec,
                confidence: cadmpeg_ir::codec::Confidence::High,
            } => Format::from_codec_id(codec.id().as_str()).and_then(Format::codec_id),
            _ => None,
        };
        ctx.finish_session().ok()?;
        found
    }))
    .ok()
    .flatten()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    #[test]
    fn alibre_geometry_names_history_loss() {
        let ir = cadmpeg_ir::CadIr::empty();
        let mut report = crate::Report::default();
        super::alibre_history_note(crate::Format::AlibrePart, &ir, &mut report);
        let loss = report
            .losses()
            .iter()
            .find(|loss| loss.code.as_deref() == Some("alibre/history.not-supported"))
            .unwrap();
        assert_eq!(loss.severity, crate::Severity::Degraded);
        assert!(loss.detail.contains("ACIS body"));
        assert!(loss.detail.contains("feature history could not be read"));
        let refusal = super::no_geometry_message(crate::Format::AlibrePart);
        assert!(refusal.contains("ACIS body"));
        assert!(refusal.contains("Export a STEP file from Alibre Design"));
    }

    #[test]
    fn alibre_history_rows_drop_the_history_note() {
        let mut ir = cadmpeg_ir::CadIr::empty();
        ir.model.features.push(
            serde_json::from_value(serde_json::json!({"id": "test:design:feature#0", "ordinal": 0, "suppressed": false, "definition": {"kind": "operation", "value": {"kind": "sketch", "value": {"sketch": {"kind": "planar", "sketch": "test:design:sketch#1"}}}}, "dependencies": [], "source_properties": {}, "source_content": [], "outputs": []}))
            .unwrap(),
        );
        let mut report = crate::Report::default();
        super::alibre_history_note(crate::Format::AlibrePart, &ir, &mut report);
        assert!(report
            .losses()
            .iter()
            .all(|loss| loss.code.as_deref() != Some("alibre/history.not-supported")));
    }

    use super::*;

    #[test]
    fn a_creo_part_with_no_body_points_to_a_step_export() {
        let creo = super::no_geometry_message(Format::CreoPart);
        assert!(creo.starts_with("no geometry could be read from this Creo part"));
        assert!(creo.contains("Export a STEP file from Creo"), "{creo}");
        let other = super::no_geometry_message(Format::CatiaPart);
        assert!(!other.contains("STEP"), "{other}");
    }

    #[test]
    fn solidworks_without_geometry_keeps_the_reason_and_recovery_advice() {
        let message = no_geometry_message(Format::SolidWorksPart);
        assert!(
            message.starts_with("no geometry could be read"),
            "{message}"
        );
        assert!(message.contains("looks incomplete"), "{message}");
        assert!(message.contains("not supported yet"), "{message}");
        assert!(message.contains("save it again"), "{message}");
        assert!(message.contains("export a STEP file"), "{message}");
    }

    #[test]
    fn step_shape_scan_tells_empty_from_geometry() {
        let head = "ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\n#1 = PRODUCT('a','a','',());\n";
        let tail = "ENDSEC;\nEND-ISO-10303-21;\n";
        let make = |body: &str| format!("{head}{body}{tail}");
        let styled = make(
            "#2 = SURFACE_STYLE_USAGE(.BOTH.,#3);\n#4 = ( NAMED_UNIT(*) SOLID_ANGLE_UNIT() );\n",
        );
        assert!(step_holds_no_shapes(styled.as_bytes()));
        for body in [
            "#2 = MANIFOLD_SOLID_BREP('',#3);\n",
            "#2 = ADVANCED_FACE('',(#3),#4,.T.);\n",
            "#2 = LINE('',#3,#4);\n",
            "#2 = SHELL_BASED_SURFACE_MODEL('',(#3));\n",
            "#2 = B_SPLINE_CURVE_WITH_KNOTS('',1,(#3),.UNSPECIFIED.,.F.,.F.,(2,2),(0.,1.),.UNSPECIFIED.);\n",
        ] {
            assert!(!step_holds_no_shapes(make(body).as_bytes()), "{body}");
        }
        // A name inside a string or comment is not an entity.
        let quoted = make("#2 = DESCRIPTION('MANIFOLD_SOLID_BREP(');\n/* FACE( */\n");
        assert!(step_holds_no_shapes(quoted.as_bytes()));
        // Not STEP text, or no product: not judged empty.
        assert!(!step_holds_no_shapes(b"\x00\x01 PRODUCT("));
        assert!(!step_holds_no_shapes(b"ISO-10303-21;\nDATA;\nENDSEC;\n"));
    }

    #[cfg(feature = "onshape")]
    #[test]
    fn onshape_resource_refusal_keeps_the_caller_operation() {
        let mut policy = policy();
        policy.limits.max_entities = 2;
        let arena = DecodeArena::new();
        let (ctx, _) = DecodeContext::from_root_bytes(&[], &arena, &policy).unwrap();
        assert!(ctx
            .charge_entities(3, "synthetic Onshape asset admission")
            .is_err());
        let error = onshape_failure(ctx.finish_session().unwrap_err()).to_string();
        assert!(
            error.contains("Entities") && error.contains("synthetic Onshape asset admission"),
            "{error}"
        );
    }

    #[test]
    fn incomplete_step_keeps_cadmpegs_cause_and_line() {
        let cause = "STEP reading stopped at line 42: unexpected end of input";
        let error = decode_failure(Format::Step, CodecError::Malformed(cause.to_owned()).into());
        assert_eq!(
            error.to_string(),
            format!(
                "cannot read this design: {cause}. This STEP file looks incomplete; export it again from the source application and convert the new export"
            )
        );
    }

    #[test]
    fn recovery_advice_is_for_unreadable_containers_not_missing_capabilities() {
        for (cause, text) in [
            (
                CodecError::Malformed("ZIP end record is absent".to_owned()),
                "ZIP end record is absent",
            ),
            (
                CodecError::WrongFormat("not a Fusion archive".to_owned()),
                "not a Fusion archive",
            ),
        ] {
            let details = format!("Details: {text}");
            let message = decode_failure(Format::FusionArchive, cause.into());
            assert_eq!(message.stage(), Stage::Decode);
            assert_eq!(message.upstream(), Some("cadmpeg"));
            let message = message.to_string();
            assert!(message.contains("download or copy it again"), "{message}");
            assert!(message.contains("check its extension"), "{message}");
            assert!(message.ends_with(&details), "{message}");
            assert!(
                message.contains("If the original opens in Fusion"),
                "{message}"
            );
        }
        let gap = decode_failure(
            Format::FusionArchive,
            CodecError::NotImplemented("a new container version".to_owned()).into(),
        );
        assert_eq!(
            gap.to_string(),
            "cannot read this design: not implemented yet: a new container version"
        );
    }

    #[test]
    fn catpart_recovery_preserves_capability_errors() {
        let error = decode_failure(
            Format::CatiaPart,
            CodecError::NotImplemented("a new container version".to_owned()).into(),
        );
        assert_eq!(
            error.to_string(),
            "cannot read this design: not implemented yet: a new container version"
        );
    }

    #[test]
    fn input_detection_recovery_preserves_the_reason() {
        for cause in [
            "permission denied",
            "a newer format version is not supported yet",
        ] {
            let message = incomplete_input(Format::FusionArchive, cause).to_string();
            assert!(message.contains("Re-export"), "{message}");
            assert!(message.ends_with(&format!("Details: {cause}")), "{message}");
        }
    }

    #[test]
    fn solid_edge_construction_is_retained_hidden_once() {
        use cadmpeg_ir::report::loss::{LossNote, LossTaxonomy, NamespacedLossKind};
        let mut model = cube();
        let id = |key: u64| -> cadmpeg_ir::ids::BodyId {
            serde_json::from_value(serde_json::json!(format!("solidedge:brep:body#{key}"))).unwrap()
        };
        let mut solid = model.ir.geometry.bodies[0].clone();
        solid.id = id((1 << 32) | 7);
        let mut sheet = solid.clone();
        sheet.id = id((1 << 32) | 9);
        sheet.name = Some("Construction surface".into());
        sheet.kind = cadmpeg_ir::topology::BodyKind::Sheet;
        model.ir.geometry.bodies = vec![solid, sheet];
        let note = |node: u32| {
            LossNote::new(
                NamespacedLossKind::new(
                    cadmpeg_ir::report::loss::LossNamespace::new("solidedge").unwrap(),
                    "body.construction",
                    LossTaxonomy::MetadataNotTransferred,
                ),
                format!("the body of node {node} is a construction body, not design geometry"),
            )
        };
        let unchanged = crate::ir_wire::to_value(&model.ir).unwrap();
        let mut report = Report::default();
        // No note, or another format: nothing changes and nothing is said.
        for (format, notes) in [
            (Format::SolidEdgePart, vec![]),
            (Format::InventorPart, vec![note(9)]),
        ] {
            assert!(
                hide_solid_edge_construction(format, &mut model.ir, &notes, &mut report).is_empty()
            );
            assert_eq!(crate::ir_wire::to_value(&model.ir).unwrap(), unchanged);
        }
        assert!(report.losses().is_empty());
        // A node no body has: every body stays as it is, with one counted warning.
        assert!(hide_solid_edge_construction(
            Format::SolidEdgePart,
            &mut model.ir,
            &[note(8)],
            &mut report
        )
        .is_empty());
        assert_eq!(crate::ir_wire::to_value(&model.ir).unwrap(), unchanged);
        assert_eq!(report.losses().len(), 1);
        assert_eq!(report.losses()[0].severity, Severity::Degraded);
        assert!(report.losses()[0]
            .detail
            .contains("1 construction surface could not be told apart from design geometry"));
        let mut report = Report::default();
        // Node 9 names the sheet once, however often the note repeats.
        let acted = hide_solid_edge_construction(
            Format::SolidEdgePart,
            &mut model.ir,
            &[note(9), note(9)],
            &mut report,
        );
        assert_eq!(acted.len(), 1);
        assert_eq!(model.ir.geometry.bodies.len(), 2);
        assert_eq!(model.ir.geometry.bodies[1].visible, Some(false));
        assert_ne!(model.ir.geometry.bodies[0].visible, Some(false));
        assert_eq!(report.losses().len(), 1);
        assert_eq!(report.losses()[0].severity, Severity::Info);
        assert!(report.losses()[0]
            .detail
            .contains("1 construction body placed hidden"));
        // Two bodies from different streams share node 9: ambiguous, so nothing is hidden and
        // the warning says so.
        let mut twin = model.ir.geometry.bodies[1].clone();
        twin.id = id((2 << 32) | 9);
        twin.visible = None;
        model.ir.geometry.bodies[1].visible = None;
        model.ir.geometry.bodies.push(twin);
        let mut report = Report::default();
        assert!(hide_solid_edge_construction(
            Format::SolidEdgePart,
            &mut model.ir,
            &[note(9)],
            &mut report
        )
        .is_empty());
        assert!(model
            .ir
            .geometry
            .bodies
            .iter()
            .all(|body| body.visible.is_none()));
        assert_eq!(report.losses().len(), 1);
        assert_eq!(report.losses()[0].severity, Severity::Degraded);
    }

    #[test]
    fn construction_nodes_are_read_only_from_the_construction_message() {
        assert_eq!(
            construction_node("the body of node 12 is a construction body, not design geometry"),
            Some(12)
        );
        assert_eq!(
            construction_node("the body of node x is a construction body"),
            None
        );
        assert_eq!(
            construction_node("body role 4 is read as design geometry"),
            None
        );
        assert_eq!(
            solid_edge_body_node("solidedge:brep:body#4294967305"),
            Some(9)
        );
        assert_eq!(solid_edge_body_node("inventor:brep:body#9"), None);
    }

    fn cube() -> Model {
        crate::read(
            Format::InventorPart,
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/synthetic_cube.ipt"),
            &mut Report::default(),
        )
        .unwrap()
    }

    fn mesh_import(selection: serde_json::Value) -> cadmpeg_ir::features::Feature {
        serde_json::from_value(serde_json::json!({"id": "test:model:feature#mesh", "ordinal": 0, "suppressed": false, "definition": {"kind": "operation", "value": {"kind": "mesh_import", "value": {"tessellations": selection}}}, "dependencies": [], "source_properties": {}, "source_content": [], "outputs": []}))
        .unwrap()
    }

    #[test]
    fn mesh_only_diagnostic_uses_decoded_members_before_the_geometry_gate() {
        let mut model = cube();
        model.ir.model.features =
            vec![mesh_import(serde_json::json!({"kind": "native", "value": {
                "native": "test:model:source#mesh", "members": ["17", "23"]
            }}))];
        // A mixed design keeps its existing conversion and losses.
        assert!(mesh_only_error(Format::FusionArchive, &model.ir, false).is_none());
        model.ir.geometry.bodies.clear();
        let error = mesh_only_error(Format::FusionArchive, &model.ir, false).unwrap();
        assert_eq!(error.stage(), Stage::Decode);
        assert_eq!(error.upstream(), Some("cadmpeg"));
        let transferred = mesh_only_error(Format::FusionArchive, &model.ir, true).unwrap();
        assert_eq!(transferred.stage(), Stage::Project);
        assert_eq!(transferred.kind(), "no_geometry");
        assert!(transferred
            .to_string()
            .starts_with("cannot convert this design:"));
        assert_eq!(error.to_string(), "cannot read this design: it has mesh bodies (2), which Dutchman doesn't convert yet, and no solid bodies could be read. Convert the meshes to solids in Fusion, then save a new copy");
        assert!(mesh_only_error(Format::InventorPart, &model.ir, false).is_none());
        assert!(mesh_only_error(Format::FusionMultiDocument, &model.ir, false).is_some());
        model.ir.model.features[0].suppressed = Some(true);
        assert!(mesh_only_error(Format::FusionArchive, &model.ir, false).is_none());
    }

    #[test]
    fn mesh_only_diagnostic_does_not_invent_counts_for_unresolved_sources() {
        let mut model = cube();
        model.ir.geometry.bodies.clear();
        for selection in [
            serde_json::json!({"kind": "native", "value": {"native": "test:model:source#mesh"}}),
            serde_json::json!({"kind": "unresolved", "value": {"feature": "test:model:feature#mesh"}}),
        ] {
            model.ir.model.features = vec![mesh_import(selection)];
            assert!(mesh_only_error(Format::FusionArchive, &model.ir, false).is_none());
        }
        model.ir.model.features.clear();
        assert!(mesh_only_error(Format::FusionArchive, &model.ir, false).is_none());
    }

    fn mesh_only_untransferred(namespace: &str, code: &str) -> cadmpeg_ir::report::loss::LossNote {
        use cadmpeg_ir::report::loss::{LossNote, LossTaxonomy, NamespacedLossKind};
        LossNote::new(
            NamespacedLossKind::new_owned(
                namespace.to_owned(),
                code.to_owned(),
                LossTaxonomy::GeometryNotTransferred,
            )
            .unwrap(),
            "mesh-only design: the Design asset stores no BREP entry, and 1 of its mesh geometry container(s) transferred no mesh body",
        )
    }

    #[test]
    fn external_components_without_brep_pass_the_decode_gate() {
        let mut model = cube();
        model.ir.geometry.bodies.clear();
        assert!(!has_assembly_content(&model.ir, &[]));
        let losses = vec![mesh_only_untransferred(
            "f3d",
            "assembly.components-external",
        )];
        assert!(has_assembly_content(&model.ir, &losses));
        let other = vec![mesh_only_untransferred(
            "f3d",
            "design.mesh-only-untransferred",
        )];
        assert!(!has_assembly_content(&model.ir, &other));
    }

    #[test]
    fn missing_local_body_ownership_keeps_the_geometry_refusal() {
        let model = cube();
        let mut wire = serde_json::to_value(&model.ir).unwrap();
        wire["model"]["product_definitions"] = serde_json::json!([
            {"id":"f3d:model:component#empty", "kind":"part", "bodies":[], "bom_properties":{}, "sketches":[]}
        ]);
        wire["model"]["occurrences"] = serde_json::json!([{
            "id":"f3d:model:occurrence#empty",
            "prototype":{"kind":"local", "definition":"f3d:model:component#empty"},
            "parent":{"kind":"root"}, "ordinal":0,
            "transform":[[1.0,0.0,0.0,0.0],[0.0,1.0,0.0,0.0],[0.0,0.0,1.0,0.0]],
            "scale":[1.0,1.0,1.0]
        }]);
        let ir = crate::test_products::read(&wire);
        assert!(has_assembly_content(&ir, &[]));
        let mut losses = vec![mesh_only_untransferred(
            "f3d",
            "assembly.local-occurrence-unplaced",
        )];
        assert!(!has_assembly_content(&ir, &losses));
        losses.push(mesh_only_untransferred(
            "f3d",
            "assembly.components-external",
        ));
        assert!(has_assembly_content(&ir, &losses));
    }

    #[test]
    fn undecoded_mesh_only_design_is_named_from_cadmpeg_loss() {
        let mut model = cube();
        let losses = vec![mesh_only_untransferred(
            "f3d",
            "design.mesh-only-untransferred",
        )];
        // A design with B-rep bodies keeps its conversion.
        assert!(undecoded_mesh_only_error(Format::FusionArchive, &model.ir, &losses).is_none());
        model.ir.geometry.bodies.clear();
        let error = undecoded_mesh_only_error(Format::FusionArchive, &model.ir, &losses).unwrap();
        assert_eq!(error.stage(), Stage::Decode);
        assert_eq!(error.upstream(), Some("cadmpeg"));
        assert_eq!(error.to_string(), "cannot read this design: it holds only mesh bodies, which Dutchman doesn't convert yet, and none of them could be read. Convert the meshes to solids in Fusion, then save a new copy");
        assert!(
            undecoded_mesh_only_error(Format::FusionMultiDocument, &model.ir, &losses).is_some()
        );
        assert!(undecoded_mesh_only_error(Format::InventorPart, &model.ir, &losses).is_none());
        for (namespace, code) in [
            ("f3d", "mesh.container-undecoded"),
            ("inventor", "design.mesh-only-untransferred"),
        ] {
            let other = vec![mesh_only_untransferred(namespace, code)];
            assert!(undecoded_mesh_only_error(Format::FusionArchive, &model.ir, &other).is_none());
        }
    }

    #[test]
    fn empty_assembly_with_undecoded_record_is_refused() {
        use cadmpeg_ir::report::loss::{LossNote, LossTaxonomy, NamespacedLossKind};
        let undecoded = vec![LossNote::new(
            NamespacedLossKind::new_owned(
                "decode".to_owned(),
                "record.undecoded".to_owned(),
                LossTaxonomy::GeometryNotTransferred,
            )
            .unwrap(),
            "not implemented yet: occurrence title value 3145781 is above the decoder's bound 65536; dropped=[]",
        )];
        let mut model = cube();
        model.ir.geometry.bodies.clear();
        model.ir.model.features.clear();
        model.ir.design.features.clear();
        model.ir.model.occurrences.clear();
        let error =
            undecoded_assembly_error(Format::InventorAssembly, &model.ir, &undecoded, false)
                .unwrap();
        assert_eq!(error.stage(), Stage::Decode);
        assert_eq!(error.upstream(), Some("cadmpeg"));
        assert!(error.to_string().contains(
            "this assembly's components could not be read: not implemented yet: occurrence title value 3145781 is above the decoder's bound 65536; dropped=[]. Dutchman does not write an empty assembly. Not supported yet; please report the file"
        ));
        // Without the loss, or for a part, behavior is unchanged.
        assert!(
            undecoded_assembly_error(Format::InventorAssembly, &model.ir, &[], false).is_none()
        );
        assert!(
            undecoded_assembly_error(Format::InventorPart, &model.ir, &undecoded, false).is_none()
        );
        // Geometry transferred, or a body present, keeps the conversion.
        assert!(
            undecoded_assembly_error(Format::InventorAssembly, &model.ir, &undecoded, true)
                .is_none()
        );
        let with_body = cube();
        assert!(!with_body.ir.geometry.bodies.is_empty());
        assert!(undecoded_assembly_error(
            Format::InventorAssembly,
            &with_body.ir,
            &undecoded,
            false
        )
        .is_none());
    }

    #[test]
    fn assembly_with_placements_and_undecoded_record_is_kept() {
        use cadmpeg_ir::report::loss::{LossNote, LossTaxonomy, NamespacedLossKind};
        let undecoded = vec![LossNote::new(
            NamespacedLossKind::new_owned(
                "decode".to_owned(),
                "record.undecoded".to_owned(),
                LossTaxonomy::GeometryNotTransferred,
            )
            .unwrap(),
            "not implemented yet: one record",
        )];
        let mut model = cube();
        model.ir.geometry.bodies.clear();
        let mut wire = serde_json::to_value(&model.ir).unwrap();
        wire["model"]["product_definitions"] = serde_json::json!([
            {"id":"f3d:model:component#empty", "kind":"part", "bodies":[], "bom_properties":{}, "sketches":[]}
        ]);
        wire["model"]["occurrences"] = serde_json::json!([{
            "id":"f3d:model:occurrence#empty",
            "prototype":{"kind":"local", "definition":"f3d:model:component#empty"},
            "parent":{"kind":"root"}, "ordinal":0,
            "transform":[[1.0,0.0,0.0,0.0],[0.0,1.0,0.0,0.0],[0.0,0.0,1.0,0.0]],
            "scale":[1.0,1.0,1.0]
        }]);
        wire["model"]["features"] = serde_json::json!([]);
        wire["design"]["features"] = serde_json::json!([]);
        let ir = crate::test_products::read(&wire);
        assert!(
            undecoded_assembly_error(Format::InventorAssembly, &ir, &undecoded, false).is_none()
        );
    }

    #[test]
    fn mesh_only_diagnostic_deduplicates_resolved_tessellation_identities() {
        let mut model = cube();
        model.ir.geometry.bodies.clear();
        let feature = mesh_import(
            serde_json::json!({"kind": "tessellations", "value": ["test:model:tessellation#mesh"]}),
        );
        model.ir.model.features = vec![feature.clone(), feature];
        let error = mesh_only_error(Format::FusionArchive, &model.ir, false).unwrap();
        assert!(error.to_string().contains("has mesh bodies (1)"));
    }

    fn tessellation(id: &str) -> cadmpeg_ir::tessellation::Tessellation {
        use cadmpeg_ir::math::Point3;
        use cadmpeg_ir::tessellation::{Tessellation, TessellationId, TessellationMesh};
        let point = |x: f64, y: f64, z: f64| Point3 { x, y, z };
        let mesh = TessellationMesh::List {
            vertices: vec![
                point(0.0, 0.0, 0.0),
                point(10.0, 0.0, 0.0),
                point(0.0, 10.0, 0.0),
            ],
            triangles: vec![[0, 1, 2]],
        };
        Tessellation::new(TessellationId::mint(id).unwrap(), mesh, Vec::new()).unwrap()
    }

    #[test]
    fn mesh_only_diagnostic_counts_decoded_meshes_without_a_mesh_import() {
        let mut model = cube();
        model.ir.model.features.clear();
        model.ir.model.tessellations = vec![
            tessellation("test:model:tessellation#a"),
            tessellation("test:model:tessellation#b"),
        ];
        // A design with B-rep bodies keeps its conversion.
        assert!(mesh_only_error(Format::FusionArchive, &model.ir, true).is_none());
        model.ir.geometry.bodies.clear();
        let error = mesh_only_error(Format::FusionArchive, &model.ir, true).unwrap();
        assert_eq!(error.stage(), Stage::Project);
        assert_eq!(error.kind(), "no_geometry");
        assert_eq!(error.to_string(), "cannot convert this design: it has mesh bodies (2), which Dutchman doesn't convert yet, and no solid bodies could be read. Convert the meshes to solids in Fusion, then save a new copy");
        assert!(mesh_only_error(Format::InventorPart, &model.ir, true).is_none());
    }

    #[test]
    fn mesh_only_diagnostic_counts_an_imported_mesh_once() {
        let mut model = cube();
        model.ir.geometry.bodies.clear();
        model.ir.model.tessellations = vec![tessellation("test:model:tessellation#mesh")];
        model.ir.model.features = vec![mesh_import(
            serde_json::json!({"kind": "tessellations", "value": ["test:model:tessellation#mesh"]}),
        )];
        let error = mesh_only_error(Format::FusionArchive, &model.ir, true).unwrap();
        assert!(error.to_string().contains("has mesh bodies (1)"));
        model.ir.model.features[0].suppressed = Some(true);
        assert!(mesh_only_error(Format::FusionArchive, &model.ir, true).is_none());
    }

    #[test]
    fn mesh_only_diagnostic_adds_decoded_meshes_to_native_members() {
        let mut model = cube();
        model.ir.geometry.bodies.clear();
        model.ir.model.tessellations = vec![tessellation("test:model:tessellation#decoded")];
        model.ir.model.features =
            vec![mesh_import(serde_json::json!({"kind": "native", "value": {
                "native": "test:model:source#mesh", "members": ["17", "23"]
            }}))];
        let error = mesh_only_error(Format::FusionArchive, &model.ir, false).unwrap();
        assert!(error.to_string().contains("has mesh bodies (3)"));
    }

    #[test]
    fn sketch_content_requires_geometry_and_no_body_feature() {
        let mut ir = cube().ir;
        ir.model.features.clear();
        ir.design.features.clear();
        ir.model.sketches.clear();
        ir.model.sketch_entities.clear();
        ir.design.sketches.clear();
        ir.design.sketch_entities.clear();
        assert!(!has_sketch_content(&ir));
        ir.design.sketches.push(
            serde_json::from_value(serde_json::json!({
                "id": "test:design:sketch#1", "owner": "test:design:feature#1",
                "plane": {"kind": "placed", "inputs": [], "after": [], "resolved_in": {}, "resolved": {
                    "origin": {"x": 0.0, "y": 0.0, "z": 0.0}, "x_axis": {"x": 1.0, "y": 0.0, "z": 0.0},
                    "y_axis": {"x": 0.0, "y": 1.0, "z": 0.0}, "z_axis": {"x": 0.0, "y": 0.0, "z": 1.0}}}, "solve": {"status": "current"},
                "native_options": {}, "source_settings": {}
            }))
            .unwrap(),
        );
        assert!(!has_sketch_content(&ir));
        ir.design.sketch_entities.push(
            serde_json::from_value(serde_json::json!({
                "id": "test:design:sketch-entity#1", "sketch": "test:design:sketch#1",
                "definition": {"kind": "free", "value": {"kind": "line", "value": {
                    "start": {"u": 0.0, "v": 0.0}, "end": {"u": 10.0, "v": 0.0}}}},
                "roles": [], "native_options": {}, "source_settings": {}
            }))
            .unwrap(),
        );
        assert!(has_sketch_content(&ir));
        ir.model.features = vec![mesh_import(serde_json::json!({"kind": "native", "value": {
            "native": "test:model:source#mesh", "members": ["17"]
        }}))];
        assert!(!has_sketch_content(&ir));
        ir.model.features.clear();
        ir.design.sketches.clear();
        assert!(!has_sketch_content(&ir));
    }

    #[test]
    fn duplicate_parameters_are_removed_before_geometry_validation() {
        let mut source = cube();
        for ordinal in 0..2 {
            source.ir.model.parameters.push(
                serde_json::from_value(serde_json::json!({"id": format!("test:design:parameter#{ordinal}"), "ordinal": ordinal, "name": "HoleOffset", "expression": "2 mm", "dependencies": [], "properties": {}}))
                .unwrap(),
            );
        }
        let failure = validate_decoded(
            &mut source.ir.clone(),
            DecodeDepth::Design,
            &policy(),
            0,
            &mut Report::default(),
        )
        .unwrap_err();
        assert!(
            matches!(failure, Error::Checks { ref message, .. }
            if message.contains("repeats parameter name `HoleOffset`")),
            "{failure:?}"
        );

        source.ir.model.sketches.push(
            serde_json::from_value(serde_json::json!({"id": "test:design:sketch#1", "placement": {"kind": "unresolved"}, "profiles": []}))
            .unwrap(),
        );
        for ordinal in 0..2 {
            source.ir.model.features.push(
                serde_json::from_value(serde_json::json!({"id": format!("test:design:feature#{ordinal}"), "ordinal": ordinal, "suppressed": false, "definition": {"kind": "operation", "value": {"kind": "sketch", "value": {"sketch": {"kind": "planar", "sketch": "test:design:sketch#1"}}}}, "dependencies": [], "source_properties": {}, "source_content": [], "outputs": []}))
                .unwrap(),
            );
        }
        let parent = source.ir.model.features[0].id.clone();
        let child = source.ir.model.features[1].id.clone();
        source
            .ir
            .model
            .set_feature_regeneration_parent(&child, &parent)
            .unwrap();
        source.ir.model.configurations.push(
            serde_json::from_value(serde_json::json!({"id": "test:design:configuration#1", "parameter_overrides": {"test:design:parameter#0": "HoleOffset + 1 mm"}, "properties": {"HoleOffset": "2 mm"}, "ordinal": 0, "active": false, "parameter_values": {}, "feature_states": {}}))
            .unwrap(),
        );
        let mut joint = cadmpeg_ir::products::AssemblyJoint::grounded(
            cadmpeg_ir::products::JointId::mint("test:assembly:joint#1").unwrap(),
            cadmpeg_ir::products::JointConnector {
                operand: cadmpeg_ir::products::JointOperand::root(
                    source.ir.geometry.bodies[0].id.as_str(),
                    Vec::new(),
                ),
                frame: cadmpeg_ir::transform::Transform::identity(),
                detached: false,
            },
            None,
        );
        joint.driving_parameter = Some(source.ir.model.parameters[0].id.clone());
        source.ir.model.assembly_joints.push(joint.clone());

        let mut report = Report::default();
        let mut model = source.clone();
        with_fallback(&mut model.ir, &mut report, &policy(), 0).unwrap();
        assert_eq!(model.ir.geometry.bodies.len(), 1);
        assert_eq!(model.ir.geometry.bodies, source.ir.geometry.bodies);
        assert_eq!(
            model.ir.model.product_definitions,
            source.ir.model.product_definitions
        );
        assert_eq!(model.ir.model.occurrences, source.ir.model.occurrences);
        assert_eq!(model.ir.model.appearances, source.ir.model.appearances);
        assert!(model.ir.model.parameters.is_empty());
        assert!(model
            .ir
            .populated_arena(cadmpeg_core::decode::ArenaClass::Design)
            .is_none());
        assert!(model.ir.model.feature_regeneration_parent(&child).is_none());
        joint.driving_parameter = None;
        assert_eq!(model.ir.model.assembly_joints, vec![joint]);
        assert!(report.losses().iter().any(|loss| {
            loss.severity == Severity::Degraded
                && loss.stage == Stage::Project
                && loss
                    .to_string()
                    .contains("sketches, and parameters are left out")
                && loss.to_string().contains("HoleOffset")
        }));
    }

    // Two independent copies of generic synthetic geometry, with disjoint identities.
    fn two_checked_bodies() -> cadmpeg_ir::CadIr {
        let mut ir = cube().ir;
        geometry_only(&mut ir);
        let mut wire = serde_json::to_value(&ir.geometry).unwrap();
        let original = wire.clone();
        let ids: Vec<String> = original
            .as_object()
            .unwrap()
            .values()
            .flat_map(|rows| rows.as_array().unwrap())
            .map(|row| row["id"].as_str().unwrap().to_owned())
            .collect();
        fn rename(value: &mut serde_json::Value, ids: &[String]) {
            match value {
                serde_json::Value::String(s) if ids.contains(s) => s.push_str("-second"),
                serde_json::Value::Array(values) => {
                    for value in values {
                        rename(value, ids);
                    }
                }
                serde_json::Value::Object(values) => {
                    for value in values.values_mut() {
                        rename(value, ids);
                    }
                }
                _ => {}
            }
        }
        let mut second = original;
        rename(&mut second, &ids);
        for (arena, rows) in second.as_object().unwrap() {
            wire[arena]
                .as_array_mut()
                .unwrap()
                .extend(rows.as_array().unwrap().clone());
        }
        // cadmpeg requires every arena in id order.
        for rows in wire.as_object_mut().unwrap().values_mut() {
            rows.as_array_mut()
                .unwrap()
                .sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
        }
        ir.geometry = serde_json::from_value(wire).unwrap();
        // The copy belongs to whichever definition holds the original, so the document stays whole.
        let mut definitions = serde_json::to_value(&ir.model.product_definitions).unwrap();
        for definition in definitions.as_array_mut().unwrap() {
            if let Some(bodies) = definition["bodies"].as_array_mut() {
                let copies: Vec<_> = bodies
                    .iter()
                    .filter_map(|body| body.as_str())
                    .filter(|body| ids.iter().any(|id| id == body))
                    .map(|body| serde_json::json!(format!("{body}-second")))
                    .collect();
                bodies.extend(copies);
            }
        }
        ir.model.product_definitions = serde_json::from_value(definitions).unwrap();
        ir
    }

    // Point one face of body `at` at a surface that does not exist; the check names the face.
    fn break_body(ir: &mut cadmpeg_ir::CadIr, at: usize) {
        let owners = body_owners(ir).unwrap();
        let body = ir.geometry.bodies[at].id.to_string();
        let face = ir
            .geometry
            .faces
            .iter_mut()
            .find(|face| owners[face.id.as_str()].contains(&body))
            .unwrap();
        let mut wire = serde_json::to_value(&*face).unwrap();
        let surface = wire["surface"].as_str().unwrap().to_owned();
        wire["surface"] = serde_json::json!(format!("{surface}-missing"));
        *face = serde_json::from_value(wire).unwrap();
        // Drop the surface too when nothing else uses it, so the only failures are the face's.
        if !ir
            .geometry
            .faces
            .iter()
            .any(|face| face.surface.as_str() == surface)
        {
            ir.geometry
                .surfaces
                .retain(|row| row.id.as_str() != surface);
        }
    }

    #[test]
    fn passing_checks_leave_the_document_unchanged() {
        let mut ir = two_checked_bodies();
        let geometry = serde_json::to_vec(&ir.geometry).unwrap();
        let definitions = serde_json::to_vec(&ir.model.product_definitions).unwrap();
        let mut report = Report::default();
        validate_decoded(&mut ir, DecodeDepth::Design, &policy(), 0, &mut report).unwrap();
        assert_eq!(serde_json::to_vec(&ir.geometry).unwrap(), geometry);
        assert_eq!(
            serde_json::to_vec(&ir.model.product_definitions).unwrap(),
            definitions
        );
        assert!(report
            .losses()
            .iter()
            .all(|loss| loss.code.as_deref() != Some("body.check-failed")));
    }

    #[test]
    fn one_failed_body_keeps_the_other_and_reports_one_loss() {
        let mut ir = two_checked_bodies();
        break_body(&mut ir, 1);
        let kept = serde_json::to_value(&ir.geometry.bodies[0]).unwrap();
        let omitted = ir.geometry.bodies[1]
            .name
            .clone()
            .unwrap_or_else(|| ir.geometry.bodies[1].id.to_string());
        let mut report = Report::default();
        validate_decoded(&mut ir, DecodeDepth::Geometry, &policy(), 0, &mut report).unwrap();
        assert_eq!(ir.geometry.bodies.len(), 1);
        assert_eq!(serde_json::to_value(&ir.geometry.bodies[0]).unwrap(), kept);
        let losses: Vec<_> = report
            .losses()
            .iter()
            .filter(|loss| loss.code.as_deref() == Some("body.check-failed"))
            .collect();
        assert_eq!(losses.len(), 1);
        assert!(losses[0].detail.contains("failed; not supported yet"));
        assert_eq!(losses[0].subject, format!("body {omitted}"));
        assert_eq!(losses[0].severity, Severity::Dropped);
        assert_eq!(losses[0].stage, Stage::Project);
        for check in [
            crate::report::Check::Verified,
            crate::report::Check::NotApplicable("no history".into()),
        ] {
            report.set_outcome(crate::report::Outcome {
                mode: crate::report::Mode::Import,
                check,
                features: Vec::new(),
            });
            assert!(matches!(
                report.outcome().map(|outcome| &outcome.check),
                Some(crate::report::Check::Partial(_))
            ));
        }
    }

    #[test]
    fn failed_body_keeps_other_product_membership_and_placements() {
        let mut ir = two_checked_bodies();
        let first = ir.geometry.bodies[0].id.clone();
        let second = ir.geometry.bodies[1].id.clone();
        // These definitions replace the cube's own, so the document has one root.
        ir.model.product_definitions.clear();
        for (id, name, body) in [
            ("test:product:definition#good", "Base", first.clone()),
            ("test:product:definition#partial", "Bracket", second.clone()),
        ] {
            ir.model.product_definitions.push(
                serde_json::from_value(serde_json::json!({
                    "id": id, "source_name": name, "kind": "part", "bodies": [body],
                    "bom_properties": {}, "storage": {"kind": "embedded"},
                    "occurrences": [], "instance_bodies": []
                }))
                .unwrap(),
            );
        }
        let mut wire = crate::ir_wire::to_value(&ir).unwrap();
        wire["model"]["product_definitions"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "id":"test:product:definition#root", "storage":{"kind":"file", "document":{}},
                "occurrences":["test:model:occurrence#good", "test:model:occurrence#partial"]
            }));
        wire["model"]["occurrences"] = serde_json::json!([
            {"id":"test:model:occurrence#good", "prototype":"test:product:definition#good", "transform":[[1.,0.,0.,12.],[0.,1.,0.,3.],[0.,0.,1.,5.]]},
            {"id":"test:model:occurrence#partial", "prototype":"test:product:definition#partial", "transform":[[1.,0.,0.,27.],[0.,1.,0.,7.],[0.,0.,1.,2.]]}
        ]);
        ir = crate::test_products::read(&wire);
        assert_eq!(ir.model.occurrences.len(), 2);
        let occurrences = serde_json::to_vec(&ir.model.occurrences).unwrap();
        break_body(&mut ir, 1);
        let mut report = Report::default();
        validate_decoded(&mut ir, DecodeDepth::Geometry, &policy(), 0, &mut report).unwrap();
        assert_eq!(ir.model.product_definitions[0].bodies, vec![first]);
        assert!(ir.model.product_definitions[1].bodies.is_empty());
        assert_eq!(
            serde_json::to_vec(&ir.model.occurrences).unwrap(),
            occurrences
        );
        assert!(report
            .losses()
            .iter()
            .any(|loss| loss.code.as_deref() == Some("body.check-failed")
                && loss.subject.ends_with(" in part Bracket")
                && !loss.subject.contains("test:product:definition")));
    }

    #[test]
    fn all_failed_bodies_still_refuse() {
        let mut ir = two_checked_bodies();
        break_body(&mut ir, 0);
        break_body(&mut ir, 1);
        let mut report = Report::default();
        assert!(matches!(
            validate_decoded(&mut ir, DecodeDepth::Geometry, &policy(), 0, &mut report),
            Err(Error::Checks { .. })
        ));
        assert_eq!(ir.geometry.bodies.len(), 2);
        assert!(report.losses().is_empty());
    }

    #[test]
    fn unattributed_check_does_not_remove_bodies() {
        use cadmpeg_ir::report::check::{Check, Finding, RuleName};
        let ir = two_checked_bodies();
        let finding = Finding {
            check: Check::ParameterDomain,
            rule: RuleName::from_static("eval.parameter-domain"),
            severity: CadmpegSeverity::Error,
            entity: None,
            related: Vec::new(),
            message: "a document-wide failure".into(),
        };
        assert!(recover_checked_bodies(&ir, &[finding], &policy(), 0).is_none());
    }

    #[test]
    fn geometry_validation_still_rejects_duplicate_bodies() {
        let mut model = cube();
        model
            .ir
            .geometry
            .bodies
            .push(model.ir.geometry.bodies[0].clone());
        let failure = validate_decoded(
            &mut model.ir,
            DecodeDepth::Geometry,
            &policy(),
            0,
            &mut Report::default(),
        )
        .unwrap_err();
        assert!(matches!(failure, Error::Checks { .. }), "{failure:?}");
    }

    #[test]
    fn a_body_an_active_remove_deletes_is_left_out() {
        let remove = |suppressed: bool| -> cadmpeg_ir::Feature {
            serde_json::from_value(serde_json::json!({"id": format!("test:model:feature#{suppressed}"), "ordinal": 9, "name": "RemoveBody 1", "suppressed": suppressed, "definition": {"kind": "operation", "value": {"kind": "delete_body", "value": {"bodies": {"kind": "bodies", "value": [cube().ir.geometry.bodies[0].id.clone()]}, "mode": "delete_selected"}}}, "dependencies": [], "source_properties": {}, "source_content": [], "outputs": []}))
            .unwrap()
        };
        // A suppressed Remove deletes nothing.
        let mut model = cube();
        model.ir.model.features.push(remove(true));
        let mut report = Report::default();
        drop_removed_bodies(&mut model.ir, &mut report);
        assert_eq!(model.ir.geometry.bodies.len(), 1);
        assert!(report.losses().is_empty());

        let mut model = cube();
        model.ir.model.features.push(remove(false));
        let mut report = Report::default();
        drop_removed_bodies(&mut model.ir, &mut report);
        assert!(model.ir.geometry.bodies.is_empty());
        let loss = report.losses().first().unwrap();
        assert_eq!(loss.subject, "feature \"RemoveBody 1\"");
        assert_eq!(
            loss.detail,
            "1 body it removes left out of the converted design"
        );
    }

    #[test]
    fn recreated_stored_solid_survives_earlier_delete_with_open_mesh() {
        for (producer_ordinal, suppressed, kept) in
            [(10, false, true), (8, false, false), (10, true, false)]
        {
            let mut model = cube();
            let id = model.ir.geometry.bodies[0].id.clone();
            let feature = |ordinal, operation, outputs| -> cadmpeg_ir::Feature {
                serde_json::from_value(serde_json::json!({
                    "id": format!("test:model:feature#{ordinal}"), "ordinal": ordinal,
                    "suppressed": false, "definition": {"kind": "operation", "value": operation},
                    "dependencies": [], "source_properties": {}, "source_content": [], "outputs": outputs
                })).unwrap()
            };
            let delete = feature(
                9,
                serde_json::json!({"kind":"delete_body", "value": {
                    "bodies":{"kind":"bodies", "value":[id.clone()]}, "mode":"delete_selected"
                }}),
                serde_json::json!([]),
            );
            let mut producer = feature(
                producer_ordinal,
                serde_json::json!({"kind":"sketch", "value": {
                    "sketch":{"kind":"planar", "sketch":"test:model:sketch#1"}
                }}),
                serde_json::json!([id]),
            );
            producer.suppressed = Some(suppressed);
            // Deliberately reverse arena order: ordinal defines construction order.
            model.ir.model.features = vec![producer, delete];
            model.ir.model.tessellations = vec![tessellation("test:model:tessellation#1")];
            let mut report = Report::default();
            drop_removed_bodies(&mut model.ir, &mut report);
            assert_eq!(model.ir.geometry.bodies.len(), usize::from(kept));
            if kept {
                assert!(mesh_only_error(Format::FusionArchive, &model.ir, false).is_none());
                validate_decoded(
                    &mut model.ir,
                    DecodeDepth::Geometry,
                    &policy(),
                    0,
                    &mut report,
                )
                .unwrap();
                assert_eq!(model.ir.geometry.bodies.len(), 1);
                assert!(report.losses().is_empty());
            }
        }
    }

    fn configuration_bodies() -> cadmpeg_ir::CadIr {
        let mut ir = cadmpeg_ir::CadIr::empty();
        for id in ["test:model:body#A", "test:model:body#B"] {
            ir.geometry.bodies.push(
                serde_json::from_value(serde_json::json!({"id": id, "kind": "solid"})).unwrap(),
            );
        }
        ir.model.product_definitions.push(
            serde_json::from_value(serde_json::json!({"id": "test:product:definition#0", "kind": "part", "bodies": ["test:model:body#A", "test:model:body#B"], "bom_properties": {}, "storage":{"kind":"embedded"}, "occurrences":[], "instance_bodies":[]}))
            .unwrap(),
        );
        for (ordinal, name, body, active) in [(0, "Short", "A", true), (1, "Tall", "B", false)] {
            ir.model.configurations.push(
                serde_json::from_value(serde_json::json!({"id": format!("test:design:configuration#{ordinal}"), "ordinal": ordinal, "name": name, "active": active, "bodies": [format!("test:model:body#{body}")], "properties": {}, "parameter_overrides": {}, "parameter_values": {}, "feature_states": {}}))
                .unwrap(),
            );
        }
        ir
    }

    #[test]
    fn resolved_configuration_geometry_survives_active_filtering() {
        let mut ir = configuration_bodies();
        let retained = retain_configuration_geometry(&ir);
        drop_inactive_configuration_bodies(&mut ir, &mut Report::default());
        assert_eq!(ir.geometry.bodies.len(), 1);
        assert_eq!(
            retained["Short"].geometry.bodies[0].id.as_str(),
            "test:model:body#A"
        );
        assert_eq!(
            retained["Tall"].geometry.bodies[1].id.as_str(),
            "test:model:body#B"
        );
        ir.model.configurations[1].bodies = None;
        assert!(!retain_configuration_geometry(&ir).contains_key("Tall"));
    }

    #[test]
    fn inactive_configuration_bodies_are_left_out_and_reported() {
        let mut ir = configuration_bodies();
        let mut report = Report::default();
        drop_inactive_configuration_bodies(&mut ir, &mut report);
        assert_eq!(ir.geometry.bodies.len(), 1);
        assert_eq!(ir.geometry.bodies[0].id.as_str(), "test:model:body#A");
        assert_eq!(ir.model.product_definitions[0].bodies.len(), 1);
        assert_eq!(
            ir.model.product_definitions[0].bodies[0],
            ir.geometry.bodies[0].id
        );
        assert_eq!(report.losses().len(), 1);
        let loss = &report.losses()[0];
        assert_eq!(loss.severity, Severity::Info);
        assert_eq!(loss.subject, "configurations");
        assert_eq!(
            loss.code.as_deref(),
            Some("dutchman/configuration.inactive-bodies-left-out")
        );
        assert_eq!(
            loss.detail,
            "1 body of other configurations left out; converted the saved configuration \"Short\""
        );
        drop_inactive_configuration_bodies(&mut ir, &mut report);
        assert_eq!(report.losses().len(), 1);
    }

    #[test]
    fn bodies_with_unknown_configuration_membership_are_kept() {
        let mut ir = configuration_bodies();
        ir.geometry.bodies.push(
            serde_json::from_value(serde_json::json!({"id": "test:model:body#C", "kind": "solid"}))
                .unwrap(),
        );
        drop_inactive_configuration_bodies(&mut ir, &mut Report::default());
        assert_eq!(ir.geometry.bodies.len(), 2);
        assert_eq!(ir.geometry.bodies[0].id.as_str(), "test:model:body#A");
        assert_eq!(ir.geometry.bodies[1].id.as_str(), "test:model:body#C");
    }

    #[test]
    fn active_configuration_bodies_are_kept_even_when_shared() {
        let mut ir = configuration_bodies();
        ir.model.configurations[1].bodies = ir.model.configurations[0].bodies.clone();
        let source = ir.clone();
        let mut report = Report::default();
        drop_inactive_configuration_bodies(&mut ir, &mut report);
        assert_eq!(ir, source);
        assert!(report.losses().is_empty());
    }

    #[test]
    fn unresolved_active_configuration_bodies_leave_every_body() {
        let mut ir = configuration_bodies();
        ir.model.configurations[0].bodies = None;
        let source = ir.clone();
        let mut report = Report::default();
        drop_inactive_configuration_bodies(&mut ir, &mut report);
        assert_eq!(ir, source);
        assert!(report.losses().is_empty());
    }

    #[test]
    fn two_active_configurations_leave_every_body() {
        let mut ir = configuration_bodies();
        ir.model.configurations[1].active = true;
        let source = ir.clone();
        let mut report = Report::default();
        drop_inactive_configuration_bodies(&mut ir, &mut report);
        assert_eq!(ir, source);
        assert!(report.losses().is_empty());
    }

    #[test]
    fn no_active_configuration_leaves_every_body() {
        let mut ir = configuration_bodies();
        ir.model.configurations[0].active = false;
        let source = ir.clone();
        let mut report = Report::default();
        drop_inactive_configuration_bodies(&mut ir, &mut report);
        assert_eq!(ir, source);
        assert!(report.losses().is_empty());
        ir.model.configurations.clear();
        let source = ir.clone();
        drop_inactive_configuration_bodies(&mut ir, &mut report);
        assert_eq!(ir, source);
        assert!(report.losses().is_empty());
    }

    #[test]
    fn geometry_alone_leaves_no_definition_naming_a_removed_sketch() {
        let mut model = cube();
        model.ir.model.product_definitions.push(
            serde_json::from_value(serde_json::json!({"id": "test:product:definition#0", "kind": "part", "bom_properties": {}, "bodies": [], "storage":{"kind":"embedded"}, "occurrences":[], "instance_bodies":[]}))
            .unwrap(),
        );
        model.ir.model.product_definitions[0].sketches =
            serde_json::from_value(serde_json::json!(["test:model:sketch#0"])).unwrap();
        geometry_only(&mut model.ir);
        assert!(model
            .ir
            .model
            .product_definitions
            .iter()
            .all(|definition| definition.sketches.is_empty()));
    }

    #[test]
    fn decode_gate_accepts_only_history_geometry_failures() {
        for (history, final_model) in [(true, false), (false, true), (true, true)] {
            let mut ir = cadmpeg_ir::examples::unit_cube_with_history_body().unwrap();
            let move_point = |point: &mut cadmpeg_ir::topology::Point| {
                let mut wire = serde_json::to_value(&*point).unwrap();
                wire["position"] = serde_json::json!({"x": 100.0, "y": 100.0, "z": 100.0});
                *point = serde_json::from_value(wire).unwrap();
            };
            if history {
                move_point(&mut ir.model.history_bodies[0].topology.points[0]);
            }
            if final_model {
                move_point(&mut ir.geometry.points[0]);
            }
            let geometry = ir.geometry.clone();
            let mut report = Report::default();
            let result = validate_decoded(&mut ir, DecodeDepth::Design, &policy(), 0, &mut report);
            assert_eq!(result.is_ok(), !final_model, "{result:?}");
            assert_eq!(ir.geometry, geometry);
            if final_model {
                assert!(report.losses().is_empty());
                assert_eq!(ir.model.history_bodies.len(), 1);
            } else {
                assert!(ir.model.history_bodies.is_empty());
                assert_eq!(
                    report
                        .losses()
                        .iter()
                        .filter(|l| l.severity == Severity::Degraded)
                        .count(),
                    1
                );
            }
        }
    }

    #[test]
    fn history_state_exception_is_scoped_and_counts_steps() {
        use cadmpeg_ir::report::check::{Check, Finding};
        for count in [1, 2] {
            for final_error in [false, true] {
                let mut ir = cadmpeg_ir::examples::unit_cube_with_history_body().unwrap();
                if count == 2 {
                    let mut body = ir.model.history_bodies[0].clone();
                    body.id = cadmpeg_ir::ids::HistoryBodyId::mint("test:history-body:nest#second")
                        .unwrap();
                    body.produced_by = Some(
                        cadmpeg_ir::features::FeatureId::mint("test:model:feature#second").unwrap(),
                    );
                    ir.model.history_bodies.push(body);
                }
                let mut findings: Vec<_> = ir
                    .model
                    .history_bodies
                    .iter()
                    .map(|body| Finding {
                        check: Check::GeometricConsistency,
                        rule: cadmpeg_ir::rule_name!("test.geometry"),
                        severity: CadmpegSeverity::Error,
                        message: "synthetic geometric mismatch".into(),
                        entity: None,
                        related: vec![body.id.as_str().to_owned()],
                    })
                    .collect();
                if final_error {
                    let mut finding = findings[0].clone();
                    finding.related.clear();
                    findings.push(finding);
                }
                let mut report = Report::default();
                omit_inconsistent_history_states(&mut ir, &mut findings, &mut report);
                if final_error {
                    assert_eq!(ir.model.history_bodies.len(), count);
                    assert!(report.losses().is_empty());
                    assert!(!findings.is_empty());
                } else {
                    assert!(ir.model.history_bodies.is_empty());
                    assert!(findings.is_empty());
                    assert_eq!(report.losses().len(), count);
                    assert!(report
                        .losses()
                        .iter()
                        .all(|loss| loss.severity == Severity::Degraded
                            && loss.detail.starts_with(&format!("{count} history steps'"))));
                }
            }
        }
    }

    #[test]
    fn geometry_errors_stop_without_discarding_history() {
        let mut model = cube();
        model
            .ir
            .geometry
            .bodies
            .push(model.ir.geometry.bodies[0].clone());
        let error = with_fallback(&mut model.ir, &mut Report::default(), &policy(), 0).unwrap_err();
        assert!(error.to_string().contains("retry was not needed"));
        assert_eq!(error.stage(), Stage::Project);
        let Error::Checks { facts, .. } = error else {
            panic!("expected checks")
        };
        assert!(!facts.retry);
        assert!(facts.findings.values().sum::<u64>() > 0);
    }

    #[test]
    fn mixed_findings_recheck_only_the_existing_geometry() {
        let mut model = cube();
        for ordinal in 0..2 {
            model.ir.model.parameters.push(
                serde_json::from_value(serde_json::json!({"id": format!("test:design:parameter#{ordinal}"), "ordinal": ordinal, "name": "PrivateParameter", "expression": "2 mm", "dependencies": [], "properties": {}}))
                .unwrap(),
            );
        }
        model
            .ir
            .geometry
            .bodies
            .push(model.ir.geometry.bodies[0].clone());
        let error = with_fallback(&mut model.ir, &mut Report::default(), &policy(), 0).unwrap_err();
        assert!(error.to_string().contains("checked as geometry alone"));
        assert!(error.to_string().contains("it still fails them"));
        assert!(model.ir.model.parameters.is_empty());
        let Error::Checks { facts, .. } = error else {
            panic!("expected checks")
        };
        assert!(!facts.retry);
    }

    #[test]
    fn structured_findings_classify_references_and_never_keep_private_text() {
        use cadmpeg_ir::report::check::{Check, Finding};
        let mut model = cube();
        model.ir.geometry.coedges[0].pcurves.clear();
        let curve_id = model.ir.geometry.curves[0].id.clone();
        model.ir.geometry.coedges[0].use_curve = Some(
            serde_json::from_value(serde_json::json!({
                "curve": curve_id, "parameter_range": [0.0, 1.0]
            }))
            .unwrap(),
        );
        let findings = vec![Finding {
            check: Check::ParameterDomain,
            rule: cadmpeg_ir::report::check::RuleName::from_static("eval.parameter-domain"),
            severity: CadmpegSeverity::Error,
            entity: Some(model.ir.geometry.coedges[0].id.to_string()),
            related: Vec::new(),
            message: "PrivateName 123.456 /private/design.f3z".into(),
        }];
        let facts = check_facts(&model.ir, &findings);
        assert!(!facts.retry);
        assert_eq!(facts.findings.get("parameter_domain"), Some(&1));
        assert_eq!(facts.curve_kinds.get("analytic"), Some(&1));
        model.ir.geometry.curves[0].geometry = serde_json::from_value(serde_json::json!({
            "kind": "procedural", "value": {"construction": "test:model:procedural_curve#0"}
        }))
        .unwrap();
        assert_eq!(
            check_facts(&model.ir, &findings)
                .curve_kinds
                .get("procedural"),
            Some(&1)
        );
        model.ir.geometry.curves[0].geometry = cadmpeg_ir::geometry::CurveGeometry::Solved(serde_json::from_value(serde_json::json!({
            "kind": "nurbs", "degree": 1, "knots": [0.0, 0.0, 1.0, 1.0],
            "poles": {"kind": "polynomial", "points": [{"x": 0.0, "y": 0.0, "z": 0.0}, {"x": 1.0, "y": 0.0, "z": 0.0}]},
            "periodic": false
        })).unwrap());
        assert_eq!(
            check_facts(&model.ir, &findings).curve_kinds.get("nurbs"),
            Some(&1)
        );
        assert!(!format!("{facts:?}").contains("PrivateName"));
        let mut warning = findings[0].clone();
        warning.severity = CadmpegSeverity::Warning;
        assert!(check_facts(&model.ir, &[warning]).findings.is_empty());
    }

    #[test]
    fn phase_events_close_on_refusal_and_member_boundaries() {
        use cadmpeg_codec_f3d::F3zMemberObserver;
        use std::sync::{Arc, Mutex};
        type Event = (&'static str, crate::MemberEvent, u64, u64);
        #[derive(Default)]
        struct Events(Mutex<Vec<Event>>);
        impl crate::MemberObserver for Events {
            fn member_event(
                &self,
                _: &str,
                _: crate::MemberEvent,
                _: u64,
                _: Option<&'static str>,
            ) {
            }
            fn phase_event(
                &self,
                phase: &'static str,
                event: crate::MemberEvent,
                ms: u64,
                bytes: u64,
            ) {
                self.0.lock().unwrap().push((phase, event, ms, bytes));
            }
        }
        let events = Arc::new(Events::default());
        let make = || Members {
            phase: std::cell::RefCell::new(Some(Phase::new(
                Some(events.clone()),
                "container_prepare",
                42,
            ))),
            step: Default::default(),
            bytes: 42,
            sink: events.clone(),
            started: Default::default(),
            compose: true,
        };
        drop(make()); // No member callback on a container refusal.
        let members = make();
        members.member_started("PrivateMember.f3d");
        members.member_finished("PrivateMember.f3d", Ok(()));
        drop(members);
        let events = events.0.lock().unwrap();
        assert_eq!(events.len(), 6);
        for pair in events.as_chunks::<2>().0 {
            assert_eq!(pair[0].0, pair[1].0);
            assert_eq!(pair[0].1, crate::MemberEvent::Start);
            assert_eq!(pair[1].1, crate::MemberEvent::Finish);
            assert_eq!(pair[1].3, 42);
        }
        assert_eq!(events[4].0, "container_compose");
    }

    #[test]
    fn member_observer_times_repeated_decodes_and_sends_categories_only() {
        use crate::{MemberEvent, MemberObserver};
        use cadmpeg_codec_f3d::F3zMemberObserver;
        use std::sync::{Arc, Mutex};
        type Event = (String, MemberEvent, u64, Option<&'static str>);
        #[derive(Default)]
        struct Events(Mutex<Vec<Event>>);
        impl MemberObserver for Events {
            fn member_event(
                &self,
                path: &str,
                event: MemberEvent,
                ms: u64,
                code: Option<&'static str>,
            ) {
                self.0.lock().unwrap().push((path.into(), event, ms, code));
            }
        }
        let events = Arc::new(Events::default());
        let observer = Members {
            phase: Default::default(),
            step: Default::default(),
            bytes: 100,
            sink: events.clone(),
            started: Default::default(),
            compose: true,
        };
        observer.member_started("ZebraWidget.f3d");
        std::thread::sleep(std::time::Duration::from_millis(2));
        observer.member_finished(
            "ZebraWidget.f3d",
            Err(&CodecError::Malformed("Secret decoder message".into())),
        );
        observer.member_started("ZebraWidget.f3d");
        observer.member_finished("ZebraWidget.f3d", Ok(()));
        let events = events.0.lock().unwrap();
        assert_eq!(events.len(), 4);
        assert_eq!(events[0].1, MemberEvent::Start);
        assert_eq!(events[1].1, MemberEvent::Fail);
        assert!(events[1].2 >= 2);
        assert_eq!(events[1].3, Some("malformed"));
        assert_eq!(events[2].1, MemberEvent::Start);
        assert_eq!(events[3].1, MemberEvent::Finish);
        assert_eq!(events[3].3, None);
        assert!(observer.started.borrow().is_empty());
    }

    /// A synthetic Fusion archive: copies of `generated_unit_cube.f3d` under made-up names,
    /// with cadmpeg's public F3Z recipe (a `Manifest.json` naming the root and an empty
    /// `DesignDescription.json`).
    fn archive(root: &str, members: &[(&str, &[u8])], method: zip::CompressionMethod) -> Vec<u8> {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default().compression_method(method);
        for (name, bytes) in members {
            zip.start_file(*name, options).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.start_file("Manifest.json", options).unwrap();
        zip.write_all(format!(r#"{{"root":"{root}"}}"#).as_bytes())
            .unwrap();
        zip.start_file("DesignDescription.json", options).unwrap();
        zip.write_all(b"{}").unwrap();
        zip.finish().unwrap().into_inner()
    }

    fn unit_cube() -> Vec<u8> {
        std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/generated_unit_cube.f3d"
        ))
        .unwrap()
    }

    /// The same model, report and source fidelity, or the same refusal.
    fn assert_same_read(
        serial: &Result<cadmpeg_ir::codec::DecodeResult, DecodeFailure>,
        parallel: &Result<cadmpeg_ir::codec::DecodeResult, DecodeFailure>,
    ) {
        match (serial, parallel) {
            (Ok(serial), Ok(parallel)) => {
                assert_eq!(
                    serde_json::to_vec(serial.ir()).unwrap(),
                    serde_json::to_vec(parallel.ir()).unwrap()
                );
                assert_eq!(
                    serde_json::to_vec(serial.report()).unwrap(),
                    serde_json::to_vec(parallel.report()).unwrap()
                );
                assert!(serial == parallel, "source fidelity differs");
            }
            (Err(serial), Err(parallel)) => assert_eq!(serial.to_string(), parallel.to_string()),
            _ => panic!("serial and parallel reads differ: {serial:?}, {parallel:?}"),
        }
    }

    #[test]
    fn parallel_archive_reading_matches_the_serial_read() {
        let cube = unit_cube();
        let other: &[u8] = b"not a Fusion design";
        let spares: [(&str, &[u8]); 4] = [
            ("Root.f3d", &cube),
            ("Spare A.f3d", &cube),
            ("Spare B.f3d", &cube),
            ("Unreadable.f3d", other),
        ];
        let archives = [
            (
                true,
                archive("Root.f3d", &spares, zip::CompressionMethod::Stored),
            ),
            (
                true,
                archive("Root.f3d", &spares, zip::CompressionMethod::Deflated),
            ),
            (
                false,
                archive("Unreadable.f3d", &spares, zip::CompressionMethod::Deflated),
            ),
            // A root that places two designs, beside one it never uses.
            (true, referencing_archive(true)),
        ];
        let options = DecodeOptions {
            depth: DecodeDepth::Design,
            policy: policy(),
            strictness: cadmpeg_ir::report::strictness::Strictness::default(),
        };
        for (reads, bytes) in &archives {
            let serial = cadmpeg_codec_f3d::F3dCodec.decode(&mut Cursor::new(bytes), &options);
            assert_eq!(serial.is_ok(), *reads, "{serial:?}");
            for workers in [1, 2, 4] {
                for _ in 0..2 {
                    let parallel = decode_archive_parallel(bytes, &options, limits(workers), None)
                        .expect("an archive session");
                    assert_same_read(&serial, &parallel);
                }
            }
        }
        // The placed designs really are merged, so the comparison covers composition.
        let serial = cadmpeg_codec_f3d::F3dCodec
            .decode(&mut Cursor::new(referencing_archive(true)), &options)
            .unwrap();
        assert!(
            serial
                .report()
                .notes
                .iter()
                .any(|note| note == "merged 2 external occurrence(s) from the f3z archive"),
            "{:?}",
            serial.report().notes
        );
        // A single design is not an archive session; the serial read takes it.
        assert!(decode_archive_parallel(&cube, &options, limits(2), None).is_none());
    }

    /// An explicit worker count with no budget for held results.
    fn limits(workers: usize) -> Option<ArchiveLimits> {
        Some(ArchiveLimits {
            workers,
            retained: u64::MAX,
        })
    }

    /// A copy of the unit cube design whose redirections stream places `targets`, written
    /// as cadmpeg's public F3Z test recipe writes one.
    fn with_references(design: &[u8], own: &str, targets: &[&str]) -> Vec<u8> {
        use std::io::{Read, Write};
        let mut source = zip::ZipArchive::new(Cursor::new(design)).unwrap();
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for index in 0..source.len() {
            let mut entry = source.by_index(index).unwrap();
            let name = entry.name().unwrap().into_owned();
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            zip.start_file(name, options).unwrap();
            zip.write_all(&bytes).unwrap();
        }
        let mut designs = vec![format!(
            r#"{{"file-version":1,"targetFileName":"{own}","displayName":"root","lineageUrn":"urn:x:lineage:Root","versionUrn":"urn:x:file:Root?version=1"}}"#
        )];
        let mut references = Vec::new();
        for (n, target) in targets.iter().enumerate() {
            designs.push(format!(
                r#"{{"file-version":1,"targetFileName":"{target}","displayName":"c{n}","lineageUrn":"urn:x:lineage:K{n}","versionUrn":"urn:x:file:K{n}?version=1"}}"#
            ));
            references.push(format!(
                r#"{{"from":"{own}","relativePath":"{target}","type":"XREF","properties":[{{"neutronRole":{{"value":"aaaabbbb-cccc-dddd-eeee-ffff0000111{n}","dataType":"STRING"}}}},{{"neutronData":{{"value":"aaaabbbb-cccc-dddd-eeee-ffff0000111{n}","dataType":"STRING"}}}}]}}"#
            ));
        }
        let json = format!(
            r#"{{"name":"RedirectionsStream","schema-version":0,"designs":[{}],"references":[{}]}}"#,
            designs.join(","),
            references.join(",")
        );
        zip.start_file("RedirectionsStream.dat", options).unwrap();
        zip.write_all(json.as_bytes()).unwrap();
        zip.finish().unwrap().into_inner()
    }

    /// An archive whose root places two leaf designs, with an unused spare design when
    /// `spare` is set.
    fn referencing_archive(spare: bool) -> Vec<u8> {
        let cube = unit_cube();
        let root = with_references(&cube, "Root.f3d", &["Leaf A.f3d", "Leaf B.f3d"]);
        let mut members: Vec<(&str, &[u8])> = vec![
            ("Root.f3d", &root),
            ("Leaf A.f3d", &cube),
            ("Leaf B.f3d", &cube),
        ];
        if spare {
            members.push(("Spare.f3d", &cube));
        }
        archive("Root.f3d", &members, zip::CompressionMethod::Deflated)
    }

    #[test]
    fn archive_links_use_resolved_occurrence_placements() {
        let mut report = Report::default();
        let model = crate::read_bytes(
            Format::FusionMultiDocument,
            Path::new("synthetic.f3z"),
            &referencing_archive(false),
            &mut report,
        )
        .unwrap();
        // Exercise the resolved archive tree independently of native decoder findings.
        // Explicit placement refusals are covered by unproven_positions_are_not_counted_as_placed.
        let mut report = Report::default();
        let components = crate::assembly::local(
            &model,
            &Default::default(),
            1,
            crate::PartPositions::FirstPlaced,
            &mut report,
        );
        let crate::assembly::Components::Assembly(assembly) = components else {
            panic!("expected the synthetic archive's assembly");
        };
        assert!(assembly.completeness().is_complete());
        assert!(assembly.completeness().placed >= 3);
    }

    #[test]
    fn parallel_archive_phases_stay_paired_with_one_composition() {
        use crate::{MemberEvent, MemberObserver};
        use std::sync::{Arc, Mutex};
        #[derive(Debug, Clone, PartialEq)]
        enum Event {
            Phase(&'static str, MemberEvent),
            Member(String, MemberEvent),
        }
        #[derive(Default)]
        struct Events(Mutex<Vec<Event>>);
        impl MemberObserver for Events {
            fn phase_event(&self, phase: &'static str, event: MemberEvent, _: u64, _: u64) {
                self.0.lock().unwrap().push(Event::Phase(phase, event));
            }
            fn member_event(
                &self,
                path: &str,
                event: MemberEvent,
                _: u64,
                _: Option<&'static str>,
            ) {
                self.0
                    .lock()
                    .unwrap()
                    .push(Event::Member(path.into(), event));
            }
        }
        let cube = unit_cube();
        let bytes = archive(
            "Root.f3d",
            &[
                ("Root.f3d", &cube),
                ("Spare A.f3d", &cube),
                ("Spare B.f3d", &cube),
            ],
            zip::CompressionMethod::Deflated,
        );
        let events = Arc::new(Events::default());
        let members = std::rc::Rc::new(Members {
            phase: std::cell::RefCell::new(Some(Phase::new(
                Some(events.clone()),
                "container_prepare",
                bytes.len() as u64,
            ))),
            step: Default::default(),
            bytes: bytes.len() as u64,
            sink: events.clone(),
            started: Default::default(),
            compose: true,
        });
        let options = DecodeOptions {
            depth: DecodeDepth::Design,
            policy: policy(),
            strictness: cadmpeg_ir::report::strictness::Strictness::default(),
        };
        let read = decode_archive_parallel(&bytes, &options, limits(3), Some(&members));
        assert!(matches!(read, Some(Ok(_))), "{read:?}");
        drop(members);
        let events = events.0.lock().unwrap();
        let position = |wanted: &Event| events.iter().position(|event| event == wanted).unwrap();
        let prepared = position(&Event::Phase("container_prepare", MemberEvent::Finish));
        let composing = position(&Event::Phase("container_compose", MemberEvent::Start));
        for name in ["Root.f3d", "Spare A.f3d", "Spare B.f3d"] {
            let start = position(&Event::Member(name.into(), MemberEvent::Start));
            let finish = position(&Event::Member(name.into(), MemberEvent::Finish));
            assert!(
                prepared < start && start < finish && finish < composing,
                "{events:?}"
            );
        }
        for phase in ["container_prepare", "container_compose"] {
            let count = |event| {
                events
                    .iter()
                    .filter(|seen| **seen == Event::Phase(phase, event))
                    .count()
            };
            assert_eq!(count(MemberEvent::Start), 1, "{events:?}");
            assert_eq!(count(MemberEvent::Finish), 1, "{events:?}");
        }
        assert_eq!(
            events.last(),
            Some(&Event::Phase("container_compose", MemberEvent::Finish))
        );
    }

    #[test]
    fn archive_workers_follow_designs_and_memory() {
        const GIB: u64 = 1 << 30;
        let cube = unit_cube();
        let other: &[u8] = b"not a Fusion design";
        let bytes = archive(
            "Root.f3d",
            &[
                ("Root.f3d", &cube),
                ("Spare.f3d", &cube),
                ("Unreadable.f3d", other),
            ],
            zip::CompressionMethod::Stored,
        );
        let arena = DecodeArena::new();
        let policy = policy();
        let (ctx, root) = DecodeContext::from_root_bytes(&bytes, &arena, &policy).unwrap();
        let session = cadmpeg_codec_f3d::F3dCodec
            .open_archive(&ctx, root)
            .unwrap();
        let members = session.members();
        let cpus = std::thread::available_parallelism().map_or(1, usize::from);
        // At most two automatic workers, and never more than the readable designs.
        assert_eq!(
            archive_workers(members, Some(1), Some(64 * GIB)),
            cpus.min(2)
        );
        assert_eq!(archive_workers(members, Some(1), None), cpus.min(2));
        // A design too large to estimate, or too large for two peaks, reads serially.
        assert_eq!(archive_workers(members, None, Some(64 * GIB)), 1);
        assert_eq!(archive_workers(members, Some(GIB), Some(16 * GIB)), 1);
        assert_eq!(archive_workers(&members[..1], Some(1), Some(64 * GIB)), 1);
    }

    #[test]
    fn parallel_archive_reading_keeps_held_results_within_their_budget() {
        use crate::{MemberEvent, MemberObserver};
        use std::sync::{Arc, Mutex};
        #[derive(Default)]
        struct Started(Mutex<Vec<String>>);
        impl MemberObserver for Started {
            fn member_event(
                &self,
                path: &str,
                event: MemberEvent,
                _: u64,
                _: Option<&'static str>,
            ) {
                if event == MemberEvent::Start {
                    self.0.lock().unwrap().push(path.into());
                }
            }
        }
        let bytes = referencing_archive(false);
        let options = DecodeOptions {
            depth: DecodeDepth::Design,
            policy: policy(),
            strictness: cadmpeg_ir::report::strictness::Strictness::default(),
        };
        let arena = DecodeArena::new();
        let (ctx, root) = DecodeContext::from_root_bytes(&bytes, &arena, &options.policy).unwrap();
        let session = cadmpeg_codec_f3d::F3dCodec
            .open_archive(&ctx, root)
            .unwrap();
        let member_bytes: u64 = session
            .members()
            .iter()
            .map(cadmpeg_codec_f3d::F3zMember::byte_size)
            .sum();
        let held: Vec<u64> = session
            .members()
            .iter()
            .map(|member| {
                session
                    .decode_member(member.id())
                    .unwrap()
                    .retained_bytes_estimate()
                    .unwrap()
                    * ARCHIVE_RETAINED_FACTOR
            })
            .collect();
        let all_held: u64 = held.iter().sum();
        // Only designs report a start; the archive's other entries are read silently.
        let designs = session
            .members()
            .iter()
            .filter(|member| *member.kind() == cadmpeg_codec_f3d::F3zMemberKind::Design)
            .count();
        assert_eq!(designs, 3);
        // The root's held result alone passes a budget that fits every design's bytes.
        assert!(held[0] > member_bytes, "{held:?} {member_bytes}");
        let read = |workers: usize, retained: u64| {
            let started = Arc::new(Started::default());
            let members = std::rc::Rc::new(Members {
                phase: std::cell::RefCell::new(Some(Phase::new(
                    Some(started.clone()),
                    "container_prepare",
                    bytes.len() as u64,
                ))),
                step: Default::default(),
                bytes: bytes.len() as u64,
                sink: started.clone(),
                started: Default::default(),
                compose: true,
            });
            let read = decode_archive_parallel(
                &bytes,
                &options,
                Some(ArchiveLimits { workers, retained }),
                Some(&members),
            );
            let started = started.0.lock().unwrap().clone();
            (read, started)
        };
        // Designs whose own bytes pass the budget are left to the serial read undecoded.
        let (parallel, started) = read(2, member_bytes - 1);
        assert!(parallel.is_none());
        assert!(started.is_empty(), "{started:?}");
        // Once the held results pass the budget, the workers stop taking designs.
        let (parallel, started) = read(1, member_bytes);
        assert!(parallel.is_none());
        assert_eq!(started.len(), 1, "{started:?}");
        for workers in [1, 2, 4] {
            let (parallel, _) = read(workers, all_held - 1);
            assert!(parallel.is_none());
        }
        // A budget that holds every result reads in parallel, the same as the serial read.
        let serial = cadmpeg_codec_f3d::F3dCodec.decode(&mut Cursor::new(&bytes), &options);
        for workers in [1, 2, 4] {
            let (parallel, started) = read(workers, all_held);
            assert_same_read(&serial, &parallel.expect("a parallel read"));
            assert_eq!(started.len(), designs, "{started:?}");
        }
    }

    #[test]
    fn parallel_archive_reading_needs_every_design_used() {
        let used = |bytes: &[u8]| {
            let arena = DecodeArena::new();
            let policy = policy();
            let (ctx, root) = DecodeContext::from_root_bytes(bytes, &arena, &policy).unwrap();
            let session = cadmpeg_codec_f3d::F3dCodec
                .open_archive(&ctx, root)
                .unwrap();
            archive_designs_all_used(session.members())
        };
        assert!(used(&referencing_archive(false)));
        // The serial read never decodes a design the root does not reach.
        assert!(!used(&referencing_archive(true)));
        let cube = unit_cube();
        let lone = archive(
            "Root.f3d",
            &[("Root.f3d", &cube), ("Notes.txt", b"text")],
            zip::CompressionMethod::Stored,
        );
        assert!(used(&lone));
    }

    #[test]
    fn archive_retained_budget_keeps_the_margin_and_worker_peaks() {
        const GIB: u64 = 1 << 30;
        assert_eq!(archive_retained_budget(None, 2, GIB), None);
        // 64 GiB keeps a 16 GiB margin and two 1 GiB peaks.
        assert_eq!(
            archive_retained_budget(Some(64 * GIB), 2, GIB),
            Some(46 * GIB)
        );
        assert_eq!(archive_retained_budget(Some(2 * GIB), 2, GIB), Some(0));
        assert_eq!(archive_member_peak(1), ARCHIVE_MEMBER_PEAK_FLOOR);
        assert_eq!(archive_member_peak(u64::MAX), u64::MAX);
    }
}
