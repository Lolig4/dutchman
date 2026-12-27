//! The last projections, by the contents of the document they were made from.
use std::collections::VecDeque;
use std::io::Write;
use std::sync::{Arc, Mutex};

use cadmpeg_ir::CadIr;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::Projected;
use crate::Report;

/// The most projections kept.
const MOST: usize = 24;

/// `0` keeps none; `check` makes each again and says whether the kept one is the same.
const SWITCH: &str = "DUTCHMAN_PROJECTIONS";

/// What a projection gave, and what it had to say.
type Found = (Option<(Value, Projected)>, Report);

static KNOWN: Mutex<VecDeque<([u8; 32], Arc<Found>)>> = Mutex::new(VecDeque::new());

struct Digesting(Sha256);

impl Write for Digesting {
    fn write(&mut self, part: &[u8]) -> std::io::Result<usize> {
        self.0.update(part);
        Ok(part.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The digest of everything `ir` states.
fn contents(ir: &CadIr) -> Option<[u8; 32]> {
    let mut writer = std::io::BufWriter::with_capacity(1 << 16, Digesting(Sha256::new()));
    serde_json::to_writer(&mut writer, ir).ok()?;
    // Left out of the JSON, and read by the projection.
    writer.write_all(&[u8::from(ir.fragment)]).ok()?;
    Some(writer.into_inner().ok()?.0.finalize().into())
}

/// The projection kept for a document with the contents of `ir`, or what `project` gives.
pub(super) fn projection(
    ir: &CadIr,
    report: &mut Report,
    project: impl Fn(&CadIr, &mut Report) -> Option<(Value, Projected)>,
) -> Option<(Value, Projected)> {
    let switch = std::env::var(SWITCH).ok();
    if ir.design.features.is_empty() || switch.as_deref() == Some("0") {
        return project(ir, report);
    }
    let Some(key) = contents(ir) else {
        return project(ir, report);
    };
    let kept = KNOWN.lock().ok().and_then(|known| {
        let (_, found) = known.iter().find(|(of, _)| *of == key)?;
        Some(Arc::clone(found))
    });
    if let (Some(kept), Some("check")) = (&kept, switch.as_deref()) {
        let mut said = Report::default();
        let rows = project(ir, &mut said);
        let same = format!("{rows:?}{said:?}") == format!("{:?}{:?}", kept.0, kept.1);
        eprintln!("known: a kept projection is {}", if same { "the same" } else { "ANOTHER" });
    }
    let found = kept.unwrap_or_else(|| {
        let mut said = Report::default();
        let rows = project(ir, &mut said);
        let found = Arc::new((rows, said));
        if let Ok(mut known) = KNOWN.lock() {
            known.truncate(MOST - 1);
            known.push_front((key, Arc::clone(&found)));
        }
        found
    });
    let (rows, said) = &*found;
    report.append(said.clone());
    rows.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_projection_is_made_once_for_each_content() {
        let mut ir = CadIr::empty();
        let digest = contents(&ir).unwrap();
        assert_eq!(contents(&ir.clone()), Some(digest));
        ir.fragment = !ir.fragment;
        assert_ne!(contents(&ir), Some(digest));
    }
}
