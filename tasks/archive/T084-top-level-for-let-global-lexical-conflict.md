# T084: Top-level `for (let ...)` reported as a global lexical conflict

- Status: closed-landed (2026-12-13).
- Implementation: `lexical_declared_names` (`crates/qjs-runtime/src/bytecode/compiler_lexical.rs`) now delegates to `current_scope_lexical_declared_bindings` so child-scoped `for`/`for-in`/`for-of`/`switch` lexical bindings are no longer registered in `Bytecode::global_lexical_names`; `collect_hoisted_locals` (`crates/qjs-runtime/src/bytecode/compiler.rs`) scopes `for_in_left_lexical_names` for Annex B block-function hoisting.
- Verified at: `agent/t084-for-let/agy` (rebased onto `main`); `./scripts/check.sh` (5,176 Test262 subset), `./scripts/compare-qjs.sh` (incl. `tests/fixtures/compare-qjs/top-level-loop-switch-lexical-scope.js`), 1,542/1,542 upstream Test262 across `global-code`/`block-scope`/`switch`/`for`/`for-in`/`for-of` (0 gaps vs QuickJS-NG), and independent review (0 blocking defects).
- Evidence: `crates/qjs-runtime/src/tests/scope_instantiation.rs`, `crates/qjs-runtime/src/bytecode/binding_plan/tests.rs`, `tests/fixtures/compare-qjs/top-level-loop-switch-lexical-scope.js`, and `FreshIterationScope` verified already elided for non-capturing top-level loops before and after the fix (retained for capturing loops).
- Unresolved: none (two pre-existing parser early-error gaps in `qjs-parser/src/statement/control.rs` and strict `$262.evalScript` `var`-vs-global-lexical check in `global.rs:985` were noted as unrelated pre-existing items).
- Next action: none.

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
