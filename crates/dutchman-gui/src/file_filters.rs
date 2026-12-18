//! Native dialog filters share the detection and formats-table metadata.
use std::collections::BTreeSet;

use dutchman_core::{module, Format};

/// The programs and formats whose designs Dutchman converts, from the format registry in its
/// order, each named once: drawings, IGES and the ambiguous `.prt` (recognized, not converted)
/// are left out, and a shared name such as "Creo or NX" counts as its programs.
pub(crate) fn drop_zone_families() -> Vec<String> {
    let mut families: Vec<String> = Vec::new();
    for format in Format::ALL {
        if format.is_drawing() || format.needs_module() || !format.reads_geometry() {
            continue;
        }
        let family = format.family();
        for name in family.split(" or ") {
            if !families.iter().any(|known| known == name) {
                families.push(name.to_owned());
            }
        }
    }
    families
}

/// The drop zone's list of what it converts, generated from the format registry.
pub(crate) fn drop_zone_formats() -> String {
    let families = drop_zone_families();
    if crate::i18n::current_locale() == crate::i18n::Locale::De {
        match families.split_last() {
            Some((last, rest)) if !rest.is_empty() => crate::i18n::format(
                crate::i18n::current_locale(),
                crate::i18n::Text::FormatListAnd,
                &[("programs", &rest.join(", ")), ("last", last)],
            ),
            _ => families.concat(),
        }
    } else {
        dutchman_core::join_list(&families, dutchman_core::Conjunction::And)
    }
}

/// Query on a worker once per process: module discovery can launch executables.
/// A missing/unresponsive query uses the bundled reader list only when a module exists.
pub(crate) fn board_programs(ctx: &eframe::egui::Context) -> Option<Vec<String>> {
    use std::sync::{Arc, OnceLock};
    static RESULT: OnceLock<Arc<OnceLock<Option<Vec<String>>>>> = OnceLock::new();
    let result = RESULT.get_or_init(|| {
        let result = Arc::new(OnceLock::new());
        let output = Arc::clone(&result);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let available = !dutchman_launcher::module_candidates("electronics").is_empty();
            let info = module::find()
                .and_then(|path| module::info(&path, &module::Limits::default()).ok());
            let _ = output.set(board_programs_with_module(info.as_ref(), available));
            ctx.request_repaint();
        });
        result
    });
    result.get().cloned().flatten()
}

fn board_programs_with_module(info: Option<&module::Info>, available: bool) -> Option<Vec<String>> {
    if info.is_none() && !available {
        return None;
    }
    // Bundled Electronics readers; core's detection fallback intentionally recognizes
    // only PcbDoc and is not a complete list of the bundled module's capabilities.
    let fallback: Vec<String> = [
        "PcbDoc",
        "PrjPcb",
        "kicad_pcb",
        "circuit.json",
        "tsx",
        "zip",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let extensions = info.map_or(fallback.as_slice(), |info| {
        info.advertised_extensions.as_slice()
    });
    let mut names = BTreeSet::new();
    for extension in extensions {
        let name = match extension
            .trim_start_matches('.')
            .to_ascii_lowercase()
            .as_str()
        {
            "pcbdoc" | "prjpcb" => "Altium",
            "kicad_pcb" => "KiCad",
            "circuit.json" | "tsx" => "tscircuit",
            "zip" | "gerber" => "Gerber",
            _ => extension.as_str(),
        };
        names.insert(name.to_owned());
    }
    let mut result = Vec::new();
    for name in ["Altium", "KiCad", "tscircuit", "Gerber"] {
        if names.remove(name) {
            result.push(name.to_owned());
        }
    }
    result.extend(names);
    Some(result)
}

pub(crate) fn board_line(locale: crate::i18n::Locale, programs: &[String]) -> String {
    use crate::i18n::{format, Text};
    let programs = if locale == crate::i18n::Locale::En {
        dutchman_core::join_list(programs, dutchman_core::Conjunction::And)
    } else {
        match programs.split_last() {
            Some((last, rest)) if !rest.is_empty() => format(
                locale,
                Text::FormatListAnd,
                &[("programs", &rest.join(", ")), ("last", last)],
            ),
            _ => programs.concat(),
        }
    };
    format(locale, Text::DropZoneBoards, &[("programs", &programs)])
}

fn add(extensions: &mut BTreeSet<String>, extension: &str) {
    extensions.insert(extension.to_owned());
    extensions.insert(extension.to_ascii_lowercase());
    extensions.insert(extension.to_ascii_uppercase());
}

pub(crate) fn extensions(formats: impl IntoIterator<Item = Format>) -> Vec<String> {
    let mut result = BTreeSet::new();
    for format in formats {
        for extension in format.extensions() {
            add(&mut result, extension);
        }
    }
    result.into_iter().collect()
}

pub(crate) fn cad_designs() -> Vec<String> {
    let installed =
        module::find().and_then(|program| module::info(&program, &module::Limits::default()).ok());
    designs_with_module(installed.as_ref())
}

fn designs_with_module(installed: Option<&module::Info>) -> Vec<String> {
    let mut result: BTreeSet<_> = extensions(Format::ALL).into_iter().collect();
    // A ZIP may be a Gerber set read by the electronics module, or a project archive
    // unpacked by the batch reader.
    add(&mut result, "zip");
    if let Some(info) = installed {
        for extension in info.extensions.iter().chain(&info.advertised_extensions) {
            add(&mut result, extension);
            // A native dialog filters on the last extension, so `circuit.json` offers `json`;
            // the file is then checked by name and by the module's `detect`.
            if let Some((_, last)) = extension.rsplit_once('.') {
                add(&mut result, last);
            }
        }
    }
    result.into_iter().collect()
}

pub(crate) fn drawings() -> Vec<String> {
    extensions(
        Format::ALL
            .into_iter()
            .filter(|format| format.is_drawing() || *format == Format::FreeCadDocument),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_zone_names_every_converted_family_once() {
        let families = drop_zone_families();
        for (i, name) in families.iter().enumerate() {
            assert!(!families[..i].contains(name), "{name} twice");
            assert!(!name.contains(" or "), "{name}");
        }
        for format in Format::ALL {
            if format.is_drawing() || format.needs_module() || !format.reads_geometry() {
                continue;
            }
            let family = format.family();
            for name in family.split(" or ") {
                assert!(families.iter().any(|known| known == name), "{name} missing");
            }
        }
        for name in ["Solid Edge", "OpenSCAD", "Fusion", "STEP"] {
            assert!(families.iter().any(|known| known == name), "{name}");
        }
        assert!(!families
            .iter()
            .any(|known| known == "IGES" || known == "AutoCAD"));
        assert!(drop_zone_formats().ends_with(&format!(" and {}", families[families.len() - 1])));
    }

    #[test]
    fn board_line_tracks_only_reported_formats() {
        let fallback = board_programs_with_module(None, true).unwrap();
        assert_eq!(fallback, ["Altium", "KiCad", "tscircuit", "Gerber"]);
        assert!(board_programs_with_module(None, false).is_none());
        assert!(!drop_zone_formats().contains("circuit boards"));
        let mut info = module::Info {
            name: "electronics".into(),
            version: "1".into(),
            interface: module::INTERFACE,
            extensions: vec![],
            advertised_extensions: vec![
                "zip".into(),
                "PcbDoc".into(),
                "PrjPcb".into(),
                "kicad_pcb".into(),
                "tsx".into(),
                "circuit.json".into(),
            ],
            read_options: None,
        };
        assert_eq!(
            board_programs_with_module(Some(&info), true).unwrap(),
            fallback
        );
        info.advertised_extensions.push("Eagle".into());
        assert_eq!(
            board_programs_with_module(Some(&info), true).unwrap(),
            ["Altium", "KiCad", "tscircuit", "Gerber", "Eagle"]
        );
        info.advertised_extensions = vec!["Eagle".into()];
        assert_eq!(
            board_programs_with_module(Some(&info), true).unwrap(),
            ["Eagle"]
        );
        assert_eq!(
            board_line(crate::i18n::Locale::En, &fallback),
            "Circuit boards: Altium, KiCad, tscircuit, and Gerber"
        );
        assert_eq!(
            board_line(crate::i18n::Locale::De, &fallback),
            "Leiterplatten: Altium, KiCad, tscircuit und Gerber"
        );
    }

    #[test]
    fn solid_edge_designs_are_selectable() {
        let filter = designs_with_module(None);
        for extension in ["par", "psm", "asm", "PAR", "PSM", "ASM"] {
            assert!(filter.iter().any(|found| found == extension));
        }
    }

    #[test]
    fn every_table_and_module_extension_is_selectable() {
        let info = module::Info {
            name: "electronics".into(),
            version: "1.0.0".into(),
            interface: module::INTERFACE,
            extensions: vec![
                "kicad_pcb".into(),
                "pcbdoc".into(),
                "prjpcb".into(),
                "future_board".into(),
                "circuit.json".into(),
                "tsx".into(),
            ],
            advertised_extensions: vec![
                "kicad_pcb".into(),
                "PcbDoc".into(),
                "PrjPcb".into(),
                "Future_Board".into(),
                "circuit.json".into(),
                "tsx".into(),
            ],
            read_options: None,
        };
        let filter = designs_with_module(Some(&info));
        for extension in Format::ALL
            .into_iter()
            .flat_map(Format::extensions)
            .map(|extension| extension.to_string())
            .chain(info.advertised_extensions.iter().cloned())
        {
            assert!(filter.contains(&extension), "missing {extension}");
            assert!(filter.contains(&extension.to_ascii_lowercase()));
        }
        // A native dialog sees only the last extension of `circuit.json`.
        assert!(filter.contains(&"json".to_owned()));
        assert!(designs_with_module(None).contains(&"zip".to_owned()));
    }

    #[test]
    fn drawings_include_table_drawings_and_techdraw() {
        let filter = drawings();
        for format in Format::ALL
            .into_iter()
            .filter(|f| f.is_drawing())
            .chain([Format::FreeCadDocument])
        {
            for extension in format.extensions() {
                assert!(filter.contains(&extension.to_string()));
            }
        }
        assert_eq!(
            extensions([Format::Step]),
            vec!["STEP", "STP", "step", "stp"]
        );
    }
}
