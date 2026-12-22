//! Bridge captured typed links to the neutral Insert Design writer payload.
use base64::Engine;
use cadmpeg_ir::CadIr;
use serde_json::{json, Value};
use std::collections::BTreeMap;

const MISSING: &str = "this Derived insert is not supported yet: the design reader did not supply its referenced Part Studio as a design, so no companion can be written; the final geometry is kept. Export the referenced Part Studio as STEP and convert it separately";

/// The most text all captured designs of one file may take together.
const BUDGET: usize = 256 << 20;

pub(super) fn references(
    ir: &CadIr,
    features: &BTreeMap<String, Value>,
) -> BTreeMap<String, Result<String, String>> {
    let mut budget = BUDGET;
    features
        .iter()
        .filter_map(|(id, feature)| {
            let op = feature.pointer("/definition/operation")?;
            (id.starts_with("onshape:")
                && op.pointer("/value/origin/kind").and_then(Value::as_str) == Some("linked"))
            .then(|| (id.clone(), within(&mut budget, || payload(ir, id, op))))
        })
        .collect()
}

/// Charge a captured design to what is left of the budget; none is read once it is used up.
fn within(
    budget: &mut usize,
    read: impl FnOnce() -> Result<String, String>,
) -> Result<String, String> {
    let over =
        "the captured neutral designs exceed the 256 MiB reference limit; convert a smaller studio";
    if *budget == 0 {
        return Err(over.into());
    }
    let text = read()?;
    match budget.checked_sub(text.len()) {
        Some(left) => {
            *budget = left;
            Ok(text)
        }
        None => {
            *budget = 0;
            Err(over.into())
        }
    }
}

fn payload(ir: &CadIr, feature: &str, op: &Value) -> Result<String, String> {
    let missing = || MISSING.to_owned();
    let link = op.pointer("/value/origin").ok_or_else(missing)?;
    if ["transform", "scale"]
        .iter()
        .any(|key| link.get(key).is_some_and(|v| !v.is_null()))
    {
        return Err(
            "transformed linked designs are not supported yet; kept the final geometry".into(),
        );
    }
    let definition = link
        .pointer("/document/definition")
        .and_then(Value::as_str)
        .ok_or_else(missing)?;
    let wire = serde_json::to_value(ir).map_err(|e| e.to_string())?;
    let product = wire
        .pointer("/model/product_definitions")
        .and_then(Value::as_array)
        .and_then(|rows| {
            rows.iter()
                .find(|row| row.get("id").and_then(Value::as_str) == Some(definition))
        })
        .ok_or_else(missing)?;
    let path = product
        .pointer("/storage/document/path")
        .and_then(Value::as_str)
        .ok_or_else(missing)?;
    let assets = wire
        .pointer("/model/assets")
        .and_then(Value::as_array)
        .ok_or_else(missing)?;
    let matches: Vec<_> = assets
        .iter()
        .filter(|asset| asset.get("name").and_then(Value::as_str) == Some(path))
        .collect();
    let [asset] = matches.as_slice() else {
        return Err(missing());
    };
    let data = asset
        .pointer("/content/data")
        .and_then(Value::as_str)
        .filter(|data| data.len() <= 256 << 20)
        .ok_or_else(missing)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|e| e.to_string())?;
    let step = String::from_utf8(bytes).map_err(|e| e.to_string())?;
    let view = crate::ir_read::ReadView::from_document(wire.clone());
    let retained = super::retention::read(&view, definition, &[]).rows;
    let [retained] = retained.as_slice() else {
        return Err(missing());
    };
    let keep = |id: &str| retained.ids.contains(id);
    let mut source = ir.clone();
    source.model = crate::ir_retain::model(&ir.model, &keep)?;
    source.geometry = crate::ir_retain::geometry(&ir.geometry, &keep);
    source.design = crate::ir_retain::design(&ir.design, &keep);
    let bindings = op
        .pointer("/value/source_settings/onshape:body_bindings/value")
        .and_then(Value::as_array)
        .filter(|rows| !rows.is_empty() && rows.len() <= 10_000)
        .ok_or_else(missing)?;
    let host_bodies = super::states::StateIndex::new(ir).made_by(feature);
    let mut bodies = Vec::new();
    for binding in bindings {
        let pair = binding
            .get("value")
            .and_then(Value::as_array)
            .ok_or_else(missing)?;
        let native = pair
            .first()
            .and_then(|v| v.pointer("/value/value"))
            .and_then(Value::as_str)
            .ok_or_else(missing)?;
        let body_id = pair
            .get(1)
            .and_then(|v| v.pointer("/value/picks/value/0/resolved/0/value"))
            .and_then(Value::as_str)
            .ok_or_else(missing)?;
        let body = source
            .geometry
            .bodies
            .iter_mut()
            .find(|body| body.id.as_str() == body_id)
            .ok_or_else(missing)?;
        let host_id = format!(
            "onshape:model:body#{}",
            cadmpeg_ir::ids::IdentityKey::encode_key_text(native)
        );
        let name = host_bodies
            .iter()
            .find(|body| body.id == host_id)
            .and_then(|body| body.name.clone())
            .or_else(|| body.name.clone())
            .ok_or_else(missing)?;
        body.name = Some(name.clone());
        bodies.push(json!({"id":format!("onshape:model:body#{}", cadmpeg_ir::ids::IdentityKey::encode_key_text(native)),"name":name}));
    }
    for product in &mut source.model.product_definitions {
        if product.id.as_str() == definition {
            product.storage = cadmpeg_ir::products::Storage::File {
                document: Default::default(),
                source: None,
            };
        }
    }
    let name = ["label", "title", "source_name"]
        .iter()
        .filter_map(|key| product.get(*key).and_then(Value::as_str))
        .find(|name| !name.trim().is_empty())
        .unwrap_or("Referenced design");
    Ok(json!({"schema":"dutchman.design-reference/1","ir":crate::ir_wire::to_value(&source).map_err(|e|e.to_string())?,"step":step,"name":name,"bodies":bodies}).to_string())
}

#[cfg(test)]
#[cfg(feature = "onshape")]
mod tests {
    use super::*;

    fn captured() -> (CadIr, String, Value) {
        let model = crate::decode::onshape_typed_test_input(include_bytes!(
            "../../tests/fixtures/onshape-derived.onshape-bundle"
        ))
        .unwrap();
        let feature = model
            .ir
            .design
            .features
            .iter()
            .find(|feature| {
                let value = serde_json::to_value(feature).unwrap();
                value
                    .pointer("/definition/operation/value/origin/kind")
                    .and_then(Value::as_str)
                    == Some("linked")
            })
            .unwrap();
        let id = feature.id.to_string();
        let value = serde_json::to_value(feature).unwrap();
        (model.ir, id, value["definition"]["operation"].clone())
    }

    #[test]
    fn captured_link_can_be_projected_twice_without_consuming_its_design() {
        let (ir, id, op) = captured();
        let first = payload(&ir, &id, &op).unwrap();
        assert_eq!(first, payload(&ir, &id, &op).unwrap());
        let reference: Value = serde_json::from_str(&first).unwrap();
        assert_eq!(reference["bodies"][0]["name"], "Tool");
        assert_eq!(
            reference["ir"]["model"]["features"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert!(reference["step"]
            .as_str()
            .unwrap()
            .starts_with("ISO-10303-21;"));
    }

    #[test]
    fn derived_host_history_keeps_linked_source_features_in_the_companion() {
        let (ir, _, _) = captured();
        let wire = crate::ir_wire::to_value(&ir).unwrap();
        let features = wire["model"]["features"].as_array().unwrap();
        assert_eq!(features.len(), 4);
        assert!(features.iter().all(|feature| feature["id"]
            .as_str()
            .unwrap()
            .starts_with("onshape:model:feature#")));
    }

    #[test]
    fn onshape_port_unlinked_scopes_remain_in_the_host_plan() {
        let (ir, _, _) = captured();
        let mut design = serde_json::to_value(&ir.design).unwrap();
        for feature in design["features"].as_array_mut().unwrap() {
            if feature.pointer("/definition/operation/value/origin/kind") == Some(&json!("linked"))
            {
                feature["definition"]["operation"]["value"]["origin"]["kind"] = json!("embedded");
            }
        }
        let stated = super::super::timeline::order(&design).unwrap();
        let plan = super::super::Plan::new(&design).unwrap();
        assert_eq!(plan.order.scopes.len(), stated.scopes.len());
        assert_eq!(plan.order.members.len(), stated.members.len());
    }

    #[test]
    fn two_inserts_share_the_source_design_but_keep_their_host_bindings() {
        let (mut ir, id, op) = captured();
        let first: Value = serde_json::from_str(&payload(&ir, &id, &op).unwrap()).unwrap();
        let source_body = op.pointer("/value/source_settings/onshape:body_bindings/value/0/value/1/value/picks/value/0/resolved/0/value").unwrap().as_str().unwrap();
        ir.geometry
            .bodies
            .iter_mut()
            .find(|body| body.id.as_str() == source_body)
            .unwrap()
            .name = Some("Tool".into());
        let second_id = "onshape:model:feature#Second".to_owned();
        let mut second_op = op.clone();
        second_op["value"]["source_settings"]["onshape:body_bindings"]["value"][0]["value"][0]
            ["value"]["value"] = json!("second-tool");
        let features = BTreeMap::from([
            (id, json!({"definition":{"operation":op}})),
            (
                second_id.clone(),
                json!({"definition":{"operation":second_op}}),
            ),
        ]);
        let projected = references(&ir, &features);
        assert_eq!(projected.len(), 2);
        let second: Value =
            serde_json::from_str(projected.get(&second_id).unwrap().as_ref().unwrap()).unwrap();
        assert_eq!(first["ir"]["design"], second["ir"]["design"]);
        assert_eq!(first["step"], second["step"]);
        assert_ne!(first["bodies"][0]["id"], second["bodies"][0]["id"]);
    }

    #[test]
    fn captured_designs_share_one_size_limit() {
        let mut budget = 5;
        assert_eq!(within(&mut budget, || Ok("abc".into())).unwrap(), "abc");
        assert!(within(&mut budget, || Ok("abc".into())).is_err());
        assert!(within(&mut budget, || Ok(String::new())).is_err());
    }

    #[test]
    fn uncaptured_link_keeps_the_named_refusal() {
        let (mut ir, id, op) = captured();
        ir.model.assets.clear();
        assert_eq!(payload(&ir, &id, &op).unwrap_err(), MISSING);
    }
}
