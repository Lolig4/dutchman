# Alibre Design

Dutchman recognizes `.AD_PRT` parts and `.AD_SMP` sheet-metal parts, regardless of
extension case. Native decoding is handled by cadmpeg's Alibre reader. The compound
file must contain both `SAB_DATA` and `STEP_DATA` streams. Geometry comes from the
part's ACIS binary body in `SAB_DATA` and is written as geometry in the output design.

`STEP_DATA` holds the Alibre feature model as STEP text, rather than the body
geometry. cadmpeg attempts to read and project that model into its design layer;
it reports a history-stream loss when the model cannot be read or projected.
Where cadmpeg projects it, Dutchman writes the features it can map as editable history:
the origin point, axes, and principal planes and extrusions, including one whose depth is
driven by a parameter (the parameter's name is kept on the feature as a source property).
The history stops at the first feature it can't map, and the rest of the part comes across
as geometry, with a loss for each feature that stopped it. When no history rows are written
because the model can't be read at all, the report names this output loss as
`alibre/history.not-supported`; it is not reported when rows are written. Keep the original Alibre file for history edits; the
converted geometry can be edited in SolidCraft.

If the file cannot be read or has no usable ACIS body, export STEP from Alibre
Design and convert that export instead. Alibre assemblies (`.AD_ASM`) are not
supported yet.

If the file looks incomplete, open the original in Alibre Design, save it again,
and convert the new copy. Dutchman keeps cadmpeg's reader details in the message
so the underlying read failure can be diagnosed.
