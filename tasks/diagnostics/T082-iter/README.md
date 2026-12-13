# T082 Stage Iter: frozen attribution

The attribution T082 lead decision 4 requires before any Stage Iter runtime
code. It replaces the plan's `~7,000` instructions-per-element figure, which
was a local arm64 profile.

- Instrument: `benchmarks/workloads/iter-attribution.js` and
  `benchmarks/iter-attribution-manifest.json`, attribution-only -- never a
  portfolio case, never cited by a policy, never a gate (T082 decision 5).
  Owner `agy`, lead-verified.
- Authoritative pass: `20261212T094304Z-t082-iter-attribution` on the iMac
  (i7-10700, x86_64), revision `5e73b005`, 16 cases, two engines, 30 blocks,
  exit 0 after 713 s.
- Reference: pinned `quickjs-ng` submodule `f7830186`, built with the
  documented cmake recipe; qjs-rust built with the v7 recipe.
- Agreement gate, run before any number was measured on both hosts: all 16
  cases produce identical checksums on both engines and report `operations`
  equal to the manifest's `operations_per_iteration`. The job aborts
  otherwise.

## Why the authoritative pass had to be x86

AArch64 has eight integer argument registers against x86-64 SysV's six, so
per-element instruction counts do not carry across. Round 2 of the A1 repair
measured `1.00088` on local arm64 for a case this host put at `1.0352`
([A1+Lex record](../T082-a1-lex/README.md)). The arm64 run below is reported
only to show that the structural conclusions are not a host artifact.

## Instructions per element consumed (x86_64, 30 blocks)

| case | qjs-rust | quickjs-ng | rust/NG |
|---|---:|---:|---:|
| `array_index_loop` (floor, no protocol) | 206 | 425 | **0.485** |
| `array_forof_512` | 8,101 | 545 | 14.86 |
| `array_forof_64` | 8,171 | 596 | 13.71 |
| `array_forof_8` | 9,038 | 1,122 | 8.06 |
| `array_forof_var` | 8,101 | 525 | 15.43 |
| `array_forof_let` | 8,101 | 545 | 14.86 |
| `string_forof` | 7,008 | 1,886 | 3.72 |
| `string_forof_astral` | 7,070 | 1,950 | 3.63 |
| `map_forof_entries` | 30,002 | 8,697 | 3.45 |
| `map_forof_keys` | 6,407 | 421 | 15.23 |
| `set_forof` | 6,395 | 422 | 15.15 |
| `generator_forof` | 8,068 | 719 | 11.23 |
| `custom_iterator_forof` | 6,322 | 4,479 | **1.41** |
| `array_spread_call` | 8,399 | 2,299 | 3.65 |
| `array_spread_literal` | 7,012 | 363 | **19.32** |
| `array_destructure` | 10,410 | 2,073 | 5.02 |

## Three findings that decide the stage's shape

**1. The gap is the protocol, not element access.** We are **twice as fast as
NG** on the plain indexed loop (0.485x, 206 against 425 instructions per
element). Yet `for-of` over the same array costs **39.2x** an index read in
qjs-rust against **1.28x** in NG. NG's iteration protocol is nearly free
relative to an index loop; ours is not. Nothing in this gap is about reading
an array element -- Stage A1 round 4 already took that path to 0.7374
instructions against base.

**2. Cost is per-element, not per-loop.** Fitting the three array sizes
(8/64/512 elements per measured iteration, same element total) gives a setup
term of **~7,611** instructions per `for-of` loop and a per-element term of
**~8,086**; the fit predicts the 64-element point within 0.4%. For any loop
over more than one element the per-element term dominates, so optimising
`GetIterator`/`IteratorClose` setup buys almost nothing. The per-step path is
the whole cost.

**3. Our cost barely depends on the iterator kind, and our built-ins are the
worst of them.** Per element, excluding `Map` entries: array built-in 8,101,
generator 8,068, string 7,008, `Map.keys()` 6,407, `Set` 6,395, and a
hand-written JS object with a `next()` closure returning `{value, done}`
**6,322** -- the cheapest. A spread of 1.28x across kinds. NG spans
421 to 4,479, a spread of 10.6x.

That inversion is the important one: **a generic-protocol JS iterator is
cheaper in our engine than our own built-in Array iterator.** Our built-ins
therefore add cost on top of the generic path instead of bypassing it, and the
near-flat profile across kinds puts the cost in the shared per-step machinery,
not in any per-kind iterator implementation.

## Consequence for decision 4's scope

Decision 4 scoped the stage as "an in-dispatch `IteratorStep` that does not
exit the inner loop, plus a fast path per built-in iterator kind (array,
string, `Map`, `Set`, generator) that skips the generic `call_function`, the
per-step argument `Vec` and the string-keyed `"done"` lookup".

Finding 3 says the second clause is aimed at the wrong layer. Five per-kind
fast paths built on the current structure would each re-pay the shared
per-step cost that already makes a plain JS object cheaper than our built-in
array iterator. The first clause is the lever; per-kind fast paths are a
second-order refinement to price separately, after the shared path is fixed.
See the revised scope in [T082](../../T082-structural-ng-gap.md) decision 6.

## Secondary observations

- `map_forof_entries` at 30,002 is the worst absolute cost and runs **two
  nested iteration protocols per entry**: advancing the `Map` iterator
  allocates a 2-element `[k, v]` array, and the destructuring pattern then runs
  `GetIterator` plus two `IteratorStep`s plus `IteratorClose` on that array. A
  fast path for `Map` `for-of` alone leaves the inner destructuring untouched.
- The non-loop consumers are separate ops, not `for-of` bodies:
  `array_spread_literal` (`[...a]`, the worst ratio at 19.32x),
  `array_spread_call` (`f(...a)`), and `array_destructure`
  (`const [x, y, z] = a`, which runs `IteratorClose` on every destructuring
  because the third `next()` still returns `done: false`).
- `array_forof_var` / `_let` / `const` are within 0.01% of each other, so
  Stage Lex's per-iteration binding work is fully separated from what Iter
  owns.
- `string_forof` and `string_forof_astral` differ by 0.9%, so code-point
  iteration costs us essentially nothing extra over BMP; their checksums
  differ, which is the guard that a future fast path has not silently become a
  code-unit iterator.

## Directional arm64 run, for host-independence only

Same instrument, local M1, not evidence: index loop 0.475x, `array_forof_512`
16.25x, `custom_iterator_forof` 1.55x, custom JS object (5,472) again cheaper
than the built-in array iterator (7,479), setup ~6,356 and per-element ~7,466.
Every structural conclusion above holds on both hosts; only the magnitudes
move, by 6-9%.

## The portfolio cannot gate this stage yet, so T083 comes first

A frozen performance unit names its targets as **portfolio case ids**:
`fast_gate.target_ids` and `priority.opportunity_ids` in every plan under
`tasks/performance-units/` are `development/...`, `broad/...` or `sentinel/...`
entries drawn from a generated opportunity queue, and gates come from
`benchmarks/policies/` bands. The attribution manifest is explicitly none of
those -- it is attribution-only and never a gate.

The current 86-case portfolio has no iteration-shaped case. None of the 25
broad cases or 6 sentinels exercises `for-of`, spread or `Map`/`Set`
iteration, and among the ten development drivers only `d3-delaunay.js`
contains a `for-of` at all (three of them, plus one spread); the other ten
drivers have none. The drivers are thin wrappers, so this check does not by
itself prove what the pinned libraries do internally, but it agrees with
[T083](../../archive/T083-es2015-portfolio-coverage.md)'s recorded audit at
`64bb7ac5`, which found `d3-delaunay` the only candidate exercising `for-of`,
generators and per-iteration closure capture at all.

So Stage Iter cannot name a gate target today. Its improvement would be
invisible to acceptance while any regression it caused elsewhere would be
measured -- the worst possible asymmetry for adjudicating it.

**Ordering correction.** T083 is a *prerequisite* for Stage Iter's frozen
plan, not parallel work: add the eleventh `d3-delaunay` suite, qualify policy
**v8**, commit the entry and v8 together, generate a fresh opportunity queue
at that base, and only then freeze Stage Iter's plan with
`development/d3-delaunay/*` among its targets. T082 decision 3 already called
portfolio coverage a correctness-of-measurement repair; this is the concrete
case where skipping it would make a stage unadjudicable.
