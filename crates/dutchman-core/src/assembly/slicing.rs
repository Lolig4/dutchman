//! One shared row index for component extraction. Geometry stays in compact JSON until
//! a component reaches it; only structure and history need an expanded JSON view.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::{value::RawValue, Value};

/// The arena of history bodies: bodies only an earlier history state holds.
const HISTORY_BODIES: &str = "history_bodies";

#[derive(Deserialize)]
pub(super) struct Packed<'a> {
    #[serde(borrow)]
    geometry: BTreeMap<&'a str, Vec<&'a RawValue>>,
    #[serde(borrow)]
    model: BTreeMap<&'a str, Vec<&'a RawValue>>,
    #[serde(borrow)]
    native: Option<&'a RawValue>,
    #[serde(flatten)]
    fields: serde_json::Map<String, Value>,
}

impl<'a> Packed<'a> {
    pub fn read(text: &'a str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|err| err.to_string())
    }

    pub fn sketch_profile_counts(&self) -> Result<BTreeMap<String, usize>, String> {
        #[derive(Deserialize)]
        struct Sketch {
            id: String,
            #[serde(default)]
            profiles: Vec<serde::de::IgnoredAny>,
        }
        self.model
            .get("sketches")
            .into_iter()
            .flatten()
            .map(|row| {
                let sketch: Sketch =
                    serde_json::from_str(row.get()).map_err(|err| err.to_string())?;
                Ok((sketch.id, sketch.profiles.len()))
            })
            .collect()
    }

    /// The assembly algorithms inspect these arenas and native placement records.
    /// Extracted parts retain every header field and omit native records, as before.
    pub fn document(&self) -> Result<Value, String> {
        let mut fields = self.fields.clone();
        let mut model = serde_json::Map::new();
        for name in [
            "bodies",
            "product_definitions",
            "occurrences",
            "assembly_joints",
            "features",
            "parameters",
            "appearance_bindings",
        ] {
            let home = if name == "bodies" {
                &self.geometry
            } else {
                &self.model
            };
            if let Some(rows) = home.get(name) {
                let rows: Result<Vec<Value>, _> = rows
                    .iter()
                    .map(|row| serde_json::from_str(row.get()))
                    .collect();
                model.insert(
                    name.to_owned(),
                    Value::Array(rows.map_err(|err| err.to_string())?),
                );
            }
        }
        let bodies = model
            .remove("bodies")
            .unwrap_or_else(|| Value::Array(Vec::new()));
        fields.insert("geometry".to_owned(), serde_json::json!({"bodies": bodies}));
        fields.insert("model".to_owned(), Value::Object(model));
        if let Some(native) = self.native {
            let namespaces: BTreeMap<String, &RawValue> =
                serde_json::from_str(native.get()).map_err(|err| err.to_string())?;
            if let Some(f3d) = namespaces.get("f3d") {
                let arenas: BTreeMap<String, &RawValue> =
                    serde_json::from_str(f3d.get()).map_err(|err| err.to_string())?;
                let mut selected = serde_json::Map::new();
                for name in [
                    "xref_designs",
                    "xref_references",
                    "design_component_occurrences",
                    "display_poses",
                    // Joint sides that name only their joint origin are traced through these
                    // to the component the origin was placed on (resolve_joint_origin_operands).
                    "design_body_reference_tails",
                    "body_visibilities",
                ] {
                    if let Some(rows) = arenas.get(name) {
                        selected.insert(
                            name.to_owned(),
                            serde_json::from_str(rows.get()).map_err(|err| err.to_string())?,
                        );
                    }
                }
                // Of the feature scopes only the joint origins: the rest can be large.
                if let Some(rows) = arenas.get("design_parameter_scopes") {
                    let rows: Vec<&RawValue> =
                        serde_json::from_str(rows.get()).map_err(|err| err.to_string())?;
                    let mut origins = Vec::new();
                    for row in rows
                        .into_iter()
                        .filter(|row| row.get().contains("JointOrigin"))
                    {
                        let row: Value =
                            serde_json::from_str(row.get()).map_err(|err| err.to_string())?;
                        if row.get("kind").and_then(Value::as_str) == Some("JointOrigin") {
                            origins.push(row);
                        }
                    }
                    selected.insert("design_parameter_scopes".to_owned(), Value::Array(origins));
                }
                fields.insert("native".to_owned(), serde_json::json!({ "f3d": selected }));
            }
        }
        Ok(Value::Object(fields))
    }
}

#[derive(Clone, Copy)]
pub(super) enum Row<'a> {
    Value(&'a Value),
    Packed(&'a RawValue),
}

impl<'a> Row<'a> {
    pub fn value(self) -> Result<Cow<'a, Value>, String> {
        match self {
            Self::Value(value) => Ok(Cow::Borrowed(value)),
            Self::Packed(value) => serde_json::from_str(value.get())
                .map(Cow::Owned)
                .map_err(|err| err.to_string()),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Entry<'a> {
    pub arena: &'a str,
    pub row: Row<'a>,
}

pub(super) struct Index<'a> {
    pub document: &'a Value,
    pub rows: BTreeMap<String, Entry<'a>>,
    /// Unordered children whose v11 wire stores only the parent pointer.
    pub children: BTreeMap<String, Vec<String>>,
    /// Reverse presentation edges, shared by all component slices. Ids are
    /// complete identities, including instance scope; suffixes are not aliases.
    pub bindings: BTreeMap<&'a str, Vec<&'a Value>>,
    /// `body_centers` lists that features of more than one definition carry. Such a list
    /// can't be the state of each owning component, so a component's slice leaves it out.
    pub shared_centers: BTreeMap<&'a str, Option<String>>,
    /// For each definition, the body slots its feature states list that another definition
    /// owns. Definitions whose states list the same slot at the same place share one body
    /// namespace; a slot there belongs to the definition whose feature first affects it. A
    /// namespace with a slot no feature claims is left alone.
    pub foreign_slots: BTreeMap<String, BTreeSet<String>>,
    /// History bodies by the feature that produces or consumes them. A slice keeping
    /// either feature carries the complete nested body with it.
    pub nests: BTreeMap<String, Vec<String>>,
}

impl<'a> Index<'a> {
    fn new(document: &'a Value) -> Self {
        let mut bindings: BTreeMap<&str, Vec<&Value>> = BTreeMap::new();
        for binding in document
            .pointer("/model/appearance_bindings")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            // Parts are shared by every placement of their definition. Scoped
            // assignments cannot be copied into that shared definition.
            if ["path", "state"].iter().any(|key| {
                binding
                    .get("target")
                    .and_then(|target| target.get(key))
                    .is_some_and(|value| !value.is_null())
            }) {
                continue;
            }
            if let Some(target) = binding
                .pointer("/target/entity/value")
                .and_then(Value::as_str)
            {
                bindings.entry(target).or_default().push(binding);
            }
        }
        let mut owners: BTreeMap<&str, BTreeSet<Option<&str>>> = BTreeMap::new();
        for feature in document
            .pointer("/model/features")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(centers) = feature
                .pointer("/source_properties/body_centers")
                .and_then(Value::as_str)
            {
                owners
                    .entry(centers)
                    .or_default()
                    .insert(feature.get("product_definition").and_then(Value::as_str));
            }
        }
        let (foreign_slots, owned_slots) = foreign_slots(document);
        let shared_centers = owners
            .into_iter()
            .filter(|(_, definitions)| definitions.len() > 1)
            .map(|(centers, definitions)| {
                (centers, sole_owner(centers, &definitions, &owned_slots))
            })
            .collect();
        Self {
            document,
            rows: BTreeMap::new(),
            children: BTreeMap::new(),
            bindings,
            shared_centers,
            foreign_slots,
            nests: BTreeMap::new(),
        }
    }

    fn insert(&mut self, id: String, entry: Entry<'a>) {
        self.rows.insert(id, entry);
    }

    pub fn packed(source: &Packed<'a>, document: &'a Value) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct Identity {
            id: Option<String>,
            body: Option<String>,
            shell: Option<String>,
            sketch: Option<String>,
            produced_by: Option<String>,
            consumed_by: Option<String>,
            input_of: Option<String>,
            output_of: Option<String>,
        }
        let mut index = Self::new(document);
        for (&arena, rows) in source.geometry.iter().chain(&source.model) {
            for row in rows.iter() {
                let identity: Identity =
                    serde_json::from_str(row.get()).map_err(|err| err.to_string())?;
                if let Some(id) = identity.id {
                    if arena == HISTORY_BODIES {
                        for feature in [identity.produced_by, identity.consumed_by]
                            .into_iter()
                            .flatten()
                        {
                            index.nests.entry(feature).or_default().push(id.clone());
                        }
                    }
                    let parent = match arena {
                        "regions" => identity.body,
                        "faces" => identity.shell,
                        "feature_input_topologies" => identity.input_of,
                        "feature_result_topologies" => identity.output_of,
                        "sketch_entities"
                        | "sketch_constraints"
                        | "spatial_sketch_entities"
                        | "spatial_sketch_constraints" => identity.sketch,
                        _ => None,
                    };
                    if let Some(parent) = parent {
                        index.children.entry(parent).or_default().push(id.clone());
                    }
                    index.insert(
                        id,
                        Entry {
                            arena,
                            row: Row::Packed(row),
                        },
                    );
                }
            }
        }
        // Assembly preparation may restore decoded sketch selections before slicing.
        for row in document
            .pointer("/model/features")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(id) = row.get("id").and_then(Value::as_str) {
                index.insert(
                    id.to_owned(),
                    Entry {
                        arena: "features",
                        row: Row::Value(row),
                    },
                );
            }
        }
        Ok(index)
    }

    pub fn value(document: &'a Value) -> Result<Self, String> {
        let model = document
            .get("model")
            .and_then(Value::as_object)
            .ok_or("the model is malformed")?;
        let geometry = document
            .get("geometry")
            .and_then(Value::as_object)
            .ok_or("the geometry is malformed")?;
        let mut index = Self::new(document);
        for (arena, values) in geometry.iter().chain(model) {
            for row in values.as_array().into_iter().flatten() {
                if let Some(id) = row.get("id").and_then(Value::as_str) {
                    if arena == HISTORY_BODIES {
                        for field in ["produced_by", "consumed_by"] {
                            if let Some(feature) = row.get(field).and_then(Value::as_str) {
                                index
                                    .nests
                                    .entry(feature.to_owned())
                                    .or_default()
                                    .push(id.to_owned());
                            }
                        }
                    }
                    let parent = match arena.as_str() {
                        "regions" => row.get("body"),
                        "faces" => row.get("shell"),
                        "feature_input_topologies" => row.get("input_of"),
                        "feature_result_topologies" => row.get("output_of"),
                        "sketch_entities"
                        | "sketch_constraints"
                        | "spatial_sketch_entities"
                        | "spatial_sketch_constraints" => row.get("sketch"),
                        _ => None,
                    };
                    if let Some(parent) = parent.and_then(Value::as_str) {
                        index
                            .children
                            .entry(parent.to_owned())
                            .or_default()
                            .push(id.to_owned());
                    }
                    index.insert(
                        id.to_owned(),
                        Entry {
                            arena,
                            row: Row::Value(row),
                        },
                    );
                }
            }
        }
        Ok(index)
    }
}

/// Body slots by definition.
type Slots = BTreeMap<String, BTreeSet<String>>;

/// The one definition of those listing `centers` that owns every body listed there.
fn sole_owner(
    centers: &str,
    definitions: &BTreeSet<Option<&str>>,
    owned: &Slots,
) -> Option<String> {
    let mut owners = definitions.iter().flatten().filter(|definition| {
        owned.get(**definition).is_some_and(|slots| {
            centers
                .split(';')
                .filter_map(|entry| entry.rsplit_once(':'))
                .all(|(slot, _)| slots.contains(slot.trim()))
        })
    });
    let owner = owners.next()?;
    let unknown = definitions.contains(&None) || owners.next().is_some();
    (!unknown).then(|| (*owner).to_owned())
}

/// The body slots each definition lists in its feature states but another one owns (see
/// [`Index::foreign_slots`]), and those it owns where definitions share one set of slots.
fn foreign_slots(document: &Value) -> (Slots, Slots) {
    struct Row<'a> {
        ordinal: u64,
        definition: &'a str,
        affected: Vec<&'a str>,
        listed: Vec<(&'a str, &'a str)>,
    }
    let mut rows: Vec<Row<'_>> = Vec::new();
    for feature in document
        .pointer("/model/features")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let (Some(definition), Some(ordinal)) = (
            feature.get("product_definition").and_then(Value::as_str),
            feature.get("ordinal").and_then(Value::as_u64),
        ) else {
            continue;
        };
        let property = |name: &str| {
            feature
                .pointer(&format!("/source_properties/{name}"))
                .and_then(Value::as_str)
        };
        rows.push(Row {
            ordinal,
            definition,
            affected: property("affected_bodies")
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|slot| !slot.is_empty())
                .collect(),
            listed: property("body_centers")
                .unwrap_or_default()
                .split(';')
                .filter_map(|entry| entry.rsplit_once(':'))
                .map(|(slot, point)| (slot.trim(), point.trim()))
                .collect(),
        });
    }
    // Definitions join one namespace when a slot sits at the same place in both.
    let mut group: BTreeMap<&str, &str> =
        rows.iter().map(|r| (r.definition, r.definition)).collect();
    fn root<'a>(group: &BTreeMap<&'a str, &'a str>, mut id: &'a str) -> &'a str {
        while let Some(&parent) = group.get(id) {
            if parent == id {
                break;
            }
            id = parent;
        }
        id
    }
    let mut seen: BTreeMap<(&str, &str), &str> = BTreeMap::new();
    for row in &rows {
        for &(slot, point) in &row.listed {
            match seen.get(&(slot, point)) {
                Some(&other) => {
                    let (a, b) = (root(&group, other), root(&group, row.definition));
                    if a != b {
                        group.insert(b, a);
                    }
                }
                None => {
                    seen.insert((slot, point), row.definition);
                }
            }
        }
    }
    let mut namespaces: BTreeMap<&str, Vec<&Row<'_>>> = BTreeMap::new();
    for row in &rows {
        namespaces
            .entry(root(&group, row.definition))
            .or_default()
            .push(row);
    }
    let mut foreign = Slots::new();
    let mut owned = Slots::new();
    for members in namespaces.values_mut() {
        let definitions: BTreeSet<&str> = members.iter().map(|r| r.definition).collect();
        if definitions.len() < 2 {
            continue;
        }
        members.sort_by_key(|row| row.ordinal);
        let mut owner: BTreeMap<&str, &str> = BTreeMap::new();
        for row in members.iter() {
            for &slot in &row.affected {
                owner.entry(slot).or_insert(row.definition);
            }
        }
        let listed: BTreeSet<&str> = members
            .iter()
            .flat_map(|row| row.listed.iter().map(|(slot, _)| *slot))
            .collect();
        if listed.iter().any(|slot| !owner.contains_key(slot)) {
            continue;
        }
        for definition in definitions {
            let others: BTreeSet<String> = listed
                .iter()
                .filter(|slot| owner.get(*slot) != Some(&definition))
                .map(|slot| (*slot).to_owned())
                .collect();
            if !others.is_empty() {
                foreign.insert(definition.to_owned(), others);
            }
            let own = owner
                .iter()
                .filter(|(_, by)| **by == definition)
                .map(|(slot, _)| (*slot).to_owned())
                .collect();
            owned.insert(definition.to_owned(), own);
        }
    }
    (foreign, owned)
}

#[cfg(test)]
mod foreign_slot_tests {
    use super::foreign_slots;
    use serde_json::json;

    fn feature(definition: &str, ordinal: u64, affected: &str, centers: &str) -> serde_json::Value {
        json!({"product_definition": definition, "ordinal": ordinal,
               "source_properties": {"affected_bodies": affected, "body_centers": centers}})
    }

    #[test]
    fn a_slot_belongs_to_the_definition_whose_feature_first_affects_it() {
        let document = json!({"model": {"features": [
            feature("a", 0, "1", "1:0,0,0"),
            feature("b", 1, "2", "1:0,0,0;2:5,5,5"),
            feature("a", 2, "2", "1:0,0,0;2:6,6,6"),
        ]}});
        let foreign = foreign_slots(&document).0;
        assert_eq!(
            foreign
                .get("a")
                .map(|s| s.iter().cloned().collect::<Vec<_>>()),
            Some(vec!["2".to_owned()])
        );
        assert_eq!(
            foreign
                .get("b")
                .map(|s| s.iter().cloned().collect::<Vec<_>>()),
            Some(vec!["1".to_owned()])
        );
    }

    #[test]
    fn a_feature_keeps_the_foreign_slot_it_affects_itself() {
        let key = |text: &str| cadmpeg_core::text::NonBlankString::new(text).unwrap();
        let mut properties: std::collections::BTreeMap<_, _> = [
            ("affected_bodies", "2"),
            ("body_centers", "1:0,0,0;2:5,5,5;3:7,7,7"),
            ("body_centers_exact", "1,2,3"),
        ]
        .into_iter()
        .map(|(name, value)| (key(name), value.to_owned()))
        .collect();
        let foreign = ["2".to_owned(), "3".to_owned()].into_iter().collect();
        crate::assembly::drop_foreign_slots(&mut properties, &foreign);
        assert_eq!(
            properties.get(&key("body_centers")).map(String::as_str),
            Some("1:0,0,0;2:5,5,5")
        );
        assert_eq!(
            properties.get(&key("body_centers_exact")).map(String::as_str),
            Some("1,2")
        );
    }

    #[test]
    fn a_body_made_in_one_definition_and_edited_by_another_stays_in_the_edit() {
        let document = json!({"model": {"features": [
            feature("a", 0, "1", "1:0,0,0"),
            feature("b", 1, "1", "1:0,0,0;2:5,5,5"),
            feature("b", 2, "2", "1:2,0,0;2:6,6,6"),
        ]}});
        let foreign = foreign_slots(&document).0;
        let key = |text: &str| cadmpeg_core::text::NonBlankString::new(text).unwrap();
        // The slot is the first definition's, so the other loses it only where it leaves it be.
        for (affected, centers, kept) in [
            ("1", "1:2,0,0;2:5,5,5", "1:2,0,0;2:5,5,5"),
            ("2", "1:2,0,0;2:6,6,6", "2:6,6,6"),
        ] {
            let mut properties: std::collections::BTreeMap<_, _> =
                [("affected_bodies", affected), ("body_centers", centers)]
                    .into_iter()
                    .map(|(name, value)| (key(name), value.to_owned()))
                    .collect();
            crate::assembly::drop_foreign_slots(&mut properties, &foreign["b"]);
            assert_eq!(
                properties.get(&key("body_centers")).map(String::as_str),
                Some(kept)
            );
        }
    }

    #[test]
    fn definitions_that_share_no_slot_place_keep_their_own_numbering() {
        let document = json!({"model": {"features": [
            feature("a", 0, "1", "1:0,0,0"),
            feature("b", 1, "1", "1:9,9,9"),
        ]}});
        assert!(foreign_slots(&document).0.is_empty());
    }

    #[test]
    fn a_namespace_with_an_unclaimed_slot_is_left_alone() {
        let document = json!({"model": {"features": [
            feature("a", 0, "1", "1:0,0,0"),
            feature("b", 1, "", "1:0,0,0;2:5,5,5"),
        ]}});
        assert!(foreign_slots(&document).0.is_empty());
    }
}
