# Fusion: what converts today, and what stands in the way

Dutchman reads Fusion archives (`.f3d`) through cadmpeg's Fusion codec,
cadmpeg's most complete native reader. This page says what Dutchman makes of what that codec
gives and which upstream gaps remain. Improvements land in cadmpeg and reach Dutchman when the
pin is bumped.

State at the cadmpeg commit pinned in `Cargo.toml` (`dff3e1bcd7`, cadmpeg 0.7.8 with fixes from our fork):
tagged Fusion-history fork stack.
More thread and hole forms, healed Delete Face operations, shell wall selections, loft
sections and rails, circular pipes, and pattern placements decode for history mapping.
More extrude profiles and face ends, fillet edge selections, body moves, and component
placements resolve. Mapping still depends on the resolved operands each feature needs.
A loft section reported as a native profile has no resolved boundary or point for the writer
to use. It remains a named loss, with the original shape retained. Resolved historical face
boundaries and terminal points already have editable sketch representations; Dutchman does
not interpret native selection identifiers.
Sketch names follow their timeline sketch features.
Extrudes ending on a historical whole cylindrical face require SolidCraft 0.51.2
or newer and a unique replay match of the carrier, area, and boundary. Curved
starts remain not supported yet.
Independent F3Z member decodes state their own document root, so minimum-reproduction
checks validate each member as a complete document.

Face partitions made by one datum plane, or by flat faces of the input that lie on one plane,
can retain editable history on SolidCraft 0.52 or newer for surface intersection with an
extended tool, when the historical input faces have resolved boundaries and lie on one
uniquely named earlier body. A flat tool face extended is its plane, so the partition is
written as a split by that plane. A tool of sketch curves on an earlier planar sketch is
written as a split by those curves swept along the sketch normal, joined end to end: a
closed loop cuts along itself and an open chain is extended straight past its ends. Lines,
arcs, circles, and ellipses are mapped when no three curve ends meet at one point and every
open end is on a line; when the tool picks some of a sketch's curves, a copy of the sketch
keeps only those curves solid. A sketch tool that is not extended is mapped too when its
curves close into loops with no open end, since a closed loop has nothing to extend; an
unextended tool with an open end, plane, or face is left out. Branching curves, open chains that end on an arc, splines,
3D sketch, edge, and curved-face tools, several planes, and incomplete face selections are
left out with a named reason; a Split Face changes no shape, so the features after it keep
their editable history on the unpartitioned faces.

Linked components whose designs are absent from the file are left out and reported,
including unresolved placeholders in definition-owned product structure. Export the
assembly as `.f3z`, or put the linked designs' `.f3d` files beside it. Breaking a link
before export stores the component locally and does not report it as missing. Each missing
occurrence is counted as left out for this reason, whether or not the design states where it sits.

Revolve profiles and axes now follow their stored curve and region selections, including
resolved unions of subdivided regions. Unresolved stored selections remain native and
reported; a known sketch carrier can still map when Dutchman's source body check confirms
the inferred region.
An unreadable sketch point no longer discards otherwise readable design history. More
component occurrence frames and inserted-component placements resolve, and construction-plane
mirrors read their selected work plane. Known simple and clearance hole forms no longer
report an assumed diameter; tapped holes still report how their stored bore is interpreted.
A Fusion coordinate system or joint origin that cadmpeg keeps as a native construction
reference builds no geometry, so history continues past it when unused. Consumers that
already carry resolved placements need no separate datum; unresolved consumers remain
reported with a reason.

Bodies now follow the component that stored them, and component placements read from saved
local occurrence paths, so more designs open as placed parts with their own history. A local
occurrence whose placement no stored path proves stays unplaced and is reported.
When a joint supplies a missing holder pose from a placed descendant, the descendant keeps
its world position while the holder is placed. Holders with stored poses keep those poses.
The reader also retains Combine operations, partial Sweeps, path patterns, face-group edits,
spheres, Emboss, and mesh conversions in neutral history. Features that still need an operand
or form Dutchman does not map stay blocked, with the final shape preserved.
Fusion sheet-metal bends drawn on sketch lines, contour flanges, unfold and refold, mixed and
partial chamfers, mesh removals, combinations and plane cuts, surface untrim settings, and
timelines with empty slots also come through as neutral history. A Combine whose tools are
generated in another component binds them to the feature that made them. Bodies a definition
holds without being placed (stored frames) are placed with the occurrence that inserts them,
and an archive whose design metadata joins an asset identity to its version now reads.

The reader also retains more box, Pipe, unequal-wall Shell, and UnStitch definitions in
neutral history. These still need the operands and feature forms Dutchman supports;
UnStitch remains a blocker, with the final shape preserved. A box maps when its frame lies along the model axes (cadmpeg places a box by its minimum corner); one turned off them stays a blocker, since SolidCraft's box is axis-aligned.

Historical body centers use bounded samples along curved edges as well as vertices and
proven circular extrema. cadmpeg identifies incomplete edge or topology evidence separately;
only bodies certified as exact have exact bounding-box centers.

For SolidCraft 0.44 and newer, an extrude join, cut or intersection can select the
bodies it modifies. Dutchman tries the reader's modified-body outputs as targets
when earlier features have named every one, and keeps that scope only at the final
body-building feature when replay matches the final source geometry. Intermediate
body centers do not establish all participants, even when exact; an intermediate
join with one output body is the exception when the source stores as many bodies
right after it as right before it: it consumed none, so it targets its output body.
Other intermediate features keep the previous mapping. Unknown or conflicting evidence also retains
the previous mapping. Native participant expressions are not interpreted. A join
with several output bodies still uses the previous mapping because its surviving
body identities are not established by those outputs.

On SolidCraft 0.44 and newer, a consumed boolean tool with no final body row
keeps a name only when its identity is proved: the source retains exactly one
history body with `produced_by` matching its single-output producer, or the
complete replay matches the final source geometry. Replay candidates keep
their names only after that check passes; intermediate body centers cannot
confirm them. An output ID alone is not proof. Without proof, selecting the
tool stops editable history with "it selects a body that an earlier feature
has not named". Older targets keep the previous mapping.
An output missing from current geometry can bind to its exact producer's unique
historical body. A component with no current bodies retains its last proved
historical output, including its own bodies when it also holds child components.
Ambiguous history states are left unresolved.

A mirror of one body names its single new output for later combines.
A generated selection can resolve through its earlier producer when that
producer has one declared result body and one named output. Ambiguous generated
results, historical selections, and native body references remain blockers.
Targets before 0.44 keep the previous output.

## Set up Export from Fusion with CAD Lifeboat

Export from Fusion in the desktop app asks an add-in, the Fusion exporter, to export designs
from inside your Fusion. The [CAD Lifeboat](https://github.com/cad-lifeboat/lifeboat) app sets
that add-in up in Fusion and keeps it current, so Dutchman does not install the exporter
itself. The exporter runs only in Fusion, so the entry appears on Windows and macOS.

1. Open **Export from Fusion**. Dutchman looks for the running add-in every few seconds. It
   reads the small file the add-in keeps in `.cad-export/agents` in your home folder, and
   counts the add-in as running while that file was updated in the last minute. A stale file with
   Fusion's process still alive shows "Fusion is busy" and keeps waiting (Fusion can take
   minutes over one large design); a stale file with the process gone means Fusion closed.
2. If the add-in is not found and CAD Lifeboat is not installed, the window says that CAD
   Lifeboat sets up the Fusion add-in and offers **Install CAD Lifeboat**. Dutchman downloads
   the installer for your computer from CAD Lifeboat's latest release, checks it against the
   release's `SHA256SUMS` before running anything, runs it (on macOS it opens the disk image;
   drag CAD Lifeboat to Applications), and then opens CAD Lifeboat. If the download or the
   check fails, the window says so and links to CAD Lifeboat's download page.
3. If CAD Lifeboat is installed, the window offers **Open CAD Lifeboat**. Its Fusion section
   installs or updates the add-in and shows the one step you do yourself.
   The "Waiting for the Fusion add-in" spinner appears only after **Install CAD Lifeboat** or
   **Open CAD Lifeboat** has started the app (or its installer); before that the window shows
   only the status and the button.
4. Switch the add-in on once in Fusion. No program can do this for you: press Shift+S
   (Utilities > Add-Ins > Scripts and Add-Ins), find FusionBulkExport, tick **Run on Startup**,
   then switch **Run** on. Dutchman keeps waiting and carries on by itself when the add-in
   starts.

An exporter you installed by hand (a `FusionBulkExport` folder in Fusion's Add-Ins folder) keeps
working: Dutchman uses whichever exporter announces itself, whatever installed it. If that
folder holds an exporter that is not switched on, the window shows its version and the
switch-on steps instead of offering CAD Lifeboat. Dutchman does not download, replace or
update the exporter, and Settings > Updates shows no exporter row; CAD Lifeboat's own row there
covers the app.

## Public Fusion shares

The desktop app accepts pasted `a360.co` and `*.autodesk360.com` links and dropped
`.url`/`.webloc` shortcuts (or URL text where the desktop delivers it);
`dutchman convert <url>` accepts them too. The share page must expose a public file
download URL or download link reachable without login. Dutchman downloads that native
file and runs the existing local conversion; conversion coverage is unchanged.

Public share downloads screen resolved addresses on every hop and connect only to the
screened public destinations. DNS, connection, TLS, and body streaming share the two-minute
deadline. CLI cancellation and intentional exits remove the temporary source.

When a share needs login, has expired, disables downloads, or exposes no public download,
Dutchman asks you to download the design in Fusion and drop the file into the app.
Downloads stay on allowlisted Autodesk HTTPS hosts, with a 200 MB cap and two-minute
timeout. See [Public share links](guide.md#public-share-links) for limits and cleanup.

## Export from inside Fusion

A separate add-in, [Dutchman's Fusion exporter](https://github.com/dutchman-cad/dutchman-export-fusion)
(preview), reads the timeline of the design you have open in Fusion and saves it as a SolidCraft
design with its feature history. Dutchman Convert reads the saved `.f3d` file instead. Try the
add-in when a converted file keeps the shape but loses features you want to edit.

You need Fusion on Windows, or on a Mac with Apple silicon. SolidCraft 0.62 or newer
checks the exported parts; export still works without it, but the parts aren't checked.

After a `.f3d` or `.f3z` conversion fails, comes out incomplete, or loses history steps
(including steps replaced by a finished shape), the desktop app shows one **Do you have
this design in Fusion?** card for the batch. Complete results and other formats do not
show it. **Not now** hides it for this version of Dutchman. **Use the Fusion exporter**
opens the guide below. You can also open it from **Settings > Export from inside Fusion
and Inventor > How to use it**. Installing the Fusion add-in opens the same guide.
On Linux, in the web version, or when Fusion isn't found, the card links to the
[exporter's releases](https://github.com/dutchman-cad/dutchman-export-fusion/releases)
for use on another computer instead of offering an install button.

### Export from inside Fusion: seven steps

1. Install Fusion and start it once, so its API folder exists. The guide checks that folder;
   it cannot tell whether Fusion is currently running.
2. Install **DutchmanExport** with **Install** in the guide (or **Install Fusion add-in**
   in Settings). Dutchman downloads the newest release, including previews, checks the
   release's checksums, and installs it. **Check for updates** looks for a newer release;
   **Update** appears when a newer version is known. No release check or download happens
   until you press a button.
3. Install SolidCraft **0.62 or newer**. The guide uses Dutchman's existing SolidCraft
   finder, including a command-line program you chose. Without it, export still works,
   but the parts aren't checked.
4. In Fusion: **Utilities > Add-Ins**, select **DutchmanExport**, and press **Run**.
   Tick **Run on Startup** to keep it.
5. Open the design in Fusion. If you only have the `.f3d`, open that file in Fusion.
   Then choose **Utilities > Add-Ins > Export to SolidCraft...** and pick where to save.
6. Open the new `.sc` file in SolidCraft.
7. Steps missing? Choose **Tell us** in the guide to open Dutchman's report panel.
   The file ending in **.steps-to-report.json** describes the steps without names.
   Look at it before sharing. Nothing is sent automatically.

While the guide is open, local installation states refresh every few seconds off the
window thread. They say **Done**, **To do**, or **Can't tell**. Steps 4 to 7 show no state,
because Dutchman can't see what you do in Fusion or SolidCraft.

From a script: `dutchman addin install fusion` (`dutchman addin status` shows what is installed).
**Reinstall** in Settings or the guide, or running the command again, replaces the add-in
with the newest release. Failed or incomplete Fusion conversions, including lost history,
print one exporter hint on stderr in text mode (once per batch); `--json` and `--quiet`
suppress that hint. JSON reports may include the additive `fusion_exporter` advice field; see [JSON reports](json.md).

A feature the add-in can't export exactly is refused by name, with the reason. The release page
lists what exports and what doesn't yet. This add-in is separate from **Export from Fusion**:
that CAD Lifeboat bulk exporter downloads many designs from your account as files.

### Without Dutchman

1. Start Fusion once, so its add-ins folder exists.
2. Download the zip for your system from the
   [release page](https://github.com/dutchman-cad/dutchman-export-fusion/releases/tag/v0.1.0-preview.2)
   and unzip it.
3. Open a terminal in the unzipped folder and run:
   - Windows: `.\bin\dutchman-export-fusion.exe install-addin`
   - Mac: `xattr -dr com.apple.quarantine . && ./bin/dutchman-export-fusion install-addin`
4. In Fusion, open **Utilities > Add-Ins**, select **DutchmanExport**, and press **Run**.

## Export from Fusion

On Windows and macOS, Dutchman Convert can ask the Fusion exporter, an add-in running inside
your Fusion, to export designs from your Fusion account, and convert them. It needs the exporter
running (open Fusion with the exporter switched on). Choose **Export from Fusion…** (in the bar with Convert) and:

1. Dutchman asks Fusion for the list of your hubs, projects, and designs. Nothing is opened
   or changed in your account.
2. Pick designs in the list (hub, project, folder, design). The search box matches any of
   those names. Everything a picked design inserts is exported with it.
3. **Export** starts the export. The window shows which design Fusion is on and how many are
   done. **Stop** keeps everything finished so far.
4. When it ends, the export folder is converted like a folder you dropped on the window, and
   the results appear as usual.

If the window cannot find the exporter, it says so and offers **Install CAD Lifeboat** (or
**Open CAD Lifeboat** when it is installed); see [Set up Export from Fusion with CAD
Lifeboat](#set-up-export-from-fusion-with-cad-lifeboat). The window keeps waiting, and carries on
with the list of your designs by itself as soon as the exporter is running. While Fusion is busy with a large
design it says so and waits.

Dutchman writes the export into its own folder, `Dutchman Fusion exports` in your home folder.
The same set of designs always goes to the same folder, so asking again carries on where an
earlier export stopped, and designs that already exported are checked and skipped.

If some designs fail, the window says how many and offers **Try again**; the same export
resumes and only retries the failed ones. A failed or stopped export says in plain words what
happened and what to do: another export using the folder, Fusion signed out or out of
memory, a full disk, Fusion closed during the export, and so on. **Convert what exported**
converts what was finished.

Dutchman waits for Fusion while a list or an export runs. If Fusion closes, or the exporter stops
answering, for a whole minute, or Fusion does not take a request within two minutes, Dutchman gives
up with a plain message and **Try again** (the export carries on where it stopped). **Stop**
asks Fusion to stop; **Stop waiting** leaves the step without waiting for an answer. If the list
cannot be made, the window says why and waits for **Try again**; it never asks again by itself.
Dutchman only uses the exporter whose jobs folder is the `jobs` folder inside `.cad-export`, and it
shows at most 100,000 designs and 32 levels of folders.

This uses the exporter's job files in `~/.cad-export` (`%USERPROFILE%\.cad-export` on Windows):
an `inventory` job into Dutchman's folder, then an `export` job with the picked designs by id,
`include_references: true`, `formats: ["f3d", "step"]`, `rebuilt_f3z: true` and
`older_versions: "move"`. Progress comes from the job's status file, **Stop** creates its
`.cancel` file, and after the job ends Dutchman deletes its three job files. Everything the
exporter writes stays on your computer.

## Linked components

The result card puts missing linked components first, with the Fusion export fix. It lists
up to 10 known names, followed by "and N more"; when names are unknown, it shows only
the count. The command line shows the same warning before the other result details.
The linked-components loss remains in the detailed report.

A single .f3d whose components are linked from other files, and are not inside it, has no
bodies of its own. Dutchman says "this Fusion design links its components from other files,
and they aren't inside this .f3d" and asks you to export it from Fusion as .f3z (File >
Export > Fusion Archive), which carries the linked components. The JSON error has `kind`
`assembly` and stage `input`.

## Mesh bodies

A Base Mesh Feature is kept at its position in the editable timeline when cadmpeg resolves
its tessellation IDs to decoded mesh bodies. Later independent features can continue replaying.
Operations that use the mesh as an operand are not supported yet and stop replay with a named
reason. Unresolved or unavailable mesh geometry also keeps the existing fallback. Mesh history
uses the same placed vertices, welding, colors, and version-dependent shading normals as the
mesh output described below; mesh imports are supported throughout the SolidCraft target window.

A Fusion mesh body (an imported STL, OBJ, or 3MF, or a scan) is kept as a SolidCraft mesh
body. Dutchman writes the triangles cadmpeg decodes as one Mesh feature, in millimeters with the
design's placement already applied, in a component of its own that is stood up like the solids
(Fusion designs are Y-up), and the report says
"mesh kept as a mesh body (N triangles)". Equal vertices are welded so a closed mesh stays
closed, degenerate triangles are dropped, and a mesh body's name and color carry over. Shading
normals the source stores per corner are kept for SolidCraft 0.45 and newer (older targets get the mesh without them). SolidCraft's file has
no hidden state for a mesh body, so one hidden in Fusion is shown and the report says so.
A design that has only mesh bodies converts to a design of those meshes; there is no history to
replay, so the check reads "not applicable". A design with both solids and meshes converts its solids
as before and adds the meshes after they are checked, so the meshes never affect the history check.
Meshes decoded in the assembly document are also kept, using the document coordinates
supplied by the reader; occurrence placements are not applied again. Meshes available only
in separately read part files are not written yet. FreeCAD and SolidWorks output cannot keep a mesh
body: for a design of meshes alone they still say "it has mesh bodies (N), which Dutchman
doesn't convert yet, and no solid bodies could be read" and ask you to convert the meshes to
solids in Fusion, then save a new copy. The count comes from typed mesh selections and from
decoded meshes, also those of a design without a mesh-import feature, such as a mesh-workspace
design; a mesh counts once.
An undecoded mesh container or an unresolved source alone cannot supply a count, so the existing read
error remains. Designs with both B-rep and mesh bodies report reader losses for meshes it could not
decode.

Cadmpeg projects decoded mesh containers as CADIR tessellations in model millimeters,
with placement applied, and links them from mesh-import features. When a container cannot
be decoded, a mesh-import feature may instead retain native body members with the loss
`f3d/feature.mesh-import-tessellations-unresolved`. Those references carry no triangles.
Dutchman does not reconstruct mesh geometry from native records.

When cadmpeg reports `f3d/design.mesh-only-untransferred` for a Fusion design with no decoded
B-rep bodies or placed components (its only bodies are meshes, and none of them could be
read), Dutchman says "it holds only mesh bodies, which Dutchman doesn't convert yet, and none
of them could be read" with the same advice, at `error.stage: "decode"`. That loss carries no
mesh count, so the message names none.

## Parts and history

Body moves require SolidCraft 0.45 or newer. This requirement applies only to designs
with a body move; it does not trigger a general history-loss notice for older targets.
Dutchman keeps resolved translations
and axis-angle rotations, including explicit pivots, when every selected body has
a proven earlier name; in a design state that holds several bodies, a moved body is the
one earlier named body whose creating feature affected exactly its history slot. CADIR supplies millimeters and radians; the writer never
infers a transform from final geometry. Unresolved body selections, unresolved
point-to-point motion, several copies, and copies of several bodies in one move remain
blockers; a move that copies one body keeps the original and names the copy. Bodies
available only as final geometry also require a captured pre-move body. Older
targets keep the original final geometry with a named version refusal.

A face extrusion on an imported base needs a matching source result as well as a
proved input face. Matching a boundary and its outward side cannot establish that
the historical base and the final body use the same frame. The writer checks a
single-body result at the final body-building feature, including surface distance;
a missing or differing result refuses the extrusion and retains the imported final
shape. Intermediate face extrusions on imported bases are not supported yet when
that result cannot be proved.

A component that cadmpeg names no bodies for does not stop the design from being written as
components, as long as cadmpeg attributes bodies to at least one component. It stays as a
named, empty component, any bodies of it sit with the design's own bodies at their stored
position, and a Degraded `components` note names it. When no component has attributed
bodies, the design still converts as stored.

As-built joints build no geometry and do not stop the part's feature history. Typed
assembly-joint timeline rows also need no part feature, and neither do rows that copy a
component or move it into another component (Copy/Paste and Cut/Paste of components): the
placed occurrences carry them. Unresolved connector context and
assumed motion bindings are reported separately.

Bodies a Combine used up as a tool, or that a Remove step took out of the design, are left out when cadmpeg marks them hidden and no component owns them; an Info `bodies` note gives the count. A body an active Remove deletes is left out too, even when cadmpeg lists it as shown, as long as cadmpeg resolves which body the Remove names; an Info note on the Remove gives the count. Bodies you hid yourself stay available and are written marked hidden: SolidCraft 0.42 and newer open them hidden, while older releases show a part with both shown and hidden bodies whole. An Info note gives the count. A hidden body the editable history rebuilds has no STEP of its own to carry that mark, so it is listed in the design's hidden bodies instead, at every placement of its part, and opens hidden too.

Leaving these bodies out works from a plan of what to remove; the model is copied only after that plan is made, so a large design does not hold its full description and the copy in memory at the same time.

Fusion's own STEP export leaves hidden bodies out, so a STEP you export from Fusion can have fewer bodies than the design Dutchman writes, and a design whose bodies are all hidden exports as an empty STEP. When the counts differ, check the extra bodies in SolidCraft's browser: if they're hidden there, they're the bodies you hid in Fusion, not extra geometry.

| What the codec gives | What Dutchman does |
|---|---|
| The design's B-rep, with body transforms applied. | Converts it: restated as STEP, written as SolidCraft's import. |
| A design saved while Fusion was offline, which records no cloud lineage. | Reads it like any other design. |
| A Base Feature that holds a stored solid (no recipe), typed as a base body. | Writes it as a SolidCraft Import at its place in the timeline; later features keep their history. When cadmpeg keeps the Base Feature's own body (a history body, as it stood when the Base Feature ended, kept when a later feature changes it), that body is imported and the later features rebuild on it; the replay right after it is compared with the bodies the source stores there. Otherwise cadmpeg gives a base body only as the design ends: later joins and cuts on it re-apply without changing the shape, so they are kept but counted as re-applied, not rebuilt; a Base Feature whose body any other later feature changes (a Move, a blend, a deleted face) is refused, naming that feature. We require a unique stored body linked to the Base Feature for this replay; several candidate history bodies are not supported yet. When it is unavailable, the refusal explains that we need the body from the end of the Base Feature. A Base Feature proven to hold no bodies is not needed. |
| A Copy/Paste Bodies that pastes copies into another component (`insert_bodies`). | Writes the copies as a SolidCraft Import at the paste's place in the timeline, using their final bodies. Later joins and cuts re-apply without changing the shape and are counted as re-applied; other later changes are refused, naming the feature. |
| A thin extrude with a decoded typed wall definition. | On SolidCraft 0.44 and newer, writes a thin-wall Extrude with its symmetric, one-sided, or two-sided wall thickness. Supported spans, starts, and joins come from that typed record. Unsupported options and unresolved selections still stop the history with a named reason; older targets keep the final geometry. |
| A thin extrude whose wall thickness is still undecoded (its loss `f3d/feature.extrude-wall-thickness-native` names the extrude). | Stops the history at that extrude with "its wall thickness is not decoded yet, so this thin extrude is not supported yet", keeping the final geometry. |
| A Canvas: a reference image placed in the design. | Written as a SolidCraft canvas (not a timeline feature: the document's `canvases` list, with the image kept once in the container as a PNG or JPEG) on the canvas's plane, with the source's center, width, opacity and visibility; counted as not needed, and it never stops the history. Only what the source states exactly is carried: an image that is neither PNG nor JPEG, a mirrored canvas, one with no stated opacity, one whose frame stretches the image away from its proportions, and every canvas of an assembly are left out and named in the report (`images/not-carried`, with the total "the design has N images which were not carried over"). Each canvas is first opened on its own in a bare design by the SolidCraft CLI, when one is found; a canvas SolidCraft cannot open is left out and named, and the canvases that stay are covered by the final opening check. The first SolidCraft release with canvases could not be established (no version gate or release note in the repository or in the installed 0.68 names it), so they are written for every target and checked on 0.68 only. |
| A native `Canvas` record retained by an older decoder, or a Decal (an image mapped onto faces). | Neither builds geometry, so neither stops the history; both are left out of the document and named in the report with their reason. SolidCraft has a decal on a flat face, but which way up a Fusion decal's image lies on its face is not established yet, and some decals have no readable placement. |
| The `Previews` picture and `Images.BlobParts` of the container. | Not read as images of the design: the preview is a 256 by 256 picture, while SolidCraft's own picture (`cache/thumbnail.png`) must be the 512 by 384 render of this exact document, so the writer renders that instead. |
| Stored geometry from any format (`stored_geometry`) with output bodies, solids, and sheets. | The same Import, holding exactly the bodies it outputs. |
| A mesh body whose container cadmpeg cannot decode. | Leaves it out and reports it as an undecoded mesh body. |
| Parameters, planar sketches with typed and native constraints. | Mapped, including point-on-curve coincidences, point-to-line distances, resolved finite-endpoint distances, and parallel-line spacing. Dimensions keep their parameter expressions, so user parameters drive the editable geometry. Native constraints without neutral operands are reported as not carried. |
| Spatial (3D) sketches. | Mapped as SolidCraft 3D sketches at their solved positions (lines, arcs, circles, splines, points). On targets 0.44 and newer, neutral point joins, point distances, line lengths (including repeated lengths), principal-axis directions, and line-to-line and line-to-arc endpoint tangencies carry across; dimensions keep their parameters. On 0.74 and newer, so do midpoints, radii, and diameters of curves the sketch already solves that way. Meeting endpoints alone do not create relations. Sweep paths and rails follow their selected curves. A relation with no counterpart in the target, a native one, or one whose source options are not read is left out of the sketch and reported with its kind and count; links to model edges are not carried. The sketch itself is kept at its solved geometry, which is exact without the dropped relation. |
| A sketch whose plane or 3D curves cadmpeg does not state (a sketch on a non-planar face can read this way). | Left out with the Degraded loss `history/sketch-unresolved`; it no longer stops the history. A later extrude, sweep, or other feature that names the sketch's planar or 3D curves directly still maps with them, and on SolidCraft 0.44 and newer a 3D sketch it names is written just before it. When reference sketches are kept, 3D sketches nothing uses are kept as reference geometry on 0.44 and newer. An unresolved planar attachment no longer blocks independently resolved features; its spatial curves are retained even when the source also has a planar record without a usable plane. Older targets keep the original geometry for a feature that needs a 3D sketch, with its reason. |
| Cosmetic thread annotations with diameter, pitch, extent, and a resolved cylindrical face. | Writes a cosmetic ISO metric thread, including a blind length or the whole face. The designation supplies the nominal size (a Unified numbered size such as 2-56 UNC or #10-32 UNF is read by its gauge diameter, 0.060 + 0.013 x N inches); secondary diameter and pitch may agree at their stated decimal precision. An absent designation is derived exactly from diameter and pitch. Contradictions name both sizes; UNC/UNF cosmetic Thread output (written only on a SolidCraft release with Unified thread support, none yet), modeled threads, and unresolved faces remain reported losses. A thread whose stored face is slightly smaller than the nominal-size sketch circle or revolved profile line that made it (the thread class's diameter, such as Ø9.85 for M10) is rebuilt as an offset-face feature that sets the cylinder to the stored size, then the cosmetic thread: a SolidCraft cosmetic thread cannot change the size itself. Unspecified construction keeps the annotation with a Degraded note. Historical face IDs without input surface geometry remain reported losses. |
| Body Mirror and Remove steps. | A Mirror of bodies maps when its bodies are named by earlier features, are a body the final model leaves out that cadmpeg names by the extrude that made it, or are the only body in the Mirror's own input; it joins its copy to the body when Fusion did. A Remove of such bodies maps as a SolidCraft Remove on SolidCraft 0.40 and newer. |
| Typed extrudes, revolves, fillets, chamfers, and more, with selections often native. | Extrudes, revolves, lofts, sweeps, spheres, tori, coils, and whole cylinders map and whole cones on SolidCraft 0.24.1 and newer (see ARCHITECTURE.md for the cases); boxes map when their frame lies along the model axes; simple, counterbore, and countersink holes drilled at a sketch's points map, on a face of the extrusion or box made just before them; constant-radius fillets and equal-setback chamfers map from proven feature input edge geometry, including on full circles such as a boss's top edge or a hole's rim, and 45-degree distance-and-angle chamfers along a round's arc, the edges beside it, or only those edges, when SolidCraft's replay shows their faces, and those of the edges its tangent chain carries the chamfer on to, meeting square, and unequal chamfers on straight edges and full circles with the face their distance runs along proven on the source's final body, matched on SolidCraft's own replay of the history before them; an edge that a later group of the same size repeats (for example through a selected face) is blended once; groups of the same size whose edges run on smoothly into each other (an edge, then a round's arc beside it) become one blend, since SolidCraft's first blend would otherwise take the next group's edges along; selections on several bodies become one independent blend per body, with one mapped source outcome (a fillet with a tangency weight of exactly 1 maps as a circular fillet, with an Info note; any other weight is refused, curvature-continuous (G2) fillets map on SolidCraft 0.54.1 and newer only along straight edges between planar faces with planar end faces, when replay verification passes; older targets and unproven or unsupported geometry stop the history there; a fillet or chamfer set with its tangent chain off blends only its listed edges; a chord-length fillet maps as SolidCraft's chord fillet, with the same width between its contact lines; a fillet or chamfer that states non-default or unknown corner options, vertex setbacks, overflow options, or a second size value beside its radius or distance is refused by name rather than mapped with the wrong shape); a fillet with an edge cadmpeg picked as the likeliest of several possible edges (its loss `history.fillet-edge-ambiguous`) stops the history there with the Degraded loss `history/fillet-edge-ambiguous`, since a mirror-image edge would round to the same size and can pass the final check; other blends and holes placed on unresolved faces wait on input geometry (see guide.md). |

Typed fillets accept an explicit rolling-ball corner style or no corner style. Setback
fillet corners and other native corner styles are not supported yet and receive named refusals.
Typed chamfers accept Fusion's default corner (`f3d:chamfer`); mitered and blended chamfer
corners are not supported yet and receive named refusals.

Fusion fillet and chamfer option defaults audited at cadmpeg
`ca79146b3a0394d3db1ff1950dc46290d88b9d21`:

| Blend | Exact option key | Accepted default | Other decoded values |
| --- | --- | --- | --- |
| Fillet | `rolling_ball_corner` | boolean `true` (rolling-ball corner) | `false` |
| Chamfer | `corner_type` | string `"chamfer"` | `"miter"`, `"blend"` |

These exact defaults in `native_options` or `source_settings` preserve the ordinary
blend mapping. Non-default values and unfamiliar keys containing setback, corner,
overflow, roll, miter, vertex, or keep stop the history with the key named.
The pinned decoder actually retains these two settings in the JSON strings
`source_properties["fillet:sets"]` and `source_properties["chamfer:sets"]`, rather
than emitting either option arena. It names no additional option keys containing
those words (including no keep-edge flag); no default is assumed for such keys.
Group fields and radius/distance laws retain their separate checks.


Fusion stores consumed Combine tools (with keep-tools off) and bodies removed by the
timeline alongside its live bodies. For `.f3d`, designs inside `.f3z`, and component parts,
Dutchman leaves out bodies cadmpeg marks hidden only when no CADIR product definition lists
them in its `bodies`. Their exclusive geometry is left out too, with one Info note giving
the count and reason. History remains available; a reference that can no longer map is
reported as a history blocker.

User-hidden bodies that still belong to a component are kept, with an Info note. Hidden
occurrences remain hidden; the current writer shows a part with both shown and hidden bodies
whole, so its hidden members can appear visible in SolidCraft.

Extrudes starting or ending at resolved planar faces bounded by circles or mixed
lines and arcs map on SolidCraft 0.52 or newer. Resolved analytic curved end faces
also map; curved starts, unresolved trims and planar faces with holes retain named
blockers. A recovered circular starting face reports `history/extent-face-inferred`;
review that inferred face in SolidCraft. Replay still compares the result with the
source checkpoint. Older targets preserve the original geometry with a named
version reason.

Through-all holes omit the drill-point angle because no bottom forms, for every entry form and
every target down to SolidCraft 0.18.2. This preserves the geometry without a loss note. Blind
and to-face counterbores, countersinks, and chamfered entries retain their point on SolidCraft
0.22.1 and newer; older targets retain the existing refusal and original geometry.

Holes ending at a proven earlier planar extrusion or box cap retain their drill point,
including countersunk entries. Fusion measures Extents To to the cylindrical shoulder;
the conical point extends beyond the selected face. Dutchman resolves that distance
along the drilling direction and keeps the countersink at the entry. Unresolved,
offset, tilted, or unproven terminating faces retain a specific history blocker.
A terminating face with arcs, circles, or inner loops in its outline is mapped when SolidCraft's
replay before the hole contains exactly that face.
Later features rebuild when the hole maps. A refused hole still stops body-building
history; independently resolved reference sketches remain available.

Closed-edge blends need an exact historical curve carrier in addition to their
sample positions and adjacent face identities. When that carrier is missing, the
conversion reports `its closed input edge has no resolved historical curve carrier, which is not supported yet`.
The samples alone cannot distinguish a circle from an ellipse or another closed
curve. The original final geometry and the editable prefix are retained.

Holes on planar historical entry faces can keep their editable history when the boundary
includes circular arcs or whole circles, including a rounded corner or an earlier through
hole. The source's own input-edge ends, midpoints, and tangents establish the circular
centers, radii, and common plane. SolidCraft must then rebuild exactly that bounded face
before the hole; matching the plane alone is insufficient. Placements must lie inside the
filled face, clear of its curved boundary and existing holes, and drill inward. An unsigned
axis takes its drilling side from the proven face. Non-planar faces other than the existing
whole-cylinder radial-hole case remain refused with a specific reason. Without replay,
conversion keeps the original geometry and reports why the hole history cannot map.
Previously mapped straight-cap holes keep their existing output.
This extension requires a target of SolidCraft 0.40.0 or newer; older targets retain the
original geometry with a named reason.

A straight-edged entry face that is no earlier extrusion cap, such as an extrusion's side
wall, or a cap with another feature in between, is proven the same way: SolidCraft must
rebuild exactly that face before the hole.

Sketch ends that miss each other by no more than 0.0001 mm, such as an arc's end computed
from its angles and the line that meets it, are written as one point, so the profile closes.

When every active feature using a sketch selects explicit whole-loop regions, unused lines
crossing selected whole circles are kept as construction geometry. This preserves
layout lines through hole centers without splitting the circular holes during replay. If
another active consumer needs the whole sketch or a different selection form, those lines
stay solid.

When a complete-loop extrusion needs a region that solid curves it does not use subdivide
(those lines, or a notch drawn from the loop's edge that another feature's region keeps
solid), it uses an editable profile copy of the sketch. The copy retains its points, curves,
constraints, and parameter expressions, with every unused curve that touches, enters or
crosses a selected loop as construction geometry. Trimmed selections
continue to use the shared sketch. Each selected boundary must still match exactly one
SolidCraft region; unavailable or ambiguous boundaries remain history blockers.

Resolved `to_plane` extrude ends map before any body-building feature when the terminating
plane is parallel to the sketch. The plane origin becomes a fixed SolidCraft To Object point;
a construction plane or body face need not exist there. After earlier geometry, a `to_plane`
end on a face's surface maps as a pick of that face; other plane ends (a construction plane
or point) map as a blind distance from the extrude's start to the plane, on SolidCraft 0.46
or newer, on either side of a two-sided extrude whose other side is blind. Older targets keep
the stored geometry and name the release. Tilted plane ends and native,
generated, or historical vertex selections are not supported yet. Symmetric To Object ends
remain unsupported. A two-sided extrude whose end against the sketch normal reaches a face or
plane, with a blind other side, runs against the normal to that end with the blind side as its
second distance. On SolidCraft 0.52 and newer targets, two-sided extrudes with two non-blind ends, or through all against the normal,
use two one-sided features from the same profile, keeping each side’s draft. New-body
extrudes join the second side to the first body; joins and cuts apply both sides.
The report counts one source feature. Intersections remain unsupported because successive
intersections cannot preserve the union of the two sweeps.

Planar historical face selections also search intervals between trim-loop crossings when
corner-triangle picks all land in holes. Each new point must lie in the material region,
clear of every loop and the error from sampling circular boundaries. This retains offsets
on perforated frames without selecting a hole. SolidCraft 0.43 supports normal offsets,
but has no face-translation or face-rotation feature; affine MoveFace motions stay refused.

An extrude whose profile is a face of the model as it was earlier in the timeline
(`historical_faces`, "extrude this face") is rebuilt from that face's boundary. CADIR carries
no surface for such a face, but it keeps the ends, midpoint, and tangent of every edge around a
selected face in the feature's own input topology. Dutchman reads those edges as straight lines,
circular arcs and full circles in one plane, chains them into closed loops (a loop inside a loop
is a hole) and writes a sketch of them on that plane, ahead of the extrude, taking every
profile. The extrude runs along the face's outward normal, which only the body knows: after
SolidCraft has replayed the history before the extrude, Dutchman finds the face among the
rebuilt faces (same plane, same area, every boundary edge on it and named for it; SolidCraft reports
a curved edge from its mesh, so an arc counts as found when the pieces it reports, a single chord
for a small rounded corner, span the arc's whole turn about its center) and mirrors the
sketch if it was written on the inner side; fillets and chamfers after a mirrored sketch are then
proven on a fresh replay that has the extrude on its outward side. A face it cannot find exactly once, an edge that is
not a line or circular arc, a boundary that does not close or is not flat, an input topology
without edge geometry for the face, a direction of its own, a start on an object, an end on a plane, and
an extrude that re-applies to a base body cadmpeg gives only as the design ends (where the
face's outward side is not the one it had) leave the extrude unmapped with the reason. Faces that share an edge are refused. Without a
SolidCraft CLI to replay the history, the extrude waits for one like a blend does.

### Draft history

A Fusion fixed-plane Draft keeps editable history when its drafted faces and its one neutral
face are faces of the draft's own input topology, and that topology states which side of the
neutral face is outside. SolidCraft drafts the same faces by the same angle about the neutral
plane. The faces narrow along the pull, which is the neutral face's outward normal, or its
reverse when the draft is flipped. cadmpeg's flag already accounts for a negative angle, so the
angle's size is written. This was checked against Fusion's own results for flipped, unflipped,
negative and slanted drafts. A neutral plane given as more than one face or as anything other
than a face of the input, and an angle of 0 or of 90 degrees or more, are refused with that
reason, and the original geometry is kept. A pattern or mirror that repeats a draft stops
the history there for now. Drafts need SolidCraft 0.46.1 or newer; older
targets keep the original geometry with a named version reason.

### Split Body history

Fusion Split Body keeps editable history when its tool is a resolved datum plane or
input faces whose boundaries prove they lie on one plane. The faces' plane extends through
the target body. Curved or noncoplanar tools, incomplete input selections, and final-body
face selections receive specific refusal reasons; conversion keeps the original geometry.
A body kept only earlier in the timeline is imported from the source's history body before
the Split. When a Base Feature already imported that same body, or the history already names the
body that earlier state belongs to, the Split reuses it. The body check after a Split compares the
source's bodies with the result of the Split itself, not with the import placed ahead of it.
Each piece keeps its name by which side of the plane its vertices lie on. A piece whose body
has a placement of its own is placed by it first, so a piece of a moved body is named too.
The new Split history body imports and input-face tools need SolidCraft 0.40 or newer.
Existing Base Feature imports retain their version support.
Older targets keep the original geometry with a named version reason; existing datum-plane splits remain available. Targeting an installed 0.25–0.39 release also shows the usual older-version notice.

The mapper uses only cadmpeg's resolved plane, input face boundaries, and nested
`history_bodies` (`produced_by` / `consumed_by`). It does not infer a splitting plane
from final result bodies when the tool is native. Component slices carry history bodies
with their producing or consuming feature, without mixing their topology into final geometry.
They carry the stored states of their own timeline (`design.evaluations`) the same way, though
no other row points at them, so a component's features can still pick a face, edge, or body of an
earlier step. Each state is restated over the bodies the component's steps change, read, or end
with; the other components' geometry stays out of it.
The current Fusion reader pin emits produced snapshots but does not populate `consumed_by`.
A native target without a consumed body association remains a reported loss; consumed-body
preservation and mapping are covered by synthetic tests against the current neutral model API.


## Appearances

Body and face appearance bindings follow the component definition's own BREP ids into its
written geometry, including imported and stored solids. Every placement inherits that
geometry's looks. Complete xref and instance identities are kept distinct through the shared
component index. Saved wire edges beside a solid do not consume its imported body name or
discard its appearance. When STEP omits an unwritable sibling body, Dutchman checks each
body separately, for groups of up to 32 bodies, before keeping the remaining body names
and colors. These solids keep their existing STEP import names, including numbered
siblings; matching their colors does not rename them or change other components' names.
A body binding supplies
the body color, and face bindings override it per face.
When a body has no body binding and all its faces have the same resolved appearance,
Dutchman writes one body color, which SolidCraft shows in its body appearance controls.
Mixed appearances remain face looks, selected by interior points in the component's
coordinates. Resolved analytic and NURBS faces use bounded trim-curve sampling in surface
coordinates, with spatial edge evaluation when parameter-space curves are unavailable.
Planes, cylinders, and cones also have analytic picks when a trim chart is unavailable.
A projected trim must stay within
0.002 mm of its support, and its pick must clear the sampled boundary by eight times that
deviation. Cylindrical and conical trim charts account for periodic seams and holes;
narrow torus bands also check their trim orientation and retry across the minor-angle seam.
Sampling preserves exact knot endpoints. Spherical corners bounded by three minor
great-circle arcs use an oriented interior pick across the pole. Disconnected charts and
carriers that cannot be evaluated retain a Dropped note.
Resolved trim charts take precedence over vertex-only picks, so a cylindrical face keeps
its own long arc and a planar appearance cannot pick through a hole in its outer boundary.
Imported body names are made unique across the design so an unpainted namesake in another
component cannot receive a painted body's appearance.
When a partial or unverified editable history is hidden beside the final shape, the
visible final-shape Import receives its own names and colors. Names remain distinct
from those of the editable copy.
When a partial history is kept hidden, appearance losses refer to the visible final
shape rather than to final bodies absent from that partial copy.
A hidden editable-history copy builds no body of its own: its body-building features are
written suppressed and only its sketches stay live. The visible final-shape Import is the
part, so a STEP export, a render, a body count, or a mass measure of the design sees each
part once. To edit the history, unsuppress its features in the timeline and suppress or
hide the final-shape Import while you work. The conversion check in
`scripts/written-design-compare.py` fails when any hidden editable-history copy holds a
body, and names the part it would duplicate.
The look keeps the resolved color, opacity, and appearance name; it does not infer a
physical material from a visual preset.

A binding whose target or appearance cannot be resolved is reported as Dropped under
`appearance`. An unplaced binding identifies its body or face target and distinguishes a
target absent from the decoded model from existing geometry that is not placed. Missing
decoded targets need a cadmpeg decoding fix; Dutchman does not guess another instance by
matching an id suffix. Bindings to consumed or removed Fusion geometry are reported
separately when that geometry is filtered out. Faces without a resolved interior point
cannot receive SolidCraft's point-selected face looks yet; their bindings are also reported
as Dropped. A decoded body without geometry that STEP can write retains a separate note;
its writable siblings can still receive their colors.
Uniformly painted curved bodies can still use a body color. Conflicting assignments to
one target are left out and reported. Textures and shader properties are not mapped by this
look mapping.

The pinned cadmpeg CADIR supports body and face appearance targets, but has no component or
occurrence appearance target kind. cadmpeg must project those assignments onto body/face
targets, or represent them through an IR extension, before Dutchman can map them. Source
assignments absent from CADIR cannot be reconstructed; remaining gray bodies may therefore
still need additional decoding in cadmpeg.

## Assembly memory

Reference sketches are mapped from the sketch, feature, and parameter data alone, built once per
conversion: on the Voron V1.8 that takes the peak from 11.0 GB to 8.7 GB, with the same output.

## Sketch text

Fusion sketch text maps to SolidCraft sketch text, and SolidCraft sets the letters. The words,
font, bold, baseline start, angle, height, and the horizontal (left, center, right) and vertical
(top, middle, bottom) alignment are kept. Width scaling, a medium weight, and top or bottom
anchoring (which can sit differently in SolidCraft's font box) are reported as degraded notes.
A text with no stored placement, such as one laid out along a curve, is left out of its sketch
with a degraded note, and the rest of the sketch maps.

## Sketches without a timeline row

Fusion keeps some sketches with no Sketch step in the timeline; cadmpeg then lists the sketch
alone. A feature whose profile uses such a sketch gets it written just before itself, so the
feature finds it; any other such sketch is kept for reference after the timeline, as before.

Some designs, such as Fusion Electronics board models, hold many such sketches. cadmpeg can
give their owners as a group at the start of the timeline; Dutchman then writes those sketches
first in the history, before every timeline feature. A group that holds anything other than
sketches is not projected yet, and the design keeps its final geometry with a named reason.

## Sketches on construction planes

A Fusion sketch starts at the model origin projected onto its plane. When the decoder gives a
sketch on a construction plane that plane's own anchor point as its origin, it is written at the
projected origin instead, so a cut sketched on it removes material where Fusion does. A sketch moved
in Fusion keeps its own origin.

## A design whose timeline did not decode

A design that carries no feature history converts as an import, and the report says "the design
carries no feature history". When the file does hold a timeline but cadmpeg could not decode it (for
example a sheet-metal settings record it could not read), the report says so instead: the feature
timeline is in the file, but cadmpeg could not decode it, followed by what it could not read.

## Trimmed and unresolved profile regions

Profile fragments with stated ends use those ends to trim their analytic carrier,
including across a closed curve's seam. Dutchman checks that both ends lie on the
carrier and preserves a stated traversal direction. Without ends, the sketch
arrangement must still prove the fragment numbering. Coincident ends remain
unsupported because they do not distinguish an empty span from a complete turn.

A through-all hole can use the proven cap of an earlier extrusion whose explicit profile
region takes its single sketch loop. The complete cap boundary must still match; a
face present only in the final shape does not prove an entry face for the hole.

One stored sketch loop does not prove a native profile selection when other solid
curves remain, including curves needed by a later trimmed cut. Dutchman requires
source-confirmed inference in that case; otherwise it preserves the final shape
and reference sketches instead of rebuilding extra regions. A later fillet may
therefore be reported behind the earlier unresolved profile.


Trimmed regions select a point strictly inside their stored boundary, for revolves and other
profile consumers. Parameter intervals and traversal directions distinguish regions that share
whole curves, including the two halves of a circle split by a diameter. Boundaries must close
unambiguously; a missing interior point blocks the feature with a named reason. Angular carriers
whose stored chart differs from the solved sketch still require consistent directed closure.

Narrow regions use a finer search only when the existing point search cannot select them.
It samples curves more closely, scans between boundary crossings in both directions, and
scales the preferred clearance to the room inside the region, capped at 0.001 mm. The point
must still pass the even-odd boundary test inside that region and outside its holes and
smaller selected regions, with clearance greater than the sampled curves' sagitta and
measured endpoint gaps, plus displacement from merging defining sketch points. Regions
narrower than that combined bound are refused. Successful existing point selections keep
their exact coordinates.
Legacy angular readings that agree only within the existing 0.001 mm tolerance retain
that uncertainty in the clearance proof; narrow regions cannot settle an ambiguous chart.

When a native profile selection cannot resolve to a region, Dutchman tries its selected neutral
curve identities, when available, and then its carrier sketch. Each candidate runs the normal
feature mapping and is kept only when the existing source body comparison confirms its replay.
At the last body-building feature, the complete rebuilt shape must match the original. Earlier
features need usable stored source bodies at that same state. Unknown or failed checks block the
feature. Every accepted inference adds `history/profile-region-inferred`; the original geometry
remains available as before.

When neither candidate is confirmed, measured inference takes over. The regions of the carrier
sketch come from its loops, each loop with the loops directly inside it as holes (a ring and the
disc inside it are two regions); a selection of one native pick tries each region, a selection of
two tries each pair (under even-odd nesting a union is the loops in an odd number of them). When
other curves divide those loops (a line across a circle, a loop cadmpeg does not list), the
regions SolidCraft finds in the written sketch (`sketch.inspect`) have no proven selectors yet.
Their area centroids may lie outside their own regions; an annulus and its inner disc can share
one. Dutchman refuses this fallback rather than omit a candidate and claim a unique match.
Source-loop candidates retain their explicit boundaries, and deduplication uses those loop
identities. When the loops bound one region and a native pick is read as that region, the extrude
gets its own copy of the sketch with the curves crossing the loops made construction, so
SolidCraft finds that one region, while the shared sketch keeps them for other features.
A profile that picks the same region twice is written with that region once. SolidCraft takes at
most 128 regions in one profile, and a region with more holes than that is refused too: such a
feature stops with a reason naming the limit instead of writing a design SolidCraft can't open.
At most 24 candidates and one 120 s budget per feature, covering region discovery,
including `sketch.inspect`, mapping, source, replay, and surface evaluations; late results are
refused.
Each candidate is mapped normally and replayed in
SolidCraft against the original final shape: body count, box, volume, and area within the check's
tolerances, both face counts, and the largest distance between the two surfaces from
`inspect.compare` with the source loaded beside the replay, within the box allowance of 0.01 mm
or 2e-4 of the body's diagonal. New measured regions are tried only at the last body-building
feature; stored body centers alone cannot prove an earlier region's shape. Exactly one match is kept, with
`history/profile-region-measured`. Of several, the one alone with the source solid's face count is
kept; otherwise it is a tie and the feature stays blocked, as it does when none matches or any
candidate cannot be measured. New final-shape inferences require a one-body part and a successful
surface comparison with both face counts. Every source and replayed body must also have
finite volume, area, complete bounds, and derived placement; unavailable comparisons or missing
measurements keep the refusal. The earlier two-reading comparison stays permissive. A final shape that later differs from the source cuts the timeline
before the first measured feature, so it never keeps fewer features than without measuring.

The same applies to the last fillet or chamfer of a history when its input edges cannot be proven
on the rebuilt body (a midpoint off every edge, or an edge with other ends or length). For each
source edge the candidates are the up to three nearest rebuilt edges of its kind (straight or
curved) within 2 mm of its midpoint; every combination using distinct edges, up to 24, is written
and the complete replay compared with the original final shape. Blends before the last stay
refused: the bodies the source stores after them barely move with a fillet, so they cannot tell
candidate edges apart.

## Coordinate orientation

Fusion 360 models in a right-handed coordinate system that defaults to Y-up in older versions
(Autodesk made Z-up default for new installations around 2019). SolidCraft uses Z-up.

By default (automatic), Dutchman stands a design up when its source states that it is Y-up,
and keeps the source coordinates when it is Z-up or when nothing states the up axis. It never
guesses. The Fusion exporter writes each design's `up_axis` (`"y"` or `"z"`, or `null` with
an `up_axis_error`) in the export folder's `manifest.json`; an export without the field, or a
design outside an export folder, has an unknown up axis. Standing up rotates the model +90°
about +X (mapping source +Y to SolidCraft +Z and +Z to -Y), for imported geometry, assemblies
and rebuilt history.

`--stand-up` always rotates, and `--keep-axes` (or `--no-stand-up`) never does, whatever the
source says. In an assembly every design shares one frame: the root design's up axis applies,
and the report names any inserted design that states another.

The report's `up_axis` object gives `found` (`y`, `z`, or `unknown`), `origin`
(`export_manifest`, `file`, or `none`), `reason` when unknown, `mode`, `applied` (`stood_up` or
`kept_axes`) and a `summary` such as "Stood up: the export says this design is Y-up" or
"Kept the file's axes: up axis unknown (...)". The same sentence is an information line under
the subject `orientation`.

## Assembly placements

**Part positions** defaults to **Smart**. For each occurrence, Smart prefers a displayed
pose bound to it by the decoder's `native.f3d.display_poses` arena. Only rows with
`binding.state: "bound"` select a pose; ambiguous and unbound rows are skipped. These
root-design world matrices are already in millimeters and bypass the current-pose guards.
Missing holder worlds are derived bottom-up as child displayed world × inverse of child
local placement, only when all available children agree within 0.001 mm and 1e-6 rotation
entries and reproduce each of them. A holder whose children conflict keeps its first
placement, even inside a holder that moves, and is reported. Admitted float32 scene rotations
are normalized before inversion; translations are unchanged.
Smart also checks every displayed holder (bound or derived): when a part below it that follows
its pose, or a part with a displayed pose that is known to lie outside, would leave the
first-placement assembly bounds grown by 10%, the holder, and everything inside it keep their
first placement. A local placement that matches the stored one within 0.001 mm and 1e-6
rotation entries is written unchanged, so components whose copies keep the same arrangement
stay shared.
An absent arena supplies no displayed poses; unbound scene matrices do not choose a
placement. Otherwise it accepts a native
current pose only when touching joints close (or there are none), the placed geometry fits
inside the assembly's first-placement bounds grown by 10%, and copies of the same inserted
design keep their relative placement. Other occurrences retain their first placement.

Bounds checks use conservative geometry envelopes. Unsupported or missing bounds keep the
first placement, as do unsupported touching joints and ambiguous pose carriers. Rejections
are deterministic. Joints then work from the selected placements as before.

The report names the parts whose position nothing confirms. A part whose placement could not be
read sits at its design's origin, and the sentence always shown on the result card says so,
naming the first few, with all of them in a warning below. A part with only a
stored pose and no joint, or with a later pose that was not used, is named in a note, because
those positions are usually right: when one looks misplaced, it's the place to look. The full list is
`part_positions.assumed` in the [JSON report](json.md).

An occurrence with no displayed pose uses its own stored transform. A component with neither
is left out, with what it holds, and the report says that the design states no placement for
it. **As first placed** reads no displayed poses, so it needs the stored transform.

**As Fusion last showed them** prefers the displayed-pose source, then uses current poses
where available without Smart's checks, and first placements otherwise. Until displayed
poses are bound by the decoder, this option relies on current poses, which can be stale.
**As first placed** ignores later poses throughout. Native current-pose matrices use centimeters and are
converted to millimeters. A pose in an inserted design is composed with that document's
insertion. Definition-local operation poses are not used as world poses. First placements retain
the decoder's existing path and component-operation placements; native current-pose records
remain a separate selectable source.

Select with CLI `--part-positions smart|last-shown|first-placed`, desktop **Advanced →
Part positions**, or MCP `part_positions`. The desktop remembers the choice. To restore
the old placement choice, use `--part-positions first-placed`; `--stored-placements` remains
an alias. Reports include an Info summary of the rule counts, `choices.part_positions`,
and `part_positions` counts and fallback reasons. Counts describe source occurrences,
including assembly holders, rather than additional history representations in the output.

## Components

At this pin, each product definition lists its children once. Dutchman expands
those children for every insertion and applies nested placement, visibility and
suppression overrides along that insertion path. File definitions that also stand
for a root component retain the document container in the written component tree.

Exact placement compatibility remains blocked for archives whose joint operands
lose an insertion path during cadmpeg's shared-occurrence rewrite. The product
placements survive, but the joint can no longer select one copy. This is an
upstream limitation, not a reason to substitute a guessed placement; see
[the product API notes](cadir-v11.md#definition-owned-product-structure).

Assemblies with multiple top-level designs group each design's features into a uniquely
named timeline folder, including the root design's own features when present, while keeping
feature order and leaving joints outside folders; a single part or one top-level design
gets no folders.
Features of one design separated by another design's features use numbered folders to
preserve timeline order.

A Fusion design can define components and place them, several times over (a copy and paste
of a component places it twice). cadmpeg gives each placement as a local occurrence with its
transform, and each component as a product definition.

- **When a component lists its bodies,** Dutchman writes the design as SolidCraft components:
  one per component, holding only that component's bodies as an import, one occurrence per
  placement, and the design's own loose bodies as one more component at the origin. This works
  for any format whose CADIR says which bodies a component owns.
- **Each component keeps its own history:** all features and parameters cadmpeg identifies as
  belonging to its definition, including features with no output-body links, plus the features
  that make its bodies and the sketches it owns with their building features. Referenced
  features come along, but timeline predecessors alone do not. A feature explicitly owned by
  another component stays out; without ownership, the existing body and sketch links still
  select history. A sketch another component builds that a feature of this one uses (designed
  in the context of the assembly) is the exception: when each of the two components has a single
  instance, its sketch feature comes in as this component's, with the sketch's plane moved into
  this component's coordinates. A component placed more than once also takes the sketch when
  exactly one of its instances puts the selected profile on the part. If none or several do,
  the history stops at the feature that uses it.
  Root-owned history goes to the design's loose-body component when it exists.
  Each sketch is written under the part that owns it, once per part however often it is
  placed, and a sketch owned by a component that holds no bodies goes under that component;
  only sketches with no owner, or whose owner component is not written, stay in the assembly
  root (counted in the report).
  A sketch the part's history builds nothing on, or that the source hides, starts hidden.
  The component's history is then mapped and checked like a single part's; when it does not
  map, the component keeps its bodies as an import and the report names its first blocker.
- **When it does not,** the design converts as stored and the report says so (Degraded,
  `components`): the geometry is written once, so a placement whose geometry the file does
  not store separately is not shown.
- **Instances that hold different layouts** are written as one definition per layout. When
  two instances of a component hold different components, or the same ones at different local
  placements (compared deepest first, within 1e-7 of each cell, so a difference anywhere below
  makes every component above it differ), the component becomes `<component>` for the first
  layout met and `<component> (2)`, `<component> (3)` for the others, in order of first
  appearance; every instance sits at its resolved pose, and instances with the same layout
  share one definition. The report notes how many components were written as how many
  definitions. A component's own bodies are the same in every layout, but each definition
  carries its own copy of them (the geometry and its STEP data are written once per
  definition). Mirrored placements combine with this: a mirrored instance of a layout uses
  that layout's `(mirrored)` copy.
- **Mirrored placements** use a shared component named `<component> (mirrored)` with
  reflected geometry and outward-facing solids. Ordinary copies retain the original
  component and its history. Nested reflections compose, including pairs that cancel.
  Mirrored definitions keep imported geometry only; the report notes any history left out.
  Joints touching a mirrored component are left out with a note and the placed pose retained.
  Tiny numeric drift in placements is corrected. Non-finite, scaled, or sheared placements
  beyond tolerance are left out with a Dropped note naming the occurrence index and kind.
- **Components inside components** become sub-assemblies: a component that holds others
  becomes a SolidCraft component with them beneath it, placed by occurrences inside it, and its
  own bodies as one more component at its origin. cadmpeg places the components a design's root
  component contains inside one occurrence of that root component, so such a design converts
  as the root component with its components beneath it. A component placed several times that
  holds different components in different instances is written once per layout (above); when
  a placement is inside an occurrence the design does not place, the design converts as stored
  and the report says why.
- **Hidden components and bodies** stay hidden: a placement whose occurrence the design hides,
  or whose part holds only bodies the design hides (a design's own body hidden beside its
  components, say), is written as a SolidCraft occurrence hidden in every placement of what
  holds it. Its geometry is still converted and can be shown again in SolidCraft. In a part with
  shown and hidden bodies, the hidden ones are written marked hidden: SolidCraft 0.42 and newer
  open them hidden, older releases show the part whole.
- **Suppressed components** (an occurrence the source itself marks suppressed, as in Inventor
  and Solid Edge assemblies) are placed hidden at their position, the same way; they stay in
  the design and its part list, and an Info `suppressed components` note names them. A
  component a Fusion insertion does not hold (the suppression Fusion uses to select a stored
  layout) is left out as before.
- **Joints** between components become SolidCraft joints: fixed ones rigid (their offset kept),
  revolute ones turning about the connector's z axis with their limits, slider ones along it.
  A joint that is suppressed in the file is written suppressed. It moves no part, and no
  part is grounded because of it.
  A joint's rest position isn't carried over. A joint whose limits can't be read is written
  without them. The report says both. A joint whose position an expression sets is written
  without the expression, so it can move.
  Each connector frame is in its own part. Offsets apply to the second connector:
  `C0 = C1 * T(offset) * Rz(angle) * F`, where `C0` and `C1` are the stored connector
  world frames. `F` is a half turn about x for `opposed` frame sense (also the default),
  or identity for `aligned`. Fixed offsets translate in the second connector's axes before
  turning about its z axis; a revolute's angular offset turns that same connector.
  Dutchman folds these offsets into SolidCraft's second snap, so placement and the written
  joint use the same relation. Slider translation offsets also apply to the second snap;
  their distance is expressed along the first snap's z, with its sign reversed for aligned
  frames. With no offsets, opposed frames meet face to face: the same origin and opposite
  z axes; aligned frames meet with their axes pointing the same way. When cadmpeg states neither,
  Dutchman takes the frames as opposed, and a note names each such joint that placed a part.
  Fusion can store a joined
  part where it was before its joints were solved, so Dutchman places joined parts where their
  joints put them: from the design's own root, each joint places the part at its other end; a
  joint neither of whose parts is placed yet normally moves its first part to its second,
  as Fusion moves the first part picked for a joint. When starting a group of joints that
  reaches nothing placed, a non-identity stored world pose takes precedence over an identity
  pose on the other side; otherwise the outermost occurrence stays put. Joints that already
  close at the stored poses hold their parts in their common component before any open joint
  moves a part. That component can still travel with an outer joint.
  A joint to a part inside an identity-placed component carries the component when child
  poses describe its relative layout, or all its children belong to the joined group, and
  the joints reaching into it agree on its place. An unrelated internal joint is insufficient. If that outer component is only an organizer,
  Dutchman tries the deepest smaller holder whose children are connected, then the named part.
  A body's identity placement at a holder's origin can also identify the holder as the moving
  assembly, including a holder with a non-identity placement, provided every outside joint
  reaches it through that same body. A joint that names the holder itself prevents this
  promotion. Children independently reached by other joints stay with their own placements.
  Internal joints solve first, so the outer joint uses the inner part's
  solved connector position. A file pose, grounding joint, or earlier joint holds that component in
  place instead; a conflicting outer joint is suppressed. Of a joint between a component and a
  part inside it, as a rigid group holds its members to its first, the inner part moves and the
  component keeps its own placement; a component holding a part already placed by an outer
  joint is never moved to meet that part, as that would move the part too. A component a joint
  moves leaves the parts inside it that outer joints placed already where they are, and carries the
  parts the file poses inside it, whose poses are relative to it. Internal
  joints alone do not fix their holder in the assembly. A component the file stores at the pose it shows
  it in starts placed: its joints are checked there instead of moving it back to where it was
  inserted. Within an already posed component, an isolated leaf pose marker yields to a
  partner held by joints that already close; the design root alone does not override that
  child pose. Explicit holder poses and child poses already
  confirmed by a solved joint stay protected. A joint from the design root to a child with
  an explicit source pose checks that child's placement directly, including when its containing
  component has no pose of its own. This also preserves a child component named by
  a contained pose inside an inserted design when that design has no current pose of its own. An inserted design's own current
  pose holds the design; its children still use their own poses or joints. A contained pose is
  matched within that design instance and its stored owner chain, so an
  unrelated component or mirrored sibling does not inherit the pose. A part two joints would
  place differently is reported, and the joint that cannot hold it is written suppressed:
  SolidCraft solves the joints when it opens a design, and the part stays where the file places
  it. Earlier internal joints are checked again after outer joints place their holders,
  so an active joint cannot move those parts again on open. A joint to the design's root component holds its occurrence to the design. Fusion joint motion converts from Dutchman 0.1.5 on (before it, every Fusion joint was
  fixed). A revolute limit on one side only is left out, and the report says so. A component
  placed more than once is held once in the SolidCraft design, so a joint between two parts
  inside one copy of it is that component's own: it is written once, through the first copy, as
  SolidCraft solves joints between repeated parts in the first placement's frame, and every copy
  follows; so is a joint between a copy and a part inside that copy. A joint from a part inside
  one copy to something outside that copy cannot hold the part alone, so it holds the whole copy
  where the part is, and the report says so; when another joint already holds that copy itself
  to the same occurrence, as a rigid group holding both does, the part's joint is left out
  instead. A part inside a design inserted into a component, which Fusion names by its key
  alone, is found inside that component. A component empty in its source becomes an empty
  SolidCraft component, so the joints to it are kept. A joint to a part inside a component that
  isn't written, such as a linked design whose file is missing, holds the whole component where the
  part is, and the report says so. This needs the design to say where the part is; otherwise the
  joint is left out. A grounded part that isn't written, and a part named only by a key that
  nothing in the design has, still hold the component around them without a note. A joint is left out, and reported as
  Dropped (`joints`), when it is of another kind, joins a component to itself, to one in
  another design or to one this design does not place, joins a component placed more than once
  when the file does not say which copy (or joins such a component's origin), or grounds a part
  inside a component placed more than once (grounding it would ground every copy).
  These mapping notes identify a joint by its source browser name when present, or by
  its one-based number otherwise. Duplicate names include the number too:
  `joint "Latch pivot" (joint 2)`.

### Upstream gaps

1. **Component bodies.** cadmpeg says which bodies a component owns when the file binds the
   component to its entities (its naming space): the bodies whose body-map entries lie in the
   component's entity range. A component placed by an operation the file does not bind (as in
   some copy-and-paste designs) has no bodies, so that design converts as stored.
2. **Joint motion.** cadmpeg reads revolute and slider joints, and revolute limits; other
   motion types, slider limits, and one-sided limits stay fixed with its
   `assembly.joint-motion-undecoded` loss, which the report carries.
3. **Joints between referenced designs.** In an `.f3z`, a joint names each part by its design's
   Fusion document id and occurrence id, which cadmpeg does not yet tie to the occurrences it
   merges, and the merged occurrences do not say which bodies they hold; such a design converts
   as stored.

`.f3z` multi-document archives (a design with the designs it references) convert like `.f3d`:
cadmpeg merges the referenced designs into the root design with their placements, as
components. Links resolved inside the archive use their occurrence transforms, even when
the original link record does not repeat the pose; explicit unreadable-placement findings
still report the affected parts as unplaced.

While reading an `.f3z`, Dutchman shows the current stage and elapsed time with a five-second
still-working heartbeat. cadmpeg owns member discovery and composition; decode attempts
can repeat, so the progress display does not infer unique design counts or a determinate
reading bar for `.f3z`.
A single `.f3d` reports one design when its read succeeds.

Optional [diagnostic logs](troubleshooting.md#diagnostic-logs-for-unfinished-runs) record salted `.f3z`
member ids, sizes, actual decode starts/finishes/failures, and re-decode counts. Per-member
records appear when the decoder reports them; they do not establish a unique design total
for the progress bar. The pinned decoder's observer is installed on the decoding thread.

### Spatial sketch profiles on SolidCraft 0.44

An explicitly selected closed planar loop in a 3D sketch can supply an extrude, and so can a
loop picked piece by piece: picks that are parameter intervals of the sketch's curves are cut
exactly at their ends, copied into the planar profile sketch, and must be proven planar and
closed. Lines, circles, arcs, and NURBS with an exact planar representation are supported; a
part of a spline is not mapped yet.
Dutchman keeps the 3D sketch and writes a separate planar profile sketch in CADIR's
resolved profile frame. Its source body check must confirm the extrusion before it
is retained. Skew loops, curves with no exact planar representation and native selections without
neutral boundaries remain blockers. The profile copy retains its initial geometry;
line lengths and in-plane axis directions also carry into that copy. Other relations
do not drive subsequent edits to the profile copy. The copy has a total budget of
400,000 constraints, counting every repeated line occurrence across all rows.
Exceeding that budget refuses the profile with a constraint copy limit reason;
reduce repeated relations and convert again. The original shape is retained.

The pinned decoder does not expose neutral fixed, parallel, perpendicular, collinear
or equal spatial-line constraints, or spatial radius/angle dimensions. Those native
relations remain reported losses. One sketch carries at most 400,000 wire constraints;
additional relations are reported and their solved geometry is retained. An unresolved sketch binding cannot be replaced
by guessed geometry; the sketch is left out (`history/sketch-unresolved`) and later features use
only the curves they name. A nonplanar historical face boundary remains a separate face
selection blocker. Targets before 0.44 keep their existing output and refusals.

## A .f3d whose inserted designs are missing

A Fusion assembly saved as one `.f3d` can hold components inserted from other Fusion designs. The
`.f3d` keeps the placements but not those designs, so only its own parts convert. cadmpeg states
each such insertion's prototype as unresolved (`f3d/assembly.component-insert-container-assumed`,
`f3d/feature.component-insert-membership-assumed`). Dutchman reports one Dropped loss per missing
design (subject `inserted design <name>`) and one summary (subject `linked components`):

> N inserted components come from other Fusion designs that this .f3d doesn't contain; convert the
> whole export folder (or its zip) so the inserted designs come along, or export the assembly as a
> Fusion Archive (.f3z) from Fusion's File > Export.

The summary is also the `completeness.left_out` reason, the status line of the command line and the
app, the batch line, and the plugin's `missing_parts` reason; the JSON report counts the missing
components in `missing_linked_components`. A design whose own bodies make no assembly, with every
component inserted or linked, is still marked incomplete with the same sentence, on the card, in the
report, and in the batch summary. The design is never marked verified. When output is written,
`dutchman convert` returns exit code 3 even if missing links are the only omission; the
JSON fields, including `ok`, stay unchanged. Convert the
export folder (or its zip) as below, or in Fusion use File > Export > Fusion Archive (`.f3z`), which
carries the inserted designs inside it.

## Converting an export folder with inserted designs

A bulk export writes every design an assembly inserts as its own `.f3d` next to the assembly, and a
`manifest.json` that lists, per design, the designs it references (`references[]`: the design's `id`
and, in newer manifests, its `version` and the path of the design's newest exported file). Give Dutchman the export
folder (or its zip) and each top-level assembly converts whole:

```
dutchman convert "My export" --out converted
dutchman convert "My export.zip" --out converted
```

A single `.f3d` converts the same way when its folder (or a folder above it, up to eight levels)
holds the `manifest.json`: `dutchman "My export/Gauge Assembly v14.f3d"`.

- Dutchman reads only the manifest's JSON listing. It never reads a design file itself: every
  inserted design is read through the same decoder as any other `.f3d`, and placed where the
  assembly's insertion puts it, like the components the assembly holds itself. Designs inserted
  into inserted designs are placed in turn.
- Each insertion is matched to a listed design by what cadmpeg states about it. When the reader
  states the identity of the design an insertion places (its document id, and version when
  stated), that identity is matched to the reference's `id` (and `version`). Otherwise the
  insertion's name (`<design> v<version>:<instance>`) is matched to the listed design's name and
  version. A stated identity that fits no listed design, a name that fits none, or one that fits
  more than one, matches none, and that insertion is reported as missing (below), never guessed.
  Some files state an insertion only by a kind label or a role identifier and no design identity;
  those cannot be matched until the reader states which design each insertion places, and they
  stay missing, with a note saying how many designs the manifest lists for the assembly. A stated
  version that is not a number matches nothing.
- When a reference states a `version`, that exact version is placed, whatever its `path` (the
  newest export of the design) says: it is found by `id` and `version` among the entries that are
  `done` (their `.f3d`) or `moved` (the file under `Older versions/`). A version the export
  deleted (`removed`), or never held, is reported as missing; a newer version is never placed
  under the older one's name. A `path` must name a `.f3d`.
- A listed design is read once however often it is inserted, by any assembly at any level of the
  nesting. A reference whose file is not in the
  export, or a path that leaves the export folder, is left out and reported; so is a listed design
  that cannot be read, with its reason.
- In a folder or zip, a design that an assembly actually places (an insertion of the assembly is
  matched to it and it can be read) is placed inside that assembly and not converted again as a
  result of its own. A design the manifest lists for an assembly that no insertion matches, or
  that cannot be read, still converts as a result of its own, as do designs nothing references.
  When assemblies insert each other in a cycle, the first of them by path stays a result of its
  own and the plan says so. When the
  export also holds a rebuilt `.f3z` beside an assembly's `.f3d`, the `.f3z` is converted (it
  carries the inserted designs) and the `.f3d` is not converted a second time.
- Limits: a manifest over 128 MB or listing over 200,000 designs is refused (the manifest is read
  as a stream and keeps only the fields it needs); an assembly inserts at most 1,000 designs and
  reads at most 4,000 design files in all, at every level of nesting; designs nest at most 32
  deep, and the report says when a level below that is not read.

## Hidden parts with `--import-only`

`--import-only` (stored geometry only) keeps every part the design hides, hidden as in the
source, so it holds the same parts as the default preset. A hidden occurrence is still placed, its
component still holds its stored body as an Import, and the design's `visibility.hidden_occurrences`
lists it. The default preset adds, beside many parts, an "Editable history" component with the
rebuilt body, named `Body (<part>)` or `Body 1 (<part>)`; those rebuilt copies exist only there, so
a body-name count is higher in the default result without any stored part being missing. On the
public RailCore II 300ZL (CC BY-SA 4.0), `--import-only --no-sketches` holds 287 occurrences in 188
components with 20 hidden occurrences, 270 bodies; the default preset holds the same 287
occurrences plus 29 "Editable history" occurrences, and 333 bodies. TopPanel, ElectroGuard,
Right_Panel, Back Panel, X_Endstop_Mount, Front_Motor_Mount, Titan_Mount, 5015BlowerFan,
Back_X_Carriage, Front_X_Carriage, 300ZL Bed, and Belt_Retainer_Clip are bodies in both.

## Stored body fallback

When a new-body extrude, revolve, sweep, or loft requires a profile or path absent
from the source, Dutchman can keep its stored result as an Import named after the
feature and continue the later history. Ordinary mapping and measured inference
must fail first. Unresolved selections within existing sketches, unsupported options
and failed measurement checks keep their usual refusal. A missing input is proved
by its CADIR reference or a missing-profile loss attributed to that feature; an
unresolved carrier alone does not establish that it belongs to an external design.
It uses the history body produced by that feature first. A final-model body is used
only when no later active feature changes it. Joins, cuts, and intersections never use
this fallback: replacing them would discard earlier body history. No geometry is
reconstructed from an unavailable sketch. The feature is `mapped`, written as an Import, and
`history/body-fallback-imported` reports the lost recipe as Degraded. Later features
and verification use the imported body as usual.
When a later feature changes that final-model body (a fillet, a moved face) and the source keeps no
history body for the feature, the feature is refused: the source stores the body only as the design
ends, so neither a stored result nor a profile read from the faces of that body can be proven. The
reason keeps the original refusal first, says the source states no sketch for the profile, and names
the later feature that changes the body.

A new-body extrude that ends on a curved face Dutchman cannot rebuild for the target (a
surface kind other than a cylinder, cone, sphere, or torus, a target older than SolidCraft
0.52, or a face it cannot pin down) is also written as its stored result: the source's
history body for that feature, or its final body when no later feature changes it. The
Degraded loss `history/curved-end-imported` keeps the refusal reason, and later features
continue. Joins, cuts, and extrudes with no stored result still stop there.

This includes an extrude whose "to" face is a historical face of the feature's own input state
that the source states as curved (the reason then says it is a curved face, naming the kind, so
it can be told from a flat one). A face the source states as flat, or with no single stated
carrier, keeps its ordinary refusal.

Fusion thread construction records carry a designation, nominal-size text, profile/type,
physical pitch, and, in extended records, class and hand controls. The cosmetic mapper reads
the designation, numeric `diameter`, string `standard`, pitch, and extent from CADIR, or
the nominal size and standard from an extended ThreadSpec. It does not reproduce the
class annotation, hand, or pitch diameter;
modeled operations stop before that mapping. Their presence alone does not prove an exact
target groove profile.
Dutchman uses only that neutral operation. The table designation supplies the nominal size;
secondary numeric values are compared at their serialized decimal precision. Unsupported
class or hand suffixes in a designation are still reported. See [cosmetic threads](history.md)
for rounding, inch units, and target limits.

On SolidCraft 0.54.1 and newer, a cosmetic thread can also resize a cylinder to its
stored class diameter: the external major diameter or internal minor diameter.
Dutchman proves the change from the resolved class-sized face and an earlier cylinder,
or pairs a design-layer ThreadSpec with its model-history projection by feature identity.
In the latter case, literal class dimensions and the captured input-cylinder witness
establish the resize even when the legacy projection omits those dimensions. A resolved
face identity still describes final geometry; it must not replace the input witness
when the thread changed the cylinder's radius. The face still needs
a complete cylindrical band, and the radius change must stay within 3 %.
Dutchman inserts an offset-face step before the annotation and requires complete replay
verification. Cylinders already at the class radius keep their size; older targets keep
the existing behavior and report an unproven resize as
`history/thread-face-resize-unproven`.

A captured base import can name the same body by its final and historical geometry
identities. A Move selecting the sole body in its own input state resolves those
aliases to one earlier SolidCraft body name. Distinct earlier body names remain
ambiguous and are refused; native identifiers and final geometry do not establish
a historical match. A Combine, Mirror, Move, or pattern that selects that body by its final
identity also finds the one body, not two bodies sharing a name.

Modeled thread history remains blocked even on SolidCraft 0.45: SolidCraft's nominal
profile without tolerance allowances cannot prove an exact helical reconstruction. The final modeled geometry is
retained, with the source designation in a Degraded `history/modeled-thread-retained`
loss. See [modeled threads](history.md) for the profile and face-selection limits.

A Fusion Thread whose record the decoder does not decode (no designation, nominal size or
faces) arrives as an unresolved Thread. The history stops there with "threads whose
construction is unresolved are not supported yet", now followed by what is missing: the
source does not say whether the thread is cosmetic or modeled, so Dutchman cannot map it.
The fix is in the decoder, which has to recognize that thread's record layout.

Where the file doesn't settle which component owns a body, cadmpeg lists the body in a part of
its own, placed at the origin. Its features keep the sketches of the component they belong to
where that component has them, since the stored body is in the same coordinates.

Unreadable local and xref positions, including local stored-frame fallbacks and
positions assumed to be the identity, count
as unplaced in `completeness.unplaced`, together with children whose world position
depends on them. They produce an incomplete result with partial verification and JSON `ok: false`.
This includes single designs flattened into one part when local occurrence poses
remain unreadable. Overlapping native-envelope and unresolved-path findings use
the largest aggregate count, since the reader cannot identify distinct occurrences.
The position-selection counters still describe expanded occurrences, so those
counters can be zero while completeness reports unplaced local components.
Bodies decoded into the neutral model but absent from written component occurrences
are counted in `completeness.left_out`; an undecoded geometry blob remains a reader
loss and does not establish how many bodies it contains.
The release gate rejects these positions even when the written design matches the
imported source. Exceptions must name each part and document the reason and tracking
issue in the gate matrix's `unplaced_allowances` map; unmatched legacy loss
explanations also need an explicit allowance key. There are no default exceptions.

SolidCraft 0.52 and newer can retain symmetric and two-sided extrude drafts.
Symmetric distance is the total thickness: a distance the Fusion file states per side is
doubled, and one it states as the total is kept. Two-sided extrudes keep each side's
draft angle, including an undrafted side and travel against the sketch normal.
Older targets keep the original geometry with the named draft refusal.
Drafted extents with both ends on the same side of the sketch, and inner wires
specified to taper like the outer wire, remain unsupported.

When decoded Fusion CADIR contains CAM setups, operations, or tools, conversion reports
`f3d/cam-not-converted`: CAM setups, toolpaths, and the design's tool library were not
converted. The loss detail includes decoded record counts for each kind; these are
record counts, not proof of complete toolpath decoding. No new JSON fields are added.

Revolve axes use the decoded CADIR construction's model-space `axis.origin` and
`axis.direction`. The selected reference may be a sketch line, construction axis,
straight edge, or origin axis; its resolved placement supplies the sweep direction.
An unresolved axis remains a stop: Dutchman does not choose a nearby sketch line or
an origin axis on the source's behalf. A newer decode that resolves the construction
can therefore move the first stop to a later feature without a mapper change.

When a hole reports that the source decoder did not resolve its termination,
CADIR contains an unresolved end condition. Dutchman keeps the imported shape;
it cannot safely infer a blind depth or a through-all hole from this record.
Resolving that end condition requires a decoder improvement before the hole can
be rebuilt as editable history.

Replay placement checks compare body centers and bounding boxes independently. A
missing box does not discard a measured center, and a missing center does not
discard measured bounds. A differing placement keeps the stored geometry visible
instead of promoting the rebuilt result. This does not infer a missing component
frame or establish that every offset reported in issue #924 is resolved.

Component history keeps the design parameters its features reference, including their
parameter dependencies, even when the complete parameter table cannot be projected.
Bindings use the full parameter identity, including member-document qualifiers and source
paths; similarly named parameters in other components are not substitutes. A binding still
needs a resolved numeric value.

Design-layer fillet and chamfer selections use cached resolved edges only when they
belong to the feature's input state. Native picks and resolved rule-chain members
can also identify a unique input edge by their historical witness: endpoints and
interior point, with direction and curve kind checked when supplied. Final-body
edge identities alone do not establish input geometry; missing or mismatched
witnesses leave the feature blocked with a reason.

Extrude face origins and face limits use resolved face identities only when they
belong to the feature's stored input topology (the evaluation after its preceding
feature). Native picks whose identities changed, and witness-only picks, can instead
name a unique input face with exactly matching stored surface geometry. Ambiguous
or differing witnesses and picks with neither an input identity nor a witness stay
as geometry with a named reason; bare picks still need cadmpeg#3611. This proof
applies to both `origin.faces` and the start and end of a span. It never searches
the final body for a replacement face. Witnesses with additional constraints are
not supported yet.

Design-history sketch projection preserves unique entity references when an assembly
member qualifier is omitted. Stored stream paths remain part of the identity, and
ambiguous references remain unsupported. Native region text on named sketch picks
is retained for the profile mapper. Sketch points do not partition trimmed regions.

Design-history extrusions with explicit Boolean body targets can use the complete input
body set when a unique stored input topology proves that set. A selection of only some
input bodies is not supported yet. Symmetric amounts still require a stated total or
per-side measure; an unstated measure is not guessed.

Design-history projection indexes stored evaluations once per projection and resolves states
only when needed for input topology or body bindings. Tool evaluations whose result is not
used are no longer resolved in a discarded preliminary pass. These performance changes keep
the same projected history and final-body bindings.

Unnamed opaque Fusion operations with no stored result and no later input consumers
are reported as left out: “an unidentified Fusion operation with no stored result was
skipped”. Later history continues to map. Final geometry verification still decides
whether the history can be retained; a mismatch keeps the imported final shape.

Sketch-region fragment picks that resolve to equivalent bounded carriers share one
selection when their resolved spans agree. Duplicate lines may run in either direction;
round curves must state the same geometry and parameter bounds. Duplicate carriers do
not create intersection cuts. Collinear carriers with different extents, inconsistent
fragment counts, and boundaries that do not close uniquely remain named refusals.

For design-layer picks, the implicit input is the nearest evaluated state before
the feature in the design's global timeline order, including evaluations stored
in another stream or scope. An unevaluated intervening feature does not hide that
state. A pinned `at` anchor uses exactly its stated position; it does not fall back
to a nearby evaluation. Missing input geometry remains a refusal.

Typed design combines retain their existing body and pinned-producer selection
paths, including tool naming, retention, and target-version checks. A previously
refused native pick can additionally resolve through its explicit neutral body
identity when exactly one earlier stored feature result holds that identity.
Missing, ambiguous, and forward identities remain refused; native expressions
are not interpreted. This fallback preserves join, cut, intersection, and tool retention.

Whole selected design-layer profile boundaries read only their named carriers.
An unrelated curve does not block that boundary's projection. Fragment selections
still require the sketch's complete nonconstruction arrangement to prove their
cut counts; unsupported intersections and ambiguous chains remain unsupported.

Sketch mapping now refuses duplicate resolved entity identities and arcs with zero or
multiple-turn sweeps (including full turns that need a circle). Nonpositive circle and
arc radii are refused too. Reports name endpoint sharing that moves defining points,
and datum-anchor placement corrections; check
those sketches' closed regions and placement before editing. Resolved projected, included,
intersected, linked, and offset curves use their solved neutral sketch-space geometry;
unsupported references remain reported. Closed-region count and area equivalence is not
yet independently verified for every sketch.

Infinite reference lines and retained construction curves remain available as dimension
anchors and do not count as lost profile curves. Unresolved curves that are actually
left out still report a loss, or stop profile mapping.
