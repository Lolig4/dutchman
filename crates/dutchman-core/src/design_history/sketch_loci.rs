//! Point roles retain endpoint identity without inferring it from coordinates.
use super::super::json::{kind, payload, rows, text};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub(super) struct Roles<'a> {
    entities: BTreeMap<&'a str, &'a Value>,
}
impl<'a> Roles<'a> {
    pub(super) fn new(design: &'a Value) -> Self {
        Self {
            entities: rows(design, "sketch_entities")
                .filter_map(|e| Some((text(e, "id")?, e)))
                .collect(),
        }
    }
    pub(super) fn entity(&self, sketch: &str, id: &str) -> Option<&'a Value> {
        self.entities
            .get(id)
            .copied()
            .filter(|e| text(e, "sketch") == Some(sketch))
    }
    fn is_point(entity: &Value) -> bool {
        let curve = match entity.pointer("/definition/kind").and_then(Value::as_str) {
            Some("free") => entity.pointer("/definition/value"),
            Some("defined") => entity.pointer("/definition/value/solved"),
            _ => None,
        };
        curve.and_then(kind) == Some("point")
    }
    pub(super) fn locus(&self, sketch: &str, id: &str) -> Option<Value> {
        let Some(point) = self.entity(sketch, id) else {
            return Some(json!({"kind":"entity","value":id}));
        };
        if !Self::is_point(point) {
            return Some(json!({"kind":"entity","value":id}));
        }
        let roles: Vec<_> = rows(point, "roles")
            .filter(|role| {
                matches!(
                    role.get("role").and_then(kind),
                    Some("start" | "end" | "center")
                ) && text(role, "of").is_some_and(|id| self.entity(sketch, id).is_some())
            })
            .take(2)
            .collect();
        if let [role] = roles.as_slice() {
            return Some(json!({"kind":role.get("role").and_then(kind)?,"value":role.get("of")?}));
        }
        Some(json!({"kind":"entity","value":id}))
    }

    pub(super) fn contact(&self, sketch: &str, relation: &Value) -> Option<(Value, Value)> {
        let ends = relation.get("contact")?;
        if kind(ends) != Some("ends") {
            return None;
        }
        let [a, b] = payload(ends).as_array()?.as_slice() else {
            return None;
        };
        let end = |point: &Value, operand: &str| {
            let curve = relation.get(operand)?;
            if kind(curve) != Some("entity") {
                return None;
            }
            self.entity(sketch, payload(curve).as_str()?)?;
            let point = self.entity(sketch, point.as_str()?)?;
            if !Self::is_point(point) {
                return None;
            }
            let mut roles = rows(point, "roles").filter(|r| {
                r.get("of") == Some(payload(curve))
                    && matches!(r.get("role").and_then(kind), Some("start" | "end"))
            });
            let role = roles.next()?;
            if roles.next().is_some() {
                return None;
            }
            Some(json!({"kind":role.get("role").and_then(kind)?,"value":payload(curve)}))
        };
        Some((end(a, "a")?, end(b, "b")?))
    }
}

pub(super) fn bindings(design_entities: &[&Value], built: &mut [Value]) {
    let mut refs: BTreeMap<(&str, &str), Vec<&str>> = BTreeMap::new();
    for entity in design_entities {
        let Some(id) = text(entity, "id") else {
            continue;
        };
        if !Roles::is_point(entity) {
            continue;
        }
        for role in rows(entity, "roles") {
            if let (Some(target), Some(role)) = (text(role, "of"), role.get("role").and_then(kind))
            {
                refs.entry((target, role)).or_default().push(id);
            }
        }
    }
    for row in built {
        let Some(id) = text(row, "id") else { continue };
        let endpoint = |name: &str| {
            let points = refs.get(&(id, name))?;
            let [point] = points.as_slice() else {
                return None;
            };
            Some((*point).to_owned())
        };
        let (ends, center) = ((endpoint("start"), endpoint("end")), endpoint("center"));
        if let (Some(a), Some(b)) = ends {
            row["endpoint_refs"] = json!([a, b]);
        }
        if let Some(center) = center {
            row["center_ref"] = json!(center);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;
    fn id(n: u32) -> String {
        format!("test:design:sketch-entity#{n}")
    }
    fn design() -> Value {
        let mut entities = Vec::new();
        for (n, a, b) in [(1, 0.0, 10.0), (2, 10.0, 20.0)] {
            entities.push(json!({"id":id(n),"sketch":"test:design:sketch#1","construction":false,"roles":[],
                "definition":{"kind":"free","value":{"kind":"line","value":{"start":{"u":a,"v":0.0},"end":{"u":b,"v":0.0}}}},
                "native_options":{},"source_settings":{}}));
        }
        for (n, curve, role, u) in [
            (3, 1, "end", 10.0),
            (4, 2, "start", 10.0),
            (5, 1, "start", 0.0),
            (6, 2, "end", 20.0),
        ] {
            entities.push(
                json!({"id":id(n),"sketch":"test:design:sketch#1","construction":true,
                "roles":[{"of":id(curve),"role":{"kind":role}}],
                "definition":{"kind":"free","value":{"kind":"point","value":{"u":u,"v":0.0}}},
                "native_options":{},"source_settings":{}}),
            );
        }
        let _: Vec<
            cadmpeg_ir::design::ops::sketch::SketchEntity<cadmpeg_ir::design::ops::sketch::Planar>,
        > = serde_json::from_value(json!(entities)).unwrap();
        json!({"sketches":[{"id":"test:design:sketch#1"}],"sketch_entities":entities})
    }
    #[test]
    fn endpoint_roles_bind_contacts_without_guessing_from_coincident_positions() {
        let mut design = design();
        let relation = json!({"kind":"tangent","value":{"a":{"kind":"entity","value":id(1)},
            "b":{"kind":"entity","value":id(2)},"contact":{"kind":"ends","value":[id(3),id(4)]}}});
        let _: cadmpeg_ir::design::ops::sketch::SketchRelation<
            cadmpeg_ir::design::ops::sketch::Planar,
        > = serde_json::from_value(relation.clone()).unwrap();
        let roles = Roles::new(&design);
        assert_eq!(
            roles.contact("test:design:sketch#1", payload(&relation)),
            Some((
                json!({"kind":"end","value":id(1)}),
                json!({"kind":"start","value":id(2)})
            ))
        );
        let mut wrong = relation.clone();
        wrong["value"]["contact"]["value"] = json!([id(4), id(3)]);
        assert!(roles
            .contact("test:design:sketch#1", payload(&wrong))
            .is_none());
        let mut ambiguous = design.clone();
        ambiguous["sketch_entities"][2]["roles"]
            .as_array_mut()
            .unwrap()
            .push(json!({"of":id(1),"role":{"kind":"start"}}));
        assert!(Roles::new(&ambiguous)
            .contact("test:design:sketch#1", payload(&relation))
            .is_none());
        design["sketch_constraints"] = json!([{"id":"test:design:sketch-constraint#1","sketch":"test:design:sketch#1","relation":relation}]);
        let projected = super::super::constraints(&design, &[json!({"id":"test:design:sketch#1"})]);
        assert_eq!(
            projected[0]["definition"],
            json!({"kind":"tangent_loci",
            "first":{"kind":"end","value":id(1)},"second":{"kind":"start","value":id(2)}})
        );
        let (_, entities, _) = super::super::Sketches::new(&design)
            .build("test:design:sketch#1")
            .unwrap();
        assert_eq!(entities[0]["endpoint_refs"], json!([id(5), id(3)]));
        design["sketch_constraints"][0]["relation"] = json!({"kind":"coincident","value":{
            "a":{"kind":"entity","value":id(3)},"b":{"kind":"entity","value":id(4)}}});
        let projected = super::super::constraints(&design, &[json!({"id":"test:design:sketch#1"})]);
        assert_eq!(
            projected[0]["definition"],
            json!({"kind":"coincident_loci","loci":[
            {"kind":"end","value":id(1)},{"kind":"start","value":id(2)}]})
        );
    }
    #[test]
    fn same_plane_derivation_keeps_a_copy_only_for_matching_solved_geometry() {
        let mut design = design();
        let mut copy = design["sketch_entities"][0].clone();
        copy["id"] = json!(id(7));
        copy["construction"] = json!(true);
        let selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
            "target":{"kind":"sketch_entity","value":id(1)}}]}});
        let form = json!({"kind":"derived","value":{"mode":{"kind":"project"},"source":selection}});
        copy["definition"] = json!({"kind":"defined","value":{"form":form,
            "solved":design["sketch_entities"][0]["definition"]["value"]}});
        let _: cadmpeg_ir::design::ops::sketch::SketchEntity<
            cadmpeg_ir::design::ops::sketch::Planar,
        > = serde_json::from_value(copy.clone()).unwrap();
        design["sketch_entities"].as_array_mut().unwrap().push(copy);
        let project = |design: &Value| {
            super::super::constraints(design, &[json!({"id":"test:design:sketch#1"})])
        };
        assert_eq!(
            project(&design)[0]["definition"],
            json!({"kind":"projected_copy","source":id(1),"result":id(7)})
        );
        design["sketch_entities"][6]["definition"]["value"]["solved"]["value"]["end"]["u"] =
            json!(11.0);
        assert!(project(&design).is_empty());
    }
}
