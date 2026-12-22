# Solid Edge: what converts today, and what stands in the way

Dutchman recognizes Solid Edge parts (`.par`), sheet-metal parts (`.psm`), and assemblies
(`.asm`) and reads their geometry through cadmpeg. The desktop app's Open and Add dialogs
and the SolidCraft plugin's File > Open offer all three extensions.

Parts and sheet-metal parts convert as geometry; feature history is not read yet. Assemblies
convert the bodies stored in the file; component placements are not read yet. See the
[formats table](formats.md#solid-edge) for the current reader behavior.

Drawings (`.dft`) are recognized, but their sheets are not read yet and the plugin does not
register them. See [Drawings](formats.md#drawings).

The remaining work is tracked under [#840](https://github.com/dutchman-cad/dutchman/issues/840).

## Parts with only sketches

When cadmpeg supplies only sketches and helper features, with no geometry SolidCraft can
import, Dutchman writes a SolidCraft design of those sketches. This also covers stored wire bodies and sheets that
cannot supply an imported body. The report is `ok` and says: "This part has only sketches; Dutchman wrote them as sketches."

See `note` in [JSON reports](json.md).

## What has to land first

The steps below track detection, geometry, and the remaining history and assembly work.

| Step | What it brings | Issue |
|---|---|---|
| Detect `.par`, `.psm`, and `.asm` | The files are recognized and handed to cadmpeg's codec, with a plain report when the codec can't read one. | [#841](https://github.com/dutchman-cad/dutchman/issues/841) |
| Part bodies | Parts convert as geometry, with a report that the history isn't read yet. | [#842](https://github.com/dutchman-cad/dutchman/issues/842) |
| Units and template settings | The part's units carried into SolidCraft. | [#843](https://github.com/dutchman-cad/dutchman/issues/843) |
| Synchronous-mode parts | A plain report for parts with no ordered history to replay. | [#844](https://github.com/dutchman-cad/dutchman/issues/844) |
| Sketches and profiles | Editable sketches. | [#845](https://github.com/dutchman-cad/dutchman/issues/845) |
| Extrudes and revolves | Protrusions and cutouts as editable features. | [#846](https://github.com/dutchman-cad/dutchman/issues/846) |
| Holes | Hole features. | [#847](https://github.com/dutchman-cad/dutchman/issues/847) |
| Rounds and chamfers | Rounds and chamfers, including setbacks. | [#848](https://github.com/dutchman-cad/dutchman/issues/848) |
| Patterns and mirrors | Pattern and mirror features. | [#849](https://github.com/dutchman-cad/dutchman/issues/849) |
| Sheet metal (`.psm`) | Sheet-metal parts to SolidCraft sheet metal. | [#850](https://github.com/dutchman-cad/dutchman/issues/850) |
| Assemblies (`.asm`) | Assemblies to SolidCraft assemblies. | [#851](https://github.com/dutchman-cad/dutchman/issues/851) |
| Desktop app and plugin | The formats listed in the desktop app and the SolidCraft plugin. | [#852](https://github.com/dutchman-cad/dutchman/issues/852) |
| Fixture Builder | Recipes for synthetic Solid Edge test files. | [#854](https://github.com/dutchman-cad/dutchman/issues/854) |

## Testing

Native Solid Edge fixtures are not included. Design-history tests build synthetic CADIR
documents in code; these prove shared mapping, not native decoding. Tests use synthetic files
only; native Solid Edge fixtures will come
from cadmpeg's encoders once the codec exists
([#854](https://github.com/dutchman-cad/dutchman/issues/854)). The `.dft` drawing tests build
their files in code.

## Design-layer extrusion and revolution limits

When cadmpeg supplies design-layer history, Dutchman projects stated extrusion and
revolution extents into the shared history mapper. Finite, symmetric, two-sided, and
through-all extrusion extents retain their source limits and Boolean (protrusion or
cutout). Equal two-sided revolutions rebuild as symmetric sweeps; two sides covering
one full turn rebuild as a full turn. Unequal partial revolutions retain a named
refusal. Through-all revolutions report that material-search termination is not
supported yet. Missing profiles, axes, directions, or limits are never inferred
from the final geometry; Dutchman keeps the original geometry when replay is refused.
This does not add native Solid Edge decoding or establish STEP agreement for real parts.

## Sketch history mapping

The shared CADIR design-history projection accepts a named whole-sketch profile at
its feature's input, including a sketch owned by that feature. It writes the stated
planar curves as an editable sketch and lets SolidCraft find regions when no profile
loops were supplied. Missing source curves now stop profile mapping with a specific
reason; Dutchman keeps the original body rather than inventing a profile. Missing
placement also prevents replay. Native profile picks and other evaluation states
remain unsupported, with a reason in the history report. This shared mapping does
not enable native Solid Edge decoding before the codec dependency lands.

## Resolved hole history

When cadmpeg supplies holes in shared model history, Dutchman uses the same hole
mapper as for other formats. Synthetic CADIR tests cover simple, drilled,
counterbore and countersink holes, including metric cosmetic thread labels. The
resolved bore and entry dimensions are kept; blind drill-point depths are measured
to the cylindrical shoulder in SolidCraft. Existing SolidCraft version gates still
apply, including those for entry-recess drill points and thread details.

An unresolved entry form, counterbore dimensions, or countersink dimensions leaves
the source geometry in place with a specific reason. A missing extent is refused
rather than guessed to mean through all, and the bore diameter must be positive.
Native hole tables are not interpreted by Dutchman. Design-only hole operations
still require projection into shared model history; these tests do not establish
native Solid Edge hole decoding or comparison against a STEP export.

## Design-layer rounds and chamfers

When CADIR supplies design-layer blend groups, Dutchman projects constant-radius rounds
and chamfer dimensions into the shared history mapper. Named edges selected at the feature's
input are bound only to that feature's unique historical input topology. The existing
SolidCraft replay must still prove the selected edges before a blend is kept editable;
final-body edges are never substituted for missing input geometry.

Vertex setbacks are not supported yet and receive a named refusal, keeping the stored
geometry. Variable rounds require a proven chain direction and are refused without it.
Missing input topology, parameter-bound dimensions, and native selections retain explicit
refusal reasons. This projection does not add a native Solid Edge decoder.

Solid Edge assemblies read referenced `.par`, `.psm`, and nested `.asm` files from disk.
Dutchman first matches the stored basename beside the assembly (including differences in
letter case), then searches the project and additional search folders with the usual search
limits. Directories saved on another machine are not used. Keep linked files beside the
assembly or provide their project/search folders. A missing or unreadable reference name
keeps an empty occurrence and reports the Solid Edge reference and folder searched.

For SolidCraft 0.60.0 or newer, resolved one-sided revolve history preserves literal
negative angles by reversing the proven sweep direction. Zero angles, turns beyond
a full revolution, and signed two-sided ends without a proven angular start retain
the stored geometry. Chamfer reference
faces and unordered Along stations remain unsupported. SolidCraft 0.63 and 0.64
provide `distance2`, `angle`, and `flip` for solid chamfers, but no reference-face
selector by identity or point: `flip` switches between the face facing most upward
and the other face. A stated source reference face therefore retains a named
refusal rather than being discarded.

Sheet walls, contour flanges, and edge flanges may carry unread native option maps,
including maps on referenced sheet rules. Dutchman reports that the options were not
read and requires the rebuilt geometry to match the original before showing it.
Opaque source settings on these constructions and their referenced rules use the
same check, with an Info note that counts unread keys without exposing values.
Typed thickness, bend radius, neutral factor, relief, and side operands still must
be supported and unambiguous. Constructions without this check retain their named refusals;
cuts across bends and cuts normal to the flat remain unsupported.

Extrudes that start at an offset measure it along the stated direction, also when the design
reverses the sketch normal. Symmetric and two-sided spans keep that same start. An extrude whose
direction isn't stated, or is oblique, isn't supported yet; the original geometry is kept.
