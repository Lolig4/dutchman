#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

#[path = "../support/open_surfaces.rs"]
mod synthetic;

use cadmpeg_ir::topology::BodyKind;

#[test]
fn source_kind_names_sheets_beside_solids_without_guessing_from_shape() {
    let model = synthetic::part(true, 2);
    let surfaces = model.source_open_surfaces().unwrap();
    assert_eq!(surfaces.part, "Box and sheets");
    assert_eq!(surfaces.names, ["Sheet 1", "Sheet 2"]);
    assert!(synthetic::part(true, 0).source_open_surfaces().is_none());
    assert!(synthetic::part(false, 1).source_open_surfaces().is_none());

    let mut model = model;
    let sheet = model
        .ir
        .geometry
        .bodies
        .iter_mut()
        .find(|body| body.kind == BodyKind::Sheet)
        .unwrap();
    let identity = sheet.id.to_string();
    sheet.name = None;
    assert!(model
        .source_open_surfaces()
        .unwrap()
        .names
        .contains(&identity));
    // Neither a generic body nor a faulty source solid is declared an intentional sheet.
    for body in &mut model.ir.geometry.bodies {
        body.kind = BodyKind::General;
    }
    assert!(model.source_open_surfaces().is_none());
    for body in &mut model.ir.geometry.bodies {
        body.kind = BodyKind::Solid;
    }
    assert!(model.source_open_surfaces().is_none());
}
