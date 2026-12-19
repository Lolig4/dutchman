//! Keep the copyable JSON examples and their documented schema identifiers usable.

use serde_json::Value;

#[test]
fn json_docs_examples_parse_with_documented_schemas() -> Result<(), Box<dyn std::error::Error>> {
    // In document order, including the two independent diagnostic log records.
    // Adding an example requires recording its documented schema here too.
    let schemas = [
        "dutchman.progress/1",
        "dutchman.convert/1",
        "dutchman.convert/1",
        "dutchman.convert-all/1",
        "dutchman.formats/1",
        "dutchman.inspect/1",
        "dutchman.contents/1",
        "dutchman.watch-event/1",
        "dutchman.diagnostics/1",
        "dutchman.diagnostics/1",
        "dutchman.preflight/1",
    ];
    let mut examples = Vec::new();
    let mut block = None;
    let mut in_fence = false;
    for (index, line) in include_str!("../../../../docs/json.md").lines().enumerate() {
        if !in_fence && line.trim() == "```json" {
            block = Some((index + 1, String::new()));
            in_fence = true;
        } else if line.trim().starts_with("```") {
            if let Some(example) = block.take() {
                examples.push(example);
            }
            in_fence = !in_fence;
        } else if let Some((_, contents)) = block.as_mut() {
            contents.push_str(line);
            contents.push('\n');
        }
    }
    assert!(block.is_none(), "docs/json.md has an unclosed JSON fence");
    assert_eq!(
        examples.len(),
        schemas.len(),
        "update the documented schemas"
    );
    for ((line, contents), schema) in examples.iter().zip(schemas) {
        let report: Value = serde_json::from_str(contents).map_err(|error| {
            format!("docs/json.md:{line}: JSON example does not parse: {error}")
        })?;
        assert_eq!(
            report.get("schema").and_then(Value::as_str),
            Some(schema),
            "docs/json.md:{line}: example must carry its documented schema"
        );
        if schema == "dutchman.convert-all/1" {
            let results = report.get("results").and_then(Value::as_array);
            assert!(results.is_some(), "batch example must include results");
            for result in results.into_iter().flatten() {
                assert_eq!(
                    result.get("schema").and_then(Value::as_str),
                    Some("dutchman.convert/1"),
                    "docs/json.md:{line}: batch results must be conversion reports"
                );
            }
        }
    }
    Ok(())
}
