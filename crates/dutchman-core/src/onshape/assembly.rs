//! Adapt cadmpeg's decoded product graph to Dutchman's placed Part Studio models.
use std::collections::BTreeMap;
use std::path::Path;

use cadmpeg_ir::ids::Identity;
use cadmpeg_ir::products::{ProductDefinitionKind, Storage};
use serde_json::{json, Value};

use super::{archive::Bundle, read_studio, rows, text};
use crate::assembly::{
    Assembly, HistoryOwner, LeftOut, Placement, MAX_DEPTH, MAX_PARTS, MAX_PLACEMENTS,
};
use crate::placement::{compose, Placement3x4, IDENTITY};
use crate::{Error, Model, Progress, Report, Severity, Stage};

#[allow(clippy::too_many_arguments)]
pub(super) fn read(
    ctx: &cadmpeg_core::decode::DecodeContext<'_>,
    path: &Path,
    bytes: &[u8],
    bundle: &Bundle,
    manifest: &Value,
    report: &mut Report,
    progress: Option<&Progress<'_>>,
) -> Result<Model, Error> {
    let ir = crate::decode::onshape_structure(ctx, bytes, report)?;
    if ir.design.features.iter().any(|feature| {
        matches!(
            &feature.definition.operation,
            cadmpeg_ir::design::feature::FeatureOperation::Joint(_)
        )
    }) {
        report.push_coded(
            Severity::Degraded,
            "Onshape mates",
            "onshape/assembly.mates-not-supported",
            "Assembly mates are not supported yet; kept the saved instance positions",
        );
    }
    let mut parts = Vec::new();
    // Body identities are scoped by cadmpeg to their Part Studio file. Map them
    // back to the same STEP member's identities; body order and names are not keys.
    let mut bodies = BTreeMap::new();
    let mut budget = 256 << 20;
    for element in rows(manifest, "elements").map_err(Error::Decode)? {
        if element.get("type").and_then(Value::as_str) != Some("PARTSTUDIO") {
            continue;
        }
        if parts.len() >= MAX_PARTS {
            return Err(Error::Decode("Onshape assembly exceeds the supported Part Studio limit; fetch a smaller assembly".into()));
        }
        let eid = text(element, "id").map_err(Error::Decode)?;
        let mut selected = manifest.clone();
        let fields = selected.as_object_mut().ok_or_else(|| {
            Error::Decode("the Onshape bundle manifest is not a JSON object".into())
        })?;
        fields.insert("elements".into(), json!([element]));
        fields.insert("root_element".into(), json!(eid));
        let mut studio = match read_studio(
            ctx,
            path,
            bundle,
            &selected,
            "",
            0,
            &mut budget,
            report,
            progress,
        ) {
            Ok(studio) => studio,
            Err(error) => {
                if ctx.resource_refusal().is_some() {
                    return Err(error);
                }
                report.push_coded(Severity::Degraded, eid, "onshape/assembly.part-not-supported",
                    format!("Part Studio could not be converted: {error}; continued with the other parts"));
                continue;
            }
        };
        studio.name = element
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(eid)
            .to_owned();
        studio.source_file = Some(format!("{eid}.onshape-bundle"));
        let tail = cadmpeg_ir::ids::IdentityKeyTail::try_new(format!(
            "/{}",
            cadmpeg_ir::ids::IdentityKey::encode_key_text(eid)
        ))
        .map_err(|error| Error::Decode(error.to_string()))?;
        let roots: Vec<_> = studio
            .ir
            .model
            .product_definitions
            .iter()
            .filter(|d| d.is_root())
            .collect();
        let file_key = if studio.ir.source.is_some() && roots.len() == 1 {
            roots
                .first()
                .and_then(|root| Identity::new(root.id.as_str().to_owned()).ok())
                .map(|id| id.with_key_tail(&tail).key().as_str().to_owned())
        } else {
            None
        };
        let index = parts.len();
        for body in &studio.ir.geometry.bodies {
            let scoped = if let Some(key) = &file_key {
                let (format, rest) =
                    body.id.as_str().split_once(':').ok_or_else(|| {
                        Error::Decode("the decoded body has no CADIR scope".into())
                    })?;
                format!("{format}:{key}@{rest}")
            } else {
                Identity::new(body.id.as_str().to_owned())
                    .map_err(|error| Error::Decode(error.to_string()))?
                    .with_key_tail(&tail)
                    .as_str()
                    .to_owned()
            };
            bodies.insert(scoped, (index, body.id.as_str().to_owned()));
        }
        parts.push(studio);
    }
    let template = Model {
        ir: ir.clone(),
        fidelity: None,
        name: path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Onshape assembly")
            .into(),
        source_file: path.file_name().map(|s| s.to_string_lossy().into_owned()),
        assembly: None,
        source_step: None,
        merge_bodies: false,
        openscad: None,
        configuration_geometry: Default::default(),
    };
    let mut adapter = Adapter {
        ir: &ir,
        studios: &parts,
        bodies: &bodies,
        template: &template,
        assembly: Assembly {
            links: Vec::new(),
            own_part: None,
            parts: Vec::new(),
            definitions: Vec::new(),
            identities: Vec::new(),
            placements: Vec::new(),
            joints: Vec::new(),
            left_out: Vec::new(),
            held: Vec::new(),
            joint_notes: Vec::new(),
            stored_placements: Vec::new(),
        },
        selected: BTreeMap::new(),
        visited: 0,
        report,
    };
    let roots: Vec<_> = ir
        .model
        .product_definitions
        .iter()
        .filter(|d| d.is_root() && d.kind == Some(ProductDefinitionKind::Assembly))
        .collect();
    if roots.is_empty() {
        return Err(Error::Decode(
            "The Onshape assembly definition is not available; fetch a new assembly bundle".into(),
        ));
    }
    for root in roots {
        adapter.walk(root.id.as_str(), IDENTITY, false, 0)?;
    }
    let assembly = adapter.assembly;
    let mut model = template;
    // The holder must not write cadmpeg's geometry/history a second time.
    model.ir = cadmpeg_ir::CadIr::empty();
    model.assembly = Some(assembly);
    Ok(model)
}

struct Adapter<'a> {
    ir: &'a cadmpeg_ir::CadIr,
    studios: &'a [Model],
    bodies: &'a BTreeMap<String, (usize, String)>,
    template: &'a Model,
    assembly: Assembly,
    selected: BTreeMap<String, usize>,
    visited: usize,
    report: &'a mut Report,
}

impl Adapter<'_> {
    fn left_out(&mut self, name: Option<String>, reason: String) {
        self.report.push_coded(
            Severity::Degraded,
            name.as_deref().unwrap_or("Onshape instance"),
            "onshape/assembly.part-not-supported",
            &reason,
        );
        self.assembly.left_out.push(LeftOut {
            part_without_file: None,
            name,
            file: None,
            reason,
            stage: Stage::Map,
        });
    }

    fn walk(
        &mut self,
        definition: &str,
        transform: Placement3x4,
        hidden: bool,
        depth: usize,
    ) -> Result<(), Error> {
        if depth >= MAX_DEPTH || self.visited >= MAX_PLACEMENTS {
            return Err(Error::Decode("Onshape assembly exceeds the supported placement or nesting limit; fetch a smaller assembly".into()));
        }
        self.visited = self.visited.saturating_add(1);
        let ir = self.ir;
        let Some(product) = ir
            .model
            .product_definitions
            .iter()
            .find(|p| p.id.as_str() == definition)
        else {
            self.left_out(
                None,
                "The decoded part definition is missing; fetch a new bundle".into(),
            );
            return Ok(());
        };
        if product.kind == Some(ProductDefinitionKind::Assembly) {
            for oid in &product.occurrences {
                let Some(occurrence) = ir.model.occurrences.iter().find(|o| o.id == *oid) else {
                    self.left_out(
                        None,
                        "The decoded occurrence is missing; fetch a new bundle".into(),
                    );
                    continue;
                };
                let Some(local) = occurrence.transform else {
                    self.left_out(
                        occurrence.name.clone(),
                        "The saved placement is not available; fetch a new bundle".into(),
                    );
                    continue;
                };
                // cadmpeg has already converted the source meters to millimeters.
                let world = compose(&transform, &local.affine_rows());
                let before = self.assembly.placements.len();
                self.walk(
                    occurrence.prototype.as_str(),
                    world,
                    hidden
                        || occurrence.visible == Some(false)
                        || occurrence.suppressed == Some(true),
                    depth + 1,
                )?;
                if self.assembly.placements.len() == before.saturating_add(1) {
                    if let Some(placement) = self.assembly.placements.get_mut(before) {
                        placement.name.clone_from(&occurrence.name);
                    }
                }
            }
            return Ok(());
        }
        if product.bodies.is_empty() {
            self.left_out(product.label.clone(), "The referenced part is not available in this bundle; fetch its Part Studio and try again".into());
            return Ok(());
        }
        let part = if let Some(index) = self.selected.get(definition) {
            *index
        } else {
            if self.assembly.parts.len() >= MAX_PARTS {
                return Err(Error::Decode(
                    "Onshape assembly exceeds the supported part limit; fetch a smaller assembly"
                        .into(),
                ));
            }
            let selection = (|| -> Result<Model, String> {
                let matched: Vec<_> = product
                    .bodies
                    .iter()
                    .filter_map(|body| self.bodies.get(body.as_str()))
                    .collect();
                if matched.len() == product.bodies.len() {
                    let studio_index = matched.first().ok_or("The part has no body")?.0;
                    if !matched.iter().all(|entry| entry.0 == studio_index) { return Err("The part spans several Part Studios; this is not supported yet".into()); }
                    let studio = self.studios.get(studio_index).ok_or("The Part Studio is missing")?;
                    if matched.len() == studio.ir.geometry.bodies.len() { return Ok(studio.clone()); }
                    let wire = crate::ir_wire::to_value(&studio.ir).map_err(|error| error.to_string())?;
                    let ids: Vec<_> = matched.iter().map(|entry| entry.1.as_str()).collect();
                    crate::assembly::only(studio, &wire, &ids, HistoryOwner::Root, product.label.clone().unwrap_or_else(|| studio.name.clone()))
                } else if self.ir.model.product_definitions.iter().any(|d| {
                    matches!(&d.storage, Storage::File { document, .. } if document.path.as_ref().is_some_and(|path| path.as_str().starts_with("external/")))
                        && Identity::new(d.id.as_str().to_owned()).ok().is_some_and(|root| {
                            product.bodies.iter().all(|body| {
                                Identity::new(body.as_str().to_owned()).ok().is_some_and(|body| {
                                    body.as_str().split(':').nth(1).is_some_and(|scope| scope.starts_with(&format!("{}@", root.key().as_str())))
                                })
                            })
                        })
                }) {
                    let wire = crate::ir_wire::to_value(self.ir).map_err(|error| error.to_string())?;
                    let ids: Vec<_> = product.bodies.iter().map(|body| body.as_str()).collect();
                    crate::assembly::only(self.template, &wire, &ids, HistoryOwner::Definition(definition), product.label.clone().unwrap_or_else(|| "Onshape part".into()))
                } else { Err("The decoded part could not be matched to its converted Part Studio; retained the other instances".into()) }
            })();
            let model = match selection {
                Ok(model) => model,
                Err(reason) => {
                    self.left_out(product.label.clone(), reason);
                    return Ok(());
                }
            };
            let index = self.assembly.parts.len();
            self.assembly.parts.push(model);
            self.assembly.identities.push(Some(definition.into()));
            self.assembly.definitions.push(Some(definition.into()));
            self.selected.insert(definition.into(), index);
            index
        };
        self.assembly.stored_placements.push(transform);
        self.assembly.placements.push(Placement {
            part,
            name: product.label.clone(),
            transform,
            hidden,
            unproven: false,
        });
        Ok(())
    }
}
