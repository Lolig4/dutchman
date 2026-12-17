//! User-facing notices; source archive paths never reach the host's notice.
#[cfg(any(test, target_arch = "wasm32"))]
use dutchman_core::{Error, Format};

/// Formats whose parts are separate files beside the assembly.
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn needs_part_folder(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    lower.ends_with(".iam") || lower.ends_with(".sldasm") || lower.ends_with(".asm")
}

/// One plain line: what the plugin can't do here, then the app and where to get it.
pub(crate) fn needs_app(cant: &str) -> String {
    format!(
        "{cant} Use the Dutchman app: {}",
        crate::preflight::DOWNLOAD
    )
}

/// The plugin opens an Onshape download; it cannot make one. Said with every opened Onshape file.
pub(crate) fn onshape_needs_app() -> String {
    needs_app("The plugin can only open a copy of an Onshape document that was already downloaded (a .onshape-bundle file); it can't download from Onshape or open an Onshape link. The app fetches your Onshape documents, with or without an Onshape API key (CAD Lifeboat, no keys needed).")
}

/// Said with a converted design that left out parts the file only links to.
pub(crate) fn missing_parts_need_app() -> String {
    needs_app("The plugin can't look for or download the missing parts: it reads only the file you opened and the folder you gave it. The app can read whole folders and zips, follow Fusion and Google Drive links, and export from Fusion.")
}

/// Said for a file the plugin does not convert. A link and a circuit board are named as such.
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn unsupported_needs_app(file_name: &str, format: Option<Format>) -> String {
    let lower = file_name.to_ascii_lowercase();
    let link = [".url", ".webloc", ".desktop", ".html", ".htm", ".txt"]
        .iter()
        .any(|extension| lower.ends_with(extension));
    let board = format == Some(Format::ModuleBoard);
    needs_app(if link {
        "The plugin can't open a link or download anything: it opens only a CAD file on your computer. The app fetches Onshape, Fusion, and Google Drive links."
    } else if board {
        "The plugin can't open circuit boards. The app converts electronics boards."
    } else {
        "The plugin opens only Fusion, Inventor, SolidWorks, and FreeCAD files and downloaded Onshape files, one file at a time. The app opens more formats, whole folders, and batches."
    })
}

/// Said when a file, or the design made from it, is past a size the plugin handles.
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn size_needs_app() -> String {
    needs_app("The plugin can't take a file or a result this large.")
}

/// Said when an assembly reads more files than the plugin allows.
#[cfg(target_arch = "wasm32")]
pub(crate) fn many_files_need_app() -> String {
    needs_app("The plugin reads at most 4096 files for one assembly.")
}

/// Said when SolidCraft refuses the plugin's read of the folder beside the opened file. It
/// names the grant, what it is for, and how to give it; the host's own wording follows.
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn folder_access(file_name: &str, host: &str) -> String {
    let what = if needs_part_folder(file_name) {
        "an assembly's part files are separate files in that folder"
    } else {
        "the design refers to other files in that folder"
    };
    format!(
        "Dutchman needs read access to the folder that holds {file_name}: {what}. It reads only that folder, never writes, and never looks elsewhere. Give it that access by approving \"read access to the input folder\" when you install Dutchman (Preferences > Plugins > Install plugin...), keep the parts beside the assembly, then open the file again. {} SolidCraft said: {host}",
        needs_app("The plugin can't read a folder SolidCraft has not allowed it to.")
    )
}

/// The `dutchman.convert/1` report of a failed conversion, the shape the Dutchman app writes to
/// `<name>.failed.json`: the input, and the error with its kind, stage and reason codes. Archive
/// paths are left out of the message as everywhere else in the plugin.
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn failure_report(file_name: &str, error: &Error) -> serde_json::Value {
    let path = std::path::Path::new(file_name);
    let format = dutchman_core::Format::from_path(path);
    let mut fields = serde_json::json!({
        "message": plain(&error.to_string()).chars().take(1500).collect::<String>(),
        "stage": error.stage().id(),
        "upstream": error.upstream(),
        "kind": error.kind(),
    });
    if let (Some(cause), Some(object)) = (error.cause(), fields.as_object_mut()) {
        object.insert("cause".into(), serde_json::json!(cause));
    }
    serde_json::json!({
        "schema": "dutchman.convert/1",
        "ok": false,
        "input": {
            "path": file_name,
            "format": format.map(dutchman_core::Format::id),
            "format_name": format.map(dutchman_core::Format::name),
            "program": format.map(dutchman_core::Format::family),
            "extension": dutchman_core::Format::source_extension(path),
            "words": format.map(dutchman_core::Format::words),
        },
        "error": fields,
    })
}

/// What a person sees when `file_name` fails: the plain reason and the help links, then the full
/// failure report in the text itself. The host gives a plugin no clipboard and no file to write,
/// so the message is the only place the report can travel; it says how to get the same report
/// as a file from the Dutchman app.
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn failure_in(file_name: &str, error: &Error) -> String {
    let base = failure(error);
    // A size refusal is one plain line that points to the app; the report adds nothing to it.
    if matches!(error, Error::MemoryBudget(_) | Error::EmptyExport(_)) {
        return base;
    }
    let stem = std::path::Path::new(file_name).file_stem().map_or_else(
        || file_name.to_owned(),
        |s| s.to_string_lossy().into_owned(),
    );
    let report = failure_report(file_name, error);
    format!(
        "{base}\n\nFull report ({stem}.failed.json, the dutchman.convert/1 report with its reason codes; the Dutchman app writes the same file when you open {file_name} in it: {DOWNLOAD}):\n{report}",
        DOWNLOAD = crate::preflight::DOWNLOAD
    )
}

/// Said when SolidCraft refuses a read of the folder the person picked for the parts. It names
/// the grant (the Parts folder field), what it is for, and how to give it.
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn parts_folder_access(file_name: &str, host: &str) -> String {
    format!(
        "Dutchman needs read access to the parts folder for {file_name}, and SolidCraft has not granted it. Pick the folder in the \"Folder with the parts\" field when you open the file (Browse...), or leave that field empty to read the folder that holds {file_name} instead. A saved or scripted value does not grant access: the folder has to be picked or edited in the dialog. Dutchman only reads that folder, never writes, and never looks elsewhere. {} SolidCraft said: {host}",
        needs_app("The plugin can't read a folder SolidCraft has not allowed it to.")
    )
}

pub(crate) const QUESTION: &str = "Is there a problem? Is something missing?";
pub(crate) fn help() -> String {
    let policy: serde_json::Value =
        serde_json::from_str(include_str!("../../dutchman/assets/report-policy.json"))
            .unwrap_or_default();
    let invite = policy
        .get("inviteUrl")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let user = policy
        .get("dutchyUserId")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    format!("{QUESTION}\nJoin our Discord server: {invite}\nDM Dutchy: https://discord.com/users/{user}\nGitHub issue: {}", dutchman_core::FILE_DID_NOT_CONVERT)
}

/// Keep readable feature names while replacing archive paths and opaque byte records.
pub(crate) fn plain(text: &str) -> String {
    dutchman_core::counted_text(&dutchman_core::clean_refusal(text))
        .split_whitespace()
        .map(|word| {
            if word.contains('/')
                || word.contains('\\')
                || word.contains("BlobParts")
                || word.contains("BulkStream.dat")
            {
                word.split(['/', '\\'])
                    .find(|part| {
                        let lower = part
                            .trim_matches(['\'', '"', ':', ',', ';'])
                            .to_ascii_lowercase();
                        [
                            ".f3d",
                            ".f3z",
                            ".ipt",
                            ".iam",
                            ".sldprt",
                            ".sldasm",
                            ".par",
                            ".psm",
                            ".asm",
                            ".fcstd",
                            ".onshape-bundle",
                            ".onshapebundle",
                        ]
                        .iter()
                        .any(|extension| lower.ends_with(extension))
                    })
                    .map(|part| part.trim_matches(['\'', '"', ':', ',', ';']).to_owned())
                    .unwrap_or_else(|| "a part of the design".to_owned())
            } else {
                word.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The line that sends a person to the app when the plugin itself is the limit. A refusal for
/// size already carries it; a file the plugin does not open, and a size past what it takes, get it.
#[cfg(any(test, target_arch = "wasm32"))]
fn app_line(error: &Error) -> Option<String> {
    match error {
        Error::NotSupportedYet { format } => Some(unsupported_needs_app("", Some(*format))),
        Error::UnknownFormat { path } => Some(unsupported_needs_app(
            &path.to_string_lossy(),
            Format::from_path(path),
        )),
        Error::Module(_) => Some(unsupported_needs_app("", Some(Format::ModuleBoard))),
        Error::TooLarge { .. } => Some(size_needs_app()),
        Error::Encode(reason) if reason.contains("exceeds") => Some(size_needs_app()),
        _ => None,
    }
}

#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn failure(error: &Error) -> String {
    let reason = match error {
        Error::MemoryBudget(reason) | Error::EmptyExport(reason) => reason.clone(),
        Error::Decode(reason)
        | Error::Encode(reason)
        | Error::Assembly(reason)
        | Error::Restate(reason) => plain(reason),
        _ => plain(&error.to_string()),
    };
    // A reason can quote a whole record; the person needs the start of it.
    let reason: String = reason.chars().take(2000).collect();
    let reason = match app_line(error) {
        Some(line) => format!("{reason}\n\n{line}"),
        None => reason,
    };
    let intro = if matches!(error, Error::MemoryBudget(_) | Error::EmptyExport(_)) {
        ""
    } else {
        "If this file opens in the app that made it, it's a bug in Dutchman. Help us fix it:\n"
    };
    format!("{reason}\n\n{intro}{}", help())
}
