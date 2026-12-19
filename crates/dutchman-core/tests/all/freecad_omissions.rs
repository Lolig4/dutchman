//! Document.xml ZIPs authored here; no external CAD designs.
#![cfg(feature = "freecad")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
use dutchman_core::{read_bytes, Format, Report};
use std::{
    io::{Cursor, Write},
    path::Path,
};

fn document(kind: &str, property: &str) -> Vec<u8> {
    let xml = format!(
        r#"<?xml version="1.0"?><Document SchemaVersion="4"><Properties Count="0"/><Objects Count="1"><Object type="{kind}" name="Subject"/></Objects><ObjectData Count="1"><Object name="Subject"><Properties Count="1">{property}</Properties></Object></ObjectData></Document>"#
    );
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("Document.xml", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(xml.as_bytes()).unwrap();
    zip.finish().unwrap().into_inner()
}

#[test]
fn unsupported_relationships_are_named_even_without_shapes() {
    for (kind, property, code) in [
        (
            "Sketcher::SketchObject",
            r#"<Property name="ExternalGeometry" type="App::PropertyLinkSubList"><LinkSubList count="1"><Link obj="Other" sub="Edge1"/></LinkSubList></Property>"#,
            "freecad/sketch-reference",
        ),
        (
            "Sketcher::SketchObject",
            r#"<Property name="CarbonCopy" type="App::PropertyLink"><Link value="Other"/></Property>"#,
            "freecad/sketch-reference",
        ),
        (
            "Spreadsheet::Sheet",
            r#"<Property name="cells" type="Spreadsheet::PropertySheet"><Cells Count="1"><Cell address="A1" content="12 mm" alias="width"/></Cells></Property>"#,
            "freecad/spreadsheet-layout",
        ),
        (
            "PartDesign::Feature",
            r#"<Property name="ExpressionEngine" type="App::PropertyExpressionEngine"><ExpressionEngine count="1"><Expression path="Length" expression="Sheet.width"/></ExpressionEngine></Property>"#,
            "freecad/expression-binding",
        ),
        (
            "App::Link",
            r#"<Property name="AttachedBy" type="App::PropertyString"><String value="Assembly4"/></Property>"#,
            "freecad/assembly-workbench",
        ),
        (
            "App::FeaturePython",
            r#"<Property name="SolverId" type="App::PropertyInteger"><Integer value="1"/></Property>"#,
            "freecad/assembly-workbench",
        ),
    ] {
        let mut report = Report::default();
        let _ = read_bytes(
            Format::FreeCadDocument,
            Path::new("synthetic.FCStd"),
            &document(kind, property),
            &mut report,
        );
        assert!(
            report
                .losses()
                .iter()
                .any(|loss| loss.code.as_deref() == Some(code)
                    && loss.subject == "Subject"
                    && loss.detail.contains("not supported yet")),
            "{code}: {:?}",
            report.losses()
        );
    }
}
