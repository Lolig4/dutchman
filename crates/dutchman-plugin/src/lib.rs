//! The same CADIR and SolidCraft writer pipeline as the CLI, with host-owned file access.
#[cfg(target_arch = "wasm32")]
mod adapter;
// The guest's evaluator over the host's `evaluate` import, and its tests.
#[cfg(any(test, target_arch = "wasm32"))]
mod evaluator;
mod notice;
mod preflight;
#[cfg(any(test, target_arch = "wasm32"))]
mod progress;
mod report;
pub mod settings;
mod stand_up;

use dutchman_core::{Error, Format, Report, Writer};
use dutchman_solidcraft::{SolidCraftEvaluator, SolidCraftVersion, SolidCraftWriter, Verification};
use std::path::{Path, PathBuf};

mod limits;
pub use limits::{CHUNK_BYTES, MAX_OUTPUT_BYTES, MAX_REPORT_BYTES};
#[cfg(test)]
mod tests;

/// What the report says when the Keep editable history option is off: the plugin's own
/// option, not the command line's `--import-only`.
pub const EDITABLE_HISTORY_OFF: &str = "Keep editable history is turned off";

/// The manifest property that asks for read access to a folder of part files; the grant
/// SolidCraft hands the plugin is named after it.
pub const PARTS_FOLDER: &str = "parts_folder";

mod options;
mod report_catalog;
pub use options::{Options, UpAxis};
mod supported;

pub fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 255
        || matches!(name, "." | "..")
        || name.contains(['/', '\\', ':', '\0'])
    {
        return Err("Choose a named CAD file without folder components".into());
    }
    Ok(())
}

/// Resolve stored part paths within the input folder, preferring the longest matching
/// path suffix and nearest referring folder. The host enforces the folder grant.
pub fn resolve(stored: &str, folder: &Path, exists: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    const MAX_COMPONENTS: usize = 64;
    const MAX_PATH_BYTES: usize = 4096;
    let safe = |name: &str| {
        !name.is_empty()
            && name.len() <= MAX_PATH_BYTES
            && !name.contains('\\')
            && name.split('/').count() <= MAX_COMPONENTS
            && name
                .split('/')
                .all(|p| !p.is_empty() && !p.starts_with('.') && !p.contains([':', '\0']))
    };
    let normalized = stored.replace('\\', "/");
    let mut components: Vec<_> = normalized.rsplit('/').take(MAX_COMPONENTS).collect();
    components.reverse();
    let folder = PathBuf::from(folder.to_string_lossy().replace('\\', "/"));
    let folders: Vec<_> = folder
        .ancestors()
        .take(MAX_COMPONENTS)
        .filter(|p| p.as_os_str().is_empty() || safe(&p.to_string_lossy()))
        .collect();
    for start in 0..components.len() {
        let tail = components.get(start..).unwrap_or_default().join("/");
        if !safe(&tail) {
            continue;
        }
        for folder in &folders {
            let joined = folder.join(&tail);
            let candidate = PathBuf::from(joined.to_string_lossy().replace('\\', "/"));
            if safe(&candidate.to_string_lossy()) && exists(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

pub fn convert(
    name: &str,
    options: Options,
    reader: &dutchman_core::source::SourceReader<'_>,
    resolve: &dyn Fn(&str, &Path) -> Option<PathBuf>,
    evaluator: Option<std::sync::Arc<dyn SolidCraftEvaluator>>,
) -> Result<(Vec<u8>, String), Error> {
    convert_with_progress(name, options, reader, resolve, evaluator, None)
}

/// [`convert`] that also reports decoding, history mapping and checks, feature by feature,
/// to `progress`. The result is the same.
pub fn convert_with_progress(
    name: &str,
    options: Options,
    reader: &dutchman_core::source::SourceReader<'_>,
    resolve: &dyn Fn(&str, &Path) -> Option<PathBuf>,
    evaluator: Option<std::sync::Arc<dyn SolidCraftEvaluator>>,
    progress: Option<&dutchman_core::Progress<'_>>,
) -> Result<(Vec<u8>, String), Error> {
    validate_name(name).map_err(Error::Decode)?;
    let path = Path::new(name);
    let format =
        Format::from_path(path).ok_or_else(|| Error::UnknownFormat { path: path.into() })?;
    if !supported::supports(format) {
        return Err(Error::NotSupportedYet { format });
    }
    let bytes = reader(path, dutchman_core::MAX_INPUT_BYTES)?;
    preflight::check(
        format,
        bytes.len() as u64,
        std::io::Cursor::new(&bytes),
        options.editable_history,
    )?;
    let main_bytes = std::cell::RefCell::new(Some(bytes));
    let checked_reader = |requested: &Path, limit| {
        if requested == path {
            main_bytes
                .borrow_mut()
                .take()
                .ok_or_else(|| Error::Decode("Main file requested more than once".into()))
        } else {
            reader(requested, limit)
        }
    };
    let mut report = Report::default();
    let model = dutchman_core::source::read_with_progress(
        format,
        path,
        options.include_hidden_bodies,
        dutchman_core::PartPositions::Smart,
        &checked_reader,
        resolve,
        &mut report,
        progress,
    )?;
    let mut design = Vec::new();
    // With the host's evaluator, the history is checked in SolidCraft itself, in a private
    // session apart from every open design, before stand-up below; without one it stays
    // unverified and hidden, as before. The trait doesn't discover the host's release.
    let writer = SolidCraftWriter::new()
        .threads(1)
        .target_version(Some(SolidCraftVersion::default()))
        .hide_unverified_history(true)
        .caller_orients()
        .import_only(!options.editable_history)
        .import_only_reason(EDITABLE_HISTORY_OFF);
    let writer = match evaluator {
        Some(evaluator) => writer.evaluator(evaluator).verification(Verification::Auto),
        None => writer.verification(Verification::Off),
    };
    writer.write_with_progress(&model, &mut design, &mut report, progress)?;
    // The rotation is applied to the written design, so the writer leaves it to this choice.
    let orientation = match options.up_axis {
        UpAxis::Auto => dutchman_core::Orientation::Auto,
        UpAxis::AsIs => dutchman_core::Orientation::KeepAxes,
        UpAxis::StandUp => dutchman_core::Orientation::StandUp,
    };
    let found = report
        .up_axis()
        .map(|up| up.found.clone())
        .unwrap_or_default();
    let stands_up = orientation.stands_up(&found);
    report.record_orientation(orientation, stands_up);
    if report
        .up_axis()
        .is_some_and(dutchman_core::UpAxisReport::worth_stating)
    {
        report.push_at(
            dutchman_core::Stage::Write,
            dutchman_core::Severity::Info,
            "orientation",
            orientation.sentence(&found),
        );
    }
    if stands_up {
        design = stand_up::apply(&design)?;
    }
    if design.len() > MAX_OUTPUT_BYTES {
        return Err(Error::Encode(
            "Converted design exceeds 256 MiB; convert fewer parts at once".into(),
        ));
    }
    Ok((
        design,
        report::encode_locale(
            &report,
            format == Format::OnshapeBundle,
            report_catalog::host_locale(options.locale.as_deref()),
        )?,
    ))
}
