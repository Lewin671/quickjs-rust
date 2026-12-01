# Clean core consolidation

Implemented architecture for [T078](../../tasks/archive/T078-clean-core-architecture.md) (`22e8f8a6`). This
consolidates and completes the structural [core rebuild](core-rebuild.md) work
around spec-sound encapsulation, genuine multi-Realm isolation, safe cycle/weak
semantics, Latin-1/UTF-16 strings, and a single verified register bytecode VM.

## Diagnosis at `9d1a4bb5`

Pushing configured Test262 pass counts and isolated benchmark ratios left five
structural defects in `qjs-runtime`, `qjs-cli`, and the Test262 harness:

1. **Fake NUL-prefixed internal slots.** Over fifteen built-in families store
   spec internal slots (`[[PromiseState]]`, `[[PromiseResult]]`, `[[WeakMapData]]`,
   `[[WeakRefTarget]]`, `[[OriginalSource]]`, `[[ErrorData]]`, `[[DataView]]`,
   wrapper data, iterators) as ordinary string properties starting with `'\0'`,
   hidden by `is_internal_property_key` in `value/object.rs`. Legitimate JS
   properties starting with `'\0'` vanish from enumeration and `JSON.stringify`,
   while user JS can forge brands (`Error.isError({["\0ErrorData"]: true})`) and
   read or overwrite internal state (`wm["\0weak_map_entries"]`,
   `p["\0PromiseResult"]`, `r["\0RegExpSource"]`).
2. **Unembeddable host surface and fragile CLI/REPL.** `qjs-runtime` exposes
   only stateless one-shot `eval*` functions with no persistent `Runtime` or
   `Realm` handle. `qjs-cli` splices `var scriptArgs = ...` into user source
   text (breaking `let scriptArgs` and shifting line numbers), guesses error
   types by substring matching on messages, and re-executes all prior REPL
   history from line 1 on every prompt ($O(N^2)$ side effects).
3. **Test262 harness shims and production global pollution.** Every realm
   unconditionally installs 18–26 `__quickjsRust*` globals onto `globalThis`.
   `scripts/test262-baseline.sh` and `test262-subset.sh` replace 14 upstream
   Test262 loop files with 770 lines of dedicated Rust functions in
   `test262_host.rs`, and fake `$262.createRealm()` with a 490-line JS
   `Object.create(globalThis)` shim backed by `__quickjsRustRealm*Prototype` and
   `__quickjsRustDynamicFunctionRealm` special cases across object/call paths.
4. **Unchecked native stack recursion and missing resource guards.** Deep input
   nesting in `qjs-parser`, `JSON.parse`, and non-compact `Vm` calls overflows
   the host thread stack and aborts the process; embedders have no interrupt or
   memory-limit hook.
5. **Eight-accelerator execution zoo (~80k LOC in `bytecode/`).** The general
   stack `Vm`, `vm_numeric_leaf`, `vm_this_property_leaf`, `compact_fn`,
   `numeric_plan`, `wide`, `vm_numeric_mutation_loop`, `typed_loop`, and
   parallel `virtual_object` streams coexist with overlapping admissions and
   handbacks while development wall time remains ~2.3× QuickJS-NG.

## Target invariants

1. **True internal slots.** Spec internal slots live exclusively in typed Rust
   storage (`ObjectData` flags, `ColdPayload` / `ObjectColdData`, and
   `NativeCaptures`), never in `NamedStore`. `'\0'` is an ordinary JS property
   character with zero special filtering.
2. **Persistent `Runtime` and `Realm` embedding API.** `Runtime` owns the shared
   `AtomDomain` and `RuntimeGroup`; `Realm` owns one global environment and its
   intrinsics, supports multi-script and module evaluation, global property
   definition/lookup, structured `EvalError` error-kind/constructor reporting,
   and explicit opt-in `install_test262_host()`. Production realms expose zero
   `__quickjsRust*` bindings.
3. **Real multi-Realm.** Cross-realm `Function`, `Array`, `Object`, and builtin
   constructors resolve intrinsics through the target function's owning `Realm`
   (`GetFunctionRealm`), retiring the JS `createRealm` shim and all
   `__quickjsRustRealm*` / `__quickjsRustDynamicFunctionRealm` property hooks.
4. **Bounded recursion and host guards.** Parser, JSON, RegExp, teardown, and VM
   entry points enforce explicit depth/stack budgets and return structured
   `SyntaxError` / `RangeError` errors without aborting the host process.
5. **Single register bytecode VM.** Execution converges on one explicit
   activation stack and one register bytecode dispatch loop (absorbing T077
   S3d–S4), deleting the eight auxiliary executors before representation/GC
   stages (S5–S7).

## Migration stages

- **Stage 1 — Embeddable `Runtime`/`Realm`, clean CLI/REPL, Test262 de-pollution:**
  land `Runtime` and `Realm`; move `qjs-cli` script args and persistent REPL
  onto `Realm`; isolate Test262 host globals behind `--test262-host` /
  `Realm::install_test262_host()`; delete the 14 Rust loop replacements in
  `test262_host.rs` so Test262 executes real JS.
- **Stage 2 — True internal slots:** migrate all `\0`-prefixed object/function
  internal properties to typed Rust state, fix `WeakMap`/`WeakSet` `Proxy` keys
  and `FinalizationRegistry` callback retention, and delete
  `is_internal_property_key`.
- **Stage 3 — Real multi-Realm:** wire `$262.createRealm()` to
  `Runtime::create_realm()`, complete `GetFunctionRealm` across constructors,
  and delete the 490-line JS realm shim plus all `__quickjsRustRealm*` and
  `__quickjsRustDynamicFunctionRealm` hooks.
- **Stage 4 — Stack/resource guards and single register VM:** enforce parser,
  JSON, and VM recursion guards; land S3d/S3e/S4 unified register VM and delete
  all eight auxiliary accelerators.
- **Stage 5 — Cycle collection and weak semantics:** complete T077 S5–S7
  (compact value header, trial-deletion cycle collector, real ephemerons/weak
  refs, and UTF-16/Latin-1 strings).
