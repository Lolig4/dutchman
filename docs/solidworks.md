# SolidWorks blend picks

For general conversion support, see [SolidWorks parts](sldprt.md).

Constant fillets and equal-distance chamfers with bounded generated-face edge
picks use the body rebuilt before the blend when their design input state has no
legacy edge geometry. Each pick must identify exactly one edge by its adjacent
generated faces and any stated end faces. Missing faces, missing edges and
ambiguous matches retain the original geometry with a named reason. Source edge
indexes cannot break a tie between replayed edges.

Generated-face edge picks require SolidCraft 0.53.0 or newer. Older targets keep
the original geometry with the existing version reason. Picks with stored input
edge samples continue to use those samples. Pinned, scoped, and unsupported blend
treatments retain their existing checks; final-body edges are not substituted
for the blend's input edges.

Historical input evaluations may store straight-edge carriers and endpoint
vertices without parameter ranges. Dutchman samples these edges only when both
vertices are distinct and lie on the stored line, after applying the input body's
rigid placement. Other missing ranges and inconsistent carriers retain a named
refusal. The blend still has to match the rebuilt input body uniquely.

Stored input sampling and rebuilt-body matching are separate checks. An input
state with named faces, coedges, line carriers, and endpoint vertices supplies the
source edge geometry without SolidCraft. Replay then proves that each sampled
edge selects exactly one edge on the rebuilt body. Turning verification and
replay off prevents that final match; it does not mean the stored input is
missing. Conversion measurements must take history counts and blockers from the
verified conversion, including clearing blockers when that conversion succeeds.

Stored design input geometry can supply trimmed ellipse and B-spline edge samples
for blend selection. Polynomial and rational B-splines use cadmpeg's typed curve
evaluation. The reader checks the trim
endpoints against the edge's vertices; missing or unproven facts keep the existing
refusal. Curved samples do not enable curved flange attachments.

Unsupported design-history operations include their stated native kind or family in the
refusal reason when it is a short label (at most 64 ASCII letters, digits, underscores,
hyphens, colons, periods, or spaces). Other labels keep the original reason.
Feature names and native entity names are not used as kind labels. These diagnostics
do not enable additional rebuilding or change replay, verification, or version checks.
