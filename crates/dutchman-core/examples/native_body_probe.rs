//! Counts and enum diagnostics only; decoding stays in cadmpeg.
use dutchman_core::{design_history, read, Format, Report};
use serde_json::{json, Value};
use std::path::Path;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    for input in std::env::args().skip(1) {
        let model = read(
            Format::FusionArchive,
            Path::new(&input),
            &mut Report::default(),
        )?;
        let projected = design_history::project(&model.ir, &mut Report::default());
        let design = serde_json::to_value(&model.ir.design)?;
        let index = design_history::states::StateIndex::new(&model.ir);
        let states: Vec<_> = model
            .ir
            .design
            .features
            .iter()
            .map(|f| {
                let id = f.id.as_str();
                json!({"feature":id,"input":index.input_topology(id),
                "made":index.made_by(id).iter().map(|b| &b.id).collect::<Vec<_>>()})
            })
            .collect();
        // This diagnostic is consumed by lanejob's bounded summary, never printed raw.
        serde_json::to_writer(
            std::io::stdout(),
            &json!({"file":input,"design":design,"states":states,
            "projection":projected.map(|(value, counts)| json!({"rows":value,"mapped":counts.features.saturating_sub(counts.unprojected),"blocked":counts.unprojected})).unwrap_or(Value::Null)}),
        )?;
        println!();
    }
    Ok(())
}
