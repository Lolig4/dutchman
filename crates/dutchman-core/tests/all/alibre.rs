//! Synthetic Alibre envelopes; native decoding stays in cadmpeg.
#![cfg(feature = "alibre")]
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::path::Path;

use dutchman_core::{read_bytes, Format, Report};

// An authored CFB v3 envelope with a regular (not mini-FAT) STEP stream.
fn envelope(step: &[u8]) -> Vec<u8> {
    let size = step.len().max(4096);
    let sectors = size.div_ceil(512);
    assert!(sectors < 125);
    let mut bytes = vec![0; (sectors + 3) * 512];
    bytes[..8].copy_from_slice(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1");
    let put16 = |bytes: &mut [u8], at, value: u16| {
        bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
    };
    let put32 = |bytes: &mut [u8], at, value: u32| {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    };
    put16(&mut bytes, 24, 0x3e);
    put16(&mut bytes, 26, 3);
    put16(&mut bytes, 28, 0xfffe);
    put16(&mut bytes, 30, 9);
    put16(&mut bytes, 32, 6);
    put32(&mut bytes, 44, 1); // FAT sector count
    put32(&mut bytes, 48, 1); // directory
    put32(&mut bytes, 56, 4096);
    put32(&mut bytes, 60, 0xfffffffe);
    put32(&mut bytes, 68, 0xfffffffe);
    for at in (76..512).step_by(4) {
        put32(&mut bytes, at, 0xffffffff);
    }
    put32(&mut bytes, 76, 0);
    for at in (512..1024).step_by(4) {
        put32(&mut bytes, at, 0xffffffff);
    }
    put32(&mut bytes, 512, 0xfffffffd);
    put32(&mut bytes, 516, 0xfffffffe);
    for index in 0..sectors {
        let next = if index + 1 == sectors {
            0xfffffffe
        } else {
            (index + 3) as u32
        };
        put32(&mut bytes, 512 + (index + 2) * 4, next);
    }
    for (offset, name, kind) in [(1024, "Root Entry", 5), (1152, "STEP", 2)] {
        for (i, unit) in name.encode_utf16().enumerate() {
            put16(&mut bytes, offset + i * 2, unit);
        }
        put16(&mut bytes, offset + 64, ((name.len() + 1) * 2) as u16);
        bytes[offset + 66] = kind;
        bytes[offset + 67] = 1;
        for at in [68, 72, 76] {
            put32(&mut bytes, offset + at, 0xffffffff);
        }
        put32(&mut bytes, offset + 116, 0xfffffffe);
    }
    put32(&mut bytes, 1024 + 76, 1);
    put32(&mut bytes, 1152 + 116, 2);
    bytes[1152 + 120..1152 + 128].copy_from_slice(&(size as u64).to_le_bytes());
    bytes[1536..1536 + step.len()].copy_from_slice(step);
    bytes
}

#[test]
fn alibre_without_required_streams_explains_next_step() {
    let error = read_bytes(
        Format::AlibrePart,
        Path::new("synthetic.AD_PRT"),
        &envelope(b"no geometry"),
        &mut Report::default(),
    )
    .unwrap_err();
    let message = error.to_string();
    assert!(message.contains("SAB_DATA and STEP_DATA"), "{error}");
    assert!(message.contains("ACIS body"), "{error}");
    assert!(message.contains("export a STEP file"), "{error}");
}

/// The public CC0 Alibre part P01a (see `fixtures/README.md`): its design-layer history keeps
/// the origin datums and the parameter-driven extrusion as rows, not as a stop at the first
/// feature.
#[test]
fn p01a_history_keeps_its_datums_and_parameter_driven_extrusion() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/alibre-cc0/P01a.AD_PRT");
    let bytes = std::fs::read(&path).unwrap();
    let mut report = Report::default();
    let model = read_bytes(Format::AlibrePart, &path, &bytes, &mut report).unwrap();
    let rows = serde_json::to_value(&model.ir.model.features).unwrap();
    let kinds: Vec<&str> = rows
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row.pointer("/definition/value/kind")?.as_str())
        .collect();
    assert!(
        kinds.iter().any(|kind| kind.starts_with("datum")),
        "{kinds:?}"
    );
    assert!(kinds.contains(&"extrude"), "{kinds:?}");
    let stopped: Vec<_> = report
        .losses()
        .iter()
        .filter(|loss| loss.code.as_deref() == Some("design-history/feature-not-projected"))
        .map(|loss| loss.detail.as_str())
        .collect();
    assert!(stopped.is_empty(), "{stopped:?}");
    assert!(
        report
            .losses()
            .iter()
            .all(|loss| loss.code.as_deref() != Some("alibre/history.not-supported")),
        "{:?}",
        report.losses()
    );
}

// Damage only in-memory copies of the public fixture documented in fixtures/README.md.
fn assert_incomplete_alibre(bytes: &[u8]) {
    // A panic fails the test directly; it must return an ordinary read error.
    let error = read_bytes(
        Format::AlibrePart,
        Path::new("incomplete.AD_PRT"),
        bytes,
        &mut Report::default(),
    )
    .unwrap_err();
    let message = error.to_string();
    assert!(message.contains("file looks incomplete"), "{message}");
    assert!(message.contains("save it again"), "{message}");
    // cadmpeg owns the reader details; Dutchman's recovery wording must stay plain.
    let recovery = message.split("Reader details:").next().unwrap();
    assert!(
        !recovery.to_ascii_lowercase().contains("invalid"),
        "{message}"
    );
    assert!(!message.to_ascii_lowercase().contains("panic"), "{message}");
}

#[test]
fn alibre_truncated_file_explains_how_to_recover() {
    let fixture = include_bytes!("../fixtures/alibre-cc0/P01a.AD_PRT");
    for length in [7, 64, 511, 512, 1024] {
        assert_incomplete_alibre(&fixture[..length]);
    }
}

#[test]
fn alibre_damaged_header_explains_how_to_recover() {
    let mut bytes = include_bytes!("../fixtures/alibre-cc0/P01a.AD_PRT").to_vec();
    bytes[..8].fill(0);
    assert_incomplete_alibre(&bytes);
}
