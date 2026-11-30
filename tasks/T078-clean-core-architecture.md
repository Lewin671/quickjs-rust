# T078: Clean core architecture consolidation

- Status: active; authorized 2026-11-30 to fix structural shortcuts (fake NUL internal slots, Test262 shims/global pollution, missing `Runtime`/`Realm` host API, fake multi-realm, unchecked stack recursion, and the 8-accelerator zoo).
- Implementation: Stage 1 (`f5919607`, merged at `75e63c89`: `Runtime`/`Realm` host API, clean CLI/REPL, `--test262-host` isolation, deletion of the 14 Rust Test262 loop replacements, zero release warnings) and Stage 2 (`45d8e39e`, merged at `004838d6`: typed Rust internal slots across all built-ins/iterators, `RuntimeGroup` `PromiseJob` queue, `Proxy` weak-collection keys, `is_internal_property_key` removal) integrated onto `main`.
- Verified at: `004838d6` via `./scripts/check.sh`, `./scripts/compare-qjs.sh`, and `CARGO_PROFILE_RELEASE_LTO=false cargo check --release --workspace`, 2026-11-30.
- Evidence: [design](../docs/design/clean-core.md), [core rebuild](../docs/design/core-rebuild.md), [retirement](../docs/design/core-rebuild-retirement.md).
- Unresolved: Stages 3–5 below; pre-existing `switch` case function hoisting and `AsyncIteratorClose` `await return()` from [T077](T077-core-rebuild.md).
- Next action: start Stage 3 (real multi-Realm: wire `$262.createRealm()` to `Runtime::create_realm()`, resolve cross-realm intrinsics via `GetFunctionRealm`, delete the 490-line JS `createRealm` shim and `__quickjsRustRealm*` hooks).

## Goal

Turn `quickjs-rust` into an honest, embeddable, single-VM ECMAScript runtime by
removing test-specific shims, fake NUL-prefixed internal properties, synthetic
JS cross-realm hacks, process-aborting recursion paths, and redundant
accelerator tiers. Target invariants and stage order live in
[clean-core](../docs/design/clean-core.md).

## Scope

- Allowed paths: workspace crates (`crates/qjs-*`), `scripts/test262-*.sh`,
  `docs/`, `tasks/`, `tests/`.
- Forbidden paths: `third_party/` (read-only).
- Owner boundary:
  - Stage 1 (`agent/t078-clean-core/agy`, `worktrees/quickjs-rust/t078-clean-core`):
    `crates/qjs-runtime/src/{lib.rs,host.rs,global.rs,test262_host.rs,module/mod.rs,function/native_kind.rs,native/}`,
    `crates/qjs-cli/src/main.rs`, `scripts/test262-*.sh`, `docs/`, `tasks/`.
  - Stage 2 (`agent/t078-internal-slots/sub1`, `worktrees/quickjs-rust/t078-internal-slots`):
    `crates/qjs-runtime/src/value/object*` and builtin object/iterator modules.

## Stage checklist and acceptance

- [x] **Stage 1 — Embeddable `Runtime`/`Realm`, clean CLI/REPL, Test262 de-pollution**
  - Public `Runtime` and `Realm` handles support persistent multi-script and
    module evaluation, global definition/lookup, `scriptArgs` installation
    without source splicing (`let scriptArgs = 42` works), and structured
    `EvalError` constructor names (`throw new Error("RangeError")` reports
    `Error`, not `RangeError`).
  - REPL evaluates against one persistent `Realm` without re-running history.
  - Default realms expose zero `__quickjsRust*` globals; Test262 helpers install
    only via `Realm::install_test262_host()` / `qjs --test262-host`.
  - Delete the 14 Rust Test262 loop replacements in `test262_host.rs` and
    `emit_quickjs_rust_case_source` in `scripts/test262-*.sh`.
- [x] **Stage 2 — True internal slots (zero `'\0'` fake object properties)**
  - Migrate all `\0`-prefixed object/function internal properties across
    `Error`, `Boolean`, `Number`, `BigInt`, `Symbol`, `RegExp`, `DataView`,
    `WeakMap` (including `Proxy` keys), `WeakSet` (including `Proxy` keys),
    `WeakRef`, `FinalizationRegistry` (retaining `cleanup_callback`),
    `DisposableStack`, `Promise`, iterators, and `Array.fromAsync` to typed Rust
    internal state while keeping `size_of::<ObjectData>() == 96`.
  - Delete `is_internal_property_key`; user `"\0..."` keys enumerate and
    serialize per spec, and JS cannot forge brands or read/mutate internal state.
- [ ] **Stage 3 — Real multi-Realm**
  - Expose `Runtime::create_realm()` to `$262.createRealm()`, resolve cross-realm
    intrinsics via `GetFunctionRealm`, and delete the 490-line JS `createRealm`
    shim plus `__quickjsRustRealm*` / `__quickjsRustDynamicFunctionRealm` hooks.
- [ ] **Stage 4 — Recursion/resource guards and single register VM**
  - Bound recursion in `qjs-parser`, `json`, `regexp`, and `Vm` (structured
    `SyntaxError` / `RangeError`, never host stack abort); add host interrupt
    hook; converge on one explicit activation stack and one register VM,
    deleting all eight auxiliary accelerators ([T077](T077-core-rebuild.md) S3d–S4).
- [ ] **Stage 5 — Cycle collection, real weak semantics, and UTF-16 strings**
  - Complete [T077](T077-core-rebuild.md) S5–S7 (`Value` header, backup cycle
    collector, real weak/ephemeron tables and finalizers, Latin-1/UTF-16 strings).

## Verification

```sh
./scripts/check.sh
./scripts/compare-qjs.sh
```
