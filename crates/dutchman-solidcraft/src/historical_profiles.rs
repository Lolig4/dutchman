//! Retained sketch loops are candidates, not a resolved material-region selection.
use dutchman_core::Model;
use serde_json::{json, Value};

/// Bound combinatorial work and only reconsider one ambiguous historical pick.
pub(crate) fn candidates(model: &Model) -> Vec<(usize, Value)> {
    let Ok(document) = dutchman_core::ir_wire::to_value(&model.ir) else {
        return Vec::new();
    };
    let features = document
        .pointer("/model/features")
        .and_then(Value::as_array);
    let mut selected = None;
    for (index, feature) in features.into_iter().flatten().enumerate() {
        let Some(readings) = readings(feature, &document) else {
            continue;
        };
        if selected.is_some() {
            return Vec::new();
        }
        selected = Some((index, readings));
    }
    let Some((index, readings)) = selected else {
        return Vec::new();
    };
    // The design layer has no typed form for these model-layer readings, so they stay JSON.
    readings
        .into_iter()
        .map(|definition| (index, definition))
        .collect()
}

fn readings(feature: &Value, document: &Value) -> Option<Vec<Value>> {
    let definition = feature.get("definition")?;
    let operation = definition.pointer("/value/value")?;
    if definition.pointer("/value/kind")?.as_str()? != "extrude"
        || !matches!(
            operation.pointer("/profile/value/kind")?.as_str()?,
            "historical" | "historical_faces"
        )
    {
        return None;
    }
    let properties = feature.get("source_properties")?;
    if properties.get("historical_face_offset").is_some() {
        return None;
    }
    let raw = properties.get("historical_face_sketch")?.as_str()?;
    let qualified = feature
        .get("id")?
        .as_str()?
        .split_once('@')
        .and_then(|(prefix, _)| {
            raw.strip_prefix("f3d:")
                .map(|tail| format!("{prefix}@{tail}"))
        });
    let sketch = document
        .pointer("/model/sketches")?
        .as_array()?
        .iter()
        .find(|sketch| {
            let id = sketch.get("id").and_then(Value::as_str);
            id == Some(raw)
                || qualified
                    .as_deref()
                    .is_some_and(|qualified| id == Some(qualified))
        })?;
    let text = properties.get("historical_face_profiles")?.as_str()?;
    if text.len() > 100 {
        return None;
    }
    let mut loops = text
        .split(',')
        .map(str::parse::<usize>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    loops.sort_unstable();
    loops.dedup();
    let sketch_row = sketch;
    let count = sketch_row.get("profiles")?.as_array()?.len();
    if loops.is_empty() || loops.len() > 3 || loops.iter().any(|i| *i >= count) {
        return None;
    }
    let mut out = Vec::new();
    for mask in 1usize..(1usize.checked_shl(u32::try_from(loops.len()).ok()?)?) {
        let profiles: Vec<_> = loops
            .iter()
            .enumerate()
            .filter_map(|(bit, index)| {
                (mask & 1usize.checked_shl(u32::try_from(bit).ok()?)? != 0).then_some(*index)
            })
            .collect();
        let mut candidate = definition.clone();
        *candidate.pointer_mut("/value/value/profile/value")? = json!({
            "kind":"sketch_profiles", "value":{"sketch":sketch.get("id")?.as_str()?, "profiles":profiles}
        });
        out.push(candidate);
    }
    Some(out)
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;
    use crate::{SolidCraftEvaluator, SolidCraftWriter};
    use std::io::Cursor;
    use std::sync::Arc;
    use std::time::Duration;

    pub(crate) fn model() -> Model {
        let mut model = crate::testing::cube();
        let mut wire = dutchman_core::ir_wire::to_value(&model.ir).unwrap();
        let sketch = "synthetic:model:sketch#rings";
        wire["model"]["sketches"] = json!([{"id":sketch,"placement":{"kind":"resolved","frame":{
            "origin":{"x":0.0,"y":0.0,"z":0.0},"normal":{"x":0.0,"y":0.0,"z":1.0},"u_axis":{"x":1.0,"y":0.0,"z":0.0}}},
            "profiles":[[{"entity":"synthetic:model:sketch-entity#outer","reversed":false}],[{"entity":"synthetic:model:sketch-entity#inner","reversed":false}]]}]);
        wire["model"]["sketch_entities"] = json!([
            {"id":"synthetic:model:sketch-entity#outer","sketch":sketch,"construction":false,"geometry":{"kind":"circle","center":{"u":5.0,"v":5.0},"radius":4.0},"endpoint_refs":[]},
            {"id":"synthetic:model:sketch-entity#inner","sketch":sketch,"construction":false,"geometry":{"kind":"circle","center":{"u":5.0,"v":5.0},"radius":2.0},"endpoint_refs":[]}
        ]);
        // A square base makes the circles cut candidates rather than new bodies;
        // new-body area proofs would correctly reject circles as the source cube.
        let square: Vec<Value> = (0..4).map(|i| json!({"entity":format!("synthetic:model:sketch-entity#square{i}"),"reversed":false})).collect();
        wire["model"]["sketches"][0]["profiles"]
            .as_array_mut()
            .unwrap()
            .insert(0, json!(square));
        for (i, (a, b)) in [
            ([0.0, 0.0], [10.0, 0.0]),
            ([10.0, 0.0], [10.0, 10.0]),
            ([10.0, 10.0], [0.0, 10.0]),
            ([0.0, 10.0], [0.0, 0.0]),
        ]
        .into_iter()
        .enumerate()
        {
            wire["model"]["sketch_entities"].as_array_mut().unwrap().push(json!({"id":format!("synthetic:model:sketch-entity#square{i}"),"sketch":sketch,"construction":false,"geometry":{"kind":"line","start":{"u":a[0],"v":a[1]},"end":{"u":b[0],"v":b[1]}},"endpoint_refs":[]}));
        }
        wire["model"]["sketch_constraints"] = json!([]);
        wire["model"]["parameters"] = json!([]);
        let builder = crate::testing::feature(
            1,
            0,
            "Rings",
            json!({"kind":"sketch","value":{"sketch":{"kind":"planar","sketch":sketch}}}),
        );
        let mut extrude = crate::testing::feature(
            3,
            2,
            "Sweep",
            json!({"kind":"extrude","value":{
            "profile":{"kind":"planar","value":{"kind":"historical","value":{"state":"synthetic:model:state#before","faces":["synthetic:model:face#cap"],"native":["synthetic pick"]}}},
            "direction":{"kind":"profile_normal"},"start":{"kind":"profile_plane"},"extent":{"kind":"one_sided","side":{"termination":{"kind":"blind","length":10.0}}},"op":"cut"}}),
        );
        extrude["source_properties"] =
            json!({"historical_face_sketch":sketch,"historical_face_profiles":"1,2"});
        let base = crate::testing::feature(
            2,
            1,
            "Base",
            json!({"kind":"extrude","value":{
            "profile":{"kind":"planar","value":{"kind":"sketch_profiles","value":{"sketch":sketch,"profiles":[0]}}},"direction":{"kind":"profile_normal"},"start":{"kind":"profile_plane"},"extent":{"kind":"one_sided","side":{"termination":{"kind":"blind","length":10.0}}},"op":"new_body"}}),
        );
        wire["model"]["features"] = json!([builder, base, extrude]);
        // The sweep selects the cap face of the state stored before it.
        wire["model"]["feature_input_topologies"] = json!([{
            "id": "synthetic:model:state#before", "input_of": "f3d:model:feature#3",
            "bodies": [], "faces": ["synthetic:model:face#cap"], "edges": ["synthetic:model:edge#ring"],
            "edge_geometry": [{"edge": "synthetic:model:edge#ring", "faces": ["synthetic:model:face#cap"],
                "start": {"x": 7.0, "y": 5.0, "z": 0.0}, "interior": {"x": 3.0, "y": 5.0, "z": 0.0},
                "end": {"x": 7.0, "y": 5.0, "z": 0.0}, "tangent": {"x": 0.0, "y": -1.0, "z": 0.0}}],
            "face_geometry": [{"face": "synthetic:model:face#cap", "surface": {"kind": "plane",
                "origin": {"x": 0.0, "y": 0.0, "z": 0.0}, "normal": {"x": 0.0, "y": 0.0, "z": 1.0},
                "u_axis": {"x": 1.0, "y": 0.0, "z": 0.0}}}],
            "face_owners": [], "body_writers": [], "vertices": []}]);
        // The rows above are the model-history view; the adapter states them in the design layer.
        model.ir = crate::testing::design::legacy::from_value(wire).unwrap();
        model
    }

    #[derive(Debug)]
    pub(crate) struct Measurement {
        pub(crate) tie: bool,
        pub(crate) unavailable: bool,
    }
    impl SolidCraftEvaluator for Measurement {
        fn evaluate(&self, design: &[u8], _: Duration, _: &str) -> Result<Value, String> {
            if self.unavailable {
                return Err("measurement unavailable".to_owned());
            }
            let mut archive = zip::ZipArchive::new(Cursor::new(design)).unwrap();
            let doc: Value =
                serde_json::from_reader(archive.by_name("document.json").unwrap()).unwrap();
            let extrude = doc["features"]
                .as_array()
                .unwrap()
                .iter()
                .rev()
                .find(|f| f["type"] == "extrude" && f["suppressed"] != true);
            let matches = extrude.is_none_or(|f| {
                let profiles = f["profiles"].to_string();
                self.tie || (profiles.contains("\"c2\"") && !profiles.contains("\"c1\""))
            });
            Ok(
                json!({"bodies":[{"volume_mm3":if matches {1000.0} else {500.0},"area_mm2":600.0,"faces":6,"bbox":{"min":[0,0,0],"max":[10,10,10]}}],"timeline":[],"total":{"faces":6}}),
            )
        }
        fn run(&self, _: &[u8], _: &[Value], _: Duration, _: &str) -> Result<Vec<Value>, String> {
            Err("not supported by this synthetic evaluator".to_owned())
        }
    }

    #[test]
    fn repeated_equal_ranked_profile_recovery_has_identical_history() {
        let model = model();
        let writer = SolidCraftWriter::new().evaluator(Arc::new(Measurement {
            tie: false,
            unavailable: false,
        }));
        for _ in 0..64 {
            // Decoded model-layer loop subsets are not design-layer inputs.
            assert!(writer
                .confirm_historical_profile(&model, "", None, &[])
                .is_none());
            let tied = SolidCraftWriter::new().evaluator(Arc::new(Measurement {
                tie: true,
                unavailable: false,
            }));
            assert!(tied
                .confirm_historical_profile(&model, "", None, &[])
                .is_none());
        }
    }

    #[test]
    fn historical_profiles_require_a_unique_complete_shape_match() {
        let model = model();
        assert_eq!(
            candidates(&model).len(),
            3,
            "{:#}",
            dutchman_core::design_history::project(
                &model.ir,
                &mut dutchman_core::Report::default()
            )
            .map(|(rows, _)| rows["features"].clone())
            .unwrap_or_default()
        );

        let older = SolidCraftWriter::new()
            .target_version(Some(crate::SolidCraftVersion::V0_45_0))
            .evaluator(Arc::new(Measurement {
                tie: false,
                unavailable: false,
            }));
        assert!(older
            .confirm_historical_profile(&model, "", None, &[])
            .is_none());
        for (tie, unavailable, confirmed) in [
            (false, false, false),
            (true, false, false),
            (false, true, false),
        ] {
            let writer =
                SolidCraftWriter::new().evaluator(Arc::new(Measurement { tie, unavailable }));
            let found = writer.confirm_historical_profile(&model, "", None, &[]);
            assert_eq!(
                found.is_some(),
                confirmed,
                "tie={tie} unavailable={unavailable}"
            );
        }
    }
}
