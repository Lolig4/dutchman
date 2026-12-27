//! Source body kinds, before restatement or a kernel can change a solid into a surface.

use std::collections::{HashMap, HashSet};

use cadmpeg_ir::topology::BodyKind;

use crate::{Model, OpenSurfaces};

impl Model {
    /// Sheets beside solids in this part's effective source geometry. Hidden/suppressed
    /// geometry already removed by source filtering stays removed. Bodies without faces
    /// cannot supply a surface. General bodies have no definite sheet kind, so no intent
    /// or kind is inferred for them. In particular, a failed source solid is never a sheet.
    pub fn source_open_surfaces(&self) -> Option<OpenSurfaces> {
        let geometry = &self.ir.geometry;
        let regions: HashMap<_, _> = geometry
            .regions
            .iter()
            .map(|region| (&region.id, &region.body))
            .collect();
        let shells: HashMap<_, _> = geometry
            .shells
            .iter()
            .filter_map(|shell| Some((&shell.id, *regions.get(&shell.region)?)))
            .collect();
        let with_faces: HashSet<_> = geometry
            .faces
            .iter()
            .filter_map(|face| shells.get(&face.shell).copied())
            .collect();
        if !geometry
            .bodies
            .iter()
            .any(|body| body.kind == BodyKind::Solid && with_faces.contains(&body.id))
        {
            return None;
        }
        let mut names: Vec<String> = geometry
            .bodies
            .iter()
            .filter(|body| body.kind == BodyKind::Sheet && with_faces.contains(&body.id))
            .map(|body| {
                body.name
                    .as_deref()
                    .filter(|name| !name.trim().is_empty())
                    .map_or_else(|| body.id.to_string(), str::to_owned)
            })
            .collect();
        names.sort();
        (!names.is_empty()).then(|| OpenSurfaces {
            part: self.name.clone(),
            names,
        })
    }
}
