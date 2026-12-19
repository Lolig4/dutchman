//! Keep the commands and options taught to agents in sync with clap.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::collections::BTreeSet;
use std::path::Path;

fn markdown(path: &Path) -> Vec<(String, String)> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(path).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(markdown(&path));
        } else if path.extension().is_some_and(|ext| ext == "md") {
            files.push((
                path.display().to_string(),
                std::fs::read_to_string(path).unwrap(),
            ));
        }
    }
    files
}

fn vocabulary(command: &clap::Command, options: &mut BTreeSet<String>) {
    for arg in command.get_arguments() {
        if let Some(long) = arg.get_long() {
            options.insert(format!("--{long}"));
        }
        if let Some(aliases) = arg.get_all_aliases() {
            options.extend(aliases.into_iter().map(|alias| format!("--{alias}")));
        }
    }
    for subcommand in command.get_subcommands() {
        vocabulary(subcommand, options);
    }
}

#[test]
fn skills_name_existing_commands_and_options() {
    let _integration_test = crate::parallel_test();
    let mut command = dutchman::cli::command();
    command.build();
    let mut options = BTreeSet::new();
    vocabulary(&command, &mut options);
    let mut failures = Vec::new();
    for (path, text) in markdown(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills")) {
        for (line, content) in text.lines().enumerate() {
            let fenced_command = content.trim_start().starts_with("dutchman ");
            let content = if fenced_command {
                format!("`{content}`")
            } else {
                content.to_owned()
            };
            for (index, span) in content.split('`').enumerate() {
                if index % 2 == 0 {
                    continue;
                }
                let words: Vec<_> = span.split_whitespace().collect();
                if words.first() == Some(&"dutchman") {
                    let mut current = &command;
                    for word in words.iter().skip(1) {
                        if word.starts_with('-') || word.contains('.') || word.starts_with('<') {
                            break;
                        }
                        if let Some(sub) = current.find_subcommand(word) {
                            current = sub;
                        } else if current.get_name() == "dutchman" {
                            failures.push(format!("{path}:{}: unknown command {word}", line + 1));
                            break;
                        } else {
                            break;
                        }
                    }
                }
                // These spans explicitly belong to other programs, not Dutchman.
                if span.starts_with("solidcraft-cli ") || span.starts_with("--bodies ") {
                    continue;
                }
                for token in span.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')) {
                    if token.starts_with("--") && token.len() > 2 && !options.contains(token) {
                        failures.push(format!("{path}:{}: unknown option {token}", line + 1));
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
