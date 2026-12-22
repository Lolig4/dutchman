//! Translate synthetic loft, sweep, helix and sheet rows to design operands.
use super::{lit, output, profile, resolved, whole_sketch};
use serde_json::{json, Value};

pub(super) fn pick(value: &Value) -> Option<Value> {
    let value = if value["kind"] == "planar" {
        &value["value"]
    } else {
        value
    };
    // A face section keeps its picks, for the projector to prove at the loft's input.
    if value["kind"] == "historical_faces" {
        return super::body::selection(
            &json!({"kind":"historical","value":{"faces":value["value"]["faces"]}}),
            "face",
        );
    }
    if value["kind"] == "unresolved" {
        return Some(json!({"at":{"kind":"input"},"picks":{"kind":"unread"}}));
    }
    // Region boundaries are installed by sketches::translate once all entities exist.
    if matches!(
        value["kind"].as_str(),
        Some("sketch_profiles" | "sketch_regions")
    ) {
        return Some(profile(value["value"]["sketch"].as_str()?));
    }
    if let Some(sketch) = whole_sketch(value) {
        return Some(profile(&sketch));
    }
    if value.get("kind")?.as_str()? == "native" {
        return Some(
            json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{"target":{"kind":"native","value":{}}}]}}),
        );
    }
    if value.get("kind")?.as_str()? == "historical_edges" {
        // Whole named edges of the feature's own input state.
        let edges = value.pointer("/value/edges")?.as_array()?;
        let picks: Vec<_> = edges
            .iter()
            .map(|edge| {
                // A sampled historical edge does not establish who generated it.
                // Its identity is resolved only in this captured input state.
                json!({"target":{"kind":"native","value":{}},
                    "native":{"codec":"test","value":{"kind":"text","value":edge}},
                    "resolved":[{"kind":"edge","value":edge}]})
            })
            .collect();
        return Some(json!({"at":{"kind":"input"},"picks":{"kind":"named","value":picks}}));
    }
    if value.get("kind")?.as_str()? == "edges" {
        // No edge identities were recovered, but the source still states an edge rail.
        if value.get("value")?.as_array()?.is_empty() {
            return Some(
                json!({"at":{"kind":"input"},"picks":{"kind":"unread"},"native":["topological-edge rail"]}),
            );
        }
        return None;
    }
    let spatial = value.get("kind")?.as_str()? == "spatial_sketch_curves";
    let body = value.get("value")?;
    let ids = body
        .get("curves")
        .or_else(|| body.get("entities"))?
        .as_array()?;
    let picks: Vec<_> = ids.iter().map(|id| json!({"target":{"kind":if spatial {"spatial_sketch_entity"} else {"sketch_entity"},"value":id}})).collect();
    Some(json!({"at":{"kind":"input"},"picks":{"kind":"named","value":picks}}))
}
fn result(op: &Value, solid: bool) -> Option<Value> {
    let mut out = output(op, Some(true))?;
    if !solid {
        out["body"] = json!({"kind":"sheet"});
    }
    Some(out)
}
fn extent(v: &Value) -> Value {
    let mut out = json!({});
    for (old, new) in [("along_fraction", "along"), ("against_fraction", "against")] {
        if let Some(n) = v.get(old) {
            out[new] = lit(n.clone());
        }
    }
    out
}
pub(super) fn operation(kind: &str, v: &Value) -> Option<Value> {
    let mut out = match kind {
        "spatial_sketch" => return Some(json!({"kind":"spatial_sketch","value":v.get("sketch")?})),
        "sheet_metal_corner" if v.get("effect")?.as_str()? == "unchanged" => {
            return Some(json!({"kind":"sheet_metal","value":{
                "kind":{"kind":"unchanged_corner","value":{"bend":v.get("bend")?}},
                "native_options":{},"source_settings":{}}}));
        }
        "sweep" => {
            let shape = v.get("shape")?;
            let section = shape.get("section")?;
            let mut out = json!({"section":{"kind":"profile","at":{"kind":"input"}},"path":pick(v.get("path")?)?,"controls":{},"guides":[],"limits":{},"output":result(shape.get("op").unwrap_or(&json!("new_body")), shape.get("kind")?.as_str()? == "solid")?});
            out["section"] = match section.get("kind")?.as_str()? {
                "profile" => {
                    let mut sec = pick(section.get("value")?)?;
                    sec["kind"] = json!("profile");
                    sec
                }
                "unresolved" => {
                    json!({"kind":"profile","at":{"kind":"input"},"picks":{"kind":"unread"}})
                }
                "generated" => json!({"kind":"generated","shape":{"kind":"circle","value":{
                    "diameter":lit(json!(2.0 * section.pointer("/value/region/outer_radius")?.as_f64()?))}}}),
                _ => return None,
            };
            if let Some(e) = v.get("path_extent") {
                out["extent"] = extent(e);
            }
            for field in ["twist", "taper"] {
                if let Some(n) = v.get(field) {
                    let (key, tag) = if field == "twist" {
                        ("twist", "angle")
                    } else {
                        ("scaling", "taper")
                    };
                    out["controls"][key] = json!({"kind":tag,"value":lit(n.clone())});
                }
            }
            if let Some(n) = v.get("scale") {
                out["controls"]["scaling"] = json!({"kind":"law","value":{"kind":"linear","value":{"start":lit(json!(1.0)),"end":lit(n.clone())}}});
            }
            if let Some(o) = v.get("orientation") {
                let tag = match o.get("kind")?.as_str()? {
                    "corrected_frenet" => "minimum_twist",
                    "binormal" => "direction",
                    "auxiliary" => "curve",
                    "guide_surface" => "surface",
                    k => k,
                };
                out["controls"]["orientation"] = match tag {
                    "direction" => {
                        json!({"kind":tag,"value":resolved(o.get("direction")?.clone())})
                    }
                    "curve" => json!({"kind":tag,"value":{"path":pick(o.get("path")?)?,
                        "tangent":lit(o.get("tangent")?.clone()),"curvilinear":lit(o.get("curvilinear")?.clone())}}),
                    "surface" => {
                        json!({"kind":tag,"value":super::dress_up::selection(o.get("faces")?,"face")?})
                    }
                    _ => json!({"kind":tag}),
                };
            }
            if let Some(t) = v.get("transition").and_then(Value::as_str) {
                out["transition"] = json!({"kind":match t {"transformed"=>"carried","right_corner"=>"mitre","round_corner"=>"round",k=>k}});
            }
            if let Some(g) = v.get("guide_rail") {
                let mut rail = json!({"path":pick(g.get("path")?)?});
                if let Some(e) = g.get("extent") {
                    rail["extent"] = extent(e);
                }
                out["guides"] = json!([rail]);
            }
            out
        }
        "loft" => {
            let mut out = json!({"sections":[],"cross":[],"guides":[],"shape":{},"output":result(v.get("op")?,v.get("solid").and_then(Value::as_bool).unwrap_or(true))?});
            let mut sections = Vec::new();
            for s in v.get("sections")?.as_array()? {
                if s.get("kind")?.as_str()? == "point" {
                    let p = s.get("value")?;
                    let p = if p.get("kind").and_then(Value::as_str) == Some("point") {
                        p.get("value")?
                    } else {
                        p
                    };
                    let key = if sections.is_empty() { "start" } else { "end" };
                    let p = if p.get("kind").and_then(Value::as_str) == Some("point") {
                        p.get("value")?
                    } else {
                        p
                    };
                    let position = if p.get("kind").and_then(Value::as_str) == Some("native_point")
                    {
                        Value::Null
                    } else {
                        p.clone()
                    };
                    out[key] = json!({"point":resolved(position)});
                } else {
                    let mut form = pick(s.get("value")?)?;
                    form["kind"] = json!("profile");
                    sections.push(json!({"form":form}));
                }
            }
            out["sections"] = json!(sections);
            for k in ["closed", "ruled", "max_degree"] {
                if let Some(n) = v.get(k) {
                    out["shape"][k] = lit(n.clone());
                }
            }
            if let Some(g) = v.get("guidance") {
                if g.get("kind").and_then(Value::as_str) == Some("centerline") {
                    out["spine"] =
                        json!({"kind":"centerline","path":pick(g.get("value")?)?,"stations":[]});
                }
                if g.get("kind").and_then(Value::as_str) == Some("guides") {
                    out["guides"] = json!(g
                        .get("value")?
                        .as_array()?
                        .iter()
                        .map(|p| Some(json!({"path":pick(p)?})))
                        .collect::<Option<Vec<_>>>()?);
                }
            }
            out
        }
        "helical_sweep" => {
            let c = v.get("construction")?;
            let mut z = c.get("axis_direction")?.clone();
            // The design helix carries travel sense in its placed axis.
            if c.get("reversed").and_then(Value::as_bool) == Some(true) {
                for axis in ["x", "y", "z"] {
                    z[axis] = json!(-z.get(axis)?.as_f64()?);
                }
            }
            let frame = frame(c.get("axis_origin")?, &z)?;
            let law = match c.get("law")?.as_str()? {
                "pitch_height_angle" => {
                    json!({"kind":"pitch_height","value":{"pitch":lit(c.get("pitch")?.clone()),"height":lit(c.get("travel")?.get("height")?.clone())}})
                }
                "pitch_turns_angle" => {
                    json!({"kind":"pitch_turns","value":{"pitch":lit(c.get("pitch")?.clone()),"turns":lit(c.get("turns")?.clone())}})
                }
                "height_turns_angle" | "height_turns_growth"
                    if c.pointer("/travel/kind").and_then(Value::as_str) == Some("axial") =>
                {
                    json!({"kind":"height_turns","value":{"height":lit(c.get("travel")?.get("height")?.clone()),"turns":lit(c.get("turns")?.clone())}})
                }
                _ => return None,
            };
            let mut section = pick(c.get("profile")?)?;
            section["kind"] = json!("profile");
            let mut out = json!({"section":section,"helix":{"placement":resolved(frame),"shape":{"kind":"helix","value":{"law":law}},"hand":lit(json!(if c.get("left_handed")?.as_bool()? {"left"} else {"right"}))},"output":result(v.get("op")?,true)?});
            if let Some(a) = c.get("cone_angle").filter(|a| a.as_f64() != Some(0.0)) {
                out["helix"]["shape"]["value"]["taper"] =
                    json!({"kind":"angle","value":lit(a.clone())});
            }
            out
        }
        "sheet_metal_contour_flange" => {
            let c = v.get("construction")?;
            let e = c.get("extent")?;
            let span = match e.get("kind")?.as_str()? {
                "one_sided" => super::between(
                    json!({"kind":"at_origin"}),
                    super::side_end(e.get("side")?)?,
                ),
                "symmetric" => {
                    json!({"kind":"symmetric","measure":"total","amount":lit(e.get("side")?.get("termination")?.get("length")?.clone())})
                }
                "two_sided" => super::between(
                    super::side_end(e.get("second")?)?,
                    super::side_end(e.get("first")?)?,
                ),
                _ => return None,
            };
            let thickness = if c.get("side")?.as_str()? == "centered" {
                json!({"kind":"symmetric","value":lit(c.get("thickness")?.clone())})
            } else {
                json!({"kind":"one_side","value":{"value":lit(c.get("thickness")?.clone()),"side":{"kind":c.get("side")?}}})
            };
            let mut sheet = json!({"kind":"sheet_metal","value":{"kind":{"kind":"contour_flange","value":{
                "profile":pick(c.get("profile")?)?,"extent":span,
                "thickness":thickness,"vertex_bends":[],
                "bend":{"radius":lit(c.get("inside_radius")?.clone()),"radius_side":"inside"},
                "rule":c.get("neutral_factor").map(|factor| json!({"k_factor":lit(factor.clone())}))
            }},"native_options":{},"source_settings":{}}});
            // CADIR's contour has normal travel and no draft operand. Preserve
            // other stated travel as opaque settings so it cannot silently map
            // to an ordinary, undrafted normal sweep.
            let settings = &mut sheet["value"]["source_settings"];
            if c["direction"]["x"].as_f64().is_some_and(|x| x != 0.0)
                || c["direction"]["y"].as_f64().is_some_and(|y| y != 0.0)
            {
                for axis in ["x", "y", "z"] {
                    settings[format!("test:contour-travel-{axis}")] =
                        json!({"kind":"length","value":lit(c["direction"][axis].clone())});
                }
            }
            if let Some(draft) = e.pointer("/side/draft") {
                settings["test:contour-draft"] = json!({"kind":"angle","value":lit(draft.clone())});
            }
            return Some(sheet);
        }
        "sheet_metal_attached_plate" | "sheet_metal_bend" => {
            let edges = v.pointer("/attachment/value/edges")?.as_array()?;
            let picks: Vec<_> = edges
                .iter()
                .enumerate()
                .map(|(index, edge)| {
                    json!({"target":{"kind":"entity","value":{"kind":"generated","value":{
                    "kind":"edge","feature":super::super::feature_id(2),"index":index}}},
                    "resolved":[{"kind":"edge","value":edge}]})
                })
                .collect();
            let mut data = json!({"attachment":{"at":{"kind":"input"},"picks":{"kind":"named","value":picks}}});
            if let Some(at) = v.pointer("/attachment/value/test_selection_at") {
                data["attachment"]["at"] = at.clone();
            }
            if kind == "sheet_metal_attached_plate" {
                data["profile"] = pick(v.get("profile")?)?;
                data["thickness"] = lit(v.get("thickness")?.clone());
                data["side"] = json!(match v.get("side")?.as_str()? {
                    "forward" => "along",
                    "reverse" => "against",
                    s => s,
                });
            } else {
                data["plate"] = v.get("plate")?.clone();
                data["inside_radius"] = lit(v.get("inside_radius")?.clone());
                for key in ["relief", "transition"] {
                    if let Some(value) = v.get(key) {
                        let mut value = value.clone();
                        for (name, operand) in value.as_object_mut()?.iter_mut() {
                            if name != "form" {
                                *operand = lit(operand.clone());
                            }
                        }
                        if key == "transition" {
                            data["transition_form"] = value["form"].clone();
                            data["transition_radius"] = value["radius"].clone();
                        } else {
                            data[key] = value;
                        }
                    }
                }
            }
            return Some(
                json!({"kind":"sheet_metal","value":{"kind":{"kind":if kind == "sheet_metal_attached_plate" { "attached_plate" } else { "attached_bend" },"value":data},"native_options":{},"source_settings":{}}}),
            );
        }
        "sheet_metal_edge_flange" => {
            // Plain `edges` name the final body, so they are not picks at the input.
            let at = if v.get("edges")?.get("kind")?.as_str()? == "edges" {
                "current"
            } else {
                "input"
            };
            let edges = v.get("edges")?.get("value")?;
            let edges = edges
                .as_array()
                .or_else(|| edges.get("edges")?.as_array())?;
            // Each selected edge is a distinct named member. Repeating the same
            // feature-result target makes a multi-edge flange an ambiguous member list.
            let picks: Vec<_> = edges
                .iter()
                .enumerate()
                .map(|(index, id)| json!({"target":{"kind":"entity","value":{"kind":"generated","value":{"kind":"edge","feature":super::super::feature_id(1),"index":index}}},"resolved":[{"kind":"edge","value":id}]}))
                .collect();
            let mut data = json!({"edges":{"at":{"kind":at},"picks":{"kind":"named","value":picks}},"bend":{"radius_side":"inside"}});
            if let Some(at) = v.pointer("/edges/value/test_selection_at") {
                data["edges"]["at"] = at.clone();
            }
            if let Some(r) = v.get("bend_radius") {
                data["bend"]["radius"] = lit(r.clone());
            }
            if let Some(h) = v.get("height") {
                data["height"] = if h["kind"] == "to_object" {
                    json!({"kind":"up_to","value":{"target":super::dress_up::selection(&h["value"]["target"],"face")?,
                        "offset":lit(h["value"]["offset"].clone())}})
                } else {
                    json!({"kind":"distance","value":lit(h.get("value")?.clone())})
                };
            }
            if let Some(a) = v.get("angle") {
                data["angle"] = lit(a.clone());
            }
            if let Some(width) = v.get("width") {
                data["width"] = match width["kind"].as_str()? {
                    "full_edge" => json!({"kind":"full"}),
                    "symmetric" => {
                        json!({"kind":"centered","value":{"width":lit(width["width"].clone())}})
                    }
                    _ => return None,
                };
            }
            for (a, b) in [
                ("height_datum", "height_datum"),
                ("bend_position", "position"),
            ] {
                if let Some(s) = v.get(a).and_then(Value::as_str) {
                    data[b] = json!(match s {
                        "outer_faces" => "outer_sharp",
                        "inner_faces" => "inner_sharp",
                        "inside" => "material_inside",
                        "outside" => "material_outside",
                        "adjacent" => "at_edge",
                        k => k,
                    });
                }
            }
            return Some(
                json!({"kind":"sheet_metal","value":{"kind":{"kind":"flange","value":data},"native_options":{},"source_settings":{}}}),
            );
        }
        _ => return None,
    };
    out["native_options"] = json!({});
    if kind == "sweep" {
        for key in ["transformation", "path_tangent", "linearize"] {
            // The design layer states only settings that differ from a plain sweep.
            if let Some(value) = v
                .get(key)
                .filter(|value| **value != json!(false) && **value != json!("constant"))
            {
                out["native_options"][format!("dutchman:{key}")] = json!({
                    "kind":if value.is_boolean() {"bool"} else {"text"},"value":lit(value.clone())});
            }
        }
        if v.pointer("/shape/sections")
            .and_then(Value::as_array)
            .is_some_and(|s| !s.is_empty())
        {
            out["native_options"]["dutchman:extra_sections"] =
                json!({"kind":"bool","value":lit(json!(true))});
        }
    }
    out["source_settings"] = json!({});
    Some(json!({"kind":kind,"value":out}))
}
fn frame(origin: &Value, z: &Value) -> Option<Value> {
    let x = z.get("x")?.as_f64()?;
    let y = z.get("y")?.as_f64()?;
    let zz = z.get("z")?.as_f64()?;
    let n = x.hypot(y).hypot(zz);
    if n == 0.0 {
        return None;
    }
    let z = [x / n, y / n, zz / n];
    let a = if z[0].abs() < 0.9 {
        [0.0, z[2], -z[1]]
    } else {
        [-z[2], 0.0, z[0]]
    };
    let n = a[0].hypot(a[1]).hypot(a[2]);
    let a = a.map(|v| v / n);
    Some(
        json!({"origin":origin,"x_axis":super::super::xyz(a),"y_axis":super::super::xyz([z[1]*a[2]-z[2]*a[1],z[2]*a[0]-z[0]*a[2],z[0]*a[1]-z[1]*a[0]]),"z_axis":super::super::xyz(z)}),
    )
}

/// Move edited spatial arenas before the compatibility reader strips model-only fields.
// Move legacy inline operands into the typed design rule arena before decoding.
fn sheet_rules(design: &mut Value) {
    let scope = design["scopes"][0]["definition"].clone();
    let mut rules = design["sheet_metal_rules"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for feature in design["features"].as_array_mut().into_iter().flatten() {
        let Some(data) = feature.pointer_mut("/definition/operation/value/kind/value") else {
            continue;
        };
        let Some(rule) = data.get("rule").filter(|r| r.is_object()).cloned() else {
            continue;
        };
        let id = format!("test:design:sheet-metal-rule#{}", rules.len() + 1);
        let thickness =
            if data.pointer("/thickness/kind").and_then(Value::as_str) == Some("one_side") {
                data.pointer("/thickness/value/value")
            } else {
                data.pointer("/thickness/value")
            };
        rules.push(json!({"id":id,"scope":scope,"thickness":thickness,
            "bend":data["bend"],"allowance":{"kind":"k_factor","value":rule["k_factor"]},
            "native_options":{},"source_settings":{}}));
        data["rule"] = json!(id);
    }
    design["sheet_metal_rules"] = json!(rules);
}

pub(super) fn spatial_arenas(wire: &mut Value) {
    sheet_rules(&mut wire["design"]);
    for arena in [
        "spatial_sketches",
        "spatial_sketch_entities",
        "spatial_sketch_constraints",
        "feature_input_topologies",
    ] {
        let Some(rows) = wire
            .get_mut("model")
            .and_then(Value::as_object_mut)
            .and_then(|m| m.remove(arena))
        else {
            continue;
        };
        if arena == "feature_input_topologies" {
            super::states::translate(wire, rows);
            continue;
        }
        let expanded: Vec<_> = rows.as_array().into_iter().flatten().flat_map(|row| {
            if arena == "spatial_sketch_constraints" && row["definition"]["kind"] == "repeated_line_length" {
                row["definition"]["entities"].as_array().into_iter().flatten().enumerate().map(|(i,id)| {
                    let mut member = row.clone();
                    member["id"] = json!(format!("{}-member-{i}",row["id"].as_str().unwrap()));
                    member["definition"] = json!({"kind":"line_length","entity":id,"parameter":row["definition"]["parameter"]});
                    member
                }).collect::<Vec<_>>()
            } else { vec![row.clone()] }
        }).collect();
        let rows:Vec<_>=expanded.iter().filter_map(|row| {
            let mut out: Value;
            if arena=="spatial_sketches" {
                let id=row.get("id")?;
                let owner=wire["design"]["features"].as_array()?.iter().find(|f|f.pointer("/definition/operation/value")==Some(id))?.get("id")?;
                // Only planar sketches list their loops.
                out=json!({"id":id,"owner":owner,"solve":{"status":"current"}});
                if let Some(name)=row.get("name") {out["name"]=name.clone();}
            } else if arena=="spatial_sketch_entities" {
                let g=row.get("geometry")?;
                let definition = if g["kind"] == "native" {
                    json!({"kind":"defined","value":{"form":{"kind":"native","value":g.get("native_kind")?}}})
                } else {
                    json!({"kind":"free","value":spatial_curve(g)?})
                };
                out=json!({"id":row.get("id")?,"sketch":row.get("sketch")?,"construction":row.get("construction").and_then(Value::as_bool).unwrap_or(false),"definition":definition,"roles":row.get("design_roles").cloned().unwrap_or(json!([]))});
            } else {
                let d=row.get("definition")?;
                let kind = d.get("kind")?.as_str()?;
                if kind == "line_length" {
                    return Some(json!({"id":row.get("id")?,"sketch":row.get("sketch")?,
                        "relation":{"kind":"length","value":{"of":[d.get("entity")?],
                            "value":{"kind":"parameter","value":d.get("parameter")?}}},
                        "native_options":{},"source_settings":{}}));
                }
                if kind == "parallel_to_direction" {
                    let direction = &d["direction"];
                    let axis = ["x","y","z"].into_iter().find(|axis| {
                        direction[*axis].as_f64().is_some_and(|n| n.abs() > 0.0)
                            && ["x","y","z"].into_iter().filter(|other| other != axis)
                                .all(|other| direction[other].as_f64() == Some(0.0))
                    })?;
                    let principal = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
                        "target":{"kind":"principal","value":{"entity":format!("{axis}_axis")}}}]}});
                    let relation = json!({"kind":"parallel","value":{"a":{"kind":"entity","value":d["entity"]},
                        "b":{"kind":"model","value":principal}}});
                    return Some(json!({"id":row["id"],"sketch":row["sketch"],"relation":relation,
                        "native_options":{},"source_settings":{}}));
                }
                let mut relation = json!({"kind":if kind == "point_distance" {"distance"} else {kind},"value":{"a":{"kind":"entity","value":d.get("first")?},"b":{"kind":"entity","value":d.get("second")?}}});
                if kind == "point_distance" {
                    relation["value"]["value"] = json!({"kind":"parameter","value":d.get("parameter")?});
                }
                out=json!({"id":row.get("id")?,"sketch":row.get("sketch")?,"relation":relation});
            }
            out["native_options"]=json!({});out["source_settings"]=json!({});Some(out)
        }).collect();
        wire["design"][arena] = json!(rows);
    }
}
fn spatial_curve(g: &Value) -> Option<Value> {
    let kind = g.get("kind")?.as_str()?;
    if kind == "point" {
        return Some(json!({"kind":"point","value":g.get("position")?}));
    }
    let mut bounded = json!({});
    let carrier = match kind {
        "line" => {
            let start = g.get("start")?;
            let end = g.get("end")?;
            let delta = [
                end.get("x")?.as_f64()? - start.get("x")?.as_f64()?,
                end.get("y")?.as_f64()? - start.get("y")?.as_f64()?,
                end.get("z")?.as_f64()? - start.get("z")?.as_f64()?,
            ];
            let n = delta[0].hypot(delta[1]).hypot(delta[2]);
            if n == 0.0 {
                return None;
            }
            bounded["range"] = json!([0.0, n]);
            json!({"kind":"line","origin":start,"direction":super::super::xyz(delta.map(|v|v/n))})
        }
        "circle" | "arc" => {
            let normal = g.get("normal")?;
            let f = frame(&json!({"x":0,"y":0,"z":0}), normal)?;
            if kind == "arc" {
                bounded["range"] = json!([g.get("start_angle")?, g.get("end_angle")?]);
            }
            json!({"kind":"circle","center":g.get("center")?,"axis":normal,"ref_direction":g.get("reference_direction").unwrap_or(&f["x_axis"]),"radius":g.get("radius")?})
        }
        "nurbs" => {
            let mut c = g.get("curve")?.clone();
            c["kind"] = json!("nurbs");
            c
        }
        _ => return None,
    };
    bounded["carrier"] = carrier;
    Some(json!({"kind":"bounded","value":bounded}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn historical_edge_rails_keep_resolved_identities_in_typed_picks() {
        let selected = pick(&json!({"kind":"historical_edges","value":{"edges":[
            "synthetic:geometry:edge#1","synthetic:geometry:edge#2"]}}))
        .unwrap();
        let _: cadmpeg_ir::design::selection::OrderedSelection =
            serde_json::from_value(selected.clone()).unwrap();
        // A sweep path is ordered. Also read the complete public operation so
        // this fixture cannot pass against an unrelated selection schema.
        let sweep = operation("sweep", &json!({"shape":{"kind":"solid","op":"new_body",
            "section":{"kind":"profile","value":{"kind":"sketch","value":"test:design:sketch#section"}}},
            "path":{"kind":"historical_edges","value":{"edges":[
                "synthetic:geometry:edge#1","synthetic:geometry:edge#2"]}}})).unwrap();
        let typed: cadmpeg_ir::design::feature::FeatureOperation =
            serde_json::from_value(sweep.clone()).unwrap();
        let restored = serde_json::to_value(typed).unwrap();
        assert_eq!(restored["value"]["path"], selected);
        assert_ne!(
            selected["picks"]["value"][0]["native"],
            selected["picks"]["value"][1]["native"]
        );
        assert_eq!(
            selected["picks"]["value"][0]["resolved"][0]["value"],
            "synthetic:geometry:edge#1"
        );
        assert_eq!(
            selected["picks"]["value"][1]["resolved"][0]["value"],
            "synthetic:geometry:edge#2"
        );
    }

    #[test]
    fn reversed_helix_places_its_axis_against_the_source_direction() {
        for reversed in [false, true] {
            let row = operation(
                "helical_sweep",
                &json!({"op":"join","construction":{
                    "profile":{"kind":"sketch","value":"synthetic:sweep:sketch#1"},
                    "axis_origin":{"x":0.0,"y":0.0,"z":0.0},
                    "axis_direction":{"x":0.0,"y":0.0,"z":1.0},
                    "law":"height_turns_growth","travel":{"kind":"axial","height":20.0},
                    "turns":4.0,"left_handed":false,"reversed":reversed
                }}),
            )
            .unwrap();
            let _: cadmpeg_ir::design::feature::FeatureOperation =
                serde_json::from_value(row.clone()).unwrap();
            assert_eq!(
                row["value"]["helix"]["placement"]["resolved"]["z_axis"]["z"],
                json!(if reversed { -1.0 } else { 1.0 })
            );
        }
    }

    #[test]
    fn attached_plate_pairs_use_typed_bends_and_distinct_edge_targets() {
        let attachment = json!({"kind":"historical","value":{"edges":[
            "test:geometry:edge#1","test:geometry:edge#2"]}});
        for (kind, value, expected) in [
            (
                "sheet_metal_attached_plate",
                json!({"profile":{"kind":"sketch","value":"test:design:sketch#1"},
                "thickness":1.0,"side":"forward","attachment":attachment}),
                "attached_plate",
            ),
            (
                "sheet_metal_bend",
                json!({"plate":"test:design:feature#4",
                "inside_radius":2.0,"attachment":attachment,
                "relief":{"form":"style_default","width":1.0,"depth":0.5,
                    "minimum_remnant":0.0,"seam_gap":0.0},
                "transition":{"form":"style_default","radius":0.0}}),
                "attached_bend",
            ),
        ] {
            let row = operation(kind, &value).unwrap();
            let typed: cadmpeg_ir::design::feature::FeatureOperation =
                serde_json::from_value(row.clone()).unwrap();
            let _: cadmpeg_ir::design::feature::FeatureOperation =
                serde_json::from_value(serde_json::to_value(typed).unwrap()).unwrap();
            assert_eq!(row["value"]["kind"]["kind"], expected);
            let picks = &row["value"]["kind"]["value"]["attachment"]["picks"]["value"];
            assert_ne!(picks[0]["target"], picks[1]["target"]);
            assert_eq!(picks[0]["resolved"][0]["value"], "test:geometry:edge#1");
            assert_eq!(picks[1]["resolved"][0]["value"], "test:geometry:edge#2");
        }
    }

    #[test]
    fn contour_rules_keep_the_source_neutral_factor() {
        for side in ["right", "centered"] {
            let row = operation(
            "sheet_metal_contour_flange",
            &json!({"construction":{
                "profile":{"kind":"sketch_entities","value":{"sketch":"synthetic:sweep:sketch#1","entities":["synthetic:sweep:sketch-entity#1"]}},
                "extent":{"kind":"one_sided","side":{"termination":{"kind":"blind","length":10.0}}},
                "side":side,"thickness":2.0,"inside_radius":2.0,"neutral_factor":0.4
            }}),
        )
        .unwrap();
            assert_eq!(
                row["value"]["kind"]["value"]["rule"]["k_factor"],
                lit(json!(0.4))
            );
            let mut design = json!({"scopes":[{"definition":"test:design:product-definition#1"}],
            "features":[{"definition":{"operation":row}}]});
            sheet_rules(&mut design);
            let _: cadmpeg_ir::design::ops::sheet_metal::SheetMetalRule =
                serde_json::from_value(design["sheet_metal_rules"][0].clone()).unwrap();
            let _: cadmpeg_ir::design::feature::FeatureOperation =
                serde_json::from_value(design["features"][0]["definition"]["operation"].clone())
                    .unwrap();
        }
    }

    #[test]
    fn final_body_edges_reach_the_typed_flange_projector() {
        let row = operation(
            "sheet_metal_edge_flange",
            &json!({
                "edges":{"kind":"edges","value":["test:geometry:edge#1"]},
                "height":{"kind":"distance","value":30.0},"angle":1.5,"bend_radius":2.0
            }),
        )
        .unwrap();
        let _: cadmpeg_ir::design::feature::FeatureOperation =
            serde_json::from_value(row.clone()).unwrap();
        assert_eq!(row["value"]["kind"]["kind"], "flange");
        assert_eq!(
            row["value"]["kind"]["value"]["edges"]["picks"]["value"][0]["resolved"][0]["value"],
            "test:geometry:edge#1"
        );
    }

    #[test]
    fn input_flange_members_keep_two_distinct_resolved_edges() {
        let edges = json!([
            "test:sheet:historical-edge#front",
            "test:sheet:historical-edge#back"
        ]);
        let row = operation(
            "sheet_metal_edge_flange",
            &json!({"edges":{"kind":"historical","value":{"edges":edges}},
                "height":{"kind":"distance","value":30.0},"angle":1.5,"bend_radius":2.0}),
        )
        .unwrap();
        let _: cadmpeg_ir::design::feature::FeatureOperation =
            serde_json::from_value(row.clone()).unwrap();
        let selection = &row["value"]["kind"]["value"]["edges"];
        assert_eq!(selection["at"], json!({"kind":"input"}));
        let picks = selection["picks"]["value"].as_array().unwrap();
        assert_eq!(picks.len(), 2);
        assert_ne!(picks[0]["target"], picks[1]["target"]);
        for (pick, edge) in picks.iter().zip(edges.as_array().unwrap()) {
            assert_eq!(pick["resolved"], json!([{"kind":"edge","value":edge}]));
        }
    }

    #[test]
    fn attached_plate_picks_keep_the_historical_edge_identity() {
        let edge = "test:sheet:historical-edge#front";
        let row = operation(
            "sheet_metal_attached_plate",
            &json!({
                "profile":{"kind":"sketch","value":"test:design:sketch#1"},
                "thickness":1.0,"side":"forward",
                "attachment":{"kind":"historical","value":{"edges":[edge]}}
            }),
        )
        .unwrap();
        let _: cadmpeg_ir::design::feature::FeatureOperation =
            serde_json::from_value(row.clone()).unwrap();
        assert_eq!(
            row["value"]["kind"]["value"]["attachment"]["picks"]["value"][0]["resolved"][0],
            json!({"kind":"edge","value":edge})
        );
    }

    #[test]
    fn sweep_and_loft_payloads_use_the_locked_design_types() {
        let p = json!({"kind":"sketch","value":"test:design:sketch#1"});
        let sweep=operation("sweep", &json!({"shape":{"kind":"solid","op":"new_body","section":{"kind":"profile","value":p}},"path":p,"twist":0.5})).unwrap();
        let _: cadmpeg_ir::design::ops::swept::Sweep =
            serde_json::from_value(sweep["value"].clone()).unwrap();
        let loft=operation("loft", &json!({"op":"new_body","solid":true,"sections":[{"kind":"profile","value":p},{"kind":"profile","value":p}],"closed":false,"ruled":false})).unwrap();
        let _: cadmpeg_ir::design::ops::swept::Loft =
            serde_json::from_value(loft["value"].clone()).unwrap();
    }

    #[test]
    fn spatial_lines_store_a_unit_carrier_and_distance_interval() {
        let curve = spatial_curve(
            &json!({"kind":"line","start":{"x":1,"y":2,"z":3},"end":{"x":1,"y":2,"z":8}}),
        )
        .unwrap();
        let _: cadmpeg_ir::design::ops::sketch::SpatialCurve =
            serde_json::from_value(curve.clone()).unwrap();
        assert_eq!(curve["value"]["range"], json!([0.0, 5.0]));
        assert_eq!(
            curve["value"]["carrier"]["direction"],
            json!({"x":0.0,"y":0.0,"z":1.0})
        );
    }
}

#[cfg(test)]
mod schema_tests {
    use super::*;

    #[test]
    fn spatial_point_distance_uses_the_current_dimension_relation() {
        let mut wire = json!({"model": {"spatial_sketch_constraints": [{
            "id": "test:design:constraint#1", "sketch": "test:design:sketch#1",
            "definition": {"kind": "point_distance", "first": "test:design:entity#1",
                "second": "test:design:entity#2", "parameter": "test:design:parameter#1"}
        }]}, "design": {}});
        spatial_arenas(&mut wire);
        let relation = &wire["design"]["spatial_sketch_constraints"][0]["relation"];
        assert_eq!(relation["kind"], "distance");
        assert_eq!(
            relation["value"]["value"],
            json!({"kind":"parameter","value":"test:design:parameter#1"})
        );
    }
}

/// Resolve only explicit synthetic vertex identities through the fixture geometry.
pub(super) fn resolve_vertices(wire: &mut Value) {
    let vertices = wire["geometry"]["vertices"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let points = wire["geometry"]["points"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    fn visit(value: &mut Value, vertices: &[Value], points: &[Value]) {
        if value["kind"] == "vertex" {
            if let Some(position) = vertices
                .iter()
                .find(|v| v["id"] == value["value"])
                .and_then(|v| points.iter().find(|p| p["id"] == v["point"]))
                .and_then(|p| p.get("position"))
            {
                *value = json!({"kind":"point","value":position});
                return;
            }
        }
        match value {
            Value::Object(fields) => {
                for child in fields.values_mut() {
                    visit(child, vertices, points);
                }
            }
            Value::Array(rows) => {
                for child in rows {
                    visit(child, vertices, points);
                }
            }
            _ => {}
        }
    }
    if let Some(features) = wire
        .pointer_mut("/model/features")
        .and_then(Value::as_array_mut)
    {
        for feature in features {
            if feature
                .pointer("/definition/value/kind")
                .and_then(Value::as_str)
                == Some("loft")
            {
                if let Some(sections) = feature.pointer_mut("/definition/value/value/sections") {
                    visit(sections, &vertices, &points);
                }
            }
        }
    }
}

#[cfg(test)]
mod point_tests {
    use super::*;

    #[test]
    fn nested_point_sections_and_centerlines_use_typed_operands() {
        let profile =
            json!({"kind":"profile","value":{"kind":"sketch","value":"test:design:sketch#1"}});
        let point =
            json!({"kind":"point","value":{"kind":"point","value":{"x":5.,"y":5.,"z":10.}}});
        for sections in [json!([point, profile]), json!([profile, point])] {
            let row = operation(
                "loft",
                &json!({"op":"new_body","sections":sections,
                "guidance":{"kind":"centerline","value":{"kind":"native","value":"unread"}}}),
            )
            .unwrap();
            let _: cadmpeg_ir::design::ops::swept::Loft =
                serde_json::from_value(row["value"].clone()).unwrap();
            assert_eq!(row["value"]["spine"]["kind"], "centerline");
            let end = row["value"]
                .get("start")
                .or_else(|| row["value"].get("end"))
                .unwrap();
            assert_eq!(end["point"]["resolved"]["z"], 10.);
        }
    }
}

/// A selected spatial boundary supplies an ordered chain and its explicitly
/// stated plane. The design sketch itself has no separate profile arena.
pub(super) fn spatial_profiles(wire: &mut Value) {
    let source = wire["model"].clone();
    for feature in wire["model"]["features"]
        .as_array_mut()
        .into_iter()
        .flatten()
    {
        let op = &mut feature["definition"]["value"];
        if op["kind"] != "extrude" {
            continue;
        }
        let value = &mut op["value"];
        let profile = &value["profile"];
        if profile["kind"] != "spatial_sketch_profiles" {
            continue;
        }
        let sketch = &profile["value"]["sketch"];
        let Some(indices) = profile["value"]["profiles"].as_array() else {
            continue;
        };
        let [index] = indices.as_slice() else {
            continue;
        };
        let Some(row) = source["spatial_sketches"]
            .as_array()
            .and_then(|rows| rows.iter().find(|s| s["id"] == *sketch))
        else {
            continue;
        };
        let Some(frame) = index
            .as_u64()
            .and_then(|i| usize::try_from(i).ok())
            .and_then(|i| row["profiles"].get(i))
        else {
            continue;
        };
        let Some(boundary) = frame["boundary"].as_array() else {
            continue;
        };
        if boundary.iter().any(|edge| edge["reversed"] == true) {
            continue;
        }
        let ids: Vec<_> = boundary.iter().map(|edge| edge["entity"].clone()).collect();
        let sketch = sketch.clone();
        value["profile"] =
            json!({"kind":"spatial_sketch_curves","value":{"sketch":sketch,"curves":ids}});
        if value["start"]["kind"] == "profile_plane" {
            value["start"] = json!({"kind":"from_plane","plane":{
                "origin":frame["origin"],"normal":frame["normal"],"u_axis":frame["u_axis"]}});
        }
    }
}
