# T078: Clean core architecture consolidation

- Status: closed (completed 2026-12-01); all five consolidation stages implemented, verified, and integrated onto `main`.
- Implementation: Stage 1 (`f5919607` / `75e63c89`: `Runtime`/`Realm` host API, clean CLI/REPL, `--test262-host` isolation, deletion of 14 Rust Test262 loop shims), Stage 2 (`45d8e39e` / `004838d6`: typed Rust internal slots across all built-ins/iterators, `RuntimeGroup` `PromiseJob` queue, `Proxy` weak keys, `is_internal_property_key` removal), Stage 4a (`bdc09d7f` / `c84ad550`: `qjs-parser`/`JSON`/`RegExp`/`StackPolicy` recursion guards, `RuntimeOptions`, interrupt hook), Stage 3 (`cc2c10df` / `3804e0f1`: real `$262.createRealm()`, `GetFunctionRealm`, cross-realm `Symbol` sharing, deletion of 490-line JS shim and `__quickjsRustRealm*` markers), Stage 5a (`5f0a58de` / `eb673fd8`: safe-Rust trial-deletion cycle GC + `WeakTarget` ephemerons/weak tables/finalizers, upstream Test262 weak suites 302/302), Stage 4b (`70992089` / `1c53e684`: explicit heap JS activation stack + single verified 12-byte `RegInst` register VM, deleting all 8 auxiliary accelerators / 78 files / net -45,599 LOC), and Stage 5b (`9fb2a69e` / `22e8f8a6`: primary `Latin1(Vec<u8>) | Wide(Vec<u16>)` `JsString`, direct `StringUnits` `string/` + `regexp/` + `json/`, split ASCII/non-ASCII `AtomDomain`).
- Verified at: `22e8f8a6` via `./scripts/check-context.py`, `CARGO_PROFILE_RELEASE_LTO=false cargo check --release --workspace` (0 warnings), `./scripts/check.sh`, `./scripts/compare-qjs.sh`, and 28/28 `T077-s3a-depth-probe.py` debug+release probes (0 `stack-abort`), 2026-12-01.
- Evidence: [design](../../docs/design/clean-core.md), [architecture](../../docs/architecture.md), [core rebuild](../../docs/design/core-rebuild.md), [retirement](../../docs/design/core-rebuild-retirement.md).
- Unresolved: none in T078; formal iMac 30-block wall/RSS standing, optional `RegCode` scalar optimizer passes, and optional 8-byte `Value` representation follow in [T077](../T077-core-rebuild.md).
- Next action: closed; continue measured optimization and formal iMac baseline comparison under [T077](../T077-core-rebuild.md).

## Goal

Turn `quickjs-rust` into an honest, embeddable, single-VM ECMAScript runtime by
removing test-specific shims, fake NUL-prefixed internal properties, synthetic
JS cross-realm hacks, process-aborting recursion paths, and redundant
accelerator tiers. Target invariants and stage order live in
[clean-core](../../docs/design/clean-core.md).

## Scope

- Allowed paths: workspace crates (`crates/qjs-*`), `scripts/test262-*.sh`,
  `docs/`, `tasks/`, `tests/`.
- Forbidden paths: `third_party/` (read-only).

## Stage checklist and acceptance

- [x] **Stage 1 — Embeddable `Runtime`/`Realm`, clean CLI/REPL, Test262 de-pollution** (`f5919607` / `75e63c89`)
  - Public `Runtime` and `Realm` handles support persistent multi-script and
    module evaluation, global definition/lookup, `scriptArgs` installation
    without source splicing (`let scriptArgs = 42` works), and structured
    `EvalError` constructor names (`throw new Error("RangeError")` reports
    `Error`, not `RangeError`).
  - REPL evaluates against one persistent `Realm` without re-running history.
  - Default realms expose zero `__quickjsRust*` globals; Test262 helpers install
    only via `Realm::install_test262_host()` / `qjs --test262-host`.
  - Deleted the 14 Rust Test262 loop replacements in `test262_host.rs` and
    `emit_quickjs_rust_case_source` in `scripts/test262-*.sh`.
- [x] **Stage 2 — True internal slots (zero `'\0'` fake object properties)** (`45d8e39e` / `004838d6`)
  - Migrated all `\0`-prefixed object/function internal properties across
    `Error`, `Boolean`, `Number`, `BigInt`, `Symbol`, `RegExp`, `DataView`,
    `WeakMap` (including `Proxy` keys), `WeakSet` (including `Proxy` keys),
    `WeakRef`, `FinalizationRegistry` (retaining `cleanup_callback`),
    `DisposableStack`, `Promise`, iterators, and `Array.fromAsync` to typed Rust
    internal state while keeping `size_of::<ObjectData>() == 96`.
  - Deleted `is_internal_property_key`; user `"\0..."` keys enumerate and
    serialize per spec, and JS cannot forge brands or read/mutate internal state.
- [x] **Stage 3 — Real multi-Realm** (`cc2c10df` / `3804e0f1`)
  - Exposed `Runtime::create_realm()` to `$262.createRealm()`, resolved cross-realm
    intrinsics via `GetFunctionRealm` and shared well-known/registered `Symbol`s,
    and deleted the 490-line JS `createRealm` shim plus all `__quickjsRustRealm*`
    and `__quickjsRustDynamicFunctionRealm` hooks (net -1,732 LOC).
- [x] **Stage 4 — Recursion/resource guards and single register VM** (`bdc09d7f` / `c84ad550`, `70992089` / `1c53e684`)
  - Bounded recursion in `qjs-parser`, `json`, `regexp`, and `Vm` (`StackPolicy`
    + `RuntimeOptions` + `Runtime::set_interrupt_handler` + 16 MiB CLI thread;
    28/28 depth probes pass with 0 `stack-abort`).
  - Converged on one explicit heap activation stack (`Vm::callers`) and one
    verified 12-byte `RegInst` register VM (`reg_code.rs`, `reg_lower.rs`),
    deleting all eight auxiliary accelerators (78 files, net -45,599 LOC).
- [x] **Stage 5 — Cycle collection, real weak semantics, and UTF-16 strings** (`5f0a58de` / `eb673fd8`, `9fb2a69e` / `22e8f8a6`)
  - Landed 100% safe-Rust trial-deletion cycle collector (`gc.rs`) + real
    `WeakTarget` ephemeron/weak tables and `FinalizationRegistry` cleanup jobs
    (upstream Test262 weak suites 302/302).
  - Landed primary canonical `Latin1(Vec<u8>) | Wide(Vec<u16>)` `JsString`
    (`size_of::<StringData>() == 56`), $O(1)$ UTF-16 code-unit indexing, and
    direct `StringUnits` execution across `string/`, `regexp/`, `json/`, and
    `AtomDomain`, retiring PUA sentinel UTF-8 runtime strings and `matcher_view`.

## Verification

```sh
./scripts/check.sh
./scripts/compare-qjs.sh
```
