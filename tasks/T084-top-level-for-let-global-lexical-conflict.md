# T084: Top-level `for (let ...)` reported as a global lexical conflict

- Status: active.
- Implementation: none. Diagnosed only; no fix attempted.
- Verified at: reproduced at `8a536148` and still present at `87245c1e`
  (Stage A1 + Lex merge). No gates run for this task yet.
- Evidence: the reproduction below; surfaced during the T082 Stage Lex review,
  recorded in [T082](T082-structural-ng-gap.md) and
  [its evidence](diagnostics/T082-a1-lex/README.md).
- Unresolved: whether the fix belongs in the binding plan's declaration
  classifier or in `$262.evalScript`'s global lexical registration; and
  whether `FreshIterationScope` can then be dropped for top-level
  `for (let ...)`.
- Next action: locate where a top-level loop head's `let`/`const` is
  registered as a *global lexical* declaration, make loop and `switch` block
  scopes register in their own scope instead, and add focused cases for all
  three shapes plus the `$262.evalScript` path.

## Goal

At script top level, `let`/`const` in a `for` head, a `for-of`/`for-in` head,
and a `switch` case block must declare into that construct's own scope, not
into the global lexical environment. Success is the reproduction below
running without error, with no change to genuine redeclaration errors.

## The divergence

At script top level the engine registers these three shapes as global lexical
declarations:

- `for (let x = 0; x < 2; x++) {}`
- `for (const x of [1]) {}`
- `switch (v) { case 1: let x = 1; }`

So a prior top-level `let x = 1` makes a later loop over the same name
collide:

```js
let x = 1;
$262.evalScript("for (let x = 0; x < 2; x++) {}");
// SyntaxError: global lexical declaration x conflicts...
```

This is legal: a loop's per-iteration scope is not the global lexical
environment, and the inner `x` shadows the outer binding. QuickJS-NG accepts
it.

## Why it is filed separately

Identical at `8a536148`, before Stage Lex, so it is **pre-existing** and not
caused by that stage. T082's Stage Lex closed and merged without it, which is
the condition that record set for giving it its own task.

A likely second effect: because the loop head's binding is treated as global
lexical, `FreshIterationScope` probably stays alive for top-level
`for (let ...)` where it should not be needed. Confirm that before and after
the fix; a per-iteration scope that is no longer required is a cost on every
top-level loop.

## Scope

Binding classification and global lexical registration in `qjs-runtime`,
plus focused tests. No parser change is expected: the shapes parse correctly
and the divergence is in how their declarations are classified.

## Verification

1. Focused cases for the three shapes, each with and without a conflicting
   prior top-level `let`, through both direct script evaluation and
   `$262.evalScript`.
2. A `tests/fixtures/compare-qjs/` fixture, since NG's behaviour is the
   reference here.
3. Genuine conflicts must still throw: two top-level `let x` in the same
   scope, and `let x` after `var x`.
4. `./scripts/check.sh` and `./scripts/compare-qjs.sh`.
5. Report whether `FreshIterationScope` is still created for top-level
   `for (let ...)` after the fix.
