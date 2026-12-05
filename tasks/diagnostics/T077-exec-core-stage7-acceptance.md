# T077 execution-core Stage 7 acceptance

Lead decision (2026-12-04): **accepted as a payoff stage** and integrated on `main`.
Measured candidate runtime `8167d24a` on `agent/t077-exec-core-s7/agy`; later branch commits add only
receipts, the resume block and this record. Preceding milestone: `main` `cfd230f9` (Stage 6).
[Proposal, lead amendments and receipts](../proposals/T077-exec-core-stage7.md),
[attribution](T077-stage7-attribution/README.md).

Stage 7 is the first structural stage inside `dispatch::<false>` itself. It adds:
- **S7.1a:** `Value` becomes `#[repr(u8)]` with the primitives at tags `0..=3`, so a slot store checks
  `is_primitive()` with one `cmpb` instead of running drop glue; dead primitive temp clears on numeric
  paths are removed.
- **S7.1b:** cold paths outlined (including `to_int32_number_slow`, 13 copies → 2), the `AtomDomain`
  cached per frame, a simpler `GetPropNamed` value load, and `property_key_lease` inlined with a cold
  miss helper. `dispatch::<false>` fell 20,960 B → 17,120 B.
- **S7.2:** one late `select_specialized_ops` pass emits seven specialized ops chosen by measured
  dev-lane frequency — `CmpLtJumpFalse`, `Mul`, `Sub`, `Add`, `AddConst`, `CmpConstStrictEqJumpFalse`,
  `StrictEqConst` (12.70% of executed dev ops) — removing the second indirect jump on the multiplexed
  `Binary`/`CompareJumpFalse` arms. Every earlier pass still sees only the generic forms; each
  specialized arm handles its fast case and delegates every miss to the existing generic slow path.

## History before acceptance

- The lead amended the frozen proposal: S7.1 was split into two separately screened sub-steps; the
  `Value` reorder required a written order-dependence audit instead of an assumption of "0 match-site
  edits"; S7.2 had to come from one late pass with no second implementation of the generic semantics and
  an op set chosen by measured frequency (≥ ~1% of dev ops); `audio-beat-detection` was excluded as
  evidence because it reads wall-clock time inside the workload.
- **S7.3 was reverted, not kept.** Its initial attempt (`383e74eb`) and its repair (`f2144239`) both
  failed their screens: `global_this` holds more than 64 builtins and is permanently in dictionary mode,
  so factoring `try_fast_global_op` pushed the actually hot global-variable path out of line
  (`bitops-bitwise-and` +9.1% instructions, `math-partial-sums` +6.4% even after the repair), and the
  added `CLEAN_SIMPLE` branches cost extra `pc` copies in the dispatch header. `2ed9d7d5` reverts it,
  keeping only a release-warning fix.
- The `Value` order-dependence audit found no site that depends on variant order: `Value` derives only
  `Clone`, `CollectionKey::hash` matches explicitly, the two `mem::discriminant` uses are `!=` only, and
  there are no `as u8` casts, range matches, kind sorting or serialization. The reorder is enforced by
  `const _: ()` assertions and an exhaustive 12-variant `is_primitive` test.
- An independent review of `cfd230f9..8167d24a` found it mergeable with no bugs. (A first review attempt
  died from an infrastructure error; it was re-run from scratch, with its one surviving lead — pc-pattern
  matching near the specialized ops — written into the second brief.)

## Formal comparison (iMac, 30 blocks, wall time)

Job `20261204T132552Z-t077-s7-formal-b30` compares `8167d24a` with `cfd230f9` and QuickJS-NG. It was not
disturbed (light background activity in 3 samples), it is ready for unit gates, and no case is imprecise.

| Aggregate | Candidate/`cfd230f9` | Candidate/NG |
| --- | ---: | ---: |
| Development (10) | **0.9470** | 1.8008 |
| External (45) | **0.9061** | 1.1258 |
| Broad + sentinel (31) | **0.9151** | 1.3303 |
| Equal-case selection portfolio (86) | **0.9140** | — |

All 11 Stage 6 local regressions recovered, to between 0.70 and 0.87.

Local regressions are reported here; they are not vetoes:
- broad `array_index_of` 1.042;
- broad `global_read` 1.036 — the path S7.3 was meant to improve before it was reverted.

Dev-lane max RSS geomean is 1.012 (0.977–1.054), within the 1.10 per-case / 1.05 geomean rule.

## Held-out acceptance

Job `20261204T132554Z-t077-s7-heldout` ran six layouts × 30 pairs: 1,620 valid attempts and 0 heavy
samples (light background activity in 9 samples).
- Geomean of medians: **0.9701** wall (instructions 0.9703).
- Per layout: 0.9670–0.9713.
- Improved:
  - crypto-js 0.932;
  - decimal.js 0.932;
  - acorn 0.950;
  - esprima 0.951;
  - mustache 0.965;
  - handlebars 0.979;
  - marked 0.994;
  - ramda 0.997.
- Regressed (reported, not a veto): d3-array 1.036 wall, with instructions 0.9999 — a code-placement
  effect, not extra work.

## Correctness

All checks below were run at `8167d24a`:
- `check.sh`, with 2,386 `qjs-runtime` tests.
- `compare-qjs.sh`: 349/349 in debug and release, both default and with `QJS_DISABLE_IC=1`.
- A 0-warning release build.
- The complete configured Test262 `--all --exact`: 42,672/42,672 with 0 gaps; results are unchanged.
- The depth probe: 28/28 vs `cfd230f9`, with 0 lost depth (several cases gained depth).
- Binding fuzz with 8,000 seeds: 0 CHANGED, 0 mode failures.
- Dual debug stress: 2,386/2,386, both with and without `QJS_FORCE_EVAL_EXPOSURE`.
- The Stage 4/5/6 reviewer corpora and fuzzers (`fuzz`, `fuzz2`, `fuzzcb`, `recfuzz`, `fuzzic`,
  `fuzzcall`): 0 semantic diffs.
- A new mixed-type arithmetic and comparison fuzzer, 8,000 seeds: 0 diffs vs `cfd230f9`.

After the merge, the lead ran `compare-qjs` on `main`.

Release x86_64 `dispatch::<false>` measures 20,048 B, within the 21,504 B budget, and the frame shrank
from `subq $456` to `subq $440`.

## Noted for a later task, not Stage 7

The new arithmetic fuzzer surfaced two pre-existing conformance differences vs QuickJS-NG, identical in
`cfd230f9` and `8167d24a`: relational comparison passes the `Symbol.toPrimitive` hint `'default'` where
the specification requires `'number'`, and QuickJS-NG's own `-1n <= -2147483648` result looks wrong. The
Stage 6 reviewer separately saw about 8% of its `fuzzic.py` NG-mode seeds where head and base agree but
differ from QuickJS-NG. None of these are Stage 7 regressions; they need their own triage.
