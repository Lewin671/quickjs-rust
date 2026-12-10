# T081 bridge: `codegen-units=1` over `codegen-units=16` at one revision

What the recipe change costs, and what the offset swap bought, measured
directly instead of inferred. Both are needed because the v7 calibration
changed the recipe and the offset list at once and so cannot separate them.

- Measured at: `94efda729e128cefdeda204dd12e67490ee49fbf` (`main`, Stage 18
  head), both roles the same source, differing only in
  `--config=profile.release.codegen-units=`.
- Evidence: job `20261210T164946Z-t081-bridge-r2`, exit `0` after `3603 s`,
  `--timing`, `2` light background samples in `intruders.log` (below the
  disturbance threshold). Fourteen builds, seven screens of all `86` cases at
  `3` pairs, every screen `SCREEN_EXIT k=0 complete`.
- Protocol: `layout_panel` refuses a cross-recipe pair (it requires both
  matrices' `host` to equal the live `host_identity()`, and the recipe is part
  of that host) and `perf-compare.sh` cannot produce one (it builds both roles
  with the current checkout's recipe), so this ran on the raw
  `layout_variants` + `tools.benchmark.screen` path over the **union** of the
  v6 and v7 offset lists, `{0, 16, 32, 64, 240, 512, 1008}`, pairing offset
  `k` against the same offset `k` and never a `32` against a `64`.
  `new6 = {0, 16, 32, 240, 512, 1008}` is exactly v7's list and
  `old6 = {0, 16, 64, 240, 512, 1008}` exactly v6's.

## The guard that had to pass first

The `cgu=1` role builds from `git archive 94efda72`, whose `Cargo.toml` still
says `codegen-units = 16`, and relies on the CLI `--config` taking precedence
over the archived manifest. Had it not, both roles would have been the same
build, every ratio a plausible `1.000`, and the bridge worthless. The job
asserts the recorded recipe per role and that all seven offset pairs differ by
`sha256`: `BRIDGE_GUARD ok: 7 matched offsets, every pair distinct across
recipes`.

The `cgu=1` natural binary came out at
`a8d4526fa7b1b8e564d457ed98d6e47681f3d885d56cdf59c856127d5a782e1e` — byte
identical to the `portfolio_image` frozen in
[the calibration plan](../../calibration-plans/T081.json), independently
rebuilt a day later. The recipe is reproducible to the bit.

## What the recipe costs

Each figure is the lane geomean over its cases of that case's cross-offset
median ratio, `cgu=1 / cgu=16`.

| lane | cases | instructions new6 | wall new6 | instructions old6 | wall old6 |
| --- | --- | --- | --- | --- | --- |
| broad | 25 | `1.00256` | `0.99734` | `1.00256` | `0.99523` |
| sentinel | 6 | `0.99831` | `1.01288` | `0.99831` | `1.01066` |
| development | 10 | `1.00440` | `1.00300` | `1.00442` | `1.00231` |
| external | 45 | `1.00496` | `0.99901` | `1.00496` | `0.99871` |
| portfolio | 86 | `1.00373` | `0.99995` | `1.00373` | `0.99894` |

`cgu=1` retires **`+0.37%`** more instructions portfolio-wide and is
**wall-neutral** (`0.99995`). That is coherent rather than surprising: one
codegen unit means fewer duplicated inlined copies and more real calls, so
more retired instructions, against the `-23/-58` `(%rbp)` spills it removes
from `run_frame_dispatch::<false>` / `Vm::dispatch::<false>` and better
instruction locality. Since `Cargo.toml` moved with the recipe, this is now
also what ships.

One lane is adverse: `sentinel` is `1.29%` slower on wall at `0.17%` *fewer*
instructions — the usual placement/IPC shape, on the six-case lane with the
least averaging.

**`13` of `86` cases move more than `1%` on instructions**, the floor
`layout_rule.py:56` applies:

| case | instructions |
| --- | --- |
| `external/sunspider-1.0/string-fasta` | `1.03188` |
| `external/sunspider-1.0/string-unpack-code` | `1.02295` |
| `sentinel/string_key_map_churn` | `0.97808` |
| `external/sunspider-1.0/regexp-dna` | `1.02155` |
| `external/sunspider-1.0/date-format-tofte` | `1.02053` |
| `broad/local_read` | `1.01751` |
| `broad/array_allocation` | `0.98468` |
| `broad/empty_loop` | `1.01124` |
| `external/kraken-1.1/json-parse-financial` | `1.01103` |
| `external/jetstream3-js-subset/gaussian-blur` | `1.01099` |
| `external/kraken-1.1/audio-fft` | `1.01077` |
| `external/jetstream3-js-subset/hash-map` | `1.01059` |
| `broad/many_locals_call` | `1.01022` |

This is the table that makes the point of the whole exercise: a cross-recipe
comparison would report thirteen of the portfolio's cases as regressions or
wins under v7's bands, with no source change at all. **There is no conversion
factor.** A stage figure is a candidate/base ratio whose two roles shared a
recipe, so no past ratio can be rescaled by anything here. Stage `<= 18`
results stay valid exactly as measured, carrying v6's wider drift allowance,
and must never be compared against a v7-era figure case by case.

`broad/array_allocation` at `0.98468` confirms the Stage 18 attribution from
the other direction: `cgu=1` retires `1.5%` *fewer* instructions there,
consistent with `<BTreeMap<usize, SetValZST> as Drop>::drop` keeping the
`root == null` early return that the `cgu=16` partition had dropped
([Stage 18](../../proposals/T077-exec-core-stage18.md)).

## What the offset swap bought: nothing measurable

The swap was justified on phase coverage — the old list realizes `mod 64`
phases `{0, 16, 0, 48, 0, 48}`, so phase `32` is never sampled, while the new
list realizes `{0, 16, 32, 48, 0, 48}`. The claim was formally true. It is
also, measured, **operationally empty**, and a band is derived from
`spread(values) = max/min` over the six per-layout medians, so spread is the
only thing that can justify it:

| quantity | new6 (v7) | old6 (v6) |
| --- | --- | --- |
| wall spread, median over 86 cases | `1.04164` | `1.04251` |
| wall spread, max over 86 cases | `1.41297` | `1.43498` |
| instruction spread, median | `1.00016` | `1.00016` |
| cases where this list's wall range is the wider of the two | `15/86` | `19/86` |
| the swapped offset is the list's min or max | `32`: `26/86` | `64`: `24/86` |

On the remaining `52` of `86` cases the two spreads agree within `0.1%`. Where
they differ it is `19` to `15` in favour of the old list being the wider one,
and the new list's spread is marginally **narrower**, not wider, on both the
median and the maximum. Offset `32` turns out to be an extreme about as often
as offset `64` was. Phase `32` is not special: at `64`-byte granularity the
extremes are not phase-determined, and whatever drives them was already
covered. The two lists are interchangeable for band derivation.

So the swap is harmless and pointless. **v7's tightened bands come from the
recipe, not from the offsets** — which is exactly the attribution this bridge
existed to recover, and it lands against the argument that motivated the
swap. The claim in [T081](../../archive/T081-cgu1-layout-policy-v7.md) that the new
list is an improvement is corrected there. Nothing needs re-measuring: an
equivalent list is still a valid list, and reverting it would cost another
full A/A to gain nothing.

Caveat on these spreads: they are spreads of a paired cross-recipe ratio at
one revision, not of an A/A, so they bound rather than equal a band. The
`new6` versus `old6` comparison is within one data set and so is like for
like, which is the only comparison drawn from them.

## Standing item this strengthens

`broad/array_allocation` has the widest wall spread of all `86` cases,
`0.8939` to `1.2630` (`1.41`) across offsets, so v7's wide `1.2760` band on it
is the case's own placement sensitivity and not a v7 artifact. It is also the
case whose always-empty `holes: BTreeSet` costs `2.88M` construct/destruct
pairs per run and which sets the broad lane's wall ceiling. Removing that
allocation is carried in [T077](../../T077-core-rebuild.md) Unresolved.
