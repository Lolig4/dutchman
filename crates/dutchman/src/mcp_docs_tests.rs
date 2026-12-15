//! Compare the public parameter inventories with the actual tools/list schemas.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

fn parameters(schema: &Value, prefix: &str, names: &mut BTreeSet<String>) {
    if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
        for (name, child) in properties {
            let path = format!("{prefix}{name}");
            names.insert(path.clone());
            parameters(child, &format!("{path}."), names);
            if let Some(items) = child.get("items") {
                parameters(items, &format!("{path}[]."), names);
            }
        }
    }
}

fn inventory(document: &str) -> BTreeMap<String, BTreeSet<String>> {
    let (_, rest) = document
        .split_once("<!-- mcp-parameters:start -->")
        .unwrap();
    let (table, _) = rest.split_once("<!-- mcp-parameters:end -->").unwrap();
    let mut result = BTreeMap::new();
    for row in table.lines().filter(|line| line.starts_with("| `")) {
        let columns: Vec<_> = row.split('|').collect();
        assert_eq!(columns.len(), 4, "Malformed MCP inventory row: {row}");
        let name = columns[1].trim().trim_matches('`').to_owned();
        let cell = columns[2].trim();
        let mut names = BTreeSet::new();
        if cell != "none" {
            for parameter in cell.split(", ") {
                assert!(parameter.starts_with('`') && parameter.ends_with('`'));
                assert!(names.insert(parameter.trim_matches('`').to_owned()));
            }
        }
        assert!(
            result.insert(name, names).is_none(),
            "Duplicate tool: {row}"
        );
    }
    result
}

#[test]
fn registered_mcp_tools_and_parameters_match_documentation() {
    let mut registered = BTreeMap::new();
    for tool in tools().as_array().unwrap() {
        let name = tool["name"].as_str().unwrap().to_owned();
        let mut names = BTreeSet::new();
        parameters(&tool["inputSchema"], "", &mut names);
        assert!(registered.insert(name, names).is_none());
    }
    for (path, document) in [
        ("docs/mcp.md", include_str!("../../../docs/mcp.md")),
        (
            "skills/dutchman-converting/SKILL.md",
            include_str!("../../../skills/dutchman-converting/SKILL.md"),
        ),
    ] {
        assert_eq!(
            inventory(document),
            registered,
            "Update {path}: MCP tools or parameters are missing or no longer registered"
        );
    }
}
