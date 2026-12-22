//! The placements read from the synthetic SolidWorks assembly `placed_cubes.sldasm`.

#![allow(clippy::unwrap_used)]

use std::path::Path;

use dutchman_core::{read, Format, Report, Severity};

/// The file holds four references to the cube part: two placed, one suppressed and one mirrored.
/// cadmpeg states the suppressed instance (with its placement), and omits the mirrored one. A
/// suppressed SolidWorks component has no geometry in the assembly, so only the two placed ones
/// are placed: a hidden third would add its volume and faces to the written design.
#[cfg(feature = "solidworks")]
#[test]
fn placed_cubes_places_the_two_unsuppressed_cubes_only() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/placed_cubes.sldasm");
    let mut report = Report::default();
    let model = read(Format::SolidWorksAssembly, &path, &mut report).unwrap();
    let assembly = model.assembly.unwrap();
    let parts = assembly.parts[0].assembly.as_ref().unwrap();
    let placed: Vec<_> = parts
        .placements
        .iter()
        .map(|placement| (placement.name.as_deref().unwrap_or(""), placement.hidden))
        .collect();
    assert_eq!(placed, [("First-1", false), ("Second-1", false)]);
    assert!(report.losses().iter().any(|loss| {
        loss.severity == Severity::Dropped
            && loss.subject == "occurrence \"Suppressed-1\""
            && loss.detail.contains("suppressed")
    }));
    assert!(!report
        .losses()
        .iter()
        .any(|loss| loss.subject == "suppressed components"));
}
