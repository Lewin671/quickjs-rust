# T080: Pre-Existing `Object.prototype.toString` and `Object.hasOwn` Conformance Divergences

- Status: active
- Implementation: none
- Verified at: `474a4bee` (2026-12-10, independent review during T077 Stage 18; all three pre-exist on `main` `35c690bd`)
- Evidence: `crates/qjs-runtime/src/object/prototype.rs:581-649`, `crates/qjs-runtime/src/value/object/cold.rs:169-204`, `crates/qjs-runtime/src/object/enumeration.rs:159-187`, `crates/qjs-runtime/src/bytecode/vm_fast_native.rs:1058-1235`
- Unresolved: Three pre-existing spec divergences in `Object.prototype.toString` and `Object.hasOwn` (both slow and fast paths where applicable).
- Next action: Fix each divergence in the slow path first (keeping `vm_fast_native.rs` in lockstep or bailing out to slow path), add focused unit tests and Test262 coverage, and verify with `./scripts/check.sh`.

## Goal

Close three pre-existing ES2025 conformance divergences catalogued during the T077 Stage 18 independent differential review (intentionally not fixed inside Stage 18; the fourth item from that review, `RegExp.prototype.test` ignoring a user-defined `exec`, is already tracked in [T079](T079-regexp-test-exec-override.md)).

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

## Scope

- Allowed paths: `crates/qjs-runtime/src/object/`, `crates/qjs-runtime/src/value/object/`, `crates/qjs-runtime/src/property/`, `crates/qjs-runtime/src/bytecode/vm_fast_native.rs`, `tests/test262/`
- Forbidden paths: `third_party/`

## Acceptance

- [ ] `Object.prototype.toString.call(Object.create((function(){ return arguments; })()))` returns `"[object Object]"` on both direct and `.call`/slow paths.
- [ ] `Object.prototype.toString.call(prim)` invokes a `Proxy` prototype's `get` trap for `Symbol.toStringTag` per ES2025 20.1.3.6.
- [ ] `Object.hasOwn(Proxy.revocable({}, {}).proxy, "a")` (after `revoke()`) throws `TypeError` per ES2025 20.1.2.13 / 10.5.5.
- [ ] Focused unit tests and Test262 cases pass under `./scripts/check.sh` and `./scripts/compare-qjs.sh`.

## Verification

```sh
cargo test -p qjs-runtime
./scripts/compare-qjs.sh
./scripts/test262-subset.sh
./scripts/check.sh
```
