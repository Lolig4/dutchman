//! Images placed in a design: a Fusion Canvas (a raster image on a plane) becomes a SolidCraft
//! canvas, and what cannot be carried is named in the report instead of being dropped.
//!
//! A SolidCraft canvas is not a timeline feature. The document keeps it in its top-level
//! `canvases` list, beside its image in the container (`blobs/<sha256>.png` or `.jpeg`), on a
//! plane given by an origin and two axes, with a center and a width on that plane.
//!
//! Only what the source states exactly is written. A canvas is carried when its image is stored
//! in the file as a PNG or JPEG, it is not mirrored, it states its opacity and its frame keeps
//! the image's proportions. Anything else is left out and reported with its reason. So is every
//! decal: SolidCraft has a decal on a flat face, but which way up the source's image lies on its
//! face is not established.

use std::collections::BTreeMap;
use std::io::{Cursor, Read};

use cadmpeg_ir::assets::AssetContent;
use cadmpeg_ir::design::dimension::Dimension;
use cadmpeg_ir::design::feature::FeatureOperation;
use dutchman_core::{Error, Model, Report, Severity};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// The report subject of the lines that say what became of the design's images.
const IMAGES: &str = "images";
/// Loss code of an image left out.
const NOT_CARRIED: &str = "images/not-carried";
/// How far the frame's proportions may differ from the image's, relative to the width.
const ASPECT_TOLERANCE: f64 = 1e-6;

/// Which kind of image a source feature is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Canvas,
    Decal,
}

impl Kind {
    fn noun(self) -> &'static str {
        match self {
            Kind::Canvas => "canvas",
            Kind::Decal => "decal",
        }
    }
}

/// One canvas ready for the document.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Canvas {
    /// The source feature it came from.
    pub(crate) feature: String,
    name: String,
    bytes: Vec<u8>,
    extension: &'static str,
    pixels: [u32; 2],
    origin: [f64; 3],
    x_dir: [f64; 3],
    y_dir: [f64; 3],
    center: [f64; 2],
    width: f64,
    opacity: f64,
    visible: bool,
}

/// An image left out, with the reason.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Lost {
    pub(crate) feature: String,
    pub(crate) label: String,
    pub(crate) kind: Kind,
    pub(crate) reason: String,
}

/// What the design's images become.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Plan {
    pub(crate) canvases: Vec<Canvas>,
    pub(crate) lost: Vec<Lost>,
}

impl Plan {
    /// Whether the design has any image feature at all.
    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.canvases.is_empty() && self.lost.is_empty()
    }

    /// What became of the source feature `id`, when it is an image: `Ok` when written as a
    /// canvas, `Err` with the reason when left out.
    pub(crate) fn outcome(&self, id: &str) -> Option<Result<(), &str>> {
        if self.canvases.iter().any(|canvas| canvas.feature == id) {
            return Some(Ok(()));
        }
        self.lost
            .iter()
            .find(|lost| lost.feature == id)
            .map(|lost| Err(lost.reason.as_str()))
    }
}

/// The pixel size of a PNG or JPEG, read from its header, with its container extension.
fn image_header(bytes: &[u8]) -> Option<([u32; 2], &'static str)> {
    if bytes.get(..8) == Some(b"\x89PNG\r\n\x1a\n".as_slice()) {
        let width = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
        let height = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
        return (width > 0 && height > 0).then_some(([width, height], "png"));
    }
    if bytes.get(..2) != Some([0xFF, 0xD8].as_slice()) {
        return None;
    }
    let mut at = 2usize;
    loop {
        if *bytes.get(at)? != 0xFF {
            return None;
        }
        let marker = *bytes.get(at + 1)?;
        if marker == 0xFF {
            at += 1;
            continue;
        }
        // Markers without a length: standalone ones.
        if marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            at += 2;
            continue;
        }
        let length = usize::from(u16::from_be_bytes(
            bytes.get(at + 2..at + 4)?.try_into().ok()?,
        ));
        let start_of_frame =
            (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC);
        if start_of_frame {
            let height = u16::from_be_bytes(bytes.get(at + 5..at + 7)?.try_into().ok()?);
            let width = u16::from_be_bytes(bytes.get(at + 7..at + 9)?.try_into().ok()?);
            return (width > 0 && height > 0)
                .then_some(([u32::from(width), u32::from(height)], "jpeg"));
        }
        if marker == 0xDA || length < 2 {
            return None;
        }
        at = at.checked_add(2)?.checked_add(length)?;
    }
}

fn vector(value: Option<&Value>) -> Option<[f64; 3]> {
    let value = value?;
    Some([
        value.get("x")?.as_f64()?,
        value.get("y")?.as_f64()?,
        value.get("z")?.as_f64()?,
    ])
}

/// The operation of a source feature: its kind and payload.
fn operation(feature: &Value) -> (Option<&str>, &Value) {
    let definition = feature.get("definition").unwrap_or(&Value::Null);
    let operation = match definition.get("kind").and_then(Value::as_str) {
        Some("operation") => definition.get("value").unwrap_or(&Value::Null),
        _ => &Value::Null,
    };
    (
        operation.get("kind").and_then(Value::as_str),
        operation.get("value").unwrap_or(&Value::Null),
    )
}

/// The image kind of a source feature, when it is one. A native record kept by an older
/// decoder counts by its record class, never by its editable name.
fn image_kind(feature: &Value) -> Option<Kind> {
    let (kind, payload) = operation(feature);
    match kind? {
        "reference_image" => Some(Kind::Canvas),
        "decal" => Some(Kind::Decal),
        "native" => match payload
            .get("kind")
            .and_then(Value::as_str)
            .map(|name| name.strip_prefix("f3d:").unwrap_or(name))
        {
            Some("Canvas") => Some(Kind::Canvas),
            Some("Decal") => Some(Kind::Decal),
            _ => None,
        },
        _ => None,
    }
}

/// Whether a source feature is an image (a canvas or a decal).
pub(crate) fn is_image(feature: &Value) -> bool {
    image_kind(feature).is_some()
}

/// The kind of an image feature of the design layer and what it states. The decoder states a
/// canvas as a native operation with options and a decal as an operation of its own.
fn design_image(feature: &Value) -> Option<(Kind, Value)> {
    let operation = feature.pointer("/definition/operation")?;
    let value = operation.get("value").unwrap_or(&Value::Null);
    match operation.get("kind").and_then(Value::as_str)? {
        "decal" => Some((Kind::Decal, value.clone())),
        "native" => {
            let name = value.get("kind").and_then(Value::as_str)?;
            match name.strip_prefix("f3d:").unwrap_or(name) {
                "Canvas" => Some((Kind::Canvas, stated_canvas(value.get("native_options")))),
                "Decal" => Some((Kind::Decal, Value::Null)),
                _ => None,
            }
        }
        _ => None,
    }
}

/// A canvas's options as one record. A value the decoder does not state stays absent.
fn stated_canvas(options: Option<&Value>) -> Value {
    let option = |name: &str| {
        options
            .and_then(|options| options.get(format!("f3d:{name}")))
            .and_then(|option| option.pointer("/value/value"))
            .cloned()
            .unwrap_or(Value::Null)
    };
    let vector = |name: &str| {
        json!({"x": option(&format!("{name}_x")), "y": option(&format!("{name}_y")),
            "z": option(&format!("{name}_z"))})
    };
    let corner = |at: u8| json!({"u": option(&format!("bound_{at}_u")), "v": option(&format!("bound_{at}_v"))});
    json!({"asset": option("asset"), "visible": option("visible"),
        "mirror_u": option("mirror_u"), "mirror_v": option("mirror_v"),
        "opacity": option("opacity"),
        "frame": {"origin": vector("origin"), "u_axis": vector("u_axis"),
            "v_axis": vector("v_axis")},
        "bounds": [corner(0), corner(1)]})
}

/// Applies the stand-up rotation (+90 degrees about X) to a vector.
fn rotate(stand_up: bool, v: [f64; 3]) -> [f64; 3] {
    if !stand_up {
        return v;
    }
    let rows = dutchman_core::placement::STAND_UP_Y_TO_Z;
    let mut out = [0.0; 3];
    for (slot, row) in out.iter_mut().zip(rows.iter()) {
        *slot = row.iter().zip(v.iter()).map(|(a, b)| a * b).sum();
    }
    out
}

/// Reads one canvas. `Err` names why it cannot be carried.
fn canvas(
    model: &Model,
    id: &str,
    name: &str,
    payload: &Value,
    stand_up: bool,
) -> Result<Canvas, String> {
    let asset = payload
        .get("asset")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let stored = model
        .ir
        .model
        .assets
        .iter()
        .find(|candidate| candidate.id.as_str() == asset)
        .ok_or("its image is not in the decoded design")?;
    let AssetContent::Embedded { data } = &stored.content else {
        return Err("its image is stored outside the file".to_owned());
    };
    let bytes = data.as_bytes();
    let (pixels, extension) = image_header(bytes)
        .ok_or("its image is neither a PNG nor a JPEG, the formats a SolidCraft canvas holds")?;
    if payload.get("mirror_u").and_then(Value::as_bool) != Some(false)
        || payload.get("mirror_v").and_then(Value::as_bool) != Some(false)
    {
        return Err("a mirrored canvas is not supported yet".to_owned());
    }
    let opacity = payload
        .get("opacity")
        .and_then(Value::as_f64)
        .filter(|value| (0.0..=1.0).contains(value))
        .ok_or("the source does not state its opacity")?;
    let visible = payload
        .get("visible")
        .and_then(Value::as_bool)
        .ok_or("the source does not state whether it is shown")?;
    let frame = payload.get("frame").unwrap_or(&Value::Null);
    let (Some(origin), Some(u), Some(v)) = (
        vector(frame.get("origin")),
        vector(frame.get("u_axis")),
        vector(frame.get("v_axis")),
    ) else {
        return Err("the source states no plane for it".to_owned());
    };
    let corners = payload
        .get("bounds")
        .and_then(Value::as_array)
        .filter(|corners| corners.len() == 2)
        .ok_or("the source states no extent for it")?;
    let corner = |at: usize| -> Option<[f64; 2]> {
        let point = corners.get(at)?;
        Some([point.get("u")?.as_f64()?, point.get("v")?.as_f64()?])
    };
    let (Some(first), Some(second)) = (corner(0), corner(1)) else {
        return Err("the source states no extent for it".to_owned());
    };
    let width = (second[0] - first[0]).abs();
    let height = (second[1] - first[1]).abs();
    if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
        return Err("its extent is empty".to_owned());
    }
    // A SolidCraft canvas keeps its image's proportions; a frame that stretches the image
    // would be drawn differently there.
    let wide = f64::from(pixels[0]);
    let tall = f64::from(pixels[1]);
    if (height * wide - width * tall).abs() > ASPECT_TOLERANCE * width * tall {
        return Err(
            "its frame stretches the image away from its proportions, which a SolidCraft canvas cannot"
                .to_owned(),
        );
    }
    Ok(Canvas {
        feature: id.to_owned(),
        name: name.to_owned(),
        bytes: bytes.to_vec(),
        extension,
        pixels,
        origin: rotate(stand_up, origin),
        x_dir: rotate(stand_up, u),
        y_dir: rotate(stand_up, v),
        center: [(first[0] + second[0]) / 2.0, (first[1] + second[1]) / 2.0],
        width,
        opacity,
        visible,
    })
}

/// What becomes of every image of `model`. `stand_up` is whether the written design is stood up.
pub(crate) fn plan(model: &Model, stand_up: bool) -> Plan {
    let mut plan = Plan::default();
    for feature in &model.ir.design.features {
        if matches!(feature.suppressed, Some(Dimension::Literal(true))) {
            continue;
        }
        // Only the few image features are turned into JSON, not the whole model.
        if !matches!(
            feature.definition.operation,
            FeatureOperation::Decal(_) | FeatureOperation::Native { .. }
        ) {
            continue;
        }
        let Ok(wire) = serde_json::to_value(feature) else {
            continue;
        };
        let Some((kind, payload)) = design_image(&wire) else {
            continue;
        };
        let id = feature.id.as_str().to_owned();
        let label = feature.name.clone().unwrap_or_else(|| id.clone());
        let result = if model.assembly.is_some() {
            Err(
                "the design is an assembly, and an image would need its component's placement"
                    .to_owned(),
            )
        } else {
            match kind {
                Kind::Canvas => canvas(model, &id, &label, &payload, stand_up).map(Some),
                Kind::Decal if payload.get("placement").is_none() => {
                    Err("the source's placement of it on its faces could not be read".to_owned())
                }
                Kind::Decal => Err("decals are not written yet".to_owned()),
            }
        };
        match result {
            Ok(Some(found)) => plan.canvases.push(found),
            Ok(None) => {}
            Err(reason) => plan.lost.push(Lost {
                feature: id,
                label,
                kind,
                reason,
            }),
        }
    }
    plan
}

/// The canvases of `plan` that `refusal` accepts: it gets a plan of one canvas and returns why
/// SolidCraft cannot open a design holding it. A canvas it refuses moves to the images left out.
pub(crate) fn keep_openable(
    plan: Plan,
    mut refusal: impl FnMut(&Plan) -> Result<Option<String>, Error>,
) -> Result<Plan, Error> {
    let mut kept = Plan {
        canvases: Vec::new(),
        lost: plan.lost,
    };
    for canvas in plan.canvases {
        let single = Plan {
            canvases: vec![canvas],
            lost: Vec::new(),
        };
        match refusal(&single)? {
            None => kept.canvases.extend(single.canvases),
            Some(why) => {
                for canvas in single.canvases {
                    kept.lost.push(Lost {
                        feature: canvas.feature,
                        label: canvas.name,
                        kind: Kind::Canvas,
                        reason: format!("SolidCraft could not open a design holding it ({why})"),
                    });
                }
            }
        }
    }
    Ok(kept)
}

/// Reports what became of the images: each one left out by name, with its reason, and a total.
pub(crate) fn report(plan: &Plan, report: &mut Report) {
    for lost in &plan.lost {
        report.push_coded(
            Severity::Dropped,
            IMAGES,
            NOT_CARRIED,
            format!(
                "the {} \"{}\" was not carried over: {}",
                lost.kind.noun(),
                lost.label,
                lost.reason
            ),
        );
    }
    if !plan.canvases.is_empty() {
        let count = plan.canvases.len();
        report.push(
            Severity::Info,
            IMAGES,
            format!(
                "carried {count} canvas{} with {}",
                if count == 1 { "" } else { "es" },
                if count == 1 {
                    "its image"
                } else {
                    "their images"
                }
            ),
        );
    }
    let left = plan.lost.len();
    if left > 0 {
        report.push(
            Severity::Info,
            IMAGES,
            format!(
                "the design has {left} image{} which {} not carried over",
                if left == 1 { "" } else { "s" },
                if left == 1 { "was" } else { "were" }
            ),
        );
    }
}

fn encode(err: impl std::fmt::Display) -> Error {
    Error::Encode(format!(
        "cannot add the canvases to the design container: {err}"
    ))
}

/// A finished design container with the canvases of `plan` added to its document and their
/// images stored once by content. A design with no image is returned as it is.
pub(crate) fn add_to_container(bytes: Vec<u8>, plan: &Plan) -> Result<Vec<u8>, Error> {
    use std::io::Write;
    if plan.canvases.is_empty() {
        return Ok(bytes);
    }
    let mut source = zip::ZipArchive::new(Cursor::new(bytes.as_slice())).map_err(encode)?;
    let mut doc: Value = {
        let mut file = source.by_name("document.json").map_err(encode)?;
        let mut text = Vec::new();
        file.read_to_end(&mut text).map_err(encode)?;
        serde_json::from_slice(&text).map_err(encode)?
    };
    let mut next = doc
        .get("next_id")
        .and_then(Value::as_u64)
        .ok_or_else(|| encode("the document has no next id"))?;
    let mut entries: Vec<Value> = doc
        .get("canvases")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut names: BTreeMap<String, usize> = entries
        .iter()
        .filter_map(|entry| entry.get("name").and_then(Value::as_str))
        .map(|name| (name.to_owned(), 1))
        .collect();
    let mut blobs: BTreeMap<String, &[u8]> = BTreeMap::new();
    for canvas in &plan.canvases {
        let blob = format!(
            "blobs/{}.{}",
            crate::container::hex(&Sha256::digest(&canvas.bytes)),
            canvas.extension
        );
        blobs.insert(blob.clone(), canvas.bytes.as_slice());
        let seen = names.entry(canvas.name.clone()).or_insert(0);
        *seen += 1;
        let name = if *seen == 1 {
            canvas.name.clone()
        } else {
            format!("{} {}", canvas.name, seen)
        };
        entries.push(json!({
            "angle": 0.0,
            "center": canvas.center,
            "data": "",
            "format": canvas.extension,
            "id": next,
            "image_blob": blob,
            "name": name,
            "opacity": canvas.opacity,
            "pixels": canvas.pixels,
            "plane": {"type": "custom", "plane": {
                "origin": canvas.origin, "x_dir": canvas.x_dir, "y_dir": canvas.y_dir}},
            "visible": canvas.visible,
            "width": canvas.width,
        }));
        next = next.saturating_add(1);
    }
    let fields = doc
        .as_object_mut()
        .ok_or_else(|| encode("the document is not an object"))?;
    fields.insert("canvases".to_owned(), Value::Array(entries));
    fields.insert("next_id".to_owned(), json!(next));
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..source.len() {
        let file = source.by_index_raw(index).map_err(encode)?;
        if file.name_raw() == b"document.json" {
            continue;
        }
        out.raw_copy_file(file).map_err(encode)?;
    }
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .compression_level(Some(1));
    for (name, image) in &blobs {
        if source.by_name(name).is_ok() {
            continue;
        }
        out.start_file(name, options).map_err(encode)?;
        out.write_all(image).map_err(encode)?;
    }
    out.start_file("document.json", options).map_err(encode)?;
    crate::container::validate_numbers(&doc, "document", "")?;
    out.write_all(&serde_json::to_vec(&doc).map_err(encode)?)
        .map_err(encode)?;
    Ok(out.finish().map_err(encode)?.into_inner())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;

    /// A PNG header for `width` by `height` pixels; only the header is read.
    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0]);
        bytes
    }

    fn jpeg(width: u16, height: u16) -> Vec<u8> {
        let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0, 0, 0xFF, 0xC0, 0, 11, 8];
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&[1, 1, 0x11, 0]);
        bytes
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

    fn model(image: &[u8], reference: Value) -> Model {
        let mut ir = cadmpeg_ir::CadIr::empty();
        ir.model.assets.push(
            serde_json::from_value(
                json!({"id": "test:model:asset#a", "media_type": "image/png",
                "content": {"kind": "embedded", "data": base64(image)}}),
            )
            .unwrap(),
        );
        ir.design
            .features
            .push(image_feature("test:model:feature#c", "Backdrop", reference));
        Model {
            ir,
            fidelity: None,
            name: "Image".to_owned(),
            source_file: None,
            assembly: None,
            source_step: None,
            configuration_geometry: Default::default(),
            merge_bodies: false,
            openscad: None,
        }
    }

    fn image_feature(
        id: &str,
        name: &str,
        operation: Value,
    ) -> cadmpeg_ir::design::feature::Feature {
        serde_json::from_value(json!({"id": id, "name": name,
            "suppressed": {"kind": "literal", "value": false},
            "definition": {"operation": operation}}))
        .unwrap()
    }

    fn option(kind: &str, value: Value) -> Value {
        json!({"kind": kind, "value": {"kind": "literal", "value": value}})
    }

    /// A canvas as the decoder states it, on the plane x = 1.
    fn reference(extent: [[f64; 2]; 2]) -> Value {
        let mut options = json!({"f3d:asset": option("text", json!("test:model:asset#a")),
            "f3d:visible": option("bool", json!(true)),
            "f3d:mirror_u": option("bool", json!(false)),
            "f3d:mirror_v": option("bool", json!(false)),
            "f3d:opacity": option("real", json!(0.25))});
        for (name, value) in [("origin", [1.0, 2.0, 3.0])] {
            for (axis, at) in ["x", "y", "z"].into_iter().zip(value) {
                options[format!("f3d:{name}_{axis}")] = option("length", json!(at));
            }
        }
        for (name, value) in [("u_axis", [0.0, 1.0, 0.0]), ("v_axis", [0.0, 0.0, 1.0])] {
            for (axis, at) in ["x", "y", "z"].into_iter().zip(value) {
                options[format!("f3d:{name}_{axis}")] = option("real", json!(at));
            }
        }
        for (at, [u, v]) in extent.into_iter().enumerate() {
            options[format!("f3d:bound_{at}_u")] = option("length", json!(u));
            options[format!("f3d:bound_{at}_v")] = option("length", json!(v));
        }
        json!({"kind": "native", "value": {"kind": "f3d:Canvas", "native_options": options,
            "source_settings": {}}})
    }

    fn native(kind: &str) -> Value {
        json!({"kind": "native", "value": {"kind": kind, "native_options": {},
            "source_settings": {}}})
    }

    #[test]
    fn headers_give_the_pixel_size() {
        assert_eq!(image_header(&png(40, 20)), Some(([40, 20], "png")));
        assert_eq!(image_header(&jpeg(30, 10)), Some(([30, 10], "jpeg")));
        assert_eq!(image_header(&png(0, 20)), None);
        assert_eq!(image_header(b"GIF89a"), None);
        assert_eq!(image_header(&png(40, 20)[..10]), None);
        assert_eq!(image_header(&jpeg(30, 10)[..12]), None);
    }

    #[test]
    fn a_canvas_is_placed_by_its_frame_and_extent() {
        let model = model(&png(40, 20), reference([[-10.0, 4.0], [30.0, 24.0]]));
        let plan = plan(&model, false);
        assert!(plan.lost.is_empty());
        let [canvas] = plan.canvases.as_slice() else {
            panic!("one canvas")
        };
        assert_eq!(canvas.pixels, [40, 20]);
        assert_eq!(canvas.center, [10.0, 14.0]);
        assert_eq!(canvas.width, 40.0);
        assert_eq!(canvas.opacity, 0.25);
        assert_eq!(canvas.origin, [1.0, 2.0, 3.0]);
        assert_eq!(canvas.x_dir, [0.0, 1.0, 0.0]);
        assert_eq!(plan.outcome("test:model:feature#c"), Some(Ok(())));
        assert_eq!(plan.outcome("test:model:feature#other"), None);
    }

    #[test]
    fn a_stood_up_design_rotates_the_plane() {
        let model = model(&png(40, 20), reference([[0.0, 0.0], [40.0, 20.0]]));
        let plan = plan(&model, true);
        let canvas = &plan.canvases[0];
        // X -> X, Y -> Z, Z -> -Y.
        assert_eq!(canvas.origin, [1.0, -3.0, 2.0]);
        assert_eq!(canvas.x_dir, [0.0, 0.0, 1.0]);
        assert_eq!(canvas.y_dir, [0.0, -1.0, 0.0]);
    }

    #[test]
    fn what_cannot_be_carried_is_named() {
        // A frame that stretches the image.
        let stretched = model(&png(40, 20), reference([[0.0, 0.0], [40.0, 30.0]]));
        let plan = plan(&stretched, false);
        assert!(plan.canvases.is_empty());
        assert!(
            plan.lost[0].reason.contains("proportions"),
            "{:?}",
            plan.lost
        );
        // An image that is not a PNG or a JPEG.
        let gif = model(b"GIF89a....", reference([[0.0, 0.0], [40.0, 20.0]]));
        assert!(plan_reason(&gif).contains("neither a PNG nor a JPEG"));
        // A mirrored canvas.
        let mut mirrored = reference([[0.0, 0.0], [40.0, 20.0]]);
        mirrored["value"]["native_options"]["f3d:mirror_u"] = option("bool", json!(true));
        assert!(plan_reason(&model(&png(40, 20), mirrored)).contains("mirrored"));
        // No opacity.
        let mut plain = reference([[0.0, 0.0], [40.0, 20.0]]);
        plain["value"]["native_options"]
            .as_object_mut()
            .unwrap()
            .remove("f3d:opacity");
        assert!(plan_reason(&model(&png(40, 20), plain)).contains("opacity"));
        // An assembly.
        let mut assembly = model(&png(40, 20), reference([[0.0, 0.0], [40.0, 20.0]]));
        assembly.assembly = Some(dutchman_core::Assembly {
            own_part: None,
            parts: vec![],
            definitions: vec![],
            identities: vec![],
            placements: vec![],
            joints: vec![],
            links: Vec::new(),
            left_out: vec![],
            held: vec![],
            joint_notes: vec![],
            stored_placements: vec![],
        });
        assert!(plan_reason(&assembly).contains("assembly"));
    }

    fn plan_reason(model: &Model) -> String {
        let plan = plan(model, false);
        assert!(plan.canvases.is_empty());
        plan.lost[0].reason.clone()
    }

    #[test]
    fn a_decal_and_a_native_canvas_are_reported_not_dropped() {
        let decal = model(&png(4, 4), native("f3d:Decal"));
        let plan = plan(&decal, false);
        assert_eq!(plan.lost.len(), 1);
        assert_eq!(plan.lost[0].kind, Kind::Decal);
        let native = model(&png(4, 4), native("f3d:Canvas"));
        assert_eq!(super::plan(&native, false).lost[0].kind, Kind::Canvas);
        let mut text = Report::default();
        report(&plan, &mut text);
        let details: Vec<String> = text
            .losses()
            .iter()
            .map(|loss| loss.detail.clone())
            .collect();
        assert!(
            details
                .iter()
                .any(|detail| detail.contains("the design has 1 image which was not carried over")),
            "{details:?}"
        );
        assert!(details
            .iter()
            .any(|detail| detail.contains("decal \"Backdrop\"")));
    }

    #[test]
    fn a_canvas_solidcraft_refuses_is_left_out_and_named() {
        let mut model = model(&png(40, 20), reference([[0.0, 0.0], [40.0, 20.0]]));
        let second = model.ir.design.features[0].clone();
        model.ir.design.features.push(second);
        let planned = plan(&model, false);
        let mut calls = 0;
        let kept = keep_openable(planned, |_| {
            calls += 1;
            Ok((calls == 2).then(|| "bad image".to_owned()))
        })
        .unwrap();
        assert_eq!(kept.canvases.len(), 1);
        assert_eq!(kept.lost.len(), 1);
        assert!(kept.lost[0].reason.contains("could not open"));
        assert!(kept.lost[0].reason.contains("bad image"));
    }

    #[test]
    fn a_suppressed_image_is_left_to_the_timeline() {
        let mut model = model(&png(40, 20), reference([[0.0, 0.0], [40.0, 20.0]]));
        model.ir.design.features[0].suppressed = Some(Dimension::Literal(true));
        assert!(plan(&model, false).is_empty());
    }

    #[test]
    fn canvases_are_added_to_a_container_once_per_image() {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("document.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(br#"{"format":"solidcraft/23","next_id":5,"features":[]}"#)
            .unwrap();
        let container = zip.finish().unwrap().into_inner();
        let mut model = model(&png(40, 20), reference([[0.0, 0.0], [40.0, 20.0]]));
        let second = model.ir.design.features[0].clone();
        model.ir.design.features.push(second);
        let plan = plan(&model, false);
        assert_eq!(plan.canvases.len(), 2);
        let written = add_to_container(container.clone(), &plan).unwrap();
        let mut archive = zip::ZipArchive::new(Cursor::new(written)).unwrap();
        let doc: Value =
            serde_json::from_reader(archive.by_name("document.json").unwrap()).unwrap();
        assert_eq!(doc["next_id"], 7);
        assert_eq!(doc["canvases"][0]["id"], 5);
        assert_eq!(doc["canvases"][1]["id"], 6);
        assert_eq!(doc["canvases"][0]["name"], "Backdrop");
        assert_eq!(doc["canvases"][1]["name"], "Backdrop 2");
        assert_eq!(doc["canvases"][0]["plane"]["type"], "custom");
        assert_eq!(doc["canvases"][0]["format"], "png");
        let blob = doc["canvases"][0]["image_blob"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(doc["canvases"][1]["image_blob"], blob.as_str());
        let mut stored = Vec::new();
        archive
            .by_name(&blob)
            .unwrap()
            .read_to_end(&mut stored)
            .unwrap();
        assert_eq!(stored, png(40, 20));
        let blobs = (0..archive.len())
            .filter(|index| {
                archive
                    .by_index(*index)
                    .unwrap()
                    .name()
                    .unwrap()
                    .starts_with("blobs/")
            })
            .count();
        assert_eq!(blobs, 1);
        // A design with no canvas is returned byte for byte.
        assert_eq!(
            add_to_container(container.clone(), &Plan::default()).unwrap(),
            container
        );
    }

    #[test]
    fn a_written_design_holds_the_canvas_and_reports_the_decal() {
        use dutchman_core::Writer;
        let mut model = crate::testing::cube();
        let image = png(40, 20);
        model.ir.model.assets.push(
            serde_json::from_value(
                json!({"id": "test:model:asset#a", "media_type": "image/png",
                "content": {"kind": "embedded", "data": base64(&image)}}),
            )
            .unwrap(),
        );
        model.ir.design.features.push(image_feature(
            "test:model:feature#canvas",
            "test:model:feature#canvas",
            reference([[0.0, 0.0], [40.0, 20.0]]),
        ));
        model.ir.design.features.push(image_feature(
            "test:model:feature#decal",
            "test:model:feature#decal",
            native("f3d:Decal"),
        ));
        let mut out = Vec::new();
        let mut report = Report::default();
        crate::SolidCraftWriter::default()
            .write(&model, &mut out, &mut report)
            .unwrap();
        let mut archive = zip::ZipArchive::new(Cursor::new(out)).unwrap();
        let doc: Value =
            serde_json::from_reader(archive.by_name("document.json").unwrap()).unwrap();
        assert_eq!(doc["canvases"].as_array().map(Vec::len), Some(1));
        assert_eq!(doc["canvases"][0]["pixels"], json!([40, 20]));
        let blob = doc["canvases"][0]["image_blob"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(archive.by_name(&blob).is_ok());
        let details: Vec<String> = report
            .losses()
            .iter()
            .map(|loss| loss.detail.clone())
            .collect();
        assert!(
            details
                .iter()
                .any(|detail| detail
                    .contains("decal \"test:model:feature#decal\" was not carried over")),
            "{details:?}"
        );
        // The canvas id differs from every feature id.
        let ids: Vec<u64> = doc["features"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|feature| feature["id"].as_u64())
            .chain([doc["canvases"][0]["id"].as_u64().unwrap()])
            .collect();
        let unique: std::collections::BTreeSet<u64> = ids.iter().copied().collect();
        assert_eq!(ids.len(), unique.len());
    }
}
