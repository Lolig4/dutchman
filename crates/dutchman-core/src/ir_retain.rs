//! Rows of a decoded document picked by identity, without writing the document out as JSON and
//! reading it back. The JSON round trip pulled every `Deserialize` implementation of the
//! reader into the SolidCraft plugin; selecting typed rows needs none of them.

use cadmpeg_ir::document::{Design, Model, Topology};
use cadmpeg_ir::schema::ArenaRecord;

fn pick<T: ArenaRecord + Clone>(rows: &[T], keep: &dyn Fn(&str) -> bool) -> Vec<T> {
    rows.iter()
        .filter(|row| keep(row.record_identity()))
        .cloned()
        .collect()
}

fn lay<T: ArenaRecord>(under: &mut Vec<T>, over: Vec<T>) {
    if over.is_empty() {
        return;
    }
    let rows: std::collections::BTreeMap<String, T> = std::mem::take(under)
        .into_iter()
        .chain(over)
        .map(|row| (row.record_identity().to_owned(), row))
        .collect();
    under.extend(rows.into_values());
}

macro_rules! topology_arenas {
    ($($field:ident),* $(,)?) => {
        /// The rows of `source` whose identity `keep` accepts, arena by arena and in order.
        /// Naming every arena here is checked: a new arena in the reader stops this compiling.
        pub(crate) fn geometry(source: &Topology, keep: &dyn Fn(&str) -> bool) -> Topology {
            let Topology { $($field),* } = source;
            Topology { $($field: pick($field, keep)),* }
        }

        /// The identity of every row of `topology`, whatever its arena.
        pub(crate) fn identities(topology: &Topology) -> Vec<&str> {
            let mut ids = Vec::new();
            $(ids.extend(topology.$field.iter().map(|row| row.record_identity()));)*
            ids
        }

        /// `topology` without the rows whose identity `keep` refuses.
        pub(crate) fn retain_geometry(topology: &mut Topology, keep: &dyn Fn(&str) -> bool) {
            $(topology.$field.retain(|row| keep(row.record_identity()));)*
        }

        /// Calls `read` with the identity of every record of `topology`.
        pub(crate) fn each_identity(topology: &Topology, read: &mut dyn FnMut(&str)) {
            $(for row in &topology.$field { read(row.record_identity()); })*
        }

        /// Calls `read` with the identity and the JSON form of every record of `topology`.
        pub(crate) fn each_record(
            topology: &Topology,
            read: &mut dyn FnMut(&str, serde_json::Value),
        ) -> Result<(), String> {
            $(for row in &topology.$field {
                let value = serde_json::to_value(row).map_err(|err| err.to_string())?;
                read(row.record_identity(), value);
            })*
            Ok(())
        }

        /// `under` with the records of `over` added, each in place of its own earlier version.
        /// The arenas come out sorted by identity, as a stored state holds them.
        pub(crate) fn overlay(under: &mut Topology, over: Topology) {
            $(lay(&mut under.$field, over.$field);)*
        }
    };
}

topology_arenas!(
    bodies,
    regions,
    shells,
    faces,
    loops,
    coedges,
    edges,
    vertices,
    points,
    surfaces,
    curves,
    subds,
    pcurves,
    procedural_surfaces,
    procedural_curves,
);

/// Drops the shells that no kept body owns, with their faces, loops and coedges. A slice follows
/// a reference from a feature into topology (a sketch drawn on a face of another component's
/// body); the body itself is not followed, so the region, shell and faces would stay behind as a
/// shell with no body, and a STEP restatement of the part would count it as one more body.
pub(crate) fn drop_unowned_shells(topology: &mut Topology) {
    use std::collections::BTreeSet;
    let bodies: BTreeSet<String> = topology
        .bodies
        .iter()
        .map(|body| body.id.as_str().to_owned())
        .collect();
    topology
        .regions
        .retain(|region| bodies.contains(region.body.as_str()));
    let regions: BTreeSet<String> = topology
        .regions
        .iter()
        .map(|region| region.id.as_str().to_owned())
        .collect();
    topology
        .shells
        .retain(|shell| regions.contains(shell.region.as_str()));
    let shells: BTreeSet<String> = topology
        .shells
        .iter()
        .map(|shell| shell.id.as_str().to_owned())
        .collect();
    topology
        .faces
        .retain(|face| shells.contains(face.shell.as_str()));
    let faces: BTreeSet<String> = topology
        .faces
        .iter()
        .map(|face| face.id.as_str().to_owned())
        .collect();
    topology
        .loops
        .retain(|boundary| faces.contains(boundary.face.as_str()));
    let loops: BTreeSet<String> = topology
        .loops
        .iter()
        .map(|boundary| boundary.id.as_str().to_owned())
        .collect();
    topology
        .coedges
        .retain(|coedge| loops.contains(coedge.owner_loop.as_str()));
}

macro_rules! design_arenas {
    ($($field:ident),* $(,)?) => {
        #[cfg(test)]
        pub(crate) const DESIGN_ARENAS: &[&str] = &[$(concat!("design.", stringify!($field))),*];
        /// The design records of `source` whose identity `keep` accepts, and the names of the
        /// entities `keep` accepts. A design record shares the identity of the `model` record it
        /// restates, so a slice that keeps a model row keeps its design record. Naming every
        /// arena here keeps the selection explicit.
        pub(crate) fn design(source: &Design, keep: &dyn Fn(&str) -> bool) -> Design {
            let mut selected = Design::default();
            $(selected.$field = pick(&source.$field, keep);)*
            selected.names = source.names
                    .entries()
                    .iter()
                    .filter(|(entity, _)| keep(entity.id()))
                    .map(|(entity, entry)| (entity.clone(), entry.clone()))
                    .collect::<std::collections::BTreeMap<_, _>>()
                    .into();
            selected
        }
    };
}

design_arenas!(
    scopes,
    containers,
    features,
    sketches,
    sketch_entities,
    sketch_constraints,
    spatial_sketches,
    spatial_sketch_entities,
    spatial_sketch_constraints,
    parameters,
    spreadsheets,
    sheet_metal_rules,
    programs,
    configurations,
    arrangements,
    publications,
    evaluations,
);

macro_rules! model_arenas {
    ($($field:ident),* $(,)?) => {
        /// The `model` home arenas [`model`] selects from, by name.
        #[cfg(test)]
        pub(crate) const MODEL_ARENAS: &[&str] = &[$(stringify!($field)),*];

        /// The rows of `source` whose identity `keep` accepts, arena by arena and in order.
        pub(crate) fn model(source: &Model, keep: &dyn Fn(&str) -> bool) -> Result<Model, String> {
            let mut selected = Model::default();
            $(selected.$field = pick(&source.$field, keep);)*
            Ok(selected)
        }
    };
}

model_arenas!(
    assets,
    product_definitions,
    occurrences,
    drawings,
    tessellations,
    appearances,
    appearance_bindings,
    attributes,
    pmi,
    presentation_layers,
    physical_materials,
    mass_properties,
    rigid_bodies,
    colliders,
    articulations,
    physics_scenes,
    solver_settings,
    declared_measures,
    point_clouds,
);

#[cfg(test)]
mod tests {
    use cadmpeg_ir::document::{ArenaHome, ArenaName};

    /// Non-exhaustive design records still require selecting every registered arena.
    #[test]
    fn every_design_arena_is_selected() {
        let mut registered: Vec<&str> = ArenaName::ALL
            .iter()
            .filter(|arena| arena.home() == ArenaHome::Design)
            .map(|arena| arena.as_str())
            .collect();
        let mut named = super::DESIGN_ARENAS.to_vec();
        registered.sort_unstable();
        named.sort_unstable();
        assert_eq!(registered, named);
    }

    /// Every arena of the `model` home is named, so none is silently dropped from a slice.
    #[test]
    fn every_model_arena_is_selected() {
        let mut registered: Vec<&str> = ArenaName::ALL
            .iter()
            .filter(|arena| arena.home() == ArenaHome::Model)
            .map(|arena| arena.as_str())
            .collect();
        let mut named: Vec<&str> = super::MODEL_ARENAS.to_vec();
        registered.sort_unstable();
        named.sort_unstable();
        assert_eq!(registered, named);
    }
}
