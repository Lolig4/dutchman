//! SolidCraft's design container: a zip holding `document.json`, `container.json` and
//! content-addressed payloads under `blobs/`, laid out as SolidCraft writes it.

use std::io::{Cursor, Write};

use dutchman_core::Error;
use serde_json::Value;
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

/// The container version SolidCraft writes and reads.
const VERSION: &str = "solidcraft-container/1";

/// A container being written: payloads first, then the document that refers to them.
pub(crate) struct Container {
    zip: ZipWriter<Cursor<Vec<u8>>>,
    step_blob: String,
    split_steps: Vec<(String, usize)>,
    /// Blob paths already written, so an identical payload is stored once.
    blobs: Vec<String>,
}

impl Container {
    /// Starts a container holding `step` as its one STEP payload.
    pub(crate) fn new(step: &[u8]) -> Result<Self, Error> {
        let mut container = Container::empty();
        container.step_blob = container.add_step(step)?;
        Ok(container)
    }

    /// Store large restatements as bounded whole-body imports.
    pub(crate) fn for_model(model: &dutchman_core::Model, step: &str) -> Result<Self, Error> {
        Self::for_model_with_limit(model, step, crate::step::MAX_STEP_BYTES)
    }

    fn for_model_with_limit(
        model: &dutchman_core::Model,
        step: &str,
        limit: usize,
    ) -> Result<Self, Error> {
        if step.len() <= limit {
            return Self::new(step.as_bytes());
        }
        let mut container = Self::empty();
        // This reference is replaced in finish; the oversized payload is never stored.
        container.step_blob = "split-original-step".to_owned();
        container.split_steps = container.add_imports(model, step, limit)?;
        Ok(container)
    }

    /// Adds `step` as one payload, or one for each body when it is over the import limit,
    /// returning each blob path with the number of shapes it holds.
    pub(crate) fn add_imports(
        &mut self,
        model: &dutchman_core::Model,
        step: &str,
        limit: usize,
    ) -> Result<Vec<(String, usize)>, Error> {
        let shapes = crate::history::faces::shape_count;
        if step.len() <= limit {
            return Ok(vec![(self.add_step(step.as_bytes())?, shapes(step))]);
        }
        crate::step::imports(model, step, limit)?
            .iter()
            .map(|text| Ok((self.add_step(text.as_bytes())?, shapes(text))))
            .collect()
    }

    /// Starts a container with no payloads yet.
    pub(crate) fn empty() -> Self {
        Container {
            zip: ZipWriter::new(Cursor::new(Vec::new())),
            step_blob: String::new(),
            split_steps: Vec::new(),
            blobs: Vec::new(),
        }
    }

    /// Adds another STEP payload, stored once by its content, and returns its blob path.
    pub(crate) fn add_step(&mut self, step: &[u8]) -> Result<String, Error> {
        let neutral = neutral_product_ids(step);
        let step = neutral.as_slice();
        validate_step_numbers(step)?;
        let name = format!("blobs/{}.step", hex(&Sha256::digest(step)));
        if !self.blobs.contains(&name) {
            self.part(&name, step, CompressionMethod::Deflated)?;
            self.blobs.push(name.clone());
        }
        Ok(name)
    }

    /// Adds a payload under the blob path `name` (`blobs/<sha256>.<extension>`), once.
    pub(crate) fn add_blob(&mut self, name: &str, bytes: &[u8]) -> Result<(), Error> {
        if !self.blobs.iter().any(|known| known == name) {
            self.part(name, bytes, CompressionMethod::Deflated)?;
            self.blobs.push(name.to_owned());
        }
        Ok(())
    }

    /// Retains a linked design so file conversion can publish it beside the main file.
    pub(crate) fn add_companion(&mut self, name: &str, bytes: &[u8]) -> Result<(), Error> {
        let path = format!("companions/{name}");
        if !self.blobs.contains(&path) {
            self.part(&path, bytes, CompressionMethod::Deflated)?;
            self.blobs.push(path);
        }
        Ok(())
    }

    /// The container path of the STEP payload, as the document refers to it.
    pub(crate) fn step_blob(&self) -> &str {
        &self.step_blob
    }

    /// Adds `document` and the container stamp, and returns the finished container.
    pub(crate) fn finish(mut self, document: &Value) -> Result<Vec<u8>, Error> {
        let mut document = document.clone();
        self.expand_imports(&mut document)?;
        validate_numbers(&document, "document", "")?;
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .compression_level(Some(1));
        self.zip
            .start_file("document.json", options)
            .map_err(encode)?;
        serde_json::to_writer(&mut self.zip, &document).map_err(encode)?;
        let stamp =
            serde_json::to_vec(&serde_json::json!({ "format": VERSION })).map_err(encode)?;
        self.part("container.json", &stamp, CompressionMethod::Stored)?;
        Ok(self.zip.finish().map_err(encode)?.into_inner())
    }

    fn expand_imports(&self, document: &mut Value) -> Result<(), Error> {
        if self.split_steps.is_empty() {
            return Ok(());
        }
        let mut next = document
            .get("next_id")
            .and_then(Value::as_u64)
            .ok_or_else(|| encode("the design has no next feature id"))?;
        if let Some(features) = document.get_mut("features").and_then(Value::as_array_mut) {
            let mut expanded = Vec::new();
            for feature in features.iter() {
                if feature.get("step_blob").and_then(Value::as_str) != Some(&self.step_blob) {
                    expanded.push(feature.clone());
                    continue;
                }
                expanded.extend(split_import(feature, &self.split_steps, || {
                    let id = next;
                    next = next
                        .checked_add(1)
                        .ok_or_else(|| encode("too many import features"))?;
                    Ok(id)
                })?);
            }
            *features = expanded;
        }
        document["next_id"] = Value::from(next);
        Ok(())
    }

    fn part(&mut self, name: &str, bytes: &[u8], method: CompressionMethod) -> Result<(), Error> {
        let level = (method == CompressionMethod::Deflated).then_some(1);
        let options = SimpleFileOptions::default()
            .compression_method(method)
            .compression_level(level);
        self.zip.start_file(name, options).map_err(encode)?;
        self.zip.write_all(bytes).map_err(encode)
    }
}

/// Rewrite only PRODUCT's id string, leaving every other byte intact. The source root
/// marker wins over file order; writers without that marker use the first product.
fn neutral_product_ids(step: &[u8]) -> Vec<u8> {
    let mut cursor = 0;
    let mut ids = Vec::new();
    while let Some(token) = step_token(step, &mut cursor) {
        if token != b"#" {
            continue;
        }
        let mut probe = cursor;
        let Some(number) = step_token(step, &mut probe) else {
            continue;
        };
        if number.is_empty()
            || !number.iter().all(u8::is_ascii_digit)
            || step_token(step, &mut probe) != Some(b"=")
            || step_token(step, &mut probe) != Some(b"PRODUCT")
            || step_token(step, &mut probe) != Some(b"(")
        {
            continue;
        }
        let Some(id) = step_token(step, &mut probe) else {
            continue;
        };
        if !id.starts_with(b"'")
            || !id.ends_with(b"'")
            || step_token(step, &mut probe) != Some(b",")
        {
            continue;
        }
        // Tokens borrow the original buffer, so their offsets locate exactly the id.
        let start = id.as_ptr() as usize - step.as_ptr() as usize;
        ids.push((
            start,
            start + id.len(),
            id.ends_with(b"#root'") || id == b"'root'",
        ));
        cursor = probe;
    }
    let root = ids
        .iter()
        .position(|(_, _, root)| *root)
        .unwrap_or_default();
    let mut output = Vec::with_capacity(step.len());
    let mut copied = 0;
    for (index, (start, end, _)) in ids.into_iter().enumerate() {
        if let Some(bytes) = step.get(copied..start) {
            output.extend_from_slice(bytes);
        }
        if index == root {
            output.extend_from_slice(b"'root'");
        } else {
            output.extend_from_slice(format!("'product-{index}'").as_bytes());
        }
        copied = end;
    }
    if let Some(bytes) = step.get(copied..) {
        output.extend_from_slice(bytes);
    }
    output
}

/// STEP tokens, respecting quoted strings (including doubled quotes) and comments.
fn step_token<'a>(bytes: &'a [u8], cursor: &mut usize) -> Option<&'a [u8]> {
    loop {
        let byte = *bytes.get(*cursor)?;
        if byte.is_ascii_whitespace() {
            *cursor += 1;
        } else if bytes.get(*cursor..)?.starts_with(b"/*") {
            *cursor += 2;
            while !bytes.get(*cursor..)?.starts_with(b"*/") {
                *cursor += 1;
            }
            *cursor += 2;
        } else {
            break;
        }
    }
    let start = *cursor;
    let first = *bytes.get(start)?;
    *cursor += 1;
    if first == b'\'' {
        loop {
            let byte = *bytes.get(*cursor)?;
            *cursor += 1;
            if byte == b'\'' {
                if bytes.get(*cursor) == Some(&b'\'') {
                    *cursor += 1;
                } else {
                    break;
                }
            }
        }
    } else if first.is_ascii_alphanumeric() || first == b'_' {
        while bytes
            .get(*cursor)
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            *cursor += 1;
        }
    }
    bytes.get(start..*cursor)
}

/// The document of a finished container.
pub(crate) fn document(container: &[u8]) -> Result<Value, Error> {
    let mut archive = ZipArchive::new(Cursor::new(container)).map_err(encode)?;
    let file = archive.by_name("document.json").map_err(encode)?;
    serde_json::from_reader(file).map_err(encode)
}

/// A finished container with `document` in place of its own.
pub(crate) fn with_document(container: &[u8], document: &Value) -> Result<Vec<u8>, Error> {
    let mut archive = ZipArchive::new(Cursor::new(container)).map_err(encode)?;
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(1));
    for index in 0..archive.len() {
        let file = archive.by_index_raw(index).map_err(encode)?;
        if file.name().is_ok_and(|name| name == "document.json") {
            zip.start_file("document.json", options).map_err(encode)?;
            serde_json::to_writer(&mut zip, document).map_err(encode)?;
        } else {
            zip.raw_copy_file(file).map_err(encode)?;
        }
    }
    Ok(zip.finish().map_err(encode)?.into_inner())
}

#[cfg(test)]
mod neutral_tests {
    use super::neutral_product_ids;

    #[test]
    fn unmarked_products_use_file_order_and_unique_ids() {
        assert_eq!(
            neutral_product_ids(b"#1=PRODUCT('same','A','',());#2=PRODUCT('same','B','',());"),
            b"#1=PRODUCT('root','A','',());#2=PRODUCT('product-1','B','',());"
        );
    }

    #[test]
    fn product_ids_are_neutral_and_other_bytes_are_unchanged() {
        let input = b"DATA;\n#1=PRODUCT('f3d:child','Child''s name','',());\n#2 = PRODUCT ( 'f3d:model:product-definition#root', 'Root', '', ());\n#3=PRODUCT_DEFINITION('f3d:child',#1);\n/* #4=PRODUCT('fake','comment','',()); */\n#5=OTHER('PRODUCT(''fake'')');\nENDSEC;";
        let expected = b"DATA;\n#1=PRODUCT('product-0','Child''s name','',());\n#2 = PRODUCT ( 'root', 'Root', '', ());\n#3=PRODUCT_DEFINITION('f3d:child',#1);\n/* #4=PRODUCT('fake','comment','',()); */\n#5=OTHER('PRODUCT(''fake'')');\nENDSEC;";
        assert_eq!(neutral_product_ids(input), expected);
        assert_eq!(neutral_product_ids(expected), expected);
    }
}

/// Lower-case hex, as SolidCraft names its blobs.
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn encode(err: impl std::fmt::Display) -> Error {
    Error::Encode(format!("cannot build the design container: {err}"))
}

// Bounds are deliberately generous: millimeters (1,000 km), degrees/radians,
// repeat counts, and otherwise scalar values. IDs retain their full integer range.
pub(crate) fn validate_numbers(value: &Value, path: &str, kind: &str) -> Result<(), Error> {
    let bound = match kind {
        "angle" | "sweep" | "rotation" => 1e6,
        "count" | "instances" | "degree" => 1e6,
        _ => 1e9,
    };
    let reject = || {
        Error::Encode(format!(
        "cannot save the design: numeric-range guard at {path}; use finite values within the supported numeric range"
    ))
    };
    match value {
        Value::Number(n) => {
            let is_id = matches!(
                kind,
                "id" | "next_id" | "component" | "parent" | "occurrence"
            );
            if !is_id && n.as_f64().is_none_or(|n| !n.is_finite() || n.abs() > bound) {
                return Err(reject());
            }
        }
        // serde_json turns non-finite floating point values into null. Numeric
        // slots must therefore reject null as well as out-of-range numbers. A sketch
        // constraint's slots name geometry (or nothing), so null there means "not set".
        Value::Null
            if !path.contains("/constraints/")
                && matches!(
                    kind,
                    "x" | "y"
                        | "z"
                        | "u"
                        | "v"
                        | "origin"
                        | "position"
                        | "start"
                        | "end"
                        | "center"
                        | "transform"
                        | "x_dir"
                        | "y_dir"
                        | "normal"
                        | "radius"
                        | "distance"
                        | "length"
                        | "angle"
                        | "count"
                        | "points"
                        | "knots"
                        | "weights"
                ) =>
        {
            return Err(reject())
        }
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                validate_numbers(item, &format!("{path}/{i}"), kind)?;
            }
        }
        Value::Object(fields) => {
            for (key, item) in fields {
                validate_numbers(item, &format!("{path}/{key}"), key)?;
            }
        }
        Value::String(expr) if kind == "expr" => {
            // Check numeric literals, including scientific notation, without
            // treating digits in parameter names as numbers.
            let mut chars = expr.chars().peekable();
            while let Some(c) = chars.next() {
                if c.is_alphabetic() || c == '_' {
                    while chars
                        .peek()
                        .is_some_and(|c| c.is_alphanumeric() || *c == '_')
                    {
                        chars.next();
                    }
                } else if c.is_ascii_digit() || c == '.' {
                    let mut token = String::from(c);
                    while let Some(&next) = chars.peek() {
                        let exponent_sign =
                            matches!(next, '+' | '-') && token.ends_with(['e', 'E']);
                        if next.is_ascii_digit() || matches!(next, '.' | 'e' | 'E') || exponent_sign
                        {
                            token.push(next);
                            chars.next();
                        } else {
                            break;
                        }
                    }
                    if token
                        .parse::<f64>()
                        .is_ok_and(|n| !n.is_finite() || n.abs() > bound)
                    {
                        return Err(reject());
                    }
                }
            }
        }
        _ => {}
    }
    Ok(())
}

// STEP strings and entity references are not measurements. Check the remaining
// numeric tokens before embedding a payload from the geometry encoder.
fn validate_step_numbers(bytes: &[u8]) -> Result<(), Error> {
    let text = std::str::from_utf8(bytes).map_err(encode)?;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\'' {
            while let Some(c) = chars.next() {
                if c == '\'' {
                    if chars.peek() == Some(&'\'') {
                        chars.next();
                    } else {
                        break;
                    }
                }
            }
        } else if c == '#' || c.is_alphabetic() || c == '_' {
            while chars
                .peek()
                .is_some_and(|c| c.is_alphanumeric() || *c == '_')
            {
                chars.next();
            }
        } else if c.is_ascii_digit() || c == '.' || c == '-' || c == '+' {
            let mut token = String::from(c);
            while chars
                .peek()
                .is_some_and(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-'))
            {
                if let Some(c) = chars.next() {
                    token.push(c);
                }
            }
            if token
                .parse::<f64>()
                .is_ok_and(|n| !n.is_finite() || n.abs() > 1e9)
            {
                return Err(Error::Encode("cannot save the design: numeric-range guard in STEP geometry; reduce the geometry to supported finite lengths".to_owned()));
            }
        }
    }
    Ok(())
}

/// One copy of the import `feature` for each of `parts`, sharing its component, suppression
/// and placement, with its body names divided between them. The first keeps the feature's
/// id; `next_id` supplies the others.
pub(crate) fn split_import(
    feature: &Value,
    parts: &[(String, usize)],
    mut next_id: impl FnMut() -> Result<u64, Error>,
) -> Result<Vec<Value>, Error> {
    let names = feature.get("body_names").and_then(Value::as_array);
    let mut offset = 0_usize;
    let mut split = Vec::new();
    for (index, (blob, count)) in parts.iter().enumerate() {
        let mut part = feature.clone();
        let fields = part
            .as_object_mut()
            .ok_or_else(|| encode("an import feature is not an object"))?;
        fields.insert("step_blob".to_owned(), Value::String(blob.clone()));
        if index > 0 {
            fields.insert("id".to_owned(), Value::from(next_id()?));
        }
        if let Some(names) = names {
            let end = offset
                .checked_add(*count)
                .ok_or_else(|| encode("too many body names"))?;
            let names = names
                .get(offset..end)
                .ok_or_else(|| encode("split STEP bodies cannot be matched to their names"))?;
            fields.insert("body_names".to_owned(), Value::Array(names.to_vec()));
            offset = end;
        }
        split.push(part);
    }
    if names.is_some_and(|names| names.len() != offset) {
        return Err(encode(
            "split STEP bodies cannot be matched to all their names",
        ));
    }
    Ok(split)
}

#[cfg(test)]
mod numeric_tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::json;

    #[test]
    fn small_container_bytes_are_unchanged() {
        let model = crate::testing::cube();
        let step = crate::step::restate(&model, &mut dutchman_core::Report::default()).unwrap();
        let old = Container::new(step.as_bytes()).unwrap();
        let doc = crate::document::import_design(&model, old.step_blob(), false);
        let new = Container::for_model_with_limit(&model, &step, step.len()).unwrap();
        assert_eq!(old.finish(&doc).unwrap(), new.finish(&doc).unwrap());
    }

    #[test]
    fn split_features_keep_placement_suppression_and_names() {
        let mut container = Container::empty();
        container.step_blob = "original".into();
        container.split_steps = vec![("first".into(), 1), ("second".into(), 2)];
        let feature = json!({"id": 3, "type": "import", "step_blob": "original",
            "name": "Original geometry (imported)", "component": 1, "suppressed": true,
            "body_names": ["One", "Two", "Three"]});
        let mut doc = json!({"next_id": 10, "features": [feature],
            "occurrences": [{"component": 1, "transform": crate::document::IDENTITY}]});
        let occurrences = doc["occurrences"].clone();
        container.expand_imports(&mut doc).unwrap();
        assert_eq!(doc["features"].as_array().unwrap().len(), 2);
        assert_eq!(doc["features"][0]["id"], 3);
        assert_eq!(doc["features"][1]["id"], 10);
        assert_eq!(doc["next_id"], 11);
        assert_eq!(doc["features"][0]["body_names"], json!(["One"]));
        assert_eq!(doc["features"][1]["body_names"], json!(["Two", "Three"]));
        for feature in doc["features"].as_array().unwrap() {
            assert_eq!(feature["component"], 1);
            assert_eq!(feature["suppressed"], true);
        }
        assert_eq!(doc["occurrences"], occurrences);
    }

    #[test]
    fn numeric_step_guard_checks_measurements_but_skips_labels_and_references() {
        assert!(
            validate_step_numbers(b"#999999999999=CARTESIAN_POINT('1e170',(1.,2.,3.));").is_ok()
        );
        assert!(validate_step_numbers(b"#1=CARTESIAN_POINT('',(1.E170,2.,3.));").is_err());
    }

    #[test]
    fn refuses_extreme_decoded_parameter_and_nan_coordinate_before_saving() {
        let decoded = 1e170_f64;
        let parameter = json!({"params": [{"expr": format!("{decoded} mm")}]});
        let coordinate = json!({"features": [{"plane": {"origin": [f64::NAN, 0.0, 0.0]}}]});
        for doc in [parameter, coordinate, json!({"radius": 1e170})] {
            let error = Container::empty().finish(&doc).unwrap_err().to_string();
            assert!(error.contains("numeric-range guard"));
        }
    }

    #[test]
    fn refuses_extreme_nested_custom_sketch_plane_coordinates() {
        for coordinate in [1e80, -1e80, f64::INFINITY, f64::NAN] {
            let doc = json!({"features": [{"plane": {"type": "custom", "plane": {
                "origin": [coordinate, 0.0, 0.0],
                "x_dir": [1.0, 0.0, 0.0], "y_dir": [0.0, 1.0, 0.0]
            }}}]});
            assert!(Container::empty().finish(&doc).is_err());
        }
    }

    #[test]
    fn keeps_normal_values_and_parameter_names() {
        let doc = json!({"params": [{"expr": "d1234567890123 + 2.5e-3 mm"}],
            "origin": [10.0, -20.0, 0.0], "count": 12, "angle": 360.0});
        assert!(Container::empty().finish(&doc).is_ok());
        assert!(Container::empty()
            .finish(&json!({"count": 1000001}))
            .is_err());
        assert!(Container::empty().finish(&json!({"angle": 1e7})).is_err());
    }
}
