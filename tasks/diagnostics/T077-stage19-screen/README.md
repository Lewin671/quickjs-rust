# T077 Stage 19 — `S19.1` / `S19.2` cross-layout screen and adjudication

Job `20261210T210507Z-t077-s19ab-screen-r2`, iMac, exit `0` after `5,812 s`.
Full per-case data: [`summary.json`](summary.json). The adjudication and the
decisions it drove live in
[the frozen proposal](../../proposals/T077-exec-core-stage19.md) §5 and §6;
this directory is the evidence, not the argument.

## What was measured

| set | revision | content |
| --- | --- | --- |
| `A` | `94b170baa94ce159248eb9e898dca129c1774f99` | branch base, tree `9c17f986`, identical to main's merge commit `d21bdd6f` |
| `B` | `d6616133e7619f0b48c9f67a1187f3ac93f7a2f5` | `S19.1` — `k0x00` in-dispatch resolution + dense `ArrayRef::with_dense_storage` |
| `C` | `ecef608f12266d80272602ddbb56f807bc477cff` | `S19.2` Fallback A — captured `CompareJumpFalse` `StrictEq`/`StrictNe` + primitive relational |

Two screens, `A->B` (`S19.1_v*.json`) and `B->C` (`S19.2_v*.json`), at each
of the six policy v7 offsets `(0, 16, 32, 240, 512, 1008)`, 3 pairs, all 86
portfolio cases, `--timing`. Guard `S19_GUARD ok` confirmed three distinct
variant sets passing the static audit with no byte-identical offset pair; all
12 per-offset screens reported `SCREEN_EXIT 0=complete`.

**This is a screen, not acceptance.** 3 pairs is below
`layout_rule.evaluate`'s 5-pair minimum, so `evaluate` cannot be run on it
and was not. `summary.json` records min/median instructions and per-offset
wall medians so the rule's *shape* can be applied by hand, and it says so in
its own `note` field. Stage acceptance is a separate certified run; held-out
is acceptance-only and was not touched.

## Headline

| | `S19.1` | `S19.2` | composed `A->C` |
| --- | ---: | ---: | ---: |
| portfolio instructions | 0.99466 | 0.99865 | **0.99333** |
| portfolio wall | 0.9953 | 0.9975 | **0.99281** |
| biggest win | `closure_allocation_call 0.6457i` | `3d-raytrace 0.9075i` | `closure_allocation_call 0.6456i` |
| rejects | 0 | 0 | — |
| control events | 0 | 2 | — |
| declared controls breached | 1 | 2 | — |

No case reaches the three-tier hard cap (`min > ceiling` **and**
`median > 1.03`), and no case shows persistent six-layout wall cost, so
nothing here rejects. What both sub-steps failed is their own pre-declared
control clause, which is a stricter bar than the policy floor by design: the
controls are pinned at the v7 `instruction_band` (`1.0008`), the band being
*measurement resolution* under `codegen-units=1`, so a control above it is
real work and not placement.

## The two regressions

`S19.1` — the cost falls on calls that are not *plain*, and only there:

| case | instructions | wall |
| --- | ---: | ---: |
| `broad/plain_function_call` | 1.0000 | — |
| `broad/function_call_two_args` | 1.0027 | 1.0085 |
| `broad/method_call` | 1.0025 | 0.9866 |
| `external/sunspider-1.0/controlflow-recursive` | 1.0024 | 0.9970 |
| `sentinel/polymorphic_call_site` | 1.0024 | 0.9939 |
| `sentinel/recursive_call_tree` (declared control) | 1.0024 | 1.0040 |
| `sentinel/capturing_closure_call` | 1.0019 | 0.9761 |
| `broad/dynamic_method_call` | 1.0019 | 0.9877 |
| `external/sunspider-1.0/crypto-sha1` | 1.0009 | 0.9928 |

Sentinel is the only lane with an instruction geomean above `1.0`
(`1.00125`).

`S19.2` — the cost falls on non-fast-read loop comparisons, and only there:

| case | instructions | wall | `wall_band` |
| --- | ---: | ---: | ---: |
| `broad/global_read` | 1.0000 | — | — |
| `broad/captured_read` | 1.0000 | — | — |
| `broad/captured_write` | 1.0000 | — | — |
| `external/sunspider-1.0/bitops-bitwise-and` | **1.0127** | **1.0354** | 1.0351 (4/6 offsets over) |
| `external/sunspider-1.0/3d-morph` (declared control) | **1.0107** | 1.0012 | 1.0299 |
| `broad/top_level_function_call` (declared control) | **1.0089** | 1.0166 | 1.0541 |
| `external/kraken-1.1/imaging-gaussian-blur` | 1.0028 | 1.0023 | — |
| `external/sunspider-1.0/string-validate-input` | 1.0015 | 1.0065 | — |

`bitops-bitwise-and` and `3d-morph` are **control events**: `min` exceeds
`max(1.01, band)` at all six offsets, so the excess is consistent and not a
placement artefact.

## Two things this screen settled that reading the diff could not

1. **The implementer's own open question was the answer.** agy's handoff
   flagged that Fallback A's `try_compare_slow_dispatch` "adds a small
   31-insn non-tail-call wrapper on the `!fast_read_opt_two_hot`
   `CompareJumpFalse` path" and left it to the screen. The screen priced that
   hop at `+0.9%` to `+1.3%`. The three captured/global read controls at
   exactly `1.0000` are what localise it: the new captured helper and
   `with_operand_value_ref` are free, the added call layer is not.
2. **The lead's pre-screen risk call was wrong.** I flagged Part C growing
   `eval_binary_without_env` from `583` to `691` instructions, because Stage
   18 recorded that function growing and pushing `lodash/transform` to
   `1.0022i`. The growth was confined to one arm of the outer `match op`,
   which adds nothing to the `BitAnd` arm, and `lodash/transform` **improved**
   to `0.9936`. The `+108` instructions cost nothing measurable.

## Workflow failure worth keeping

The first attempt died in 1 second because it named `d21bdd6f` — main's merge
commit, which exists only on main and was never pushed to the runner.
`layout_variants` fails at `git rev-parse --verify`, which is the right place
to fail, and it failed before burning 14 builds. **An iMac job may only name
revisions reachable from the ref pushed to the runner**, abbreviated shas do
not resolve there, and a tree-identical substitute must be named with its
equivalence evidence. The lead had been told the base was `94b170ba` and had
verified the trees personally, and used the main-only sha anyway.
