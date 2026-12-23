# Design history readers

The design-layer projection reads extrusions, revolutions, holes, patterns,
body transforms, splits, lofts, and helical sweeps through the current projection
modules. Evaluated input states supply topology rather than final-body guesses.
Unsupported operands retain their existing refusal and final-geometry fallback.

The core's `design_history::hidden::snapshot` and
`design_history::retention::snapshot` helpers read visibility and dependency
closure for one scope from an already decoded document. These helpers are not
called by conversion and do not change default output. They return a complete
scope or decline with a reason; they never return a successful prefix or use
legacy model history as a fallback. Geometry is serialized only for these explicit
snapshot calls, not for ordinary history reads.

Visibility declines configured scopes and native FreeCAD container visibility.
Retention declines configured scopes, missing roots, missing seeds, ambiguous identities,
and over-budget dependencies. Both retain the bounds and refusal checks from the
original design-reader adapters.

Design sketch selections that identify carrier fragments by index and count still
need resolution into ordered boundaries with parameter ranges and traversal
directions. The current projection does not resolve those references; affected
history may stop at a crossed-profile refusal. Whole-carrier loops cannot safely
substitute for trimmed region boundaries.

Parameter ordinals in the model-history JSON view restart for each owner.
Two sketches can each own a dimension at ordinal zero; dimensions of the same
owner retain their relative order.

Region projection regressions build synthetic typed design sketches and selections
in code. Whole-region picks reference directed loops in the projected sketch;
tests resolve those loop references to check selected edges, holes, and shared-edge
traversal. Compressed native query decoding remains in cadmpeg.

The design reader retains source members as embedded assets. Equivalent geometry
and history can therefore have different retained source bytes, for example when
a bundle uses another accepted schema spelling or adds optional sketch information.
Regression comparisons verify those expected source differences explicitly and
require all remaining document fields to agree.

Parameter-binding regressions build typed design parameters with resolved quantity
caches and explicit expression-reference tokens. They check the consumer's projected
extent, parameter ownership, retained expression and dependency identities, and
`bound_parameter` source property. Source expression evaluation belongs to cadmpeg.

Onshape regression bundles distinguish final geometry exports from historical
body-detail snapshots. A snapshot used as a feature-input witness does not replace
the bundle's final STEP export. Typed historical edge picks use qualified geometry
identities in both the selection and the input-state membership list.

A negative revolution angle keeps its signed parameter value and an explicit
negative-angle refusal. A refused consumer does not acquire bound-parameter
metadata. An earlier refused assignment does not prevent an independently
resolved typed parameter from driving a later consumer.

Fragment reconstruction supports ellipse intersections with straight sketch lines
by transforming the line into the ellipse's unit-circle coordinates. It retains
rotated axes, bounded-arc intervals, and intervals crossing the ellipse seam.
Disjoint concentric nested ellipses and circles do not add cuts; other ellipse
and conic pairs remain unsupported until their intersections can be proved.

A stated boundary can hold several separate closed loops. When every curve end meets exactly
one other end, the exact lines, arcs, and ellipses decide what the loops mean. One loop around
all the others is an outline with holes. Loops side by side are several regions, for extrudes,
revolves, and sweeps; a loft section, a coil section, and a sheet-metal wall take one region and
name that in their refusal. Loops that touch, cross, or nest more than one deep, and curves whose
separation is not proved, are refused with that reason. Outlines run counterclockwise and holes
clockwise.

Unsupported thin features remain represented in the design layer. Regression
coverage checks their native fallback after a typed document round-trip, preserves
geometry and design records, and retains named refusal and source-fidelity checks.
An empty design arena is no longer the expected state for these features.

Translated ellipses with equal axes and radii use a shared unit-circle transform
to prove their intersections. Enclosing major-radius circles and enclosed
minor-radius disks can also prove strict separation or nesting without adding
profile cuts. The disk-separation proof declines tangencies and other inconclusive pairs.

Malformed-feature isolation coverage starts with the codec's retained unsupported
operation at the typed design boundary and an explicit rollback state. It requires
a single refusal naming that feature while independent sketch and extrusion
history and final geometry remain available. Neutral validation is retained.

Midpoint resource regressions distinguish logical curves from explicit design
endpoint records. Three midpoint carriers plus the source line and midpoint
project as four lines and nine points, including eight line endpoints. Coverage
keeps the admission-limit matrix and nine constraints, and checks the endpoint
geometry after a typed design round-trip.

Planar coincidence relations with two explicit entity operands retain both
identities as neutral coincidence loci. Other operand forms retain the native
fallback rather than guessing a local entity or dropping a constraint.

Fractional quantity regression coverage checks the retained quantity adapter
against a conflicting numeric default, then projects the resolved millimeter
value through an owned typed design parameter. It preserves the source expression,
consumer binding and expected extrusion length; native codec evaluation remains
a separate decoding responsibility.

Dimensional-quantity regressions retain the source unit/expression admission
matrix and project its result through typed parameters. Accepted length and
angle caches drive the expected extrusion or revolution; unread quantities
have no cache and require a named consumer refusal with an unresolved parameter.

Boolean-control regressions preserve direct admission checks for malformed and
repeated controls, then check typed direction and symmetry projection. Unread
controls retain a native feature with a named refusal; unread suppression does
not invent a suppression state. Source draft and second-side admission remain
the codec's responsibility.

Hole-location regression coverage decodes a compressed sketch-entity query and
uses that decoded identity as an explicit typed point selection. It checks that
only the chosen point enters the hole profile while the unused point remains
in the sketch, together with the sketch dependency and bore diameter.

Explicit hole targets use the same complete-input-body proof as extrusion
Booleans. A target list can be omitted from the projected row only when it names
exactly every body in a unique input state for that feature. Subsets, repeated
identities and missing, ambiguous, or unrelated input states remain refused.
Empty/default hole target operands retain their previous behavior.

Variable-warning regressions use typed parameters and literal fillet dimensions
with an evaluated input state. They retain source suppression-adapter checks and
exercise the active-consumer warning adapter directly, requiring one named loss
for an unbound variable use and no such loss for a suppressed consumer.

Optional sketch-information admission regressions check microversion and row-limit
refusals directly. Rejected metadata stays unavailable to history while source
bytes, independent feature responses, and the final STEP export remain available.
The STEP geometry must still decode and survive a typed round-trip and neutral
validation. Native Onshape codec diagnostics are a separate integration boundary.

A datum that cannot be projected still retains its references to other feature
records. Its picked helpers remain dependencies of the refused feature; they
must not be reported as unused merely because its placement is unresolved.

Resolved planar sketches retain their source-plane construction references as
helper dependencies. A solved frame alone does not imply that a binder is unused;
its source geometry must still satisfy the writer's existing helper checks.

When an Onshape Derived insert arrives only as a native operation, the projection
cannot supply a referenced design or publish its companion. Its refusal names that
missing reference and keeps the final geometry. Exporting the referenced Part Studio
as STEP and converting it separately is a workaround; it does not make the insert
editable.

A linked plane datum uses its resolved plane or an earlier resolved source datum.
A captured plane witness is used only with a current preceding evaluation. Its link
remains a dependency; links we can't follow and unresolved placements still stop history.

Synthetic ownership fixtures use complete codec/namespace identities and the
neutral expression grammar (`1[mm]`), with explicit unit declarations and resolved
caches. Current body selections use typed feature-result picks plus resolved
body identities so target-set checks reach the intended historical input state.

Whole design-region boundaries name their curve carriers without direction flags.
For lines and conics, projection follows the unique chain of matching endpoints
so adjacent regions can traverse a shared edge in opposite directions. A whole
circle or ellipse used as a hole runs opposite to its outer-boundary direction.
These remain whole sketch loops; recovering direction does not trim their curves
or include unselected sketch geometry.

Assembly completeness counts a component refused for missing placement once.
Bodies covered by that refusal do not add duplicate missing-occurrence entries;
independent decoded bodies with no written occurrence still count as omissions.

Tapped-hole history retains the named thread standard beside its designation.
An explicitly stated thread standard takes precedence over the hole's standard;
when the thread has none, both the name and size use the hole standard.

An input edge whose producer is not stated can still name one resolved edge of a
captured input state. It must pass the same input-membership and writer replay
proofs as a generated pick; a producer identity is not invented for it.
One-sided extrusion taper is projected when the source explicitly places its
neutral plane at the origin, tapers holes with the region, and states the forward
blind span and end angle. Other taper constructions keep a named refusal.

An appearance target without a written body name is called unwritable only when
an individual bounded STEP restatement proves that it yields no importable solid
or surface. This also covers siblings omitted before import naming is performed;
other restatement failures do not establish that classification.

Sketches whose owners are outside the timeline remain reference geometry. They
retain their entities without gaining an editable timeline feature. Synthetic
snapshot-only inputs use an unordered group rather than inventing a recipe.
When a synthetic producer explicitly clears its outputs, its previous tool and
after-feature checkpoints must also be removed; unrelated checkpoints remain.

Sketch dimensions become editable parameter references only when the design holds
one matching parameter with a finite numeric value. A missing or unresolved value
keeps the dimension as a native relation instead of inventing a usable dimension.

The FreeCAD preflight regression uses the public CC0 P01a sketch-and-pad fixture.
It requires full editable history both from the direct writer planner and through
preflight. A failure prints the forecast's planner detail, or the direct planner's
decode and planning reports, to distinguish missing reader data from planning loss.

Origin-neutral extrusion tapers retain signed end angles through the typed draft
operand for positive-distance, one-sided spans starting at the profile origin.
Symmetric, two-sided, unbounded, and independently drafted start spans remain
not supported yet; the original geometry is kept. The writer still applies its
release window, same-side-span, and unsupported-setting checks.

Loft curve-list sections use ordered sketch-entity picks, while selected regions
retain region picks. Projection keeps that distinction and the writer refuses a
curve-list section containing several loops. Native sections retain the diagnostic
that no resolved boundary or point was supplied.

A historical output binding needs a producing feature and stored geometry proving
the body. Final-body shorthand in synthetic fixtures must not survive removal of
that body as if it were independently captured history. A sketch's cached placement
also retains its construction prerequisites, so used datum helpers remain visible
in history reports. Typed native Inventor class labels of the form
`inventor:class_<eight hexadecimal digits>` retain the class-specific refusal;
the feature's display name is not used to infer its construction.

Point roles in the typed sketch retain curve endpoint identities for coincidence,
signed distance and endpoint tangency. Coincident coordinates alone do not establish
a tangent contact. A same-sketch projected or included curve retains its copy
relation when its solved geometry exactly matches the source curve.

A spatial extrusion can select an ordered chain of spatial sketch entities with
an explicitly stated plane. Projection keeps that frame; it does not infer a plane
from the curves or include unselected curves. The writer still checks that the
selected boundary is planar and closed, that its sketch is available earlier, and
that replay confirms the result against the source body.

The typed draft convention narrows material for a positive angle. Projection
converts that sign to the writer's outward taper convention on each travel side.
Inner loops stated to taper with the outer loop remain a named unsupported case.
Unsupported sweep interpolation and path options, flange widths, and height limits,
and placed holes constrained to sketch picks also retain their specific refusals.

Synthetic cached sketch placements carry prerequisite feature picks in construction
inputs. Construction post-processing steps are not feature dependencies.

Historical sweep edges may carry distinct native text names as provenance. Those
names do not prove geometry: every resolved edge must belong to exactly one
captured input state for the consuming feature. Missing or ambiguous states and
foreign edges retain their named refusals.

Attached sheet-metal bends read the design schema's separate `transition_form`
and `transition_radius` fields and retain both in the projected transition.
Repeated resolved body picks keep a plain-language refusal even when typed
selection validation rejects the repeated identities first.

Some sources keep only the final body and store no evaluation for a design. Their picked edge
ids belong to that final body, so a fillet or chamfer finds each edge on the body SolidCraft
rebuilds just before the blend, by the line or circle the pick's witness states. Exactly one
rebuilt edge must lie on it, and a stated producing feature must be written earlier in the
history. Otherwise the blend is refused with the reason: no rebuilt edge or more than one lies on
the carrier, or the carrier is another kind of curve. A pick with no witness carrier, and a design
scope that has evaluations but none holding the pick, still report that the historical input
topology is missing. Curvature-continuous fillets, distance-and-angle chamfers, and unequal
chamfers are not supported with these picks yet.

## Imported solids

A design feature that stores geometry records where the geometry came from. An imported or
copied solid is brought over as an imported solid, and a part that holds nothing else is
reported as having no feature history. A base feature keeps its place in the timeline.

## Parameters without a unit

A source can state a length or an angle without declaring a unit. Its value is read in
millimeters or degrees, and the history carries on.

## Tapered extrudes

A taper on one side, on both sides of a symmetric span, or a different taper on each side of a
two-sided span is carried. The taper must be measured from the profile. A taper where inner
loops follow the outer loop is refused by name.

## Bodies named without geometry

A feature result can name a body without its shape. Later features can still target that body.

Source STEP pcurve warnings remain visible when a finite endpoint/locus witness
cannot establish global model-space curve equivalence and direction. Core maps
cadmpeg warnings to Degraded; it does not upgrade such a witness to a global proof
or silently discard the warning when STEP geometry accompanies native history.

Flange selection first checks whether every selected edge belongs to the historical
input body, then checks whether that input carries edge geometry. A foreign edge
therefore keeps its specific refusal even when the input geometry is incomplete.

A sweep whose selected region fails boundary reconstruction remains unprojected
with that boundary's specific refusal reason. Recording an unresolved region does
not establish a successfully projected editable sweep.
Synthetic generated-edge fixtures replace native-only identity annotations when
they state a sketch producer; resolved input identities and replay checks remain.
Corner Join needs SolidCraft 0.60.0 or newer, with separate refusal checks for older
targets. Typed sheet metal has no release gate, as before.

The STEP reader's `step/topology.pcurve-global-fidelity-unproved` warning stays
Degraded: finite endpoint and locus witnesses do not prove global model-space
point-set equality or direction. It originates in STEP decoding, before writer
projection; retaining a recipe cannot discharge that proof. Tests of a separate
recipe may allow this exact diagnostic while preserving their geometry, history
and other loss checks. A missing fillet row still fails its recipe assertion.

Native-operation refusals name the feature through the enclosing diagnostic;
they need not repeat the raw codec kind. A failed sketch replay with no editable
history that can open refuses output, rather than reporting a successful design
with differing geometry. Blends named by generated faces need SolidCraft 0.60.0.
Typed design combines retain their existing body and pinned-producer selection
paths, including tool naming, retention, and target-version checks. A previously
refused native pick can additionally resolve through its explicit neutral body
identity when exactly one earlier stored feature result holds that identity.
Missing, ambiguous, and forward identities remain refused; native expressions
are not interpreted. This fallback preserves join, cut, intersection, and tool retention.

FreeCAD construction binders retain their helper role when the typed operation
uses its `fcstd:` qualified source kind. Only the two known ShapeBinder and
SubShapeBinder classes receive that role. A used binder still needs proved
source geometry; unrelated codec names do not gain a helper exemption.

Symmetric span projection accepts an explicitly stated whole amount as the total
span, and a half amount as the distance on each side. The retained total/per_side
spellings keep the same interpretation. Missing or unknown measures, nonpositive
amounts and totals that overflow still decline; projection never guesses a measure.

Stored input edges can be sampled from trimmed ellipses and polynomial or rational
B-splines, as well as lines and circles. Curved samples require a rigid body
placement (none stated means not moved), a finite trim range, a defined unit tangent
at an interior point, and evaluated endpoints within 0.001 mm of the edge's own
vertices. The stricter proof against SolidCraft's rebuilt edge still follows.
Missing vertices, unsupported placements, and unproven curve data retain the
existing refusal. Sampling does not enable curved flange attachments or relax
shell, draft, pattern, or blend replay checks.

SolidCraft conversion keeps design-layer loft source-option diagnostics in its report,
including when verification is turned off and the rebuilt history stays hidden beside
its original geometry.
