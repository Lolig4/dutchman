//! Bounded edge names in sampled input states, following CADIR §5.7.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use super::json::payload;

type Places = BTreeMap<Vec<String>, BTreeSet<u64>>;

struct Name {
    meaning: Value,
    indexes: Places,
}

impl Name {
    fn read(value: &Value) -> Option<Self> {
        // Names can nest through generators and wrappers. Bound both depth and work.
        fn visit(value: &Value, set: bool, depth: usize, left: &mut usize) -> Option<Name> {
            *left = left.checked_sub(1)?;
            if depth > 64 {
                return None;
            }
            let mut indexes = Places::new();
            let meaning = match value {
                Value::Object(fields) => {
                    let mut meaning = Map::new();
                    for (key, value) in fields {
                        if key == "index" {
                            if let Some(index) = value.as_u64() {
                                indexes.entry(Vec::new()).or_default().insert(index);
                            }
                            continue;
                        }
                        let child = visit(
                            value,
                            matches!(key.as_str(), "faces" | "ends" | "from"),
                            depth + 1,
                            left,
                        )?;
                        for (path, values) in child.indexes {
                            let path = std::iter::once(key.clone()).chain(path).collect();
                            indexes.entry(path).or_default().extend(values);
                        }
                        meaning.insert(key.clone(), child.meaning);
                    }
                    Value::Object(meaning)
                }
                Value::Array(values) => {
                    let mut meaning = Vec::new();
                    for (i, value) in values.iter().enumerate() {
                        let child = visit(value, false, depth + 1, left)?;
                        // Equal meanings within a set share one index place, regardless
                        // of their order or how many discriminators the set states.
                        let step = if set {
                            child.meaning.to_string()
                        } else {
                            i.to_string()
                        };
                        for (path, values) in child.indexes {
                            let path = std::iter::once(step.clone()).chain(path).collect();
                            indexes.entry(path).or_default().extend(values);
                        }
                        meaning.push(child.meaning);
                    }
                    if set {
                        meaning.sort_by_cached_key(Value::to_string);
                        meaning.dedup();
                    }
                    Value::Array(meaning)
                }
                other => other.clone(),
            };
            Some(Name { meaning, indexes })
        }
        visit(value, false, 0, &mut 4096)
    }
}

/// The state name table, normalized once for this pick. Indexes filter candidates
/// simultaneously; they are source discriminators, never ranks in an edge list.
pub(super) struct Names<'a> {
    entries: BTreeMap<&'a str, Name>,
}

impl<'a> Names<'a> {
    pub(super) fn new(state: &'a Value) -> Option<Self> {
        let rows = state
            .get("entity_names")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if rows.len() > 10_000 {
            return None;
        }
        let mut entries = BTreeMap::new();
        for row in rows {
            if let (Some(id), Some(name)) = (
                row.pointer("/entity/value").and_then(Value::as_str),
                row.get("name").filter(|name| !name.is_null()),
            ) {
                entries.insert(id, Name::read(name)?);
            }
        }
        Some(Self { entries })
    }

    fn indexed(&self, name: &Name, candidates: &BTreeSet<&'a str>) -> BTreeSet<&'a str> {
        let mut kept = candidates.clone();
        for (place, wanted) in &name.indexes {
            let stated = |id: &str| {
                self.entries
                    .get(id)
                    .and_then(|entry| entry.indexes.get(place))
            };
            if candidates.iter().any(|id| stated(id).is_some()) {
                kept.retain(|id| stated(id) == Some(wanted));
            }
        }
        kept
    }

    fn matched(&self, value: &Value) -> Option<BTreeSet<&'a str>> {
        let name = Name::read(value)?;
        let candidates = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.meaning == name.meaning)
            .map(|(id, _)| *id)
            .collect();
        Some(self.indexed(&name, &candidates))
    }

    pub(super) fn bounded(
        &self,
        name: &Value,
        state: &'a Value,
        members: &'a [Value],
    ) -> Option<Vec<&'a str>> {
        let fields = payload(name);
        let faces = fields.get("faces")?.as_array()?;
        let ends = fields.get("ends")?.as_array()?;
        let samples = state
            .get("edge_geometry")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if faces.len() > 64 || ends.len() > 64 || samples.len() > 10_000 || members.len() > 10_000 {
            return None;
        }
        let sides = faces
            .iter()
            .map(|face| self.matched(face))
            .collect::<Option<Vec<_>>>()?;
        let meaning = Name::read(name)?;
        let mut candidates = BTreeSet::new();
        for id in members.iter().filter_map(Value::as_str) {
            let stored = self
                .entries
                .get(id)
                .is_some_and(|entry| entry.meaning == meaning.meaning);
            // A name that states no face says nothing about what lies beside its edge.
            let adjacent = !sides.is_empty()
                && samples.iter().any(|sample| {
                    sample.get("edge").and_then(Value::as_str) == Some(id)
                        && sample
                            .get("faces")
                            .and_then(Value::as_array)
                            .is_some_and(|beside| {
                                sides.iter().all(|side| {
                                    beside
                                        .iter()
                                        .filter_map(Value::as_str)
                                        .any(|face| side.contains(face))
                                })
                            })
                });
            if stored || adjacent {
                candidates.insert(id);
            }
        }
        let mut kept = self.indexed(&meaning, &candidates);
        if kept.len() > 1 && !ends.is_empty() {
            let named = ends
                .iter()
                .map(|end| self.matched(end))
                .collect::<Option<Vec<_>>>()?;
            let narrowed = kept
                .iter()
                .copied()
                .filter(|id| {
                    named.iter().filter(|end| !end.is_empty()).all(|end| {
                        samples
                            .iter()
                            .filter(|sample| {
                                sample.get("edge").and_then(Value::as_str) == Some(*id)
                            })
                            .any(|sample| {
                                ["start", "end"].iter().any(|at| {
                                    sample
                                        .get("ends_faces")
                                        .and_then(|faces| faces.get(*at))
                                        .and_then(Value::as_array)
                                        .is_some_and(|faces| {
                                            faces
                                                .iter()
                                                .filter_map(Value::as_str)
                                                .any(|face| end.contains(face))
                                        })
                                })
                            })
                    })
                })
                .collect::<BTreeSet<_>>();
            if !narrowed.is_empty() {
                kept = narrowed;
            }
        }
        Some(kept.into_iter().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bounded_nested_indexes_filter_simultaneously_and_group_equal_set_members() {
        let generated = |index| {
            json!({"kind":"generated","value":{
            "kind":"face","feature":"base","index":index}})
        };
        let wrapped = |first, second| {
            json!({"kind":"modified","value":{
            "feature":"edit","from":{"kind":"instance","value":{
                "feature":"copy","instance":[1],"of":{"kind":"generated","value":{
                    "kind":"face","feature":"boss","index":first,
                    "generator":{"kind":"entity","value":generated(second)}}}}}}})
        };
        let state = json!({"entity_names":[
            {"entity":{"kind":"face","value":"a"},"name":wrapped(1,2)},
            {"entity":{"kind":"face","value":"b"},"name":wrapped(2,1)}]});
        let names = Names::new(&state).unwrap();
        // Each wanted index is stated by a different candidate. Neither candidate
        // satisfies both places; filtering one first must not erase the other place.
        assert!(names.matched(&wrapped(1, 1)).unwrap().is_empty());
        assert_eq!(
            names.matched(&wrapped(1, 2)).unwrap(),
            BTreeSet::from(["a"])
        );
        let target = json!({"kind":"bounded","value":{
            "faces":[generated(1),generated(2)],"ends":[]}});
        let reversed = json!({"kind":"bounded","value":{
            "faces":[generated(2),generated(1)],"ends":[]}});
        let other = json!({"kind":"bounded","value":{
            "faces":[generated(1),generated(3)],"ends":[]}});
        let state = json!({"entity_names":[
            {"entity":{"kind":"edge","value":"a"},"name":reversed},
            {"entity":{"kind":"edge","value":"b"},"name":other}]});
        assert_eq!(
            Names::new(&state).unwrap().matched(&target).unwrap(),
            BTreeSet::from(["a"])
        );
    }

    #[test]
    fn a_bounded_name_without_faces_finds_no_edge_by_what_lies_beside_it() {
        let face = json!({"kind":"generated","value":{"kind":"face","feature":"base"}});
        let state = json!({
            "entity_names":[{"entity":{"kind":"face","value":"top"},"name":face}],
            "edge_geometry":[{"edge":"rim","faces":["top","side"]}]});
        let members = [json!("rim")];
        let find = |faces: Value| {
            let name = json!({"kind":"bounded","value":{"faces":faces,"ends":[]}});
            let found = Names::new(&state).unwrap().bounded(&name, &state, &members);
            found.unwrap().len()
        };
        assert_eq!(find(json!([face])), 1);
        assert_eq!(find(json!([])), 0);
    }

    #[test]
    fn bounded_name_work_is_limited() {
        let mut nested = json!({"kind":"root","value":{"container":"base"}});
        for _ in 0..65 {
            nested = json!({"kind":"modified","value":{"feature":"edit","from":nested}});
        }
        assert!(Name::read(&nested).is_none());
        assert!(Name::read(&Value::Array(vec![Value::Null; 4097])).is_none());
    }
}
