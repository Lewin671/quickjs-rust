# T083: ES2015+ portfolio coverage

- Status: active.
- Implementation: none.
- Verified at: the coverage audit below was taken at `64bb7ac5`
  (source scan of the 86 non-held-out portfolio cases plus the lead's own
  count of `let`/`const` in the ten development libraries).
- Evidence: [coverage gap](diagnostics/T077-structural-ng-gap/README.md),
  §"portfolio coverage".
- Unresolved: whether held-out also needs an ES2015+ case.
- Next action: write the `d3-delaunay` driver (selection recorded below), check
  its checksum agrees on both engines, then qualify its per-case band on the
  iMac under the v7 policy.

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
