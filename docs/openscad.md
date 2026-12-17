# OpenSCAD

Dutchman converts OpenSCAD scripts (`.scad`) into SolidCraft designs. It reads the script
with [`solidcraft-scad`](https://github.com/raykholo/solidcraft/tree/main/crates/scad), a
reader written from the OpenSCAD language manual alone (no OpenSCAD program, source or
library code is used), and writes what the script builds as editable history: the script's
variables become design parameters and its solids become features.

```sh
dutchman convert bracket.scad bracket.sc
```

A script has no B-rep to compare against, so the check is SolidCraft's replay: every written
feature must build, and the design must hold a body. The report says whether it did.

## What converts

| In the script | In the SolidCraft design |
|---|---|
| Top-level numeric variables | Design parameters, in order, with the same names (a name SolidCraft cannot use is renamed and the report says so). An expression made of numbers, other variables, `+ - * /`, `PI`, and `sqrt abs min max floor ceil round exp sin cos tan pow ln log` stays an expression; anything else is kept as its value. |
| Customizer comments (`// [1:0.5:9]`, `// [a, b]`, `/* [Group] */`) | The parameter's comment. SolidCraft parameters have no slider. |
| `cube` | A Box. Turned by a multiple of 90 degrees it is still one Box; turned by another angle it is a Box and a Move (SolidCraft 0.45 or newer). |
| `cylinder` | A Cylinder, or a Cone when the two radii differ (SolidCraft 0.24 patch 1 or newer). A cone that ends in a point stands on its wide end. |
| `sphere` | A Sphere. |
| `linear_extrude` with no twist and no scale | A Box or Cylinder for a `square` or `circle`; a sketch and an Extrude for a `polygon`. `center` is kept. |
| `rotate_extrude` | A sketch and a Revolve about the Z axis, the full turn or `angle`. |
| `union`, `difference`, `intersection`, and the implicit top-level union | Join, Cut and Intersect. One solid on its own body applies its operation directly; a nested boolean is built as its own body and joined with a Combine. |
| `for` loops the reader recognizes as a pattern | A linear or circular Pattern. Anything else is written out copy by copy. |
| `translate`, `rotate`, `mirror`, `scale`, `multmatrix` | The solid's placement. A scale that stretches a box is exact; a scale or skew that stretches a cylinder, cone, or sphere unevenly keeps the closest round shape and says so. |
| `color` | The body's color (names such as `"red"`, `#rrggbb` and an alpha are read). |
| `%` and `*` | Left out, as in OpenSCAD: they build no geometry. `#` keeps its geometry, and `!` keeps only its own subtree. |

Circles are true circles. The reader records `$fn`, `$fa` and `$fs`, but Dutchman does not turn
them into facets, so volumes differ from the polygons OpenSCAD itself would export.

### Parameters drive features

The reader keeps, for every argument of a call, the expression it was written as, rewritten over
the script's top-level variables (through module arguments and `let` bindings). Dutchman writes
that expression to the design, translated to SolidCraft's syntax, wherever the SolidCraft feature
takes one, so editing the parameter in SolidCraft rebuilds the feature:

```scad
width = 20;
module box(w) { cube([w, w / 2, 3]); }
box(width);            // a Box: length `width`, width `width / 2`, height 3 mm
```

| Argument | Written as an expression |
|---|---|
| `cube`, `sphere`, `cylinder`, `square`, and `circle` sizes and radii (also `d`, `d1`, `d2`) | The Box, Sphere, Cylinder, or Cone dimensions. A scale multiplies the expression (`scale([2, 2, 1])` of `r` is `2 * r`); `center = true` is half of it. |
| `linear_extrude` height | The Extrude distance (or the Box or Cylinder height). |
| `translate` | The position of the Box, Cylinder, Cone, and Sphere and the Place move of a turned box, as in `shift + 4`. A translate carried through other transforms keeps its terms. |
| `polygon` points | The sketch points of the Extrude or Revolve: a point whose coordinates depend on parameters is a fixed point with `exprs`, put where they come to. A `translate` in the plane of the profile moves the points the same way. |
| `rotate_extrude` profile points | The sketch points of the Revolve. |
| `for` loops the reader recognizes as a pattern | The Pattern's count, from the loop's range (`[0:n-1]` is `n`). Around a full turn the count follows its parameter; along an arc it does not, because the arc's angle depends on it. |

An expression is checked before it is written: Dutchman evaluates it with the parameters' values
and it must come to the number the reader computed. The functions that read the same in both
languages are kept (`sqrt abs min max floor ceil round exp sin cos tan pow ln log`, with the
trigonometric ones in degrees on both sides); `%`, `sign`, the inverse trigonometric functions,
comparisons, `?:`, user functions, vectors, and list operations are not translated.

What is not written as an expression stays the number it evaluated to, and the report names it
(`openscad/parameter-expression`, with the expression text and the parameters it depends on):

- An argument SolidCraft's expressions cannot say, as above.
- The arguments of `rotate`, `scale`, `mirror`, and `multmatrix`: only a translation follows
  parameters.
- A loop's spacing that depends on a parameter (`translate([i * pitch, 0, 0])`): the count follows
  its parameter, the spacing is its value.
- A repeat that is written out copy by copy (a pattern SolidCraft cannot express, or one inside
  `rotate_extrude`) has a fixed count.
- The place along its own direction of an extrusion, the axis position of a `rotate_extrude`, and
  the radius of a revolved circle: SolidCraft takes plain numbers there.

## What does not convert

Each of these is a named loss in the report (`code` in `dutchman convert --json`):

| Code | Level | Meaning |
|---|---|---|
| `openscad/library-missing` | Degraded | An `include` or `use` file is not in the script's folder (a library such as MCAD or BOSL2). The modules it defines are left out. |
| `openscad/include-refused` | Degraded | An include path is absolute, uses `..`, or is a link out of the script's folder, so it was not read. |
| `openscad/<construct>` | Degraded | The reader does not evaluate the construct (`hull`, `minkowski`, `offset`, `text`, `surface`, `import`, an unknown module). |
| `openscad/unsupported-kept` | Degraded | The solids inside such a construct are kept as they are, without the construct applied. |
| `openscad/unsupported-dropped` | Dropped | Such a construct holds no solid to keep. |
| `openscad/polyhedron` | Dropped | SolidCraft has no polyhedron feature and Dutchman builds no faceted solids. Export STL from OpenSCAD and open it in SolidCraft. |
| `openscad/projection` | Dropped | `projection` has no SolidCraft feature. |
| `openscad/flat-shape` | Dropped | A 2D shape outside an extrusion, or a solid inside a profile. |
| `openscad/extrude-twist`, `openscad/extrude-scale` | Degraded | `linear_extrude` with a twist or scale is kept as a straight extrusion at its start size. |
| `openscad/non-rigid-transform` | Degraded | A scale or skew stretches a cylinder, cone, sphere, or revolve unevenly; the closest round shape is kept. |
| `openscad/empty-solid` | Dropped | A solid with no volume, or one a transform flattens, builds nothing. |
| `openscad/polygon-invalid` | Dropped | A polygon without usable points or paths. |
| `openscad/revolve-crosses-axis` | Dropped | A `rotate_extrude` profile reaches across the axis. |
| `openscad/pattern-too-large` | Dropped | A pattern inside `rotate_extrude` has too many copies to write out. |
| `openscad/target-too-old` | Dropped | The solid needs a newer SolidCraft than the target (a cone before 0.24 patch 1, a turned box before 0.45). |
| `openscad/parameter-not-numeric` | Degraded | A variable holds text, a list, undef, or a function, which SolidCraft parameters cannot. |
| `openscad/parameter-expression` | Degraded | An expression is kept as its value, because SolidCraft cannot read it or has no place for it: a variable's expression, or an argument that depends on parameters (the message names the text and the parameters). |
| `openscad/parameter-flag`, `openscad/parameter-renamed`, `openscad/special-variable`, `openscad/customizer-comment` | Info | A true/false variable written as 1 or 0; a renamed parameter; a `$` setting such as `$fn`, which is not a parameter; customizer details kept in a comment. |
| `openscad/color-mixed` | Degraded | One solid has parts of different colors; SolidCraft colors a body, so the first color is used. |
| `openscad/pattern-expanded` | Info | A repeat SolidCraft's patterns cannot express is written out copy by copy. |
| `openscad/exact-curves` | Info | Circles and spheres are exact, not polygons. |

Missing `include` and `use` messages name the requesting line when it can be identified
unambiguously, for example, "line 3: `gears.scad` is not in the script's folder."
For a request inside an included file, the message names that file and its line.
Comments and strings do not count as requests. If the reader provides only a filename
and more than one directive could have requested it, the message leaves out the line.
The rest of the script still converts, with the same `openscad/library-missing` code.

An `intersection` whose parts do not overlap leaves nothing, and SolidCraft reports that feature as an error in the written design.

`echo` and `assert` messages appear as Info notes. A failed `assert` stops the conversion.

## Limits

A script is refused, never run without bounds. The limits are counters, not clocks:

- The script is at most 4 MiB, 500,000 tokens, nested 128 deep, with recursion 128 deep,
  1,000,000 loop iterations, 5,000,000 evaluation steps, 20,000 constructed solids and
  1,000,000 list items. Hitting one is a conversion error that names it.
- `include` and `use` read only files inside the script's own folder tree: no absolute path,
  no `..`, and no link that leaves the folder. At most 64 files, 1 MiB each and 8 MiB in all.
- At most 20,000 SolidCraft features are written.
- The file must be UTF-8 text.

The reader is new and does not yet cover all of OpenSCAD: forward references between
variables, some overloaded searches and the exact lexical scope of `use` are
among the gaps its own README lists. A script that trips one fails with a line and column.

If a script ends inside a block, string, or comment, the error names the line where that part
starts. If it ends in the middle of a statement, the error names the last line. Both say the file
may be incomplete: check that line in OpenSCAD, save the complete script, and convert it again.
