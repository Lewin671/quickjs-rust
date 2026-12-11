# T083: ES2015+ portfolio coverage

- Status: active.
- Implementation: none.
- Verified at: the coverage audit below was taken at `64bb7ac5`
  (source scan of the 86 non-held-out portfolio cases plus the lead's own
  count of `let`/`const` in the ten development libraries).
- Evidence: [coverage gap](diagnostics/T077-structural-ng-gap/README.md),
  §"portfolio coverage".
- Unresolved: which workload to pin, and whether held-out also needs a case.
- Next action: choose and pin one real ES2015+ library or script for the
  development lane, write its driver, then qualify its per-case band on the
  iMac under the v7 policy.

## Goal

Make the portfolio able to observe post-ES2015 binding idioms, so acceptance
evidence can adjudicate work on them. [T082](T082-structural-ng-gap.md)
decision 3 is the authority for doing this; this task does it.

Success: a pinned, hash-verified third-party workload whose executed hot path
uses `let`/`const` bindings, including a `for (let ...)` loop and a loop-body
`const`, with a qualified per-case instruction band under
`benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v7.json`.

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
