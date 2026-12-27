//! Synthetic legacy body operands expressed with the pinned design schema.
use super::{lit, resolved};

use super::dress_up;
use serde_json::{json, Value};

fn pick(kind: &str, ids: &[Value]) -> Value {
    let picks: Vec<_> = ids
        .iter()
        .enumerate()
        .map(|(index, id)| if matches!(kind, "body" | "face" | "edge") {
            json!({"target":{"kind":"entity","value":{"kind":"generated","value":{"kind":kind,"feature":super::super::feature_id(1),"index":index}}},"resolved":[{"kind":kind,"value":id}]})
        } else {
            json!({"target":{"kind":kind,"value":id}})
        })
        .collect();
    json!({"at":{"kind":"input"},"picks":{"kind":"named","value":picks}})
}
pub(super) fn selection(v: &Value, kind: &str) -> Option<Value> {
    if v["kind"] == "generated" {
        return dress_up::selection(v, kind);
    }
    if v.get("kind")?.as_str()? == "native" {
        return Some(
            json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
                "target":{"kind":"native","value":{}}
            }]}}),
        );
    }
    if v.get("kind")?.as_str()? == "resolved_set" {
        let ids: Option<Vec<Value>> = v
            .pointer("/value/members")?
            .as_array()?
            .iter()
            .map(|member| member.get("body").cloned())
            .collect();
        return Some(pick(kind, &ids?));
    }
    let ids = match v.get("kind")?.as_str()? {
        "bodies" | "faces" => v.get("value")?.as_array()?,
        "resolved" => v
            .get("value")?
            .get(if kind == "body" { "bodies" } else { "faces" })?
            .as_array()?,
        "historical" => v
            .get("value")?
            .get(if kind == "body" { "bodies" } else { "faces" })?
            .as_array()?,
        _ => return None,
    };
    let mut selected = pick(kind, ids);
    // Final faces are current geometry, never evidence of input membership.
    if kind == "face" && v["kind"] != "historical" {
        selected["at"] = json!({"kind":"current"});
    }
    Some(selected)
}
fn transformation(translation: Option<&Value>, rotation: Option<&Value>) -> Option<Value> {
    let mut steps = Vec::new();
    if let Some(r) = rotation.filter(|v| !v.is_null()) {
        steps.push(json!({"kind":"rotate","value":{"axis":resolved(json!({"origin":r.get("origin")?,"direction":r.get("direction")?})),"angle":lit(r.get("angle")?.clone())}}));
    }
    if let Some(t) = translation {
        steps.push(json!({"kind":"point_to_point","value":{"from":resolved(json!({"x":0.0,"y":0.0,"z":0.0})),"to":resolved(json!({"x":t.get("x")?.as_f64()?,"y":t.get("y")?.as_f64()?,"z":t.get("z")?.as_f64()?}))}}));
    }
    Some(json!({"steps":steps}))
}
pub(super) fn operation(kind: &str, v: &Value) -> Option<Value> {
    if kind == "move_face" && v.pointer("/motion/kind").and_then(Value::as_str) == Some("offset") {
        return Some(json!({"kind":"offset","value":{"sets":[{
            "faces":selection(v.get("faces")?,"face")?,
            "distance":lit(v.pointer("/motion/distance")?.clone())}],
            "result":{"kind":"move"},"native_options":{},"source_settings":{}}}));
    }
    let (kind, mut value) = match kind {
        "base_feature" => {
            let mut out = json!({"tessellations":[],"origin":{"kind":"base"}});
            if let Some(ids) = v.pointer("/bodies/value/bodies") {
                out["bodies"] = ids.clone();
            }
            ("stored", out)
        }
        "combine" => {
            let op = match v.get("op")?.as_str()? {
                "join" => "join",
                "cut" => "cut",
                "intersect" => "intersect",
                _ => return None,
            };
            (
                "combine",
                json!({"target":selection(v.pointer("/operands/target")?, "body")?,"tools":selection(v.pointer("/operands/tools")?, "body")?,"op":{"kind":op},"tools_after":if v.get("keep_tools")?.as_bool()? {"kept"} else {"consumed"}}),
            )
        }
        "split_body" | "split_face" => {
            let tool = v.get("tool")?;
            let tools = match tool.get("kind")?.as_str()? {
                "plane" => pick("feature_result", &[tool.pointer("/value/plane")?.clone()]),
                "body" => selection(tool.get("value")?, "body")?,
                // A partially resolved selection names a face the input does not hold.
                "faces" if tool.pointer("/value/kind") == Some(&json!("historical_partial")) => {
                    pick("face", &[json!("test:model:face#unresolved")])
                }
                "faces" => selection(tool.get("value")?, "face")?,
                "path" => super::sweeps::pick(tool.get("value")?)?,
                "sketch" => pick("sketch", &[tool.get("value")?.clone()]),
                _ => return None,
            };
            let extend = ["/method/extend", "/extend"]
                .iter()
                .find_map(|path| v.pointer(path).and_then(Value::as_bool))
                .unwrap_or(false);
            // The source sweeps the curves that split a body along their sketch's normal.
            let method = if kind == "split_body" && tool.get("kind")?.as_str()? == "path" {
                json!({"kind":"project","value":{"kind":"sketch_normal"}})
            } else {
                json!({"kind":"intersect"})
            };
            (
                "split",
                json!({"mode":{"kind":"by_tools","targets":selection(v.get("targets")?, if kind == "split_body" {"body"} else {"face"})?,"tools":{"kind":"geometry","tools":tools,"extend":{"kind":if extend {"extended"} else {"off"}}},"method":method}}),
            )
        }
        "move_body" => {
            let copies = v.get("copies").and_then(Value::as_u64).unwrap_or(0);
            let bodies = selection(v.get("bodies")?, "body")?;
            (
                "transform_bodies",
                json!({"bodies":bodies,"transformation":transformation(v.get("translation"),v.get("rotation"))?,"mode":if copies == 0 {json!({"kind":"move"})} else {json!({"kind":"copy","count":lit(json!(copies)),"divisions":lit(json!(1))})}}),
            )
        }
        "delete_face" => (
            "delete_faces",
            json!({"faces":selection(v.get("faces")?,"face")?,"heal":{"kind":if v.get("heal")?.as_bool()? {"extend"} else {"open"}}}),
        ),
        "move_face" => {
            let m = v.get("motion")?;
            let transform = match m.get("kind")?.as_str()? {
                "translate" => {
                    json!({"steps":[{"kind":"translate","value":{"direction":resolved(json!({"x":m.pointer("/direction/x")?.as_f64()?,"y":m.pointer("/direction/y")?.as_f64()?,"z":m.pointer("/direction/z")?.as_f64()?})),"distance":lit(json!(m.get("distance")?.as_f64()?))}}]})
                }
                "rotate" => transformation(
                    None,
                    Some(
                        &json!({"origin":m.get("axis_origin")?,"direction":m.get("axis_dir")?,"angle":m.get("angle")?}),
                    ),
                )?,
                _ => return None,
            };
            (
                "move_faces",
                json!({"faces":selection(v.get("faces")?,"face")?,"transformation":transform}),
            )
        }
        "replace_face" => (
            "replace_faces",
            json!({"faces":selection(v.get("faces")?,"face")?,"replacement":selection(v.get("replacement")?,"face")?}),
        ),
        _ => return None,
    };
    value["native_options"] = json!({});
    value["source_settings"] = json!({});
    Some(json!({"kind":kind,"value":value}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separate_faces_have_distinct_member_keys() {
        let selected = selection(
            &json!({"kind":"faces","value":["test:model:face#1","test:model:face#2"]}),
            "face",
        )
        .unwrap();
        let typed: cadmpeg_ir::design::selection::OrderedSelection =
            serde_json::from_value(selected.clone()).unwrap();
        let roundtrip = serde_json::to_value(typed).unwrap();
        assert_eq!(roundtrip["picks"]["value"].as_array().unwrap().len(), 2);
        assert_ne!(
            selected["picks"]["value"][0]["target"],
            selected["picks"]["value"][1]["target"]
        );
    }

    #[test]
    fn resolved_sets_keep_body_identities() {
        let selected = selection(
            &json!({"kind":"resolved_set","value":{"members":[
            {"body":"test:model:body#1","native":"body:1"}]}}),
            "body",
        )
        .unwrap();
        assert_eq!(
            selected["picks"]["value"][0]["resolved"],
            json!([{"kind":"body","value":"test:model:body#1"}])
        );
        let _: cadmpeg_ir::design::selection::OrderedSelection =
            serde_json::from_value(selected).unwrap();
    }

    #[test]
    fn body_fixtures_use_typed_design_operations() {
        let bodies = json!({"kind":"bodies","value":["test:model:body#1"]});
        let faces = json!({"kind":"historical","value":{"faces":["test:model:face#1"],"state":"test:design:state#1"}});
        for (kind, value) in [
            (
                "base_feature",
                json!({"bodies":{"kind":"resolved","value":{"bodies":[]}}}),
            ),
            (
                "combine",
                json!({"operands":{"target":bodies,"tools":bodies},"op":"join","keep_tools":true}),
            ),
            (
                "split_body",
                json!({"targets":bodies,"tool":{"kind":"plane","value":{"plane":"test:design:feature#1"}}}),
            ),
            (
                "split_face",
                json!({"targets":faces,"tool":{"kind":"faces","value":faces},"method":{"extend":true}}),
            ),
            (
                "move_body",
                json!({"bodies":bodies,"copies":2,"translation":{"x":1,"y":2,"z":3}}),
            ),
            ("delete_face", json!({"faces":faces,"heal":true})),
            (
                "move_face",
                json!({"faces":faces,"motion":{"kind":"translate","direction":{"x":0,"y":0,"z":1},"distance":2}}),
            ),
            ("replace_face", json!({"faces":faces,"replacement":faces})),
        ] {
            let row = operation(kind, &value).unwrap();
            let typed: cadmpeg_ir::design::feature::FeatureOperation =
                serde_json::from_value(row.clone()).unwrap();
            assert_eq!(serde_json::to_value(typed).unwrap(), row);
        }
    }
}
