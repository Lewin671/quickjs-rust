# T080: Pre-Existing `Object.prototype.toString`, `Object.hasOwn`, and `Array.isArray` Conformance Divergences

- Status: closed-landed
- Implementation: present
- Verified at: `211a6c00` (base `65536028`, 2026-12-19): `cargo test -p qjs-runtime --lib` (2,625/2,625 pass), `./scripts/test262-subset.sh` (5,223/5,223 pass), `./scripts/find-qjsng-gaps.sh --exact --all` on `Object/prototype/toString`, `Object/hasOwn`, `Object/prototype/hasOwnProperty`, `Array/isArray`, `Array/prototype/concat`, `Array/prototype/flat`, `JSON/stringify`, `JSON/parse` (0 gaps across all 8 suites), `./scripts/compare-qjs.sh`, `./scripts/check.sh`, and iMac 30-block formal comparison `20261219T100417Z-t079-t080-formal` vs `d946c14d` (`All87` wall geomean `1.0007x`; `broad` 25 `1.0015x`, `string_slice` `0.9938x`; `sentinel` 6 `0.9974x`, `prototype_method_call` `1.0035x`; `external` 45 `0.9998x`; `development` 11 `1.0043x`).
- Evidence: `crates/qjs-runtime/src/object/{prototype,integrity,enumeration}.rs`, `crates/qjs-runtime/src/value/object.rs`, `crates/qjs-runtime/src/value/object/cold.rs`, `crates/qjs-runtime/src/value/object/tests.rs`, `crates/qjs-runtime/src/property/{mod,prototype}.rs`, `crates/qjs-runtime/src/array/{mod,is_array,species,sequence,flatten}.rs`, `crates/qjs-runtime/src/json/{stringify,parser}.rs`, `crates/qjs-runtime/src/bytecode/{vm_fast_native,vm_fast_native_tests,vm_props}.rs`, `crates/qjs-runtime/src/proxy.rs`, `crates/qjs-runtime/src/typed_array.rs`, `crates/qjs-runtime/src/module/tests.rs`, `tests/fixtures/compare-qjs/object-tostring-hasown-isarray-conformance.js`, `tests/test262/cases/object-tostring-hasown-isarray-conformance.js`.
- Unresolved: none
- Next action: none

## Goal

Close four pre-existing ES2025 conformance divergences catalogued during T077 Stage 18 independent review and lead verification (intentionally not fixed inside Stage 18; the fifth item from that review, `RegExp.prototype.test` ignoring a user-defined `exec`, is already tracked in [T079](archive/T079-regexp-test-exec-override.md)).

## Findings

1. **`Object.create(argumentsObj)` tagged `"[object Arguments]"` (ES2025 20.1.3.6)**:
   - `builtin_to_string_tag` (`crates/qjs-runtime/src/object/prototype.rs:640`) calls `object.to_string_tag()`, which walks the prototype chain, and `ObjectRef::fast_builtin_to_string_tag` (`crates/qjs-runtime/src/value/object/cold.rs:169-204`) mirrors that prototype-walk upgrade in `vm_fast_native.rs:1228`.
   - Per ES2025 20.1.3.6 step 7, `builtinTag` is `"Arguments"` only if `O` itself has a `[[ParameterMap]]` internal slot; an ordinary object inheriting from an `arguments` object must default to `"[object Object]"`.
2. **Proxy prototype under a primitive receiver gets no `get` trap on `Object.prototype.toString` (ES2025 20.1.3.6 step 16)**:
   - When `Number.prototype` / `String.prototype` / `Boolean.prototype` has a `Proxy` in its prototype chain, `Object.prototype.toString.call(prim)` must perform `Get(O, @@toStringTag)` where `O = ToObject(this)` and invoke the Proxy's `get` trap with receiver `O`.
   - Both `property_value_key` on primitive values and `fast_object_prototype_to_string` must honor the Proxy `get` trap (fast path already bails on Proxy prototypes, so the slow-path primitive `Get` must dispatch through the Proxy prototype chain).
3. **`Object.hasOwn(revokedProxy, k)` returns `false` instead of throwing `TypeError` (ES2025 20.1.2.13 / 7.3.12)**:
   - `Object.hasOwn(O, P)` calls `HasOwnProperty(obj, key)` → `O.[[GetOwnProperty]](P)`, which on a revoked Proxy must throw a `TypeError` (ES2025 10.5.5 step 2).
   - Currently `native_object_has_own` (`crates/qjs-runtime/src/object/enumeration.rs:159-187`) calls `own_property_descriptor_key(target, &key, env)?`, which returns `Ok(None)` on a revoked Proxy instead of propagating the `TypeError`.
4. **Same-realm `Array.isArray(otherRealm.Array.prototype)` returns `false` (ES2025 23.1.2.2 / 7.2.2 `IsArray`)**:
   - Repro (verified by lead on `6314c1a6`):
     ```js
     var o = __quickjsRustCreateRealm().global;
     o.Array.isArray(o.Array.prototype)                              // true  (fixed at 6314c1a6 by foreign-callee admission bail)
     Reflect.apply(o.Array.isArray, undefined, [o.Array.prototype])  // true
     Array.isArray(o.Array.prototype)                                // false <- STILL WRONG at 6314c1a6
     o.eval("Array.isArray(Array.prototype)")                        // true  (same object)
     Array.isArray(o.eval("[]"))                                     // true  (plain foreign array fine)
     ```
   - Mechanism at `crates/qjs-runtime/src/bytecode/vm_fast_native.rs:692-698`:
     ```rust
     NativeFunction::ArrayIsArray => match args.first().as_ref().map(|v| v.view()) {
         Some(crate::ValueView::Proxy(_)) => None,
         Some(crate::ValueView::Array(_)) => Some(Value::boolean(true)),
         Some(crate::ValueView::Object(object)) => realm
             .array_prototype()
             .map(|proto| Value::boolean(object.ptr_eq(&proto))),
         _ => Some(Value::boolean(false)),
     },
     ```
   - Stage 18 (`6314c1a6`) fixed only the foreign-callee route (`o.Array.isArray(...)`) because Invariant 3 bails on cross-realm callees. When the **current realm's** `Array.isArray` is called on a foreign realm's `Array.prototype`, admission passes, the argument arrives as `ValueView::Object(object)`, `object.ptr_eq(&proto)` compares against *this* realm's `array_prototype()`, and the fast path returns a definitive `Some(false)` for a condition it cannot actually decide (`IsArray` is realm-agnostic).
   - **Design constraint**: Naively returning `None` for every non-matching `Object` view would give up the hot `Array.isArray({})` fast path. The real fix needs an **object-level array-exotic predicate** (e.g., checking the object's own `is_array_prototype_exotic()` flag directly — and verifying the slow path handles foreign `Array.prototype` identically) rather than a realm-pointer comparison.
   - **Cleanup piggyback in `vm_fast_native.rs` (deferred from Stage 18 because `crates/` was frozen at `6314c1a6`)**:
     - Clarify Invariant 3's header comment that `AdmittedNative` is sealed to the `vm_fast_native` module (module-private, not absolute).
     - Expand/clarify `cross_realm_array_is_array_matches_direct_call_and_reflect` so it covers both foreign-callee and same-realm `Array.isArray(other.Array.prototype)` routes explicitly.

## Scope

- Allowed paths: `crates/qjs-runtime/src/object/`, `crates/qjs-runtime/src/value/object/`, `crates/qjs-runtime/src/property/`, `crates/qjs-runtime/src/array/`, `crates/qjs-runtime/src/bytecode/vm_fast_native.rs`, `tests/test262/`
- Forbidden paths: `third_party/`
- Scope expansion rationale (approved with iMac formal comparison `20261219T100417Z-t079-t080-formal`):
  - `crates/qjs-runtime/src/bytecode/vm_props.rs`: `Vm::try_direct_get_string` previously returned `Some(undefined)` for missing own/inherited data descriptors on `Number`, `Boolean`, `Symbol`, and `BigInt` receivers, bypassing `Proxy` prototypes and accessors on primitive prototype chains; switched to `ordinary_chain_data_value` (matching `String`) so `Proxy` `get` traps fire on primitive property reads and `Object.prototype.toString.call(prim)`. Verified hot-path-neutral on iMac (`broad/string_slice` `0.9938x`, `sentinel/prototype_method_call` `1.0035x`, `All87` `1.0007x`).
  - `crates/qjs-runtime/src/proxy.rs`: `proxy_target_is_array_result` updated to recognize exotic `Array.prototype` targets from any realm per ES2025 7.2.2 `IsArray`.
  - `crates/qjs-runtime/src/value/object.rs`, `crates/qjs-runtime/src/typed_array.rs`, `crates/qjs-runtime/src/module/tests.rs`: removed legacy prototype-walking `Prototype::to_string_tag`, `ObjectRef::to_string_tag`, and `TypedArraySlots::native`, updating test callers to own-tag-only `ObjectRef::own_to_string_tag`.
  - `crates/qjs-runtime/src/json/{stringify,parser}.rs`: routed `JSON.stringify` (including `ValueOwned::Object` `Array.prototype` serialization and replacer validation) and `JSON.parse` reviver through unified `crate::array::is_array`.
  - `tests/fixtures/compare-qjs/object-tostring-hasown-isarray-conformance.js`: added QuickJS-NG differential fixture.

## Acceptance

- [x] `Object.prototype.toString.call(Object.create((function(){ return arguments; })()))` returns `"[object Object]"` on both direct and `.call`/slow paths.
- [x] `Object.prototype.toString.call(prim)` invokes a `Proxy` prototype's `get` trap for `Symbol.toStringTag` per ES2025 20.1.3.6.
- [x] `Object.hasOwn(Proxy.revocable({}, {}).proxy, "a")` (after `revoke()`) throws `TypeError` per ES2025 20.1.2.13 / 10.5.5.
- [x] `Array.isArray(otherRealm.Array.prototype)` returns `true` on both direct fast path and slow/Reflect paths without regressing the `Array.isArray({})` fast path (uses an object-level array-exotic predicate, never `Some(false)` where undecidable).
- [x] Focused unit tests and Test262 cases pass under `./scripts/check.sh` and `./scripts/compare-qjs.sh`.

## Verification

```sh
cargo test -p qjs-runtime
./scripts/compare-qjs.sh
./scripts/test262-subset.sh
./scripts/check.sh
```
