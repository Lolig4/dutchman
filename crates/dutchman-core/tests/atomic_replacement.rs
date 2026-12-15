//! Replacement failures using a synthetic fixture and a deliberately failing writer.
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use dutchman_core::{convert_to, Error, Model, Report, Writer};

struct PartialWriter {
    output: PathBuf,
    fail: bool,
}

impl Writer for PartialWriter {
    fn extension(&self) -> &'static str {
        "sc"
    }

    fn write(
        &self,
        _model: &Model,
        out: &mut dyn std::io::Write,
        _report: &mut Report,
    ) -> Result<(), Error> {
        out.write_all(b"partial design")
            .map_err(|error| Error::Encode(error.to_string()))?;
        assert_eq!(std::fs::read(&self.output).unwrap(), b"old design");
        if self.fail {
            return Err(Error::Encode(
                "synthetic failure midway through encoding".into(),
            ));
        }
        out.write_all(b" completed")
            .map_err(|error| Error::Encode(error.to_string()))
    }
}

#[test]
fn atomic_replacement_keeps_old_design_when_conversion_fails_midway() {
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("design.sc");
    std::fs::write(&output, b"old design").unwrap();
    let input =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/generated_unit_cube.f3d");
    let mut writer = PartialWriter {
        output: output.clone(),
        fail: true,
    };
    let error = convert_to(&input, &output, &writer, true).unwrap_err();
    assert!(error.to_string().contains("synthetic failure midway"));
    assert_eq!(std::fs::read(&output).unwrap(), b"old design");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);

    writer.fail = false;
    convert_to(&input, &output, &writer, true).unwrap();
    assert_eq!(std::fs::read(&output).unwrap(), b"partial design completed");
}
