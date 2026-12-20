# SolidWorks: what converts today, and what stands in the way

## Compare placement with STEP

By default, Dutchman rotates SolidWorks parts and assemblies +90° about X to
stand their Y-up coordinates on SolidCraft's Z-up axis. A supplier STEP imported
directly into SolidCraft may keep the original coordinates. For a comparison in
the source frame, convert with `--keep-axes` (MCP: `no_stand_up: true`). This
preserves the existing geometry and does not change the default conversion.

The default placement maps `(x, y, z)` to `(x, -z, y)`, with no translation or
scaling. It rotates the centroid and principal directions too; a centroid away
from the origin can therefore appear to have shifted. Compare bounding boxes
in the same frame and match repeated bodies by placement as well as volume;
sorting equal-volume bodies can pair different occurrences. Matching volume,
area, and bounds alone does not prove that two shapes are identical.


Dutchman reads SolidWorks parts and assemblies through cadmpeg's SolidWorks codec (cadmpeg-registry's
`sldprt` feature, at the same pin as f3d and Inventor). Improvements to SolidWorks
decoding land in cadmpeg and reach Dutchman when the pin is bumped. This page says what
Dutchman makes of what that codec gives, and which upstream gaps keep SolidWorks history from
replaying. It drives what is asked of cadmpeg next.

State at the cadmpeg commit pinned in `Cargo.toml` (`ca79146b3a`, fork stack dutchman-pin-2026-12-09 with two Fusion commits reverted, and the thin-wall extrude decode and Solid Edge geometry and FreeCAD edge fixes added).
Assembly decoding completes the document root after projecting the component tree,
so assemblies retain one root definition and project conversion can group their referenced parts.

`dutchman formats` reports the reader's current reader status alongside what Dutchman converts.

Compact extrusion continuation records now supply their join or cut operation when their
owning feature and class resolve. An extrusion whose start is not the sketch plane stays
unresolved and reported. Sketch features now bind their sketch, so history stays editable
up to the first feature that doesn't map yet; the [blockers below](#what-still-stops-history)
name that feature for each kind.

## Parts (`.sldprt`)

If a part ends early or its storage header cannot be read, Dutchman says the file
looks incomplete. Open the original in SolidWorks, save it again, and convert the
saved copy. The reader detail comes from cadmpeg and is kept for diagnosis.

A solid region with closed internal voids goes through the STEP fallback as one solid with
its cavities. When cadmpeg cannot write a void or the outer shell as a closed shell, the
region is refused with a named solid/void relationship reason, because separate shell imports
can turn cavities into bodies or leave an open body with no measured volume. Export STEP from
the source application and convert that file instead.


| What the codec gives | What Dutchman does |
|---|---|
| The part B-rep, from the file's Parasolid body streams: analytic and NURBS carriers, offset and blend surfaces where they resolve, the active configuration's bodies. | Converts it: restated as STEP, written as SolidCraft's import container, like Fusion and Inventor. The body is named after the file. |
| No geometry (no Parasolid stream yields a body). | Stops: "no geometry could be read". |
| Bodies with no face whose bounds can be written (for example a lone face whose edges have no curve). | Stops: "the model has no solids or surfaces SolidCraft can import". Faces that can be bounded convert as surfaces, with the rest reported. |
| Losses: an unverified SolidWorks version, configurations inferred from geometry, opaque carriers, derived body hierarchy. | Printed as Degraded, with cadmpeg's loss code. |
| Parameters, with their expressions (`Depth = 12.5mm`). | Mapped to SolidCraft parameters when the history maps. A length the file keeps next to rounded display text (6.35 mm shown as `0.25` in an inch document) is written as its stored value, not the bare display number. An unused parameter whose value is outside the range SolidCraft stores (SolidWorks writes about 1.8e308 for unbounded values) is left out and listed in the report; a referenced one stops the conversion. |
| Feature history from the Keywords XML: extrusions with their operation, extent, and depth; sketches; suppression state; many features only as `native` records. | Keeps editable features before the first blocker and resolved sketches, hidden beside the imported final shape; the report names the blocker (below). Without a body-building prefix, keeps reference sketches beside the import. |
| Sketch geometry from the ResolvedFeatures records: lines, arcs, circles, ellipses, splines, coincidences, with a resolved plane. | Mapped as the sketch feature that binds it, and kept for reference when no feature maps. |

A part saved with several configurations converts in the configuration it was saved in.
Bodies belonging only to the other configurations are left out, and the report says so.
Source bodies retained for derived or mirrored geometry are also left out of the current
body set. Unresolved body, shell, or face ownership is reported.

Closed faces without boundary edges and closed ring edges without vertices are retained
when their surfaces and curves resolve. More offset surfaces decode over analytic, NURBS,
and swept supports. Offsets whose support orientation, distance, or trim boundaries cannot
be resolved remain reported losses.

Parts read by 0.1.5 that 0.2.0 to 0.2.2 read empty, with fewer bodies, or failing cadmpeg's
edge checks read again since 0.2.3: cadmpeg no longer lets bytes inside other
Parasolid records hide or refuse a part's bodies, and keeps the range of arcs stored past the
seam.

Stored base features name only regions that STEP can emit: a region with no shells
contributes no shape and consumes no appearance target. Empty exterior or void regions
therefore do not discard the editable history. Other shape-count mismatches leave the explicit appearance targets unbound while
keeping the base geometry and history; colors must never shift onto different bodies.

Offset datum planes retain their resolved reference frame and signed distance for later
plane consumers. A missing support does not block history when every consumer is a sketch
with its own resolved placement. A consumer needing a missing frame still stops history.

Shells map a resolved thickness and inward or outward direction with faces from their
own historical input topology and one earlier named target body. Native selections,
final-body faces, unsupported offset modes, and unresolved historical boundaries remain
specific blockers. The selected input faces must exist before shelling removes them.

A through-all extrusion cut needs an earlier named body. Features replay in neutral
ordinal order even when stored in a different order. When no earlier producer supplies a
body, the cut stops mapping with a body-producing-feature explanation before replay.

Through-all holes omit the drill-point angle because no bottom forms, for every entry form and
every target down to SolidCraft 0.18.2. This preserves the geometry without a loss note. Blind
and to-face counterbores, countersinks, and chamfered entries retain their point on SolidCraft
0.22.1 and newer; older targets retain the existing refusal and original geometry.

### Public parts checked

Every SolidWorks part in cadmpeg's public corpus (`corpus/sldprt`, 21 CC0 parts, and the two
NIST parts in `corpus/nist-pmi/sldprt`) converts with `--import-only` to closed solids, each
with the same body count as its own STEP copy where the corpus has one, and the same volume and
bounding box. The two parts from `extrude_up_to_vertex_*` hold two solids in SolidWorks too.

SolidWorks Weld Folder, Weld Sub Folder, and Detail Folder rows are folders marked
`not_needed`. Weld Bead rows remain blocked with their own reason, but do not stop later
features: display-only weld beads change no body state. These rules use the stated feature
kind, never the editable name; other blockers still stop body-building history.

## What still stops history

History replays in order and keeps every editable feature before the first one that doesn't
map; the original shape stays visible beside it, and the report names that feature and the
reason. Each kind of feature that still stops history has its own issue under
[#866](https://github.com/dutchman-cad/dutchman/issues/866), with the measurements on the public
SolidWorks set:

| Feature | What the report says | Issue |
|---|---|---|
| Extrudes | Typed thin walls with a whole-sketch projection carry their decoded inside/outside thickness to SolidCraft 0.44 or newer. Directional left/right walls remain unsupported. Most map. One whose start is offset from its sketch plane replays out of place, and one whose sketch forms no closed profile has nothing to extrude: both keep the original shape and say why. A profile that arrives unresolved reports "unresolved profiles are not mapped yet"; one with no earlier sketch reports "its feature profile has no earlier active resolved planar sketch mapping; this is not supported yet". | [#788](https://github.com/dutchman-cad/dutchman/issues/788) |
| Revolves | "its revolve profile is not resolved" (or its axis). | [#787](https://github.com/dutchman-cad/dutchman/issues/787) |
| Holes | "its face is not resolved". | [#868](https://github.com/dutchman-cad/dutchman/issues/868) |
| Sketch blocks | Definitions build no geometry. Resolved instances insert lines and points into their explicitly dependent host sketch with affine translation, rotation, and scale; circles support similarity placements. Reader-assembled profiles are preserved. Missing definitions or placements, out-of-plane or collapsed placements, and unsupported transformed curves report a named reason. | cadmpeg / Dutchman |
| Patterns and mirrors | "it patterns nothing", or "cadmpeg does not decode what it repeats or how yet". | [#789](https://github.com/dutchman-cad/dutchman/issues/789) |
| Fillets and chamfers | "its generated edge identity has no resolved source geometry, which is not supported yet"; variable fillets also need a proven chain direction (below). | [#869](https://github.com/dutchman-cad/dutchman/issues/869) |
| Shells | "an unresolved face reference". | [#870](https://github.com/dutchman-cad/dutchman/issues/870) |
| Sweeps | "it has no path", or "its swept shape is not resolved". | [#871](https://github.com/dutchman-cad/dutchman/issues/871) |
| Lofts | "a loft needs between two and fifty sections". | [#872](https://github.com/dutchman-cad/dutchman/issues/872) |
| Helices and spirals | A constant helix maps to a coil; "conical and spiral helical sweeps are not supported yet". | [#908](https://github.com/dutchman-cad/dutchman/issues/908) |
| Sheet metal | Sheet-Metal, Corner Relief, and Hem arrive untyped: "native is not mapped yet". | [#873](https://github.com/dutchman-cad/dutchman/issues/873) |
| Other untyped features (for example `EquationDrivenCurve`) | "native is not mapped yet". | cadmpeg |

A pattern can arrive with decoded directions and instance counts but no seed operands
(the features or bodies to repeat). In that case, "it patterns nothing" means the CADIR
seed list is empty; the message explicitly says that cadmpeg supplied no seed features or
bodies. It does not establish that the source design repeats nothing. The decoder
needs to resolve those operands before Dutchman can rebuild the pattern. Dutchman keeps the
original shape and does not substitute the preceding feature as a seed.

Each needs the decoder to supply the missing reference, profile, or feature type first; Dutchman
never selects a nearby sketch, infers contours from final faces, or picks edges and faces by
guesswork. Geometry fidelity of the imported shape is tracked in
[#867](https://github.com/dutchman-cad/dutchman/issues/867).

Resolved planar sketches are kept for reference even without matching timeline rows or
feature history. The original geometry remains visible; unavailable sketch geometry or
placement is reported.

## Assemblies (`.sldasm`)

Ordered child occurrences now belong to product definitions, and external file
paths and configuration names belong to the prototype definition's storage.
Dutchman follows those references through local sub-assemblies when planning
folder and ZIP projects, so parts claimed by an assembly are not converted again
as unused parts.

Assemblies convert as placed parts and nested components. cadmpeg supplies product definitions,
occurrences and placements; Dutchman resolves external `.sldprt` and `.sldasm` references
through the shared assembly file finder. Absolute Windows paths are matched by file name,
case-insensitively, beside the assembly first, then through the project and `--search` folders.
When none of the assembly's part files can be found or read, and the assembly holds no bodies
of its own, conversion stops with "none of the assembly's parts could be found or read", naming
up to three distinct part file names it looked for, followed by `...` when more are missing.
Repeated placements of one missing file use one name in that summary. "Beside the assembly"
also holds for a bare file name such as
`dutchman convert A01a.SLDASM` run in the assembly's own folder.

Missing external part diagnostics name each referenced file and the assembly folder searched,
along with the project search locations. Copy the parts beside the assembly with their
referenced names, or zip the project with its parts and convert the ZIP. Available parts
still convert when other references are missing.

See [finding part files](inventor.md#finding-the-part-files) for the shared search rules.

The file's root component stays around its placed parts, including when CADIR stores
those occurrences directly on the file definition. Local sub-assemblies keep their
component tree. Referenced assembly files are read recursively,
with cycle protection and a depth limit of 32. Repeated references to the same document and
configuration share a selected model across the whole tree, including sibling sub-assemblies.
Different configurations share one native read of their document.
Saved display tessellations are released before building that tree; exact geometry and feature
history are kept.

Assemblies with many colored faces retain their body and face colors without long pauses
while mapping those colors, including with the fast preset.

Parts that cannot be found or read are left out and reported for every affected occurrence;
the remaining parts still convert. Virtual components without readable geometry are reported.

Assembly occurrences select their requested configuration when CADIR resolves its body membership.
Different configurations of the same file become distinct components. Alternate configurations
use their resolved geometry without editable history, with a plain report note: configuration
feature states and parameter values are not supported yet by the history writer.
When membership is unresolved, Dutchman places
the available active configuration and reports a Degraded loss for each occurrence.
The note names the requested configuration and, when its identity is known, the saved
configuration used instead. Multiple active records cannot confirm a configuration. Mates are not
converted yet ([#487](https://github.com/dutchman-cad/dutchman/issues/487)).
Suppressed components and mirrored placements follow cadmpeg's projection and loss notes:
Dutchman does not reconstruct components that the reader leaves out. Reader resource limits
still apply, so an assembly can be refused before any parts are resolved.

Folder and ZIP projects read assembly references to select top-level `.sldasm` files.
Local sub-assembly holders are matched to saved `.sldasm` files by their source document
names. Each converts with its nested assemblies and parts resolved inside the project; unused
parts convert afterwards. The plan counts the full inventory before grouping references.

## Testing without real SolidWorks files

Dutchman never uses customer files. The fixtures (provenance in
`crates/dutchman-core/tests/fixtures/README.md`):

- `body_history.sldprt`, copied unchanged from cadmpeg's `authored_complete_history.sldprt`
  golden fixture: a one-triangle body and a history with an extrusion whose profile arrives unresolved
  ("unresolved profiles are not mapped yet").
  Inspect reports the history blocker; the triangle cannot convert to an importable solid
  or surface.
- `container_metadata.sldprt`, generated with cadmpeg's authored native envelope test helper:
  a readable container with no geometry.
- `solidworks_cube.sldprt`, generated with cadmpeg's own SolidWorks encoder from its 10 mm
  example cube and authored native envelope helper. It converts end to end against a golden
  document and opens in SolidCraft. All three fixtures follow the conforming envelope layout
  introduced by cadmpeg PR #286; the fixtures README records the exact commit and recipes.


Generated blend-edge identities are opaque CADIR references. An identity without
resolved sketch-entity geometry reports `its generated edge identity has no resolved
source geometry, which is not supported yet`. A numeric feature-local path alone
does not prove which rebuilt edge to select. The editable prefix and original final
geometry are retained; a generated reference with missing or blank fields is still refused.

Variable-radius fillets with an unproven chain direction report `variable fillets need
a proven chain direction: their radius stations are not bound to a source start vertex,
which is not supported yet`. Mapping a radius law requires
an ordered, directed input chain with its radius positions bound to that traversal.
Carrier sample order alone does not supply that binding. The editable prefix and original
final geometry are retained when the direction is unresolved.

In the public CC0 2023/2024 P04d and P04e parts, the variable fillet has one
opaque generated-edge identity. P04d supplies radius stations `(0, 3 mm)` and
`(1, 1 mm)`; P04e supplies `(0, 1 mm)` and `(1, 3 mm)`. The decoded model has
no historical input topology, feature result topology, or design chain start
selection connecting those stations to spatial endpoints. Feature parameter order
and final-body edge order cannot establish that missing connection. These parts
therefore retain the direction refusal; no editable variable fillet is claimed.

Profiles from sketch features require SolidCraft 0.45 or newer. Older targets retain
the original geometry and report "profiles from sketch features require SolidCraft 0.45
or newer; choose a newer target to keep this feature editable".

A resolved sketch frame alone does not prove profile geometry. A feature reference whose
sketch contains only points or reference axes is refused with "its sketch feature has no
resolved non-construction profile curves; this is not supported yet". The decoder must
supply the actual profile curves. An empty profile table can still use the complete bound
sketch when its non-construction curves are decoded; no loop or contour is guessed.

A bound sketch still has to form the profiles the operation needs. An open chain, missing
curve, or duplicate segment does not authorize adding a closing edge. If SolidCraft finds
no closed profile, or replay differs from the source's position, Dutchman retains the
original geometry and reports that refusal. The sketch binding does not override these
checks.

On SolidCraft 0.52 and newer, a through-all cut can also follow a single earlier
new-body extrude without a decoded body name, provided only sketches intervene.
Multiple unnamed producers, intervening body operations, and stored result bodies
that do not resolve to one body retain the named
`history/through-all-body-unresolved` loss. A face-profile extrude starting from
the same historical input face with zero offset uses its proven profile plane;
the existing boundary and outward-normal replay checks still apply. Other
face-profile object starts and ends retain `history/face-extrude-object`. Older
targets retain both previous refusals and the original geometry.

Through-next extrudes can use a planar face from the feature's stored input
geometry on SolidCraft 0.52 or newer. The current search accepts 2 to 64 input
faces with resolvable planar boundaries and a convex straight-edged end face.
A conservative enclosure of the sketch's stored lines, arcs, circles, and ellipses
must reach that face without meeting another input face earlier, including in the
profile's interior. Ambiguous or overlapping bounds keep the original geometry.

Replay must match every stored input face to a distinct face before the feature
and account for all faces there. A separate replay must also match the stored
source result before the feature is kept editable. Missing or incomplete input
geometry, unsupported curve bounds, and unverified results keep the original
geometry. Final geometry alone cannot identify the next face in an earlier
feature's input.

When SolidCraft is available, the geometry import check reports body counts that
differ from the decoded source and volumes that cannot be measured as finite.
This check compares against decoded geometry; it cannot establish that decoding
preserved the native file's shape.

When cadmpeg reports `sldprt/geometry.carrier-approximated`, Dutchman names the
approximate curve carriers, preserves the reader's fit evidence, and asks you to check
curved faces against the source. Exact curved boundaries are not guaranteed. This warning
is not proof that a surface was tessellated: planar faces can already be present in the
stored native body, before Dutchman writes STEP. Dutchman does not infer replacement
analytic surfaces from those planes.

When model checks fail after the existing retries, we convert the remaining bodies
only when each error is attributed to a body and the retained model passes the
checks again. We name each omitted body in a dropped `body.check-failed` loss
and mark the result partial. Unattributed failures and failures affecting every
body still stop conversion.

When a void in one solid of a SolidWorks part can't be written as a closed shell, we
leave that solid out and convert the others. A dropped `body.voids-not-closed` loss names
the solid and its part, and the result is partial (exit code 3). If no solid remains, the
part is refused as before. If we can't tell which features depend on the missing solid, the
others are written without history and the report says so. Designs that already convert
don't change.
