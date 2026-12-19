mod assembly;
mod cc0_partial_measure;
mod compare_kernel;
mod design_blend_parity;
mod design_constraint_parity;
mod design_dress_up_parity;
mod design_move_face_parity;
mod design_sheet_parity;
mod drawing;
mod drawing_rotation;
mod end_to_end;
mod helpers;
mod history;
mod onshape;
mod openscad;
mod parts_package;
mod preflight;
mod robustness;
#[path = "../../../dutchman/tests/support/phase.rs"]
mod test_phase;
mod topological_edges;

use test_phase::{exclusive_test, parallel_test};
