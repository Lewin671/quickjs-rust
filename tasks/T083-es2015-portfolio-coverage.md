# T083: ES2015+ portfolio coverage

- Status: active.
- Implementation: the driver `benchmarks/development/d3-delaunay.js` is on
  `main` but **not wired into any manifest**, because wiring it in needs a new
  policy version (below). It is inert until then.
- Verified at: driver verified at `f3ffb695` on local arm64 -- checksum
  `edf5e468` identical on `qjs --raw` and `quickjs-ng --script`, and again
  through the lane's own `tools.benchmark.development run --blocks 1`
  (candidate `631.4 ms`, NG `464.5 ms`); `./scripts/check.sh` ok with the
  driver present. The coverage audit below was taken at `64bb7ac5`.
- Evidence: [coverage gap](diagnostics/T077-structural-ng-gap/README.md),
  §"portfolio coverage"; the selection record and measurements below.
- Unresolved: whether held-out also needs an ES2015+ case; the v8
  qualification chain has not been run.
- Next action: **unblocked, and now the campaign's critical path** -- it
  gates [T082](T082-structural-ng-gap.md) Stage Iter, whose frozen plan
  needs a portfolio target that exercises the iteration protocol and has
  none in the current 86 (see
  [the Stage Iter attribution](diagnostics/T082-iter/README.md)).
  T082's Stage A1 and Stage Lex were measured
  and merged under v7 on 2026-12-12 (`87245c1e`). First concrete step is
  local and free: on a branch, add the eleventh `d3-delaunay` suite to
  `benchmarks/development-preview.json` (pinned package integrity, license
  review, driver sha256, `expected_checksum` `edf5e468`, and the library
  `files` hashes), and prove it loads with
  `python3 -m tools.benchmark --dry-run`. Only then book phase 1; the chain is
  five serialized `--timing` jobs and roughly a day of host time, so do not
  start it while a shorter job on the critical path is waiting.
  **A tooling change comes first.** An earlier note here said `check.sh` was
  unaffected by the eleventh suite; that was wrong, and so was the check behind
  it. `development_manifest_sha256` is bound by v3 through v7, tests load the
  committed bytes of v3-v6, and `load_policy` validates it against the live
  manifest whatever `live` is -- so `check.sh` does break. Worse, phase 5's
  publisher loads its parent with `live=True`, so **it cannot load v7 while the
  eleventh suite exists**: the additive path is not expressible as written, and
  T057's v2 parent only escaped because it predates the lane. The decided fix,
  its rejected alternatives and the revised order are in
  [the manifest-growth record](diagnostics/T083-manifest-growth/README.md):
  land the tooling change first as its own unit, then the suite entry, then the
  chain, then the entry and v8 together.

## Goal

Make the portfolio able to observe post-ES2015 binding idioms, so acceptance
evidence can adjudicate work on them. [T082](T082-structural-ng-gap.md)
decision 3 is the authority for doing this; this task does it.

Success: a pinned, hash-verified third-party workload whose executed hot path
uses `let`/`const` bindings, including a `for (let ...)` loop and a loop-body
`const`, with a qualified per-case instruction band under
`benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v7.json`.

## Workload selected: `d3-delaunay` 6.0.6 (2026-12-11)

Recorded **before any performance measurement of any candidate**, against the
idiom criteria in "Constraints" alone. No candidate was timed, on either
engine, before this section was written.

Pinned artifact: `dist/d3-delaunay.js`, the non-minified UMD bundle, ISC,
sole dependency `delaunator@5` bundled in. Candidates were scanned for
module format and for the syntax the blind spot is about; counts are of the
exact file that would be executed:

| candidate | size | `for (let/const` | `let` | `const` | `var` | `class` |
|---|---:|---:|---:|---:|---:|---:|
| `d3-delaunay` `dist/d3-delaunay.js` | 48K | 36 | 91 | 188 | **0** | 5 |
| `earcut` `dist/earcut.dev.js` | 42K | 21 | 74 | 94 | **0** | 0 |
| `delaunator` `delaunator.js` | 26K | 13 | 46 | 98 | **0** | 1 |
| `flatbush` `flatbush.js` | 21K | 15 | 45 | 104 | 1 | 1 |
| `rbush` `rbush.js` | 17K | 13 | 29 | 59 | **0** | 1 |
| `highlight.js` `lib/core.js` | 74K | 7 | 30 | 136 | 2 | 12 |
| `mathjs` `lib/browser/math.js` | 638K | 522 | 1395 | 1707 | 180 | 17 |
| `topojson-client` `dist/topojson-client.js` | 14K | 0 | 0 | 0 | 43 | 0 |

Why this one, in order of weight:

1. It is the richest **in-function** ES2015+ surface among the self-contained
   non-minified bundles: `for (let ...)` loops, loop-body `const`, `for-of`,
   classes and iterators, with zero `var`. `mathjs` scores higher on raw
   counts but ships only a minified bundle, which would make any later
   attribution unreadable, and it bundles `decimal.js`, a held-out library.
2. Computational geometry is a workload family the development lane does not
   have (utility, parser, persistent structures, dates, diff, CSV, YAML,
   decimal, physics, graph), so it adds coverage rather than weight to an
   idiom already represented.
3. It is deterministic without `Date`, `Intl` or locale: an integer point set
   in, an index array and cell polygons out.
4. `0` lines of the bundle come from `d3-array`, the held-out d3 case; the two
   packages share no code, so nothing here reads or tunes against held-out.

Realm **top-level** `let`/`const` cannot come from a library: a UMD factory's
top level is a function scope. That axis is carried by the first-party driver,
which declares its own state with top-level `const`/`let` rather than the
`var` the ten existing drivers use.

## Why

Source scan of the 86 non-held-out cases at `64bb7ac5`: only `7/86` contain
`for (let` or a loop-body `const` anywhere, `4/86` show any hot-path hit,
`0/86` cover top-level `let`/`const`, and `0/31` broad and sentinel cases
contain either. Of the ten development libraries, `lodash`, `immutable`,
`moment`, `matter-js` and `big.js` contain zero `let`/`const`; `js-yaml` has
one line. The portfolio therefore evaluates the engine on 2010-era idioms,
where it beats NG, and is close to blind on the idioms where local directional
measurement puts it `1.61x` (`for (let ...)`) to `2.30x` (loop-body `const`)
behind NG inside ordinary functions, and far worse at top level.

## Why this needs policy v8, not an additive band

Every qualified policy binds `development_manifest_sha256`
(`tools/benchmark/layout_policy.py:122`), so an eleventh development case
makes v7 itself unloadable: `load_policy` raises `layout policy development
manifest mismatch`, and `tools/benchmark/tests/test_development.py:111` pins
the suite count at ten. The manifest entry therefore cannot be committed
before the new policy exists -- not even on a branch, since the hook runs
these tests. The driver alone is inert and is committed.

Pin values, so the manifest entry can be rebuilt mechanically:

- package `d3-delaunay@6.0.6`, npm, ISC, evidence
  `https://www.npmjs.com/package/d3-delaunay/v/6.0.6`
- tarball `https://registry.npmjs.org/d3-delaunay/-/d3-delaunay-6.0.6.tgz`
- tarball `sha256` `642eef95edb32cba9b7c7d2d6dc0c201fad3f7ce4f9a45c5c13c0f253b8621d1`
- integrity `sha512-DMQIEvSJhZCB6pwedcXaAlQ+MeKU5LlM2XakKtc73b/VM+RBiI1SRXycOEOKg2jsKj4zZ9F0KGYG6nCGwwWu/g==`
- file `dist/d3-delaunay.js` `sha256`
  `8a77df6ab77345f39106bdf019cb6a2d65209d6bc2cd5d86af79a312806da1b6`
- case id `d3-delaunay/tessellate`, `expected_checksum` `edf5e468`,
  `reference_median_ns` `850000000.0`, `timeout_seconds` `60`

## Qualification chain (iMac, serialized through `scripts/imac-bench.sh`)

The additive development path is the one [T057](archive/T057-development-policy.md)
used for v3 and [T081](archive/T081-cgu1-layout-policy-v7.md) used for v7;
`docs/layout-policy-artifacts.md` owns the artifact contracts. Five phases, in
order, each its own job, every job with `--timing`:

1. `layout_development_a2` over the eleven-case lane, six placements, five
   pairs: freezes the new case's `wall_band` and `instruction_band` envelope.
   New envelopes come only from five-pair A2; longer runs qualify them and
   never widen them.
2. 30-pair development A/A and its automatic power continuation.
3. Sealed 86+1-case 30-block `workers-4` formal A/A.
4. The retained formal case continuation.
5. `layout_development_qualification` publish: replays every input and writes
   `benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v8.json` with its
   actual qualification state. The publisher refuses to transplant bands to a
   new host or recipe, so v8 must keep v7's recipe exactly: only the lane
   inventory changes.

v8 differs from v7 by one case and its bands, so Stage `<= Lex` numbers
measured under v7 stay comparable; T081's "no number converts across the
recipe boundary" rule is about the recipe, which v8 must not touch.

## Measured behaviour of the chosen case

Local arm64, directional, at the Stage 19 head `f3ffb695`, whole process,
`/usr/bin/time -l` retired instructions:

| phase (cumulative) | NG | rust | cumulative | marginal |
|---|---:|---:|---:|---:|
| Delaunay construction + index fold | `1.421B` | `2.570B` | `1.809x` | -- |
| `+ find` with per-iteration closures | `4.964B` | `9.573B` | `1.929x` | `1.977x` |
| `+ for-of` over `neighbors` generators | `5.068B` | `10.077B` | `1.989x` | `4.849x` |
| `+ Voronoi` cells, `contains`, hull | `5.452B` | `10.907B` | `2.000x` | `2.158x` |

At `2.00x` the case would be the worst in the development lane by a wide
margin (`immutable 1.729` is today's worst) and it is the only case that
exercises `for-of`, generators and per-iteration closure capture at all.
Sizing the generator phase is what uncovered
[T082](T082-structural-ng-gap.md) gap 3, the `17x` iteration-protocol cost.

## Constraints

- A real third-party library or script, pinned by version and hash exactly
  like every existing case; never a synthetic micro-case, and never a workload
  chosen or shaped after seeing what it scores.
- Selection criterion is idiom coverage, declared before any measurement:
  executed `let`/`const` bindings, a `for (let ...)` loop, a loop-body
  `const`, and ideally top-level lexical declarations.
- Deterministic, with a closed-form checksum, like the other development
  drivers in `benchmarks/development/`.
- The case ranks in the development lane, so it may select work. Whether
  held-out also needs an ES2015+ case is a separate decision: held-out must
  stay unprofiled, so adding one there buys an unbiased check but cannot
  guide the fix.
- Its band must be qualified before any stage cites it, and no stage already
  in flight may have its baseline changed mid-run.

## Scope

- Allowed paths: `benchmarks/development/`, `benchmarks/development-preview.json`,
  `benchmarks/policies/` (band qualification only), `tasks/`.
- Forbidden paths: `benchmarks/held-out*`.
- Owner boundary: lead.

## Acceptance

- [ ] Workload chosen against the declared idiom criteria, with the reason
      recorded before measuring it.
- [ ] Driver committed, deterministic, checksum verified against QuickJS-NG.
- [ ] Per-case A/A band qualified on the iMac under the v7 policy.
- [ ] The case reports a ratio vs QuickJS-NG in a formal run.

## Verification

`./scripts/check.sh`, a development-lane preview run on both engines to
confirm the checksum agrees, then an iMac qualification job for the band.
