//! Inspect decoded design records without reading native bytes outside cadmpeg.
use dutchman_core::{read, Format, Report};
use std::path::Path;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let input = std::env::args().nth(1).ok_or("provide a Fusion path")?;
    let format = if input.to_ascii_lowercase().ends_with(".f3z") {
        Format::FusionMultiDocument
    } else {
        Format::FusionArchive
    };
    let model = read(format, Path::new(&input), &mut Report::default())?;
    serde_json::to_writer(std::io::stdout(), &model.ir)?;
    Ok(())
}
