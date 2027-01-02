//! Looks for every step of a history that can't be rebuilt, in one go.
//!
//! A conversion ends at the first such step. With `DUTCHMAN_SURVEY` naming a folder, the
//! recorded bodies take the place of each of them instead, whatever the reason, so that every
//! later step is tried on the bodies the source had there. The folder gets one file a part, with
//! what became of each step. The design that is written holds the stored shapes alone: nothing
//! of this is meant to be kept.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use dutchman_core::design_history::states::measures::DesignStates;
use dutchman_core::{Loss, Model, Progress};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::history::bridge::{Next, Retries};
use crate::history::Mapping;
use crate::{Error, SolidCraftWriter};

const FOLDER: &str = "DUTCHMAN_SURVEY";
/// The most runs over one part's history.
const MOST: usize = 400;

/// The folder to write to, when a survey is asked for.
fn folder() -> Option<PathBuf> {
    std::env::var_os(FOLDER)
        .filter(|folder| !folder.is_empty())
        .map(PathBuf::from)
}

/// The survey of one part: where it is written, and the steps left out so far, whose recorded
/// result could not stand in for them either.
#[derive(Clone, Debug)]
pub(crate) struct Survey {
    file: PathBuf,
    pub(crate) left_out: BTreeSet<String>,
}

impl Survey {
    /// The survey of `model`, when one is asked for.
    fn asked(model: &Model) -> Option<Self> {
        let folder = folder()?;
        let mut named = Sha256::new().chain_update(model.name.as_bytes());
        for feature in &model.ir.design.features {
            named.update(feature.id.as_str().as_bytes());
        }
        let digest = named.finalize();
        let name: String = digest
            .iter()
            .take(6)
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Some(Self {
            file: folder.join(format!("{name}.json")),
            left_out: BTreeSet::new(),
        })
    }

    /// Writes what became of each step in this run, and what the replay of the whole said when it
    /// got there. Nothing depends on it, so a failure to write is only said.
    pub(crate) fn note(&self, mapping: &Mapping, whole: Option<&str>) {
        let rows: Vec<Value> = mapping
            .features
            .iter()
            .enumerate()
            .map(|(at, row)| {
                json!({
                    "at": at,
                    "kind": row.kind,
                    "name": row.name,
                    "status": format!("{:?}", row.status),
                    "imported": row.imported,
                    "cause": mapping.causes.get(&at).map(|cause| format!("{cause:?}")),
                    "reason": row.reason,
                })
            })
            .collect();
        let failed = mapping.result.as_ref().err();
        self.write(&json!({"rows": rows, "failed": failed, "whole": whole, "left_out": self.left_out.len()}));
    }

    fn write(&self, said: &Value) {
        if let Err(why) = put(&self.file, said) {
            eprintln!("survey: {}: {why}", self.file.display());
        }
    }
}

fn put(file: &Path, said: &Value) -> std::io::Result<()> {
    // A run that is stopped keeps the last whole file.
    let fresh = file.with_extension("new");
    std::fs::write(&fresh, said.to_string())?;
    std::fs::rename(&fresh, file)
}

impl SolidCraftWriter {
    /// Surveys the history of `model` when that is asked for, and says whether it was.
    pub(crate) fn surveyed(
        &self,
        model: &Model,
        step: &str,
        losses: &[Loss],
        stored: &DesignStates<'_>,
        progress: Option<&Progress<'_>>,
    ) -> Result<bool, Error> {
        let Some(survey) = Survey::asked(model) else {
            return Ok(false);
        };
        let (mut writer, _) = self.remembering();
        writer.survey = Some(survey);
        let mut retries = Retries::default();
        for _ in 0..MOST {
            let Some(next) = writer
                .retrying(&retries)
                .bridge_probe(model, step, losses, stored, progress)?
            else {
                break;
            };
            let Some(survey) = &mut writer.survey else {
                break;
            };
            // A way that was tried already did not help: the step is left out.
            let stuck = match next {
                Next::Contradicted(id) => (!retries.contradicted.insert(id.clone())).then_some(id),
                Next::MergeFillets if retries.merge_fillets => break,
                Next::MergeFillets => {
                    retries.merge_fillets = true;
                    None
                }
                Next::Unchain(id, stated) => (!retries.unchain(id.clone(), stated)).then_some(id),
                Next::Arrange(id, way) => {
                    (retries.arranged.insert(id.clone(), way) == Some(way)).then_some(id)
                }
                Next::Bridge(id, _) if retries.bridges.contains_key(&id) => Some(id),
                Next::Bridge(id, bridge) => {
                    retries.bridge(id, bridge);
                    None
                }
            };
            if let Some(id) = stuck {
                if !survey.left_out.insert(id) {
                    break;
                }
            }
        }
        Ok(true)
    }
}
