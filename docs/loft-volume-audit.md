# Loft volume comparison (#792)

The synthetic controls in `crates/dutchman-solidcraft/tests/all/history.rs` compare
CADIR section order with the written SolidCraft sketch references, in both
forward and reverse order. For two unrailed sections, CADIR `ruled=false` and
`ruled=true` produce the same SolidCraft loft: the target's two-section
interpolation is ruled. Closed lofts, degree limits, ruled lofts with more than
two sections, and ruled lofts with rails retain their existing refusal checks.
No conversion defaults or tolerances change.

This audit covers decoded settings. It does not establish the native Inventor
end tangency or continuity of the files reported in #792. The synthetic CADIR
controls have no end conditions; absence of such conditions is not evidence
that a native Inventor loft was unconstrained. If the decoder does not expose a
source setting, it must be investigated in cadmpeg rather than guessed here.

## Export a SolidCraft control

Run the following targeted test through your build queue (or in CI), with
`LOFT_792_REPRO_DIR` set to an absolute writable output directory and optionally
`SOLIDCRAFT_CLI` pointing at the SolidCraft release under investigation:

```sh
cargo test -p dutchman-solidcraft --test all history::solidcraft_loft_volume_control_for_issue_792 -- --exact
```

The test exports paired `loft-792-smooth.solidcraft` and
`loft-792-ruled.solidcraft` designs and their synthetic CADIR inputs. These use
only generic, code-built geometry: centered square sections of side 10 and 4 mm,
10 mm apart. Their analytic volume is `10 / 3 * (100 + 40 + 16) = 520 mm³`.
The retained example cube B-rep in the test CADIR is scaffolding, not a reference
for this frustum: verification is explicitly disabled when exporting. Compare
the rebuilt loft against the analytic value, not that cube.

Without a CLI the test exports only; with a CLI it requires one body and a volume
within `1e-6 mm³` of 520 for each mode. Record the SolidCraft version and both
measured volumes when handing these files upstream. These are kernel controls,
not a claim to reproduce the reported 0.1% discrepancy. A failing control can
be sent to SolidCraft without Inventor data. A passing control leaves the
reported multi-section or constrained case unresolved; decoded source settings
and a synthetic case exhibiting the difference are still needed before
assigning the original discrepancy to SolidCraft.
