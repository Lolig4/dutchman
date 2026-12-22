//! Rebuild scripts using FreeCAD's public Python scripting API. No FreeCAD code is linked.
mod assembly;
mod bodies;
mod generate;
mod prefix;
pub mod run;

use dutchman_core::{
    Check, Error, FeatureOutcome, FeatureStatus, Mode, Model, Outcome, Report, Severity, Writer,
};

/// The output report's format identifier.
pub const FORMAT: &str = "freecad-macro/1";

/// Writes a self-contained macro, including the original STEP geometry for recovery.
#[derive(Clone, Debug, Default)]
pub struct FreeCadWriter {
    import_only: bool,
}

impl FreeCadWriter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn import_only(mut self, enabled: bool) -> Self {
        self.import_only = enabled;
        self
    }

    fn part(
        &self,
        model: &Model,
        script: &mut String,
        report: &mut Report,
        outcomes: &mut Vec<FeatureOutcome>,
        depth: usize,
    ) -> Result<bool, Error> {
        if depth > dutchman_core::MAX_DEPTH {
            return Err(Error::Encode(
                "assembly nesting exceeds the macro limit".to_owned(),
            ));
        }
        if let Some(assembly) = &model.assembly {
            script.push_str("assembly_scopes.append([])\n");
            let mut rebuilt = false;
            for placement in &assembly.placements {
                let part = assembly
                    .parts
                    .get(placement.part)
                    .ok_or_else(|| Error::Encode("an assembly placement has no part".to_owned()))?;
                script.push_str("parents.append(container(\n");
                script.push_str(&generate::quoted(
                    placement.name.as_deref().unwrap_or(&part.name),
                )?);
                script.push_str(", ");
                script.push_str(&generate::data(&serde_json::json!(placement.transform))?);
                script.push_str("))\n");
                script.push_str("assembly_scopes[-1].append(parents[-1])\n");
                rebuilt |= self.part(part, script, report, outcomes, depth + 1)?;
                script.push_str("parents.pop()\n");
            }
            assembly::finish(model, assembly, script, report, self.import_only)?;
            return Ok(rebuilt);
        }
        let step = dutchman_solidcraft::restate_step(model, report)?;
        readable(&step)?;
        let mut mapping_report = Report::default();
        let mapping = dutchman_solidcraft::mapped_history(model, &mut mapping_report);
        let mut features = mapping.outcomes;
        let rows = mapping.features;
        // This part's parameters, for the dimensions its rows name by parameter.
        script.push_str("parameter_values = ");
        script.push_str(&generate::data(&serde_json::json!(
            mapping.parameter_values
        ))?);
        script.push('\n');
        let wire = dutchman_core::ir_wire::to_value(&model.ir)
            .map_err(|error| Error::Encode(error.to_string()))?;
        if let Some(parameters) = wire
            .pointer("/model/parameters")
            .filter(|value| value.as_array().is_some_and(|rows| !rows.is_empty()))
        {
            script.push_str("parameter_table(");
            script.push_str(&generate::data(parameters)?);
            script.push_str(")\n");
        }
        let multi = model.ir.geometry.bodies.len() > 1;
        let generated = if self.import_only {
            Err("geometry only was requested".to_owned())
        } else if model.ir.geometry.bodies.is_empty() {
            Err("the part has no body to rebuild".to_owned())
        } else if multi {
            rows.as_ref()
                .map_err(Clone::clone)
                .and_then(|rows| generate::history_bodies(rows))
        } else {
            rows.as_ref()
                .map_err(Clone::clone)
                .and_then(|rows| generate::history(rows))
        };
        let partial = if generated.is_err() && !self.import_only && !multi {
            prefix::recover(model, rows.ok(), mapping.sketches, &mut features)
        } else {
            None
        };
        let rebuilt = generated.is_ok() || partial.is_some();
        if rebuilt {
            report.append(mapping_report);
        } else {
            let reason = generated.as_ref().err().cloned().unwrap_or_default();
            for feature in &mut features {
                if feature.status == FeatureStatus::Mapped {
                    feature.status = FeatureStatus::Blocked;
                    feature.reason = Some(format!("part imported as STEP: {reason}"));
                }
            }
        }
        if depth > 0 {
            for feature in &mut features {
                feature.name = Some(format!(
                    "{}: {}",
                    model.name,
                    feature.name.as_deref().unwrap_or(&feature.kind),
                ));
            }
        }
        for feature in &features {
            if let Some(reason) = &feature.reason {
                report.push(
                    Severity::Info,
                    feature.name.as_deref().unwrap_or(&feature.kind),
                    reason,
                );
            }
        }
        outcomes.extend(features);
        if !dutchman_core::design_history::parameters(&model.ir).is_empty() {
            report.push(
                Severity::Info,
                "parameters",
                "the FreeCAD parameter table is not written through the design layer yet",
            );
        }
        script.push_str("original = original_step(");
        script.push_str(&generate::quoted(&model.name)?);
        script.push_str(", ");
        script.push_str(&generate::quoted(&step)?);
        script.push_str(")\nselected = original\nfallback = None\n");
        match generated {
            Ok(code) if multi => bodies::write(script, &model.name, &code)?,
            Ok(code) => {
                script.push_str("body = doc.addObject('PartDesign::Body', 'Body')\nbody.Label = ");
                script.push_str(&generate::quoted(&model.name)?);
                script.push_str("\nattach(body)\ntry:\n");
                for line in code.lines() {
                    script.push_str("    ");
                    script.push_str(line);
                    script.push('\n');
                }
                script.push_str("    doc.recompute()\n    if body.Shape.isNull() or not body.Shape.isValid():\n        raise RuntimeError('Rebuilt body has no valid shape')\n    compare_original(body.Shape, original.Shape)\n    visible(original, False)\n    selected = body\nexcept Exception as error:\n    fallback = str(error)\n    visible(body, False)\n    visible(original, True)\n    App.Console.PrintWarning('Rebuild failed; original STEP restored: ' + str(error) + '\\n')\n");
            }
            Err(reason) if partial.is_some() => {
                if let Some(partial) = partial {
                    partial.write(script, &model.name, report)?;
                }
                report.push(Severity::Info, &model.name, reason);
            }
            Err(reason) => {
                script.push_str("# Part kept as original STEP.\n");
                report.push(
                    Severity::Info,
                    &model.name,
                    format!("FreeCAD body imported as STEP: {reason}"),
                );
            }
        }
        script.push_str(&run::record(&model.name)?);
        Ok(rebuilt)
    }
}

/// Refuses STEP that FreeCAD's reader cannot take. FreeCAD 1.1 crashes the whole application on
/// trimming curves written as `CURVE_REPLICA`, so a macro embedding them would take the user's
/// other open documents down with it.
fn readable(step: &str) -> Result<(), Error> {
    if step.contains("CURVE_REPLICA(") {
        return Err(Error::Encode(
            "the geometry uses replicated trimming curves, which FreeCAD cannot read yet"
                .to_owned(),
        ));
    }
    Ok(())
}

impl Writer for FreeCadWriter {
    fn extension(&self) -> &'static str {
        "FCMacro"
    }

    fn write(
        &self,
        model: &Model,
        out: &mut dyn std::io::Write,
        report: &mut Report,
    ) -> Result<(), Error> {
        if self.import_only {
            report.mark_history_not_asked();
        }
        let mut script = generate::PRELUDE.to_owned();
        if model.assembly.is_some() {
            script.push_str(assembly::PRELUDE);
        }
        script.push_str(run::INIT);
        let mut features = Vec::new();
        let rebuilt = self.part(model, &mut script, report, &mut features, 0)?;
        script.push_str("doc.recompute()\nif App.GuiUp:\n    Gui.activeDocument().activeView().viewAxonometric()\n    Gui.activeDocument().activeView().fitAll()\n");
        // A recovered prefix in which no feature mapped rebuilds nothing; one of sketches alone
        // keeps no body-building feature. Either way, a stop in a source with history is named.
        let mapped = |sketches: bool| {
            features
                .iter()
                .any(|f| f.status == FeatureStatus::Mapped && (sketches || f.kind != "sketch"))
        };
        let kept_any = rebuilt && mapped(true);
        let kept_bodies = rebuilt && mapped(false);
        const RUN: &str =
            "run the macro in FreeCAD; original STEP is retained for comparison and recovery";
        let (mode, check) = match self.first_stop(model, &features) {
            // A body-building prefix was kept and a later feature stopped: say where. The mode
            // keeps FreeCAD's own check from overwriting this with the original's measurement.
            Some(stop) if kept_bodies => (
                Mode::PartialHistory,
                Check::Partial(format!("{stop}; {RUN}")),
            ),
            Some(stop) if kept_any => (
                Mode::Import,
                Check::Flattened(format!(
                    "{stop}; sketches kept, parts kept as embedded STEP geometry"
                )),
            ),
            Some(stop) => (
                Mode::Import,
                Check::Flattened(format!("{stop}; parts kept as embedded STEP geometry")),
            ),
            None if kept_any => (Mode::History, Check::Unverified(RUN.to_owned())),
            None => (
                Mode::Import,
                Check::NotApplicable("parts kept as embedded STEP geometry".to_owned()),
            ),
        };
        report.set_outcome(Outcome {
            mode,
            check,
            features,
        });
        out.write_all(script.as_bytes())
            .map_err(|error| Error::Encode(format!("cannot write the FreeCAD macro: {error}")))
    }
}

impl FreeCadWriter {
    /// Why nothing of `model`'s history was rebuilt, when it has one: the first feature that
    /// stopped, or a history held only in the design layer (CADIR v11). `None` when there was
    /// no history, or none was asked for (`import_only`).
    fn first_stop(&self, _model: &Model, features: &[FeatureOutcome]) -> Option<String> {
        if self.import_only {
            return None;
        }
        if let Some(feature) = features
            .iter()
            // A stored base body is geometry already, not a history left unbuilt.
            .find(|feature| {
                feature.status == FeatureStatus::Blocked && feature.kind != "stored_geometry"
            })
        {
            let name = feature.name.as_deref().unwrap_or(&feature.kind);
            let why = feature.reason.as_deref().unwrap_or("not mapped");
            return Some(format!("history stopped at feature \"{name}\": {why}"));
        }
        None
    }
}

#[cfg(test)]
mod tests;
