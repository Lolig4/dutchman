//! Canvases written into a SolidCraft design, on the generated unit cube, with a PNG and a JPEG
//! of 4 by 2 pixels. The written design is opened and saved again by a SolidCraft CLI, and
//! must still hold each canvas with its image, center, width and opacity.
//!
//! The test runs when `SOLIDCRAFT_CLI` names a SolidCraft CLI (CI's round-trip job sets it)
//! and is skipped otherwise. `CANVAS_ROUNDTRIP_OUT` names a folder that keeps the files.

// Tests run their programs directly.
#![allow(clippy::disallowed_methods)]
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use dutchman_core::{Format, Report, Writer};
use dutchman_solidcraft::{SolidCraftWriter, Verification, CLI_ENV};
use serde_json::{json, Value};

const PNG: &str = "89504e470d0a1a0a0000000d4948445200000004000000020802000000f0caea340000001249444154789c633ca1a1c100034c0c4800001b2e011c2f1e0f920000000049454e44ae426082";
const JPEG: &str = "ffd8ffe000104a46494600010100000100010000ffdb004300080606070605080707070909080a0c140d0c0b0b0c1912130f141d1a1f1e1d1a1c1c20242e2720222c231c1c2837292c30313434341f27393d38323c2e333432ffdb0043010909090c0b0c180d0d1832211c213232323232323232323232323232323232323232323232323232323232323232323232323232323232323232323232323232ffc00011080002000403012200021101031101ffc4001f0000010501010101010100000000000000000102030405060708090a0bffc400b5100002010303020403050504040000017d01020300041105122131410613516107227114328191a1082342b1c11552d1f02433627282090a161718191a25262728292a3435363738393a434445464748494a535455565758595a636465666768696a737475767778797a838485868788898a92939495969798999aa2a3a4a5a6a7a8a9aab2b3b4b5b6b7b8b9bac2c3c4c5c6c7c8c9cad2d3d4d5d6d7d8d9dae1e2e3e4e5e6e7e8e9eaf1f2f3f4f5f6f7f8f9faffc4001f0100030101010101010101010000000000000102030405060708090a0bffc400b51100020102040403040705040400010277000102031104052131061241510761711322328108144291a1b1c109233352f0156272d10a162434e125f11718191a262728292a35363738393a434445464748494a535455565758595a636465666768696a737475767778797a82838485868788898a92939495969798999aa2a3a4a5a6a7a8a9aab2b3b4b5b6b7b8b9bac2c3c4c5c6c7c8c9cad2d3d4d5d6d7d8d9dae2e3e4e5e6e7e8e9eaf2f3f4f5f6f7f8f9faffda000c03010002110311003f00e5e8a28af1cfd1cfffd9";

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
        .collect()
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let word = chunk.iter().enumerate().fold(0u32, |word, (at, byte)| {
            word | (u32::from(*byte) << (16 - 8 * at))
        });
        for at in 0..4 {
            if at <= chunk.len() {
                out.push(char::from(
                    ALPHABET[((word >> (18 - 6 * at)) & 63) as usize],
                ));
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn canvases(document: &[u8]) -> (Value, Vec<Value>) {
    let mut archive = zip::ZipArchive::new(Cursor::new(document)).unwrap();
    let doc: Value = serde_json::from_reader(archive.by_name("document.json").unwrap()).unwrap();
    let mut rows = Vec::new();
    for row in doc["canvases"].as_array().cloned().unwrap_or_default() {
        let blob = row["image_blob"].as_str().unwrap().to_owned();
        let mut image = Vec::new();
        archive
            .by_name(&blob)
            .unwrap()
            .read_to_end(&mut image)
            .unwrap();
        let mut row = row;
        row["image_bytes"] = json!(image.len());
        rows.push(row);
    }
    (doc, rows)
}

#[test]
fn canvases_survive_opening_and_saving_in_solidcraft() {
    let _integration_test = crate::parallel_test();
    let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) else {
        eprintln!("skipped: set {CLI_ENV} to check canvases in SolidCraft");
        return;
    };
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../dutchman-core/tests/fixtures/generated_unit_cube.f3d");
    let mut model =
        dutchman_core::read(Format::FusionArchive, &fixture, &mut Report::default()).unwrap();
    let mut wire = dutchman_core::ir_wire::to_value(&model.ir).unwrap();
    let mut features = wire["model"]["features"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut assets = Vec::new();
    // (image, name, center v offset, width, opacity)
    for (at, (bytes, media, name, width, opacity)) in [
        (unhex(PNG), "image/png", "Front picture", 40.0, 0.25),
        (unhex(JPEG), "image/jpeg", "Side picture", 20.0, 0.75),
    ]
    .into_iter()
    .enumerate()
    {
        let asset = format!("synthetic:test:asset#image{at}");
        assets.push(json!({"id": asset, "media_type": media,
            "content": {"kind": "embedded", "data": base64(&bytes)}}));
        let mut feature = json!({
            "id": format!("synthetic:test:feature#image{at}"), "ordinal": 100 + at, "name": name,
            "dependencies": [], "outputs": [], "suppressed": false,
            "source_properties": {}, "source_content": []});
        feature["definition"] = json!({"kind": "operation", "value": {"kind": "reference_image",
            "value": {"asset": asset, "visible": true, "mirror_u": false, "mirror_v": false,
            "frame": {"origin": {"x": 0.0, "y": 0.0, "z": 10.0 + at as f64},
                "u_axis": {"x": 1.0, "y": 0.0, "z": 0.0}, "v_axis": {"x": 0.0, "y": 1.0, "z": 0.0}},
            "bounds": [{"u": 5.0, "v": 3.0}, {"u": 5.0 + width, "v": 3.0 + width / 2.0}],
            "opacity": opacity}}});
        features.push(feature);
    }
    wire["model"]["features"] = json!(features);
    wire["model"]["assets"] = json!(assets);
    model.ir = dutchman_core::ir_wire::from_str(&wire.to_string()).unwrap();

    let writer = SolidCraftWriter::new().verification(Verification::With(cli.clone()));
    let mut written = Vec::new();
    let mut report = Report::default();
    writer.write(&model, &mut written, &mut report).unwrap();
    let (_, rows) = canvases(&written);
    assert_eq!(rows.len(), 2, "{:?}", report.losses());
    assert_eq!(
        report
            .losses()
            .iter()
            .filter(|loss| loss.detail.contains("not carried over"))
            .count(),
        0
    );

    let folder = tempfile::tempdir().unwrap();
    let input = folder.path().join("canvas.sc");
    let saved = folder.path().join("saved.sc");
    std::fs::write(&input, &written).unwrap();
    let evaluated = std::process::Command::new(&cli)
        .args(["eval"])
        .arg(&input)
        .args(["--allow-errors", "--quiet"])
        .arg("--json-out")
        .arg(folder.path().join("eval.json"))
        .output()
        .unwrap();
    assert!(
        evaluated.status.success(),
        "{}",
        String::from_utf8_lossy(&evaluated.stderr)
    );
    let resaved = std::process::Command::new(&cli)
        .arg("run")
        .arg(&input)
        .arg("--save")
        .arg(&saved)
        .arg("--quiet")
        .output()
        .unwrap();
    assert!(
        resaved.status.success(),
        "{}",
        String::from_utf8_lossy(&resaved.stderr)
    );
    if let Some(keep) = std::env::var_os("CANVAS_ROUNDTRIP_OUT").map(PathBuf::from) {
        std::fs::copy(&input, keep.join("canvas-written.sc")).unwrap();
        std::fs::copy(&saved, keep.join("canvas-resaved.sc")).unwrap();
    }
    let (_, after) = canvases(&std::fs::read(&saved).unwrap());
    assert_eq!(after.len(), 2);
    for (before, after) in rows.iter().zip(&after) {
        for key in [
            "name",
            "format",
            "pixels",
            "center",
            "width",
            "opacity",
            "visible",
            "image_bytes",
        ] {
            assert_eq!(before[key], after[key], "{key}");
        }
    }
    assert_eq!(after[0]["format"], "png");
    assert_eq!(after[1]["format"], "jpeg");
    assert_eq!(after[0]["pixels"], json!([4, 2]));
    assert_eq!(after[0]["center"], json!([25.0, 13.0]));
    assert_eq!(after[0]["width"], json!(40.0));
    assert_eq!(after[0]["opacity"], json!(0.25));
    assert_eq!(after[1]["opacity"], json!(0.75));
}
