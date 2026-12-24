//! Read boundary for one decoded document, independent of the public CADIR wire.
//!
//! The design layer is the only source of history: a reader either reads one scope completely
//! or declines it with a reason, and never returns a prefix.

use cadmpeg_ir::CadIr;
use serde_json::Value;

/// An immutable snapshot of the document as the wire shows it.
pub struct ReadView {
    document: Value,
}

/// One explicit layer of the document. Rows retain their wire shape and arena order.
#[derive(Clone, Copy)]
pub(crate) struct Layer<'a> {
    value: Option<&'a Value>,
}

impl<'a> Layer<'a> {
    pub(crate) fn arenas(self) -> impl Iterator<Item = &'a [Value]> {
        self.value
            .and_then(Value::as_object)
            .into_iter()
            .flat_map(|map| map.values())
            .filter_map(Value::as_array)
            .map(Vec::as_slice)
    }

    /// An absent arena is empty; a scalar or map is not interpreted as an arena.
    pub(crate) fn rows(self, arena: &str) -> &'a [Value] {
        self.value
            .and_then(|value| value.get(arena))
            .and_then(Value::as_array)
            .map_or(&[], Vec::as_slice)
    }
}

/// Which complete reader supplied the scope. This is not a public report field.
#[derive(Debug, PartialEq, Eq)]
pub enum Source {
    /// The design layer could not be read completely; no rows, and the fallback says why.
    Declined,
    Design,
}

/// A scope is read atomically: no prefix from a failed design read survives.
#[derive(Debug, PartialEq, Eq)]
pub struct ScopeRead<T, E> {
    pub rows: Vec<T>,
    pub source: Source,
    pub fallback: Option<Fallback<E>>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Fallback<E> {
    MissingScope,
    AmbiguousScope,
    EmptyDesign,
    Incomplete(E),
}

/// What a scope reader sees: the definition and the design layer, unmerged.
#[derive(Clone, Copy)]
pub struct Scope<'a> {
    pub(crate) definition: &'a str,
    pub(crate) model: Layer<'a>,
    pub(crate) design: Layer<'a>,
    pub(crate) geometry: Layer<'a>,
}

impl ReadView {
    #[cfg(test)]
    pub fn from_test_document(document: Value) -> Self {
        Self { document }
    }

    /// A view of an already written document.
    pub(crate) fn from_document(document: Value) -> Self {
        Self { document }
    }

    pub(crate) fn document(&self) -> &Value {
        &self.document
    }

    pub(crate) fn into_document(self) -> Value {
        self.document
    }

    pub(crate) fn new(ir: &CadIr) -> Result<Self, serde_json::Error> {
        Ok(Self {
            // Scope readers use the typed model and design arenas only. Projecting
            // model history here serialized geometry and resolved every feature again.
            document: serde_json::json!({
                "model": serde_json::to_value(&ir.model)?,
                "design": serde_json::to_value(&ir.design)?,
            }),
        })
    }

    pub(crate) fn model(&self) -> Layer<'_> {
        self.layer("model")
    }

    pub(crate) fn design(&self) -> Layer<'_> {
        self.layer("design")
    }

    pub(crate) fn has_native_namespace(&self, name: &str) -> bool {
        self.document
            .get("native")
            .and_then(|native| native.get(name))
            .is_some()
    }

    fn layer(&self, name: &str) -> Layer<'_> {
        Layer {
            value: self.document.get(name),
        }
    }

    fn scope<'a>(&'a self, definition: &'a str) -> Scope<'a> {
        Scope {
            definition,
            model: self.model(),
            design: self.design(),
            geometry: self.layer("geometry"),
        }
    }

    /// A complete-read transaction for exactly one definition.
    ///
    /// The design reader receives the unique scope record and must validate all
    /// membership, ordering, operands, ownership, configurations and bounds needed
    /// for its operation reader. It must return Err for any unsupported or missing
    /// fact, even after reading a valid prefix. Ok must mean a complete scope, not
    /// just the features the reader recognizes. An empty result is declined.
    pub(crate) fn read_design_first<'a, T, E>(
        &'a self,
        definition: &'a str,
        design: impl FnOnce(Scope<'a>, &'a Value) -> Result<Vec<T>, E>,
    ) -> ScopeRead<T, E> {
        let scope = self.scope(definition);
        let mut matching = scope
            .design
            .rows("scopes")
            .iter()
            .filter(|row| row.get("definition").and_then(Value::as_str) == Some(definition));
        let fallback = match (matching.next(), matching.next()) {
            (None, _) => Fallback::MissingScope,
            (Some(_), Some(_)) => Fallback::AmbiguousScope,
            (Some(record), None) => match design(scope, record) {
                Ok(rows) if !rows.is_empty() => {
                    return ScopeRead {
                        rows,
                        source: Source::Design,
                        fallback: None,
                    };
                }
                Ok(_) => Fallback::EmptyDesign,
                Err(reason) => Fallback::Incomplete(reason),
            },
        };
        ScopeRead {
            rows: Vec::new(),
            source: Source::Declined,
            fallback: Some(fallback),
        }
    }
}

#[cfg(test)]
mod tests;
