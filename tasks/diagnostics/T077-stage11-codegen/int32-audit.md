# T077 Stage 11.2 — Exhaustive `Int32` Non-Canonical Number Encoding Audit

- **Audited revision**: `1c4c201b` (post-S11.1 repair, prior to writing any S11.2 runtime code)
- **Method**: Mechanical `rg` sweep over `crates/qjs-runtime/src/` (no memory-based omissions).
- **Encoding added in S11.2**:
  - `INT32_TAG = 0xffff_ffff_0000_0000_u64` (top 32 bits `0xffff_ffff`, low 32 bits two's-complement `i32`).
  - Completely disjoint from heap pointers (`bits >> 48 == 0`), immediates (`bits >> 48 == 1`), and canonicalized `f64` (`0x0002_0000_0000_0000..=0x7ff2_0000_0000_0000`, `0x7ffa_0000_0000_0000`, `0x8002_0000_0000_0000..=0xfff2_0000_0000_0000`).
  - Preserves `(bits >> 49) != 0` for **all** numbers (`f64` and `Int32`), `(bits >> 48) == 0` for heap pointers, and `(bits >> 48) != 0` for primitives.
  - Under `--features portable-value`, `RawValue::int32(i32)` stores `Self::Number(f64::from(i))`, making `portable-value` an independent pure-`f64` oracle for differential testing.

---

## Part (a) — Every Place Comparing/Hashing `RawValue` Bits or Using Bit Identity as Equality or Cache/IC Key

Because `RawValue::raw_bits(&self)` is private to `crates/qjs-runtime/src/value/repr/packed.rs`, **no code outside `packed.rs` can inspect `RawValue` bits directly**. Every external consumer goes through the opaque `Value` facade.

### 1. `RawValue` Core Bit-Level Representation (`crates/qjs-runtime/src/value/repr/packed.rs`)

| Location | Mechanism | Pre-S11.2 Assumption | S11.2 Handling of Both `Int32` and `f64` |
| --- | --- | --- | --- |
| `packed.rs:71-75` | `is_valid_encoded_number(bits)` | Accepted only offset-`f64` ranges | Split into `is_valid_encoded_f64(bits)` and `is_valid_encoded_number(bits) = is_valid_encoded_f64(bits) \|\| bits >= INT32_TAG`. |
| `packed.rs:130-132` | `raw_bits(&self)` | Private to `packed.rs` | Unchanged; remains strictly private to `packed.rs`. |
| `packed.rs:208-245` | `is_heap`, `is_primitive`, `is_undefined`, `is_null`, `is_nullish`, `is_debug_poison`, `is_number`, `is_boolean` | `is_number = (bits >> 49) != 0`; `is_heap = (bits >> 48) == 0` | `INT32_TAG >> 49 == 0x7fff != 0` and `INT32_TAG >> 48 == 0xffff != 0`, so all 8 predicates remain exact for both `Int32` and `f64`. Add `is_int32 = bits >= INT32_TAG`. |
| `packed.rs:261-272` | `as_number(&self)` | Assumed `(bits >> 49) != 0` meant offset-`f64` and did `bits.wrapping_sub(DOUBLE_OFFSET)` | **Must update**: decode via `decode_number_unchecked(bits)`: if `bits >= INT32_TAG` return `f64::from(bits as i32)`, else `f64::from_bits(bits.wrapping_sub(DOUBLE_OFFSET))`. |
| `packed.rs:458-477` | `overwrite_if_number`, `add_if_number` | Checked `is_number()` / `as_number()` and wrote `Self::number(...)` | `is_number()` is true for both `Int32` and `f64` (neither owns heap memory); `as_number()` decodes both. Safe; `add_if_number` handles both via `as_number()`. |
| `packed.rs:578-595` | `view(&self)` | Assumed `(bits >> 49) != 0` meant offset-`f64` | **Must update**: decode via `decode_number_unchecked(bits)` so `ValueView::Number(f64)` yields the exact IEEE-754 value for both `Int32` and `f64`. |
| `packed.rs:664-679` | `strict_eq(&self, other)` | Checked `(lb >> 49) != 0 && (rb >> 49) != 0` then offset-`f64` `==` | **Must update**: fast path `(lb & rb) >= INT32_TAG => lb == rb` (no NaN or `-0.0` in `Int32`); mixed/f64 number path `(lb >> 49) != 0 && (rb >> 49) != 0 => decode_number_unchecked(lb) == decode_number_unchecked(rb)` (handles `Int32(3) === 3.0`, `Int32(0) === -0.0`, `NaN !== NaN`). |
| `packed.rs:685-696` | `same_value(&self, other)` | Assumed bit equality (`lb == rb`) was exact `SameValue` for all non-heap values | **CRITICAL UPDATE**: if `lb == rb` return `true` (covers `NaN` vs `NaN`, `Int32(x)` vs `Int32(x)`, `f64` vs identical `f64`); else if `(lb >> 49) != 0 && (rb >> 49) != 0` return `decode_number_unchecked(lb).to_bits() == decode_number_unchecked(rb).to_bits()`. Correctly yields `Object.is(Int32(3), 3.0) == true`, `Object.is(Int32(0), +0.0) == true`, and `Object.is(Int32(0), -0.0) == false`. |
| `packed.rs:700-715` | `same_value_zero(&self, other)` | Checked `lb == rb`, then `(lb >> 49) != 0 && (rb >> 49) != 0` with offset-`f64` `==` | **Must update**: use `decode_number_unchecked(lb) == decode_number_unchecked(rb)` when both are numbers (covers `Int32(3)` vs `3.0` and `Int32(0)` vs `-0.0`; `NaN` vs `NaN` already hits `lb == rb`). |
| `packed.rs:718-737` | `into_owned(self)` | Assumed `bits >= DOUBLE_OFFSET` meant offset-`f64` | **Must update**: decode via `decode_number_unchecked(bits)` so `ValueOwned::Number(f64)` is identical for `Int32` and `f64`. |

### 2. Safe Fallback & Value Facade

| Location | Mechanism | Handling of Both `Int32` and `f64` |
| --- | --- | --- |
| `crates/qjs-runtime/src/value/repr/portable.rs:33-456` | `portable::RawValue` enum | `int32(i)` constructs `Self::Number(f64::from(i))`, `is_int32() -> false`, `as_int32() -> None`, `as_number_pair` yields `NumPair::Float(l, r)`. Preserves pure-`f64` semantics as differential oracle. |
| `crates/qjs-runtime/src/value/mod.rs:129-134` | `impl PartialEq for Value` | Delegates to `self.0.strict_eq(&other.0)`; handles `Int32` vs `f64` automatically. |
| `crates/qjs-runtime/src/value/mod.rs:188-200` | `Value::strict_eq`, `same_value`, `same_value_zero` | Delegate to `RawValue`; handle both encodings. |
| `crates/qjs-runtime/src/value/access.rs:237-303` | `Value::kind`, `view`, `into_owned`, `is_number` | Delegate to `RawValue`; `Int32` reports `ValueKind::Number` and `is_number() == true`. |

### 3. `Map` / `Set` Hashing & Key Canonicalization

| Location | Mechanism | Handling of Both `Int32` and `f64` |
| --- | --- | --- |
| `crates/qjs-runtime/src/value/collection_key.rs:28-49` | `CollectionKey::eq` & `CollectionKey::hash` | `eq` delegates to `Value::same_value_zero`. `hash` matches `self.0.view() -> ValueView::Number(n)` and hashes `f64::to_bits()` (normalizing `NaN` and `-0.0 -> +0.0`), so `Int32(x)` and `f64(x as f64)` hash identically and compare equal. |
| `crates/qjs-runtime/src/value/map.rs:297-303` | `canonical_map_key` | Matches `ValueView::Number(v) if v == 0.0` -> `Value::number(0.0)` (or `Value::int32(0)`, both represent `+0.0`). |
| `crates/qjs-runtime/src/value/set.rs:282-288` | `canonical_set_value` | Same as `canonical_map_key`; normalizes `-0.0` to `+0.0` via `view()`. |

### 4. Constant Pools, Interning, and `switch` / `case` Lowering

| Location | Mechanism | Handling of Both `Int32` and `f64` |
| --- | --- | --- |
| `crates/qjs-runtime/src/bytecode/compiler.rs:735-738` | `const_slot(&mut self, value: Value)` | Appends directly to `self.constants` (no bit-level dedup map). |
| `crates/qjs-runtime/src/bytecode/compiler_expr.rs:301, 1086` | Number literal & loop-bound constant creation | Update to `Value::number_canonical(n)` so exact `i32` constants (excluding `-0.0` and `NaN`, tested via `n.to_bits() == f64::from(n as i32).to_bits()`) are interned as `Int32`. |
| `crates/qjs-runtime/src/bytecode/compiler_control.rs:610` | Constant creation in control flow | Update to `Value::number_canonical(value)`. |
| `crates/qjs-runtime/src/bytecode/compiler_control.rs:405-475` | `compile_switch` / `compile_switch_scoped` | Emits `Op::Binary(BinaryOp::StrictEq)` + `JumpIfFalse` (no jump table keyed on `RawValue` bits). Uses `Value::strict_eq`, which handles `Int32` vs `f64`. |

### 5. Inline Caches (ICs) and Global Binding Caches

| Location | Mechanism | Handling of Both `Int32` and `f64` |
| --- | --- | --- |
| `crates/qjs-runtime/src/bytecode/named_property_cache/constants.rs:18-46` | `ConstantValue::new` / `load` | Keyed by shape/atom, never by `RawValue` bits. Extracts number via `view() -> ValueView::Number(n)` and reloads via `Value::number_canonical(*n)` (or `Value::number(*n)`). |
| `crates/qjs-runtime/src/bytecode/global_binding_cache.rs:294, 523, 629` | Global binding cache loads/stores | Keyed by atom/version, not value bits. Reads numbers via `into_owned()` / `as_number()`, both `Int32`-aware. |
| `crates/qjs-runtime/src/binding/cell.rs:379-430` | `publish_object_number`, `number_if_active_object_route`, `try_update_*_number` | Uses `Value::overwrite_if_number`, `as_number`, `add_if_number`, all `Int32`-aware in `packed.rs`. |

### 6. Array & TypedArray Search, Equality, and `sort`

| Location | Mechanism | Handling of Both `Int32` and `f64` |
| --- | --- | --- |
| `crates/qjs-runtime/src/array/search.rs:52, 60, 143, 173, 180-187` | `Array.prototype.includes`, `indexOf`, `lastIndexOf` | `indexOf`/`lastIndexOf` use `Value::PartialEq` (`strict_eq`). `includes` uses `same_value_zero` via `Value::view() -> ValueView::Number(f64)`. Both handle `Int32` vs `f64`. |
| `crates/qjs-runtime/src/bytecode/vm_fast_native.rs:483, 576` | Fast `Object.is` & `Array.prototype.includes` | Delegates directly to `Value::same_value` and `Value::same_value_zero`. |
| `crates/qjs-runtime/src/typed_array/iteration.rs:226, 247-258` | `TypedArray.prototype.includes`, `indexOf`, `lastIndexOf` | Uses `Value::PartialEq` and `Value::view() -> ValueView::Number(f64)`. Both handle `Int32` vs `f64`. |
| `crates/qjs-runtime/src/array/sort.rs:15-90` | `Array.prototype.sort` / `toSorted` | Converts elements via `to_js_string_with_env` / comparator `to_number_with_env`; never inspects `RawValue` bits. |
| `crates/qjs-runtime/src/operations.rs:61-62, 363-495` | `strict_eq`, `abstract_eq`, relational ops | Delegates to `Value::strict_eq` and `Value::view() -> ValueView::Number(f64)`. Both handle `Int32` vs `f64`. |

### 7. Property-Key Caches, Number-to-String, `JSON`, `Math`, and `TypedArray`/`DataView`

| Location | Mechanism | Handling of Both `Int32` and `f64` |
| --- | --- | --- |
| `crates/qjs-runtime/src/bytecode/vm/inline_data.rs:1584-1617` | `try_fast_to_property_key_for_access` | Uses `array_index_from_value` (fast `Int32 >= 0` + `f64` fallback via `array_index_from_number`). |
| `crates/qjs-runtime/src/bytecode/vm/inline_props.rs:208-286` | `try_fast_get_prop_dense_hot` / `try_fast_set_prop_dense_hot` | Uses `array_index_from_value` (fast `Int32 >= 0` + `f64` fallback). |
| `crates/qjs-runtime/src/number/formatting.rs:1-60`, `prototype.rs:49-145`, `statics.rs:4-30` | `number_to_js_string`, `toFixed`, `toString`, `Number.isInteger`/`isSafeInteger`/`isFinite`/`isNaN` | Consume `f64` via `view()` / `into_owned()` / `this_number_value`; no `RawValue` bit cache. |
| `crates/qjs-runtime/src/json/parser.rs:780`, `stringify.rs:155-445` | `JSON.parse` / `JSON.stringify` | `JSON.parse` creates `Value::number(v)` (all downstream paths accept integral `f64`); `JSON.stringify` reads numbers via `view()`/`to_number_with_env`. |
| `crates/qjs-runtime/src/typed_array/element.rs`, `data_view.rs`, `math/` | `TypedArray` / `DataView` / `Math.*` | Consume `f64` via `to_number_with_env` / `as_number()` / `view()`. |

---

## Part (b) — Every Place Reading `f64` Payload After an `is_number()` / Tag Test

Mechanical `rg "is_number\(" crates/qjs-runtime/src/` found **only 6 call sites outside `value/repr/`**:

1. `crates/qjs-runtime/src/value/access.rs:301-303`: facade `Value::is_number(&self) -> self.0.is_number()` (no payload read).
2. `crates/qjs-runtime/src/bytecode/vm_fast_native.rs:208-216` (`Math.min`): guards `args.iter().all(|v| v.is_number())`, then reads `arg.as_number()` (`Int32`-aware).
3. `crates/qjs-runtime/src/bytecode/vm_fast_native.rs:229-237` (`Math.max`): guards `args.iter().all(|v| v.is_number())`, then reads `arg.as_number()` (`Int32`-aware).
4. `crates/qjs-runtime/src/bytecode/vm_call.rs:1659` (`RegExp.prototype.test` `lastIndex` guard): checks `v.is_number()`, then delegates to `native_regexp_prototype_test` which uses `to_number_with_env` (`Int32`-aware).
5. `crates/qjs-runtime/src/bytecode/vm_call.rs:1789-1791` (`String.fromCharCode` fast path): guards `arguments.iter().all(|v| v.is_number())`, then reads `value.view() -> ValueView::Number(n)` (`Int32`-aware).
6. `crates/qjs-runtime/src/value/repr/number_matrix_tests.rs:72, 99, 254, 318`: unit tests asserting `is_number()` followed by `as_number()`.

Inside `crates/qjs-runtime/src/value/repr/packed.rs`, **all 5 tag-checked numeric decoders** (`as_number`, `view`, `into_owned`, `strict_eq`, `same_value`, `same_value_zero`, plus `overwrite_if_number`/`add_if_number`) are enumerated in Part (a) §1 above and updated together in S11.2. No other site in the entire crate reads an `f64` payload directly from a tagged word.
