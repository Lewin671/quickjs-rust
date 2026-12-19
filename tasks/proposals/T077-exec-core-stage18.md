# T077 Execution-Core Stage 18 — Frozen Proposal (`35c690bd`)

- **Status**: **COMPLETE — `S18.1` + `S18.3` + `S18.4` + the Lead Decision 5 cross-realm admission fix shipped at `6314c1a6`; `S18.2` falsified in-branch; `S17.3` deferred. Certified stage measurement `20261210T065429Z-t077-s18-recert` (`35c690bd -> 6314c1a6`): development `0.98165i / 0.98161w`, external `0.99134i / 0.99276w`, broad `0.99931i`, sentinel `0.99740i`, 86-case portfolio `0.99294i / 0.99259w`, `0/86` cases above their own `instruction_band` and `0/86` above their own `wall_band`. Held-out (same job, rule `six-layout-persistence-v4`) lane `0.97979w` against its `1.01869` ceiling at `0.97361i`, `9/9` programs pass, no failures, no missing cases, no events.**
- **Frozen base**: `35c690bd1b8d09419c824f43db3fa23118e7175c` (`main` after Stage 17 merge `105e8f25` and dispatch-span bookkeeping fix `35c690bd`).
- **Branch**: `agent/t077-exec-core-s18/agy`.
- **Fresh attribution**: [Stage 18 fresh attribution](../diagnostics/T077-stage18-attribution/README.md) and [summary.json](../diagnostics/T077-stage18-attribution/summary.json).

---

## 1. Strategic Objective & Findings Governing Stage 18

Stage 17 landed `S17.1` (`TypedArray`) and `S17.4-r1` (`diff/compare`, `papaparse`, `graphlib`) at `Dev10 0.9829i / 0.9842w`, `Ext45 0.9927i / 0.9927w`, `Portfolio 0.9942i / 0.9952w`, and `Held-out 0.9945w / 0.9911i` (`9/9` pass).

Fresh `35c690bd` attribution settles all three carry-forward hypotheses and uncovers higher-leverage zero-`unsafe` targets on the four slowest remaining Development workloads (`immutable/persistent`, `meriyah/parse`, `lodash/transform`, `moment/dates`) plus `jetstream3/cdjs`:

1. **Hypothesis 1 (`S17.3` `HeapRc` hot slab) — reach ceiling is only `29.72%`**: Dev10 still allocates `33.65M` blocks (`0.9982×` vs `b4aaa565`), but all 8 `HeapRc<T>` types combined account for only `10.00M` (`29.72%`, `~1.1%` gross / `~0.5–0.8%` net Dev10 CPU ceiling) while requiring `unsafe`, Miri strict-provenance + tree-borrows, ASan, Cycle-GC integration, and RSS risk. Meanwhile `44.64%` (`15.02M`) of Dev10 allocations are `<= 32 B` `std` backing buffers, led by `~4.65M` short Latin-1 `JsString` `Vec<u8>` allocations (`96.9%` of non-empty strings are `<= 22 B`) that can be eliminated outright with **zero `unsafe`** and **lower RSS** (`S18.2`). **S17.3 is deferred.**
2. **Hypothesis 2 (`DIRECT_MUTABLE_UPVALUES` split out of `prepare_full_frame_into_storage`) — falsified**: Called only `555,956` times in Dev10 (`0.64%` CPU on `b4aaa565`, `<= 0.03%` ceiling) and **exactly `2` times** in `jetstream3/hash-map` (proving `hash-map`'s `1.0013i` in S17.4-r1 was `cgu=16` CGU drift inside the `1.0069` band). **Dropped.**
3. **Hypothesis 3 (`codegen-units=1` recipe migration) — infrastructure decision (`S18.0`, opt-in)**: Eliminates `cgu=16` pre-link CGU-collision drift (`771 -> 61` changed symbols) and trims `-23` / `-58` spills in `run_frame_dispatch::<false>` / `Vm::dispatch::<false>`, but per `docs/performance-workflow.md:162` requires `+19 s` build time, a multi-hour fresh iMac A/A calibration, a new policy artifact version (`fat1-layout-v1`), and breaks comparability with all Stage ≤ 17 figures. `tools/benchmark/build_cache.py` stays untouched unless the lead explicitly authorizes `S18.0`.
4. **Top measured opportunity on `35c690bd`**: Fast-frame materializations (`4,719,197` in Dev10 / `8.91M` frames; `1,947,626` in Ext45; `~7.4%` Dev10 CPU) are heavily concentrated in **three zero-`unsafe`, `+0 B`-dispatch mechanisms**:
   - `CallResolved` native misses (`1.37M` Dev10 — **`1.19M` from `Function.prototype.call` alone!** — plus **`597k` `String.prototype.localeCompare` in `cdjs`**),
   - non-number `Binary::Instanceof` (`327k` `moment`) + captured `StrictEq`/`StrictNe` (`836k` `lodash`/`immutable`/`js-yaml`),
   - `FAST_CALL_SLOPPY_DIRECT` (`403k` `meriyah`/`moment`) + `meriyah` `FunctionPrologueEnd` (`168k`).

---

## 2. Frozen Sub-Step Plan & Ordering

Every runtime sub-step below introduces **zero `unsafe`**, keeps **`run_frame_dispatch::<false>` at `+0 B` (`ident=True`)**, and has an independent **`1 + 1` attempt budget** (1 initial attempt + at most 1 repair round; revert cleanly in-branch on miss).

### Optional Infrastructure Boundary: `S18.0` — `codegen-units=1` Recipe Migration (Declined for Now — Separate Unit)
- **Disposition (Lead Decision 1)**: Declined for Stage 18. Policy artifacts in `benchmarks/policies/` are produced by a qualification pipeline (`layout_policy.py`, `layout_qualification.py`, `layout_held_out_policy.py`) that replays frozen estimator inputs and hash-checks against the parent policy, so qualifying `fat1-layout-v1` is a separate infrastructure unit whose first step is reading that pipeline to determine whether a fresh A/A on this host suffices with repository fixtures. `tools/benchmark/build_cache.py` stays untouched; Stage 18 (`S18.1`–`S18.4`) runs under `benchmarks/policies/imac-x86_64-rust1.95-fat16-layout-v6.json`.

### `S18.1` — In-Dispatch `vm_fast_native` Expansion (`Function.prototype.call` Forwarding + Pure Hot Natives)
- **Files**: `crates/qjs-runtime/src/bytecode/vm_fast_native.rs` (+ focused unit tests).
- **Mechanism**:
  1. Admit `NativeFunction::FunctionPrototypeCall` to `eval_fast_native_in_place` **strictly when** the resolved `this` is a plain non-bound, non-constructor `Function` whose `native` variant is re-checked against `eval_fast_native_in_place`'s own pure zero-re-entry whitelist (forwarding `args[0]` as `this_val` and `&mut args[1..]` as arguments — immediately capturing `Object.prototype.hasOwnProperty.call` and `Object.prototype.toString.call`). Bail (`return None`) on bound functions, Proxies, revoked proxies, and any callable not directly admitted by `eval_fast_native_in_place`'s whitelist; state this forwarding dependency explicitly in `vm_fast_native.rs`'s module header alongside R2.
  2. Admit `NativeFunction::ObjectPrototypeToString` strictly for primitives (`undefined`, `null`, `boolean`, `number`, `string`, `symbol`, `bigint`) and ordinary/array/function/date/regexp/map/set objects whose receiver and prototype chain carry **no** `Symbol.toStringTag` property, and **return `None` (bail to slow path) the moment the receiver or any prototype-chain link is a Proxy, module namespace, typed-array exotic, or any object with interceptors** — zero JS getter/trap re-entry.
  3. Admit `NativeFunction::StringPrototypeLocaleCompare` for plain Latin-1/ASCII strings with 0 or 1 string argument and no options/locales (matching the engine's existing `localeCompare` code-unit ordering), plus `NativeFunction::StringPrototypeToUpperCase` (ASCII fast path) and `NativeFunction::DateUtc` (finite numeric arguments).
  4. Preserve Stage 17 R2's module invariant verbatim: **zero JS VM re-entry on any admitted path**.
- **Evidence & predicted effect**: Targets **`~1.25M` Dev10 `CallResolved` materializations** (`moment 974k`, `js-yaml 119k`, `lodash 81k`, `immutable 75k`) + **`596,718` `cdjs` materializations** (`69%` of all `cdjs` materializations). Predicted: **Dev10 `-1.5% to -3.0%` instructions**, **External `cdjs` `-5% to -10%` instructions**, `Ext45 <= 0.998i`.
- **Pre-committed gates (`1 + 1` budget)**:
  - Local `x86_64` ASM pre-gate: `run_frame_dispatch::<false>` **`ident=True` (`+0 B`)**, `try_binary_slow` **`ident=True`**.
  - Screen (6-offset `layout_variants` × 3 pairs, Dev10 + target External + controls; full 86-case portfolio at stage acceptance):
    - `Dev10` instructions **`<= 0.995`** (re-derived in Lead Decision 2 before screening: `365,481 / 4,719,197 = 7.74%` of the `~7.4%` materialization cost = `0.573%`, plus `80,097` `u32`-key `hasOwnProperty` calls in `lodash/transform`),
    - `Ext` instructions **`<= 1.000`** with `jetstream3/cdjs <= 0.960i`,
    - `Broad+Sent` instructions **`<= 1.000`** (unresolved within `±0.2%`),
    - Per-case instructions: **`0` cases above binding `policy['cases'][name]['instruction_band']`** (`1.0069` for 84 cases; `1.0121` `audio-beat-detection`; `1.0163` `regexp-dna`),
    - Per-case wall: no case above binding `policy['cases'][name]['wall_band']`.
- **Falsification**: If `Function.prototype.call` in `moment`/`lodash`/`js-yaml`/`immutable` mostly targets non-whitelisted JS functions or objects with `Symbol.toStringTag`, `in_dispatch_fast_frame_materializations` will drop `< 500k` and `Dev10` instructions will stay `> 0.990`.

### `S18.2` — Inline Short Latin-1 `UnitStorage` (`<= 22 B`) in `JsString` & `JsStringBuilder`
- **Files**: `crates/qjs-runtime/src/value/js_string.rs` (and string helper callers if any; zero `unsafe`).
- **Mechanism**:
  1. Replace `UnitStorage { Latin1(Vec<u8>), Wide(Vec<u16>) }` (`24 B`) on immutable `StringData` with `UnitStorage { InlineLatin1 { len: u8, buf: [u8; 22] }, Latin1(Box<[u8]>), Wide(Box<[u16]>) }`, enforcing `const { assert!(std::mem::size_of::<UnitStorage>() == 24); assert!(std::mem::size_of::<HeapBox<StringData>>() == 72); }` at compile time.
  2. Give `JsStringBuilder` an inline `[u8; 22]` fast buffer that spills to `Vec<u8>` only when length exceeds 22 or widens to UTF-16, eliminating the temporary builder `Vec<u8>` allocation as well.
  3. Zero `unsafe`; all slice access uses safe `&buf[..usize::from(len)]` (or `len <= 22` bounded slice).
- **Evidence & predicted effect**: `StringData::from_storage` runs `4,928,455` times in Dev10 (`96.9%` of non-empty strings, `~4.65M`, are Latin-1 `<= 22 B`). Eliminates **`~4.65M` (`13.9%` of all Dev10) heap allocations + frees** (`~2.35M` / `25.5%` in `diff/compare`, `~585k` `papaparse`, `~550k` `moment`, `~490k` `js-yaml`, `~240k` `big.js`) and 1 pointer indirection per short-string read/hash/eq. Predicted: **Dev10 `-1.0% to -2.0%` instructions**, **lower per-case RSS** (`<= 1.00×` on string-heavy cases).
- **Pre-committed gates (`1 + 1` budget)**:
  - Local `x86_64` ASM pre-gate: `run_frame_dispatch::<false>` **`ident=True` (`+0 B`)**, `size_of::<HeapBox<StringData>>() == 72` unchanged.
  - `QJS_ALLOC_COUNTERS` pre-gate: Dev10 `block_allocs` drops **`>= 4.0M`** (`>= 12%`) vs `S18.1` head.
  - Screen (6-offset `layout_variants` × 3 pairs): `Dev10` instructions **`<= 0.992`** vs `S18.1`, `Ext` and `Broad+Sent` instructions **`<= 1.000`** (unresolved within `±0.2%`), **`0` cases above binding `instruction_band`**, per-case RSS **`<= 1.02×`**.
- **Falsification**: If extra `match` branching in `StringUnits` / `as_units()` offsets the eliminated `4.65M` alloc/free pairs, Dev10 instructions will miss `<= 0.992` despite the `>= 4.0M` allocation drop.

### `S18.3` — Non-Number `Binary::Instanceof` + Low-Spill Captured `StrictEq`/`StrictNe` Materialization Elision
- **Files**: `crates/qjs-runtime/src/bytecode/vm/inline_data.rs`, `crates/qjs-runtime/src/bytecode/vm/inline_compare.rs`, `crates/qjs-runtime/src/operations.rs` (zero `unsafe`).
- **Mechanism**:
  1. Handle ordinary `Binary::Instanceof` inside `try_non_number_binary_fast` via a `#[cold] #[inline(never)]` helper (admitting non-proxy `Function` RHS with ordinary own data `.prototype` and no `Symbol.hasInstance` property anywhere on RHS's prototype chain; **returning `None` — meaning "not handled, fall through to the existing path", never the JS value `false`** — if `Symbol.hasInstance` is present or the moment any chain walk hits a Proxy, module namespace, typed-array exotic, or any object with interceptors; zero JS re-entry, never touches `try_binary_slow`).
  2. Handle captured non-number `StrictEq` / `StrictNe` in `try_binary_slow` and `try_compare_jump_false_general` via a **4-argument** `#[cold] #[inline(never)]` helper `(regs, active, meta, packed_inst: u64)` so the caller needs zero outgoing stack-argument slots (explicitly avoiding Stage 17 S17.0's 7–8-arg `subq 72->104 / rbp 80->141` regression).
- **Evidence & predicted effect**: Targets **`~1.16M` (`24.6%`) of Dev10 materializations** (`lodash 562.5k` `Binary::StrictNe`, `moment 326.4k` `Binary::Instanceof`, `immutable 150.0k` `CompareJumpFalse::StrictNe` + `100.0k` `Binary::StrictEq`, `js-yaml 19.6k` `CompareJumpFalse::StrictEq`). Predicted: **Dev10 `-1.0% to -2.0%` instructions** (`lodash`, `immutable`, `moment`, `js-yaml`).
- **Pre-committed gates (`1 + 1` budget)**:
  - **Hard local `x86_64` ASM pre-gate (MUST pass before any iMac screen)**: `run_frame_dispatch::<false>` **`ident=True` (`+0 B`)**, `try_binary_slow` **`subq <= 72` and `rbp <= 80`** (no spill growth vs `35c690bd`!), and numeric-only paths inside `try_binary_slow` incur `+0` extra instructions.
  - Screen (6-offset `layout_variants` × 3 pairs, explicitly including `broad/global_read`, `broad/top_level_function_call`, `3d-morph`): `Dev10` instructions **`<= 0.992`** vs `S18.2`, `Ext` and `Broad+Sent` instructions **`<= 1.000`** (unresolved within `±0.2%`), **`0` cases above binding `instruction_band`** (and `broad/global_read <= 1.002i` to prove S17.0's numeric regression did not recur).
- **Falsification**: If the 4-argument helper still pushes `try_binary_slow` past `subq 72 / rbp 80` or regresses `global_read` above `1.002i`, drop the captured `StrictEq`/`StrictNe` half in the repair round and keep only `Binary::Instanceof` in `try_non_number_binary_fast` (`326.4k` materializations in `moment` with `try_binary_slow` `ident=True`).

### `S18.4` — In-Dispatch `FAST_CALL_SLOPPY_DIRECT` + `FunctionPrologueEnd` Elision (`meriyah` / `moment`)
- **Files**: `crates/qjs-runtime/src/bytecode/vm_call_fast.rs`, `crates/qjs-runtime/src/bytecode/vm/unchecked/fast_frame.rs`, `crates/qjs-runtime/src/bytecode/reg_lower/operand_resolve.rs` (zero `unsafe`; respects protected slot-indexed / shared-upvalue binding model — no name-keyed cache).
- **Mechanism**:
  1. Admit `FAST_CALL_SLOPPY_DIRECT` (`k0x05`, `403,396` Dev10 fallbacks: `meriyah 246k`, `moment 144k`) to `FAST_CALL_IN_DISPATCH` when `has_initialized_mutable_upvalues() || tpl.initialized_mutable_cells == 0`, reusing the existing `DIRECT_MUTABLE_UPVALUES` in-dispatch frame setup (sloppy-global fallback ops already bail to `Vm::dispatch` on miss; slot/shared-cell identity preserved verbatim).
  2. Tighten `elide_prologue_end` in `reg_lower` to elide `Op::FunctionPrologueEnd` for non-generator functions when `arguments_body_copy.is_none()` and `enter_function_body()` has no remaining side effect (or initialize `link_frame_write_capabilities` at frame entry on non-default-param functions), removing **`167,700` `FunctionPrologueEnd` materializations in `meriyah/parse`**.
- **Evidence & predicted effect**: Directly targets `meriyah/parse` (`1.71×` NG: `246k` `k0x05` + `168k` `FunctionPrologueEnd`) and `moment/dates` (`1.47×` NG: `144k` `k0x05`). Predicted: **Dev10 `-0.8% to -1.5%` instructions** (`meriyah/parse`, `moment/dates`).
- **Pre-committed gates (`1 + 1` budget)**:
  - Local `x86_64` ASM pre-gate: `run_frame_dispatch::<false>` **`ident=True` (`+0 B`)**.
  - Protected binding verification: dual debug stress (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1` with and without `QJS_FORCE_EVAL_EXPOSURE=1`) + focused tests pinning sloppy-global fallback inside in-dispatch calls and parameter-expression/closure-capture `FunctionPrologueEnd` semantics.
  - Screen (6-offset `layout_variants` × 3 pairs): `Dev10` instructions **`<= 0.994`** vs `S18.3` (`meriyah/parse <= 0.975i`), `Ext` and `Broad+Sent` instructions **`<= 1.000`** (unresolved within `±0.2%`), **`0` cases above binding `instruction_band`**.
- **Falsification**: If `meriyah`'s `167.7k` `FunctionPrologueEnd` sites genuinely require parameter-expression body-scope separation (`arguments_body_copy.is_some()` or active closure link-after-default), keep only the `FAST_CALL_SLOPPY_DIRECT` half if it alone clears `Dev10 <= 0.995i`.

---

## 3. Stage-Level Acceptance Contract & Binding Policy Gates

All Stage 18 acceptance measurements are owned and serialized by the lead on the iMac against base `35c690bd` (under `benchmarks/policies/imac-x86_64-rust1.95-fat16-layout-v6.json`, or `fat1-layout-v1.json` if `S18.0` runs first):

1. **Full 86-case portfolio per-case instruction gate (mandatory for stage acceptance)**: **`0/86`** cases above their binding `policy['cases'][name]['instruction_band']` (`1.0069` for 84 cases; `1.0121` `audio-beat-detection`; `1.0163` `regexp-dna`). Figures in `(1.001, band]` are unresolved, never auto-fail and never claimed as wins.
2. **All four lanes `< 1.000` on instructions** (Development, External, Broad, Sentinel; plus 86-case Portfolio `< 1.000` instructions), with wall never exceeding the binding lane ceilings (`broad 1.0168`, `sentinel 1.0187`, `development 1.0093`, `external 1.0058`, `portfolio 1.0068`) or per-case `wall_band` (`1.0501–1.1132`).
3. **Held-out acceptance** (lead-only, untouched by author): adjudicated on **wall** under `six-layout-persistence-v4` against the `1.0187` lane ceiling, `9/9` pass, zero failures, zero events. Held-out instructions are reported for diagnostics only and are **not** a standalone gate (`layout_rule.py:173-175` uses instructions only together with a wall excess above `B_i`; Stage 16 passed at `0.9966w / 1.0004i`).
4. **Correctness & safety**: `./scripts/check.sh`, debug + release + ASan `./scripts/compare-qjs.sh` (`352/352`), Miri (`bytecode::vm::unchecked`), dual debug binding/poisoning stress, recursion depth probe, complete configured Test262 (`QJS_CLI_PROFILE=release QJS_AGENTS=1 --exact --all`: `42,672/42,672`, `0` gaps), and independent review (different model, not the author).

---

## 4. Explicitly Dropped / Deferred Items

| Candidate | Disposition | Evidence on `35c690bd` |
| --- | --- | --- |
| `DIRECT_MUTABLE_UPVALUES` split out of `prepare_full_frame_into_storage` | **Dropped** | Only `555.9k` calls in Dev10 (`0.64%` CPU, `<= 0.03%` ceiling) and `2` calls in `hash-map`. |
| `S17.3` `unsafe` library-level `HeapRc<T>` slab | **Deferred** | Reaches only `29.72%` of Dev10 allocs (`~1.1%` gross / `~0.5–0.8%` net ceiling) vs `unsafe`/Miri/ASan/Cycle-GC/RSS cost; `S18.2` eliminates `13.9%` of all allocs with zero `unsafe` and lower RSS. |
| In-dispatch `RegOp::New` fast path (`1.21M` mat: `raytrace 717k`, `cdjs 198k`, `immutable 103k`, `moment 96k`, `hash-map 90k`) | **Deferred to Stage 19** | High upside, especially External, but touches `dispatch.rs` (`run_frame_dispatch::<false>`); Stage 18 stays strictly `+0 B` dispatch. |
| `moment/dates` `Entries::Mono` `stale_ver` thrash (`1.30M` misses, `720k` overwrites) | **Deferred to Stage 19** | Needs focused object-creation / layout-sharing diagnosis on `moment`'s ephemeral objects before designing an IC change. |
| `meriyah` `k0x03` (`139k` calls) & `immutable` `k0x01` (`209k` calls) | **Deferred to Stage 19** | Follow-up once `S18.4` (`k0x05` + `FunctionPrologueEnd`) is measured. |

---

## 5. Lead Decision 1 Amendments & Implementation Log

### Lead Decision 1 (`35c690bd`, before `S18.1` code)
- **Approved plan & order**: `S18.1 -> S18.2 -> S18.3 -> S18.4` under `benchmarks/policies/imac-x86_64-rust1.95-fat16-layout-v6.json`, each with its own `1+1` budget and written falsification criteria.
- **Declined for now**: `S18.0` (`codegen-units=1` requires inspecting the policy qualification pipeline `layout_policy.py` / `layout_qualification.py` / `layout_held_out_policy.py` as a separate unit before any calibration) and `t077-s18-attr` (NG-gap refresh can ride along with a later job).
- **Deferred (not dropped)**: `S17.3` (`HeapRc<T>` slab) — if `S18.2` lands, re-derive its remaining reach on the new allocation profile before Stage 19 ranks it.
- **Four required amendments recorded above**:
  1. Struck held-out instructions as a standalone gate (repo rule `six-layout-persistence-v4` adjudicates held-out on wall; Stage 16 passed at `0.9966w / 1.0004i`).
  2. Unambiguously specified that `S18.3` `Binary::Instanceof` bails mean `None` ("not handled, fall through to the existing path"), never the JS value `false`.
  3. Required every `Symbol.toStringTag` (`S18.1`) and `Symbol.hasInstance` (`S18.3`) prototype-chain walk to return `None` immediately on Proxy, module namespace, typed-array exotic, or any object with interceptors.
  4. Required `Function.prototype.call` forwarding to re-check the resolved target against `eval_fast_native_in_place`'s own whitelist (bailing on bound functions, Proxies, revoked proxies, and non-whitelisted callables) and state that dependency in `vm_fast_native.rs`'s module header alongside R2.

### `S18.1` Pre-Screen Local Verification (`35c690bd` base, before iMac screen)
- **Implementation**:
  - `crates/qjs-runtime/src/bytecode/vm_fast_native.rs`: updated module header with Invariant 1 (zero JS VM re-entry) and Invariant 2 (`Function.prototype.call` forwarding dependency); folded single-hop `FunctionPrototypeCall` forwarding (plain, non-bound, non-constructor, same-realm native targets only) into `eval_fast_native_in_place`'s jump-table loop; added `ObjectPrototypeToString` (`fast_object_prototype_to_string`, bailing immediately on Proxy, module namespace exotic, typed-array exotic, accessor `Symbol.toStringTag`, or mutated primitive prototype chain), `StringPrototypeLocaleCompare` (ASCII strings, `<= 1` non-undefined arg), `StringPrototypeToUpperCase` (ASCII via `crate::string::ascii_case`), `DateUtc` (`crate::date::fast_date_utc`), and zero-allocation `u32` numeric-key support in `ObjectPrototypeHasOwnProperty` / `ObjectHasOwn` (`80,097` calls in `lodash/transform`).
  - Minimal `pub(crate)` helpers in `value/object/cold.rs`, `date/constructor.rs`, `date/mod.rs`, `string/prototype/case.rs`, `string/prototype/mod.rs`, `string.rs`. Zero new `unsafe`.
- **Local `x86_64` ASM pre-gate** (exact `tools/benchmark/build_cache.py:43-58` `cgu=16` recipe, measured on **local `aarch64-apple-darwin` host cross-compiling `x86_64-apple-darwin`, `rustc 1.95.0 / LLVM 22.1.2`** against clean `git archive 35c690bd`):
  - `run_frame_dispatch::<false>`: `3,465` non-pad insns / `14,856 B` exact (`14,864 B` padded), `subq 152 / rbp 253` -> **`ident=True` (`+0 B`)**.
  - `run_frame_dispatch::<true>`: `3,586` insns / `15,232 B` exact (`15,232 B` padded), `subq 120 / rbp 236` -> **`ident=True` (`+0 B`)**.
  - `Vm::dispatch::<false>`: `959` insns / `4,048 B` exact (`4,048 B` padded), `subq 376 / rbp 227` -> **`ident=True` (`+0 B`)**.
  - `try_binary_slow`: `1,136` non-pad insns / `4,808 B` exact (`4,816 B` padded), `subq 72 / rbp 80` -> **`ident=True` (`+0 B`)**.
  - `eval_fast_native_in_place`: `3,675i / 14,178 B` (`subq 184 / rbp 272`) -> `5,173i / 17,046 B` (`17,056 B` padded, `subq 184 / rbp 282`, `+0 B` stack frame).
- **Correctness & fast checks**: `cargo test -p qjs-runtime` (`2,473/2,473` pass, incl. 4 new `vm_fast_native` test suites covering `Function.prototype.call`, `Object.prototype.toString` tags/Proxies/exotics/module-namespace/typed-array/cross-realm, `localeCompare`, `toUpperCase`, `Date.UTC`), `QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1` (`10/10` pass), `./scripts/compare-qjs.sh` (`352/352` pass), `./scripts/test262-subset.sh` (`5,176/5,176` pass), `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `./scripts/check-file-size.sh`.
- **Local `perf-counters` & directional `aarch64` pre-check (pre-screen finding)**:
  - `external/jetstream3-js-subset/cdjs`: fast-frame materializations `862,250 -> 284,737` (**`-577,513`**, `-67.0%`); directional `aarch64` instructions **`0.8790i`** (`-12.10%`).
  - `Dev10`: fast-frame materializations `4,719,197 -> 4,353,716` (**`-365,481`**, `-7.74%`); directional `aarch64` instructions **`0.9934i`** (`js-yaml/document 0.9606i`, `moment/dates 0.9836i`, `lodash/transform 0.9905i`, `meriyah/parse 0.9982i`, other 6 cases `1.0000–1.0008i`).
  - **Pre-screen falsification diagnosis**: Dev10 materializations dropped `365k` rather than `> 500k` because `CALL_STATS` shows **`743,943` of `moment/dates`'s `Function.prototype.call` calls target `Array.prototype.some`** (a JS-callback native) and **`150,005` in `immutable/persistent` target a JS function `<anon>`** — neither of which can legally enter `vm_fast_native`'s zero-re-entry whitelist. Reported transparently to lead before queueing the iMac screen (`Dev10 <= 0.990i` pre-committed gate may be tight on `x86_64` despite the clean `-0.66%` Dev10 / `-12.1%` `cdjs` / `0`-regression win).

### Lead Decision 2 (`S18.1` fail-closed realm fix, re-derived Dev10 gate, 44-case screen)
- **Required fix applied**: Replaced `target.realm().is_some_and(|r| !Rc::ptr_eq(r, realm))` (which failed open if `realm()` were ever `None`) with fail-closed `let target_realm = target.realm()?; if !std::rc::Rc::ptr_eq(target_realm, realm) { return None; }` in `vm_fast_native.rs` (`?` satisfies `clippy::question_mark` and returns `None` identically to `let-else`). No synthetic `None`-realm constructor exists outside private `Function::new`, so no artificial test scaffolding was added; cross-realm bail remains pinned by `fast_object_prototype_to_string_bails_on_module_namespace_and_typed_array_in_chain`.
- **Re-derived Dev10 gate (set before measurement)**: `Dev10 <= 0.995i` derived from `7.74% × 7.4% = 0.573%` materialization reduction plus `80,097` `u32`-key `hasOwnProperty` calls (explicitly NOT based on the directional `0.9934i` `aarch64` check). `cdjs <= 0.960i` and all other gates stand unchanged.
- **Screen set widened to 44 cases**: Added `external/sunspider-1.0/regexp-dna` (binding `instruction_band = 1.0163`, reported explicitly) to isolate whether `eval_fast_native_in_place` growth (`3,675 -> 5,173` insns, `rbp 272 -> 282`) costs already-admitted natives (`fast_regexp_prototype_test_in_realm`) anything across Dev10's `14.9M` native calls.
- **Re-verified local `x86_64` ASM pre-gate** (exact `build_cache.py:43-58` `cgu=16` recipe on local `aarch64-apple-darwin` cross-compiling `x86_64-apple-darwin`, `rustc 1.95.0 / LLVM 22.1.2`, clean `git archive 35c690bd` vs fixed head): `run_frame_dispatch::<false>` `3,465i / 14,856 B` (`14,864 B` padded, `subq 152 / rbp 253`) **`ident=True`**, `run_frame_dispatch::<true>` **`ident=True`**, `Vm::dispatch::<false>` **`ident=True`**, `try_binary_slow` **`ident=True`**, `eval_fast_native_in_place` `3,675i -> 4,720i` (`17,056 B` exact/padded, `subq 184 / rbp 277`).

### `S18.1` Acceptance Receipt (`874708b1` vs `35c690bd`) — **ACCEPTED**
- **Lead-run iMac jobs**: `20261210T000516Z-t077-s181-xlayout-screen` (full **86 cases** × 6 `layout_variants` offsets × 3 pairs; clean: 2 light intruder samples below threshold) and `20261210T010129Z-t077-s181-asm` (dedicated two-build exact `nm` comparison closing the ASM gate directly rather than inferring from `--symbols 40`). `1+1` budget not consumed.
- **Lane results**:
  - **Development (10)**: **`0.9925i` / `0.9939w`** (`<= 0.995i` **PASS**; `js-yaml/document 0.9577i`, `moment/dates 0.9824i`, `lodash/transform 0.9913i`, `meriyah/parse 0.9975i`).
  - **External (45)**: **`0.9968i` / `0.9988w`** (`<= 1.000i` **PASS**; **`jetstream3/cdjs 0.8688i / 0.8869w`** vs `<= 0.960i` gate).
  - **Broad (25)**: **`0.9998i` / `0.9994w`** (`<= 1.000i` **PASS**).
  - **Sentinel (6)**: **`1.0000i` / `1.0067w`** (`<= 1.000i` **PASS**).
  - **Portfolio (86)**: **`0.9974i` / `0.9990w`**; **`0/86`** above binding `instruction_band` (worst `broad/string_slice 1.0041i` vs `1.0069`), **`0/86`** above binding `wall_band`.
- **Exact iMac `nm` sizes (`20261210T010129Z-t077-s181-asm`)**:
  - `run_frame_dispatch::<false>`: `14,864 -> 14,864 B` (**identical**).
  - `run_frame_dispatch::<true>`: `15,232 -> 15,232 B` (**identical**).
  - `try_binary_slow`: `4,816 -> 4,816 B` (**identical**).
  - `try_non_number_binary_fast`: `368 -> 368 B` (**identical**).
  - `try_fast_native_slice_call_in_regs`: `624 -> 624 B` (**identical**).
  - `eval_fast_native_in_place`: `14,176 -> 17,056 B` (`+2,880 B`, the only function that moved).
- **`regexp-dna` control (`external/sunspider-1.0/regexp-dna`)**: **`1.0000i`** (band `1.0163`). Proves that growing `eval_fast_native_in_place` by `+2,880 B` and adding the jump-table loop cost already-admitted natives (`fast_regexp_prototype_test_in_realm`) nothing across Dev10's `14.9M` native calls — establishing evidence that widening this whitelist again later does not penalize existing entries.
- **Gate-vs-outcome comparison & over-delivery note**:
  - `cdjs` delivered `-13.1%` instructions (`0.8688i`) against a `-5%` to `-10%` prediction (`<= 0.960i` gate).
  - `Dev10` delivered `0.9925i` (`-0.75%`) against the Lead Decision 2 `<= 0.995i` gate derived from `7.74% × 7.4% = 0.573%`. The derivation under-modelled the mechanism because it counted only fast-frame materializations and omitted the direct `u32`-key `hasOwnProperty` fast-path savings (`lodash`) and direct `localeCompare` savings (`cdjs`); future gate derivations should explicitly state what they leave out.

### `S18.2` Local Falsification Receipt (No iMac Job Queued; Reverted Cleanly to `f462ea82`)
- **Implementation tested locally**: `UnitStorage::InlineLatin1 { len: u8, buf: [u8; 30] }` inside the existing `32 B` `UnitStorage` (`StringData` `56 B` with `len: Cell<u32>` cached in existing 7 B padding; `HeapBox<StringData> == 72 B` unchanged; zero `unsafe`), inline `JsStringBuilder`, `JsString::from_latin1_slice` / `from_ascii_slice`, `number_to_js_string_value` in `conversion.rs:18`, `property/key.rs:73`, and `vm_fast_native.rs:832`. Passed `2,474/2,474` `qjs-runtime` tests, `352/352` `compare-qjs`, `5,176/5,176` Test262 subset.
- **Allocation precondition (`QJS_ALLOC_COUNTERS`, `f462ea82` vs `S18.2`) — PASSED**:
  - **Dev10 `block_allocs`**: `33,282,473 -> 28,359,293` = **`-4,923,180` (`-14.79%`)**, beating the `>= 4.0M` pre-gate (`diff/compare -2,242,522 [-24.30%]`, `papaparse -669,868 [-28.33%]`, `moment -650,922 [-7.59%]`, `js-yaml -545,339 [-30.83%]`, `big.js -324,984 [-33.93%]`, `lodash -141,280`, `graphlib -114,994`, `immutable -88,648`, `meriyah -87,028`, `matter-js -57,595`).
- **Local `x86_64` ASM pre-gate** (exact `build_cache.py:43-58` `cgu=16` recipe on local `aarch64-apple-darwin` cross-compiling `x86_64-apple-darwin`, `rustc 1.95.0 / LLVM 22.1.2`):
  - Without cached `StringData::len`: `run_frame_dispatch::<false>` grew `+34` insns / `+192 B` (`14,856 -> 15,048 B`) because `inline_props.rs` inlines 4 `len_units()`/`is_empty()` calls that became 3-way branches.
  - With cached `StringData::len: Cell<u32>`: `run_frame_dispatch::<false>` returned to **`14,856 B` exact / `14,864 B` padded (`+0 B`)**, `subq 152 / rbp 251 (-2)`, `Vm::dispatch::<false>` `ident=True`, `try_binary_slow` `ident=True` — **but `run_frame_dispatch::<false>` is `ident=False`** because the 4 inlined `len_units`/`is_empty` loads changed from `movq 0x28` to `movl 0x40`.
- **Written falsification criterion triggered cleanly (verified under both `fat16` and `cgu=1` on local `aarch64`)**:
  - Under **`cgu=1`** (zero CGU-split drift, pure semantic instruction ratio vs `f462ea82`): **`Dev10 geomean = 0.9995i`** (`fat16` `0.9995i`), failing `Dev10 <= 0.992i` despite eliminating `4.92M` allocations.
  - Per-case `cgu=1` ratios: `diff/compare 0.9864` (`-237M` insns / `2.24M` allocs ≈ **`106` insns per alloc+free pair**), `papaparse 0.9951`, `big.js 0.9957`, `js-yaml 0.9959`, `matter-js 0.9997`, `immutable 0.9998`, **`lodash 1.0017`**, **`graphlib 1.0044`**, **`moment 1.0045` (`+111M`)**, **`meriyah/parse 1.0124` (`+117M`, exceeds the `1.0069` binding band!)**.
  - **Root cause & strategic lesson**:
    1. Our `SizeClassAllocator` already costs only **`~106` instructions per alloc+free pair**, so eliminating `4.92M` pairs out of `~126B` Dev10 instructions has a **gross ceiling of only `~0.42%` (`0.9958i` geomean)** even with zero read overhead.
    2. In zero-`unsafe` Rust, a 3-variant `UnitStorage` (`InlineLatin1 | Latin1 | Wide`) adds a discriminant branch on every `units()` / `as_latin1()` / `unit_at()` / `Hash` / `PartialEq` read (`sample` on `meriyah/parse` showed `BuildHasher::hash_one<&JsString>` pushed out-of-line from `0.00% -> 0.86%`, and `strict_eq_distinct_heap_cold` grew `+46%`). On read-heavy workloads (`meriyah/parse`, `moment/dates`, `graphlib/paths`), that read-branching tax (`+260M` insns) cancels out nearly the entire allocation win (`0.9995i` net).
    3. This `~106` insns/alloc+free measurement also confirms why `S17.3` (which targets `10.00M` `HeapRc` allocs, saving at most a fraction of `106` insns each) remains deferred.
- **Disposition**: Reverted all `crates/` edits cleanly back to `f462ea82` (`git diff f462ea82 -- crates/` empty), zero iMac time spent. `S18.2` closed as locally falsified; ready to proceed to `S18.3` on lead confirmation.

### `S18.3` Pre-Screen Local Verification (`202152d2` base — Written Fallback Taken: `Binary::Instanceof` Alone)
- **Why the written fallback was taken (all 3 `try_binary_slow` variants failed the hard `subq <= 72 && rbp <= 80` spill gate)**:
  - Measured on **local `aarch64-apple-darwin` host cross-compiling `x86_64-apple-darwin`, `rustc 1.95.0 / LLVM 22.1.2`**, exact `tools/benchmark/build_cache.py:43-58` `cgu=16` recipe vs clean `git archive 202152d2`:

| Variant | `run_frame_dispatch::<false>` | `try_binary_slow` (`insns` / exact B / padded B) | `try_binary_slow` `subq / rbp` | Spill gate (`<= 72 / <= 80`) | Dev10 mat delta |
| --- | :---: | ---: | :---: | :---: | ---: |
| Base (`202152d2`) | `3465i / 14856 / 14864B` | `1136i / 4808 / 4816B` | `72 / 80` | baseline | `4,353,716` |
| V1 (Full S18.3, single 4-arg packed exit) | `ident=True` | `1191i / 5068 / 5072B` | **`104 / 123`** (`+32 / +43`) | **FAIL** (spills `dst` at entry) | `-764,024` (pre-`func_proto` fix) |
| V2 (Split `left`/`rhs` 4-arg exits + `Instanceof`, unhoisted `op_code`) | `ident=True` | `1165i / 4864 / 4864B` | **`88 / 102`** (`+16 / +22`) | **FAIL** (`left_reg`/`right_reg` live across `read_captured_number_cold`) | **`-995,829` (`-22.87%`)** |
| V3 (Fast-read Exit A+C only; zero captured-left/right exits) | `ident=True` | `1159i / 4868 / 4880B` | **`72 / 98`** (`+0 / +18`) | **FAIL** (`meta` `%rcx -> %rbx` steals `%rbx`, loses `lodash -562.5k`) | `-264,230` (`-6.07%`) |
| **V4 (Written fallback: `Binary::Instanceof` in `eval_binary_without_env` only)** | **`ident=True`** | **`1136i / 4808 / 4816B` (`ident=True`)** | **`72 / 80`** (`+0 / +0`) | **PASS (`+0` numeric insns)** | **`-51,805` (`-1.19%`)** |

  - Structural reason `try_binary_slow` cannot host captured `StrictEq`/`StrictNe`: `try_binary_slow` already saturates all 5 callee-saved GPRs on `x86_64` across its two inlined `read_captured_number_inline` calls and `shldq %cl` bitmask shifts. Keeping `left_reg`/`right_reg` live across `read_captured_number_cold` adds 2 stack slots (`subq 72 -> 88`, `rbp 80 -> 102`), and even calling a cold helper taking `meta` (`%rcx`) solely on fast-read `as_number()` misses forces `movq %rcx, %rbx` in the prologue (`rbp 80 -> 98`) while losing `lodash`'s `-562,520` captured-`left` materializations.
- **Final V4 implementation (`crates/qjs-runtime/src/operations.rs`, `crates/qjs-runtime/src/symbol.rs`; `inline_data.rs` and `inline_compare.rs` untouched; zero `unsafe`)**:
  - Added `symbol::realm_has_instance_symbol(realm)` and `#[cold] #[inline(never)] operations::eval_instanceof_without_env(left, right) -> Option<bool>` dispatched from `eval_binary_without_env`.
  - Lead Decision 1 soundness invariants enforced: every bail returns `None` ("not handled, fall through to `eval_instanceof`", never JS `false`); fail-closed creation realm + `%Function.prototype%` + `Symbol.hasInstance` lookup; RHS and LHS prototype-chain walks return `None` immediately on Proxy, module-namespace exotic, typed-array exotic, symbol-primitive object, any custom own/inherited `Symbol.hasInstance` (stopping cleanly only on `realm.function_prototype()` or non-accessor `FunctionPrototypeHasInstance`), non-object `.prototype`, or chain length `>= 64`; preserves ES2025 `OrdinaryHasInstance` step 3 (non-object LHS returns `Some(false)` before reading `right.prototype`); same-realm and cross-realm `Array` instances resolve cleanly via `arr.prototype_slot()` (which carries the creation realm's `Array.prototype` seed).
  - **Per-execution cost accounting on non-benefiting cases (lead audit requirement)**:
    - Initial V4 prototype regressed `lodash/transform` to `1.0022i` on `cgu=1` because adding `BinaryOp::Instanceof` caused LLVM to (1) outline `html_dda::is_html_dda` (`0 -> 192 B`) on `fn == null`, and (2) split the leading `if let (Lt|Le|Gt|Ge, String, String)` check out from `match op`, adding an extra branch on every string `StrictEq`/`Eq` call.
    - Inlining `matches!(function.native_kind(), Some(NativeFunction::IsHtmlDda))` on the already-matched `ValueView::Function(function)` and folding `Lt|Le|Gt|Ge` into the single `match op` shrank `eval_binary_without_env` on `x86_64` from `608i / 2,220 B` (`subq 40 / rbp 23`) to **`584i / 2,148 B` (`-24` insns / `-72 B`, `subq 40 / rbp 19` `-4` spills)** and turned the non-benefiting cost **negative** (`lodash/transform 1.0022i -> 0.9939i`).
- **Final V4 local `x86_64` `cgu=16` ASM pre-gate (vs clean `git archive 202152d2`)**:
  - `run_frame_dispatch::<false>`: `3,465i / 14,856 B` exact (`14,864 B` padded), `subq 152 / rbp 253` -> **`ident=True` (`+0 B`)**.
  - `run_frame_dispatch::<true>`: `3,586i / 15,232 B` exact (`15,232 B` padded), `subq 120 / rbp 236` -> **`ident=True` (`+0 B`)**.
  - `Vm::dispatch::<false>`: `959i / 4,048 B` exact (`4,048 B` padded), `subq 376 / rbp 227` -> **`ident=True` (`+0 B`)**.
  - `try_binary_slow`: `1,136i / 4,808 B` exact (`4,816 B` padded), **`subq 72 / rbp 80`** -> **`ident=True` (`+0` numeric-path insns)**.
  - `try_non_number_binary_fast`: `108i / 363 B` exact (`368 B` padded), `subq 24 / rbp 9` -> **`ident=True` (`+0 B`)**.
  - `try_compare_numbers_slow`: `880i / 3,676 B` exact (`3,680 B` padded), `subq 40 / rbp 42` -> **`ident=True` (`+0 B`)**.
  - `eval_binary_without_env`: `608i / 2,220 B` (`2,224 B` padded, `subq 40 / rbp 23`) -> **`584i / 2,148 B` (`2,160 B` padded, `subq 40 / rbp 19`)**.
  - `eval_instanceof_without_env`: `886i / 3,492 B` exact (`3,504 B` padded), `subq 104 / rbp 125`.
- **Directional local `cgu=1` (`aarch64`) & `perf-counters` pre-check (directional filter, never a gate)**:
  - `QJS_PERF_COUNTERS` Dev10 `in_dispatch_fast_frame_materializations`: `4,353,716 -> 4,301,911` (`-51,805`, `-1.19%`: `moment/dates -50,403 [-3.28%]`, `js-yaml -1,402 [-0.57%]`). Most of `moment/dates`'s larger `-2.07%` instruction win comes from `Vm::eval_binary` (`vm_ops.rs:76`) also calling `eval_binary_without_env` in already-materialized frames (and after `try_binary_slow` misses on captured `Moment`/`Duration`), bypassing `with_context -> eval_instanceof -> ordinary_has_instance -> value_get_prototype_of`.
  - Local `cgu=1` Dev10 directional geomean: **`0.99631i`** (`moment/dates 0.9793i`, `lodash/transform 0.9939i`, `big.js 0.9967i`, `js-yaml 0.9975i`, `diff/compare 0.9980i`, `graphlib 0.9986i`, `immutable 0.9989i`, `papaparse 0.9992i`, `matter-js 0.9999i`, `meriyah/parse 1.0014i`); non-benefiting controls: `broad/global_read 1.0001i`, `broad/top_level_function_call 1.0000i`, `3d-morph 1.0000i`, `bitops-bitwise-and 0.9998i`.
  - **Note on Dev10 gate under fallback**: The original `Dev10 <= 0.992i` gate was sized for the full `-1.16M` materialization scope (including captured `StrictEq`/`StrictNe`). Under the `Binary::Instanceof`-only fallback, directional Dev10 is `0.9963i` (`moment/dates 0.9793i`, `lodash/transform 0.9939i`), so the lead should confirm the re-derived fallback Dev10 gate (e.g. `Dev10 <= 0.998i` with `moment/dates <= 0.985i`) before queueing the iMac screen.
- **Correctness & fast checks**: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `./scripts/check-file-size.sh`, `cargo test -p qjs-runtime` (`2,475/2,475` pass, incl. 2 new `operations` suites pinning ordinary/subclass/cross-realm `Array`+`Date`, primitive-before-`.prototype` ordering, custom `Symbol.hasInstance`, Proxy traps/revoked proxies in all positions, deep `> 64` chains, and direct `None` bails on module-namespace and TypedArray exotics), `QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1` (`10/10`), `./scripts/compare-qjs.sh` (`352/352`), `./scripts/test262-subset.sh` (`5,176/5,176`).
  - **Harness file-to-slice mapping gap**: `./scripts/check-touched.sh --staged --explain` auto-matched **no** focused Test262 filter for `crates/qjs-runtime/src/operations.rs` or `crates/qjs-runtime/src/symbol.rs`; `"the fast gate selected nothing"` is not `"nothing needed running"`, so `./scripts/find-qjsng-gaps.sh --filter test/language/expressions/instanceof --all` was run explicitly (`0` gaps, `0` failures).

### Lead Decision 3 — Instrument-Free `S18.3` Gate Derivation (`202152d2 -> 28b22aa9`)
- **Method (zero timing, zero `aarch64` inputs)**: Static `x86_64` `objdump` retired-instruction cost per execution on the exact `build_cache.py` `cgu=16` builds (`202152d2` vs `28b22aa9`) × deterministic `S183_PROBE` execution counts on `28b22aa9` (`0` bails across all 10 Dev cases), divided by each Dev10 case's `x86_64` total instructions (Stage 17 `b4aaa565` iMac attribution counts scaled by Stage 17 + `S18.1` iMac instruction ratios).
- **Static `x86_64` per-execution costs**:
  - **Structural finding in `202152d2`**: `operations::eval_instanceof`'s fast guard `function.internal_prototype_slot().is_none()` was dead code (`internal_prototype_slot()` always returns `Some(effective_internal_prototype())`), so every ordinary `instanceof` in `202152d2` ran `property_value_key_with_receiver(right, Symbol.hasInstance)` (`~320i`), and every object-LHS `instanceof` additionally ran `JsString::from_utf8_str("prototype")` (`~150i` incl. `106i` alloc+free pair) + `property_value_key_with_receiver(ctor, "prototype")` (`~240i`) + per-hop `value_prototype_slot` / `Prototype::to_value` / drop (`~120i`/hop).
  - **Mechanism 1 (`eval_instanceof_without_env`)**:
    - Primitive LHS (Share B, already-materialized): old `~548i` (`eval_binary_without_env` miss `40` + `eval_binary_with_realm` `48` + `eval_instanceof` `60` + `symbol_property_value_with_receiver` `320` + `ordinary_has_instance` prim `55` + cleanup `25`) vs new `~195i` (`eval_binary_without_env` `20` + `eval_instanceof_without_env` prim `175`: `function_prototype` `26` + `realm_has_instance_symbol` `13` + `own_symbol_property` `33` + `effective_internal_prototype` `19` + `is_object_like` `18` + guard/epilogue `66`) = **`-353i` / call**.
    - 1-hop Object LHS (Share B): old `~1,098i` (`548` + `ordinary_has_instance` obj `65` + `JsString("prototype")` `150` + `property_value("prototype")` `240` + 1 hop `120` - `25`) vs new `~357i` (`195` + `RawValue::view` `18` + `ObjectRef::prototype_slot` `18` + `constructor_prototype_data` hit `65` + 1-hop `ptr_eq`/epilogue `61`) = **`-741i` / 1-hop call** (`-80i` per extra hop).
    - Share A (`in_dispatch` via `try_non_number_binary_fast`) additional saving on top of Share B: **`-550i`** when avoiding fast-frame materialization (`break 'dispatch` + `materialize_fast_frames` `~200i × 1.9` frames + `Vm::eval_binary` + re-enter), and **`-120i`** when avoiding a non-materialized `Vm::eval_binary` bounce.
  - **Mechanism 2 (`eval_binary_without_env` single-`match` cleanup + inline `IsHtmlDda`)**: Removes eager `left.view()`/`right.view()` tag decoding before `match op`: **`-24i`** per `StrictEq`/`StrictNe`/`miss` call and **`-8i`** per `Eq`/`Ne` call.
- **Per-case deterministic counts & explicit division (`x86_64` Dev10)**:

| Case | Est. `x86_64` insns | `instanceof` total (`Share A [mat / non-mat]` + `Share B`; `prim / obj / hops`) | M1 saved / total (`ratio`) | M2 calls (`strict / miss / eq`) → saved / total | Combined `(M1+M2) / total` → **predicted ratio** |
| --- | ---: | --- | ---: | --- | ---: |
| `moment/dates` | `28,638,123,734` | `439,294` (`175,293 [50,403 / 124,890]` + `264,001`; `333,609 / 105,685 / 105,751`) | `-238,790,292 / 28.64B` (`0.99166i`, `-0.834%`) | `1,128,014 / 302,419 / 827,946` → `-40,953,960` (`-0.143%`) | `-279,744,252 / 28,638,123,734` = **`0.99023i` (`-0.977%`)** |
| `lodash/transform` | `11,467,782,028` | `198` (`1 [0 / 1]` + `197`; `0 / 198 / 198`) | `-146,918 / 11.47B` (`0.99999i`, `-0.001%`) | `1,328,993 / 41,624 / 2,937,680` → `-56,396,248` (`-0.492%`) | `-56,543,166 / 11,467,782,028` = **`0.99507i` (`-0.493%`)** |
| `diff/compare` | `19,989,515,031` | `0` | `0` (`1.00000i`) | `2,032,857 / 66,885 / 280,634` → `-52,638,880` (`-0.263%`) | `-52,638,880 / 19,989,515,031` = **`0.99737i` (`-0.263%`)** |
| `immutable/persistent` | `15,688,197,551` | `0` | `0` (`1.00000i`) | `1,109,980 / 25,001 / 0` → `-27,239,544` (`-0.174%`) | `-27,239,544 / 15,688,197,551` = **`0.99826i` (`-0.174%`)** |
| `js-yaml/document` | `10,261,808,576` | `5,623` (`5,607 [1,402 / 4,205]` + `16`; `0 / 5,623 / 7,026`) | `-5,554,583 / 10.26B` (`0.99946i`, `-0.054%`) | `198,898 / 291,320 / 0` → `-11,765,232` (`-0.115%`) | `-17,319,815 / 10,261,808,576` = **`0.99831i` (`-0.169%`)** |
| `big.js/arith` | `10,486,573,761` | `21,034` (`0` + `21,034`; `3,002 / 18,032 / 18,032`) | `-14,421,418 / 10.49B` (`0.99862i`, `-0.138%`) | `49,262 / 5,405 / 13,546` → `-1,420,376` (`-0.014%`) | `-15,841,794 / 10,486,573,761` = **`0.99849i` (`-0.151%`)** |
| `graphlib/paths` | `5,120,844,816` | `0` | `0` (`1.00000i`) | `313,199 / 0 / 0` → `-7,516,776` (`-0.147%`) | `-7,516,776 / 5,120,844,816` = **`0.99853i` (`-0.147%`)** |
| `meriyah/parse` | `11,164,674,440` | `0` | `0` (`1.00000i`) | `494,033 / 0 / 0` → `-11,856,792` (`-0.106%`) | `-11,856,792 / 11,164,674,440` = **`0.99894i` (`-0.106%`)** |
| `papaparse/csv` | `10,030,020,024` | `1` (`0` + `1`; `1 / 0 / 0`) | `-353 / 10.03B` (`1.00000i`) | `435,341 / 0 / 0` → `-10,448,184` (`-0.104%`) | `-10,448,537 / 10,030,020,024` = **`0.99896i` (`-0.104%`)** |
| `matter-js/simulate` | `17,061,247,383` | `0` | `0` (`1.00000i`) | `134,807 / 0 / 0` → `-3,235,368` (`-0.019%`) | `-3,235,368 / 17,061,247,383` = **`0.99981i` (`-0.019%`)** |
| **Dev10 10-case geomean** | — | `466,150` (`180,901 A + 285,249 B`) | **`0.99897i` (`-0.103%`)** | `-0.158%` lane delta | **`0.99739i` (`-0.261%`)** |

- **Honest verdict vs binding `1.0069` single-case band**:
  - **`moment/dates` (`0.99023i`, `-0.977%`, conservative because leaf callees of `symbol_property_value_with_receiver` and `property_value_key_with_receiver` are not expanded) is the ONLY Dev10 case whose predicted delta clears the `1.0069` (`0.69%`) single-case band.** Every other Dev10 case sits between `-0.02%` and `-0.49%` (inside `1.0069`), and M1 alone predicts `Dev10 0.99897i` (`-0.103%`, inside the `±0.2%` lane uncertainty). Including M2 brings predicted Dev10 to `0.99739i` (`-0.261%`). `28b22aa9` is also independently justified on code quality: it fixes the dead `internal_prototype_slot().is_none()` guard in `operations.rs` and shrinks `eval_binary_without_env` by `-24` insns / `-72 B` / `-4` spills at `try_binary_slow` `ident=True`.

### `S18.4` Pre-Screen Local Verification (`28b22aa9` base — `FAST_CALL_SLOPPY_DIRECT` + `FunctionPrologueEnd` Elision)
- **Implementation (zero `unsafe`; protected binding model preserved — slot indices + shared cells only, no name-keyed per-call snapshot)**:
  - `crates/qjs-runtime/src/bytecode/vm_call_fast.rs`: Admitted `FAST_CALL_SLOPPY_DIRECT` (`0x05`, when `FAST_CALL_NEEDS_REF_HOOKS == 0`, i.e., no unbound global writes, and `!has_dynamic_high_locals`) to `FAST_CALL_CLEAN_SIMPLE | FAST_CALL_IN_DISPATCH`, reusing `DIRECT_MUTABLE_UPVALUES | FAST_CAPTURED_CELLS`.
  - `crates/qjs-runtime/src/bytecode/ir.rs`:
    1. Widened `has_dynamic_high_locals` (`ir.rs:1080`) to include `self.locals[slot].sloppy_global_fallback` so `CLEAN_SIMPLE` sloppy-direct frames with dynamic slots `>= 32` stay off `CLEAN_SIMPLE`/`IN_DISPATCH` and can never mutate `local_init_mask >> 32`.
    2. Tightened `elide_prologue_end` (`ir.rs:938`) to allow elision of `Op::FunctionPrologueEnd` whenever `prologue_pc == 0` (plain identifier/rest parameters seeded at frame entry; `!is_generator && arguments_body_copy.is_none() && body_var_target_zero`), preserving `FunctionPrologueEnd` whenever `prologue_pc > 0` (parameter defaults or destructuring expressions) and `cached_creates_capturing_closures || cached_contains_direct_eval`.
  - `crates/qjs-runtime/src/bytecode/vm/unchecked/fast_frame.rs` & `crates/qjs-runtime/src/bytecode/vm_frame_init.rs`: Handled `FAST_CALL_SLOPPY_DIRECT` (`5`) in `install_callee_active_and_flags` and `install_clean_direct_leaf_active_into` via `if base_kind == FAST_CALL_READONLY_UPVALUES { ... } else if base_kind >= FAST_CALL_DIRECT_MUTABLE_UPVALUES { ... } else { ... }` with `debug_assert!` pinning `{2, 3, 4, 5}`.
- **Up-front per-execution accounting (lead requirement)**:
  - **Cost of widened admission on calls *already* in-dispatch**: An initial 2-value match (`FAST_CALL_DIRECT_MUTABLE_UPVALUES | FAST_CALL_SLOPPY_DIRECT`) caused LLVM to emit a range test (`leal -4; cmpl $2; jae`) ahead of `cmpl $3`, adding `+3`–`+5` insns on every `NO_UPVALUES (2)` and `READONLY_UPVALUES (3)` call (caught up-front as `sentinel/recursive_call_tree 1.0057i`, `broad/plain_function_call 1.0023i` on `cgu=1`). Rewriting the branch to `base_kind == 3` / `base_kind >= 4` caused `x86_64` LLVM to emit **one single compare** (`cmpb $0x3, %cl; jne ...; jbe ...`), reusing flags across all four admitted kinds (`2, 3, 4, 5`). Static `x86_64` per-call delta in `FastCtx::try_fast_call_local` vs `28b22aa9`: **`READONLY_UPVALUES (3)` `-2` insns**, **`NO_UPVALUES (2)` `-1` insn**, **`DIRECT_MUTABLE_UPVALUES (4)` `-4` insns**, **`SLOPPY_DIRECT (5)` `+0` extra compares**; `FastCtx::try_fast_call_or_resolved` shrank **`-6` insns / `-48 B` / `-6` spills**. On local `aarch64 cgu=1` directional controls (where LLVM emitted a second `cmp w9, #3; b.ls` for `NO_UPVALUES` instead of reusing flags): `sentinel/capturing_closure_call 0.9964i`, `broad/captured_read 0.9999i`, `broad/global_read 1.0001i`, `broad/top_level_function_call 1.0006i`, `sentinel/recursive_call_tree 1.0016i`, `broad/plain_function_call 1.0020i`, `external/sunspider-1.0/3d-morph 0.9993i`.
  - **Lowering-time cost of tightened `elide_prologue_end` on functions that do *not* qualify**: One scalar integer test (`prologue_pc == 0`) evaluated once per compiled function inside `Bytecode::build_from_ops` (which shrank `-644i / -2,880 B` on `x86_64` and `-16 B` on `aarch64 cgu=1`). Non-qualifying functions (`prologue_pc > 0`) emit identical bytecode (`Op::FunctionPrologueEnd` retained) at `+0` runtime cost.
- **Local `x86_64` `cgu=16` ASM pre-gate** (exact `build_cache.py:43-58` recipe, `rustc 1.95.0 / LLVM 22.1.2`, vs clean `git archive 28b22aa9`):
  - `run_frame_dispatch::<false>`: `3,466i / 14,864 B`, `subq 152 / rbp 253` -> **`ident=True` (`+0 B`)**.
  - `run_frame_dispatch::<true>`: `3,586i / 15,232 B`, `subq 120 / rbp 236` -> **`ident=True` (`+0 B`)**.
  - `Vm::dispatch::<false>`: `959i / 4,048 B`, `subq 376 / rbp 227` -> **`ident=True` (`+0 B`)**.
  - `Vm::dispatch::<true>`: `802i / 3,552 B`, `subq 328 / rbp 191` -> **`ident=True` (`+0 B`)**.
  - `try_binary_slow`: `1,137i / 4,816 B`, **`subq 72 / rbp 80`** -> **`ident=True` (`+0` numeric insns)**.
  - `FastCtx::try_fast_return`: `190i / 656 B`, `subq 40 / rbp 14` -> **`ident=True` (`+0 B`)**.
  - `Vm::try_fast_return_to_caller`: `642i / 2,928 B`, `subq 184 / rbp 92` -> **`ident=True` (`+0 B`)**.
  - `Vm::dispatch_call_slice`: `2,336i / 10,832 B`, `subq 888 / rbp 686` -> **`ident=True` (`+0 B`)**.
  - `FastCtx::try_fast_call_local`: `404 -> 404i`, `1,664 -> 1,664 B`, `subq 120 -> 120`, `rbp 60 -> 61` (single `cmpb $0x3` + `jne`/`jbe` reuse).
  - `FastCtx::try_fast_call_or_resolved`: **`434 -> 428i` (`-6i`), `1,936 -> 1,888 B` (`-48 B`), `subq 184 -> 184`, `rbp 121 -> 115` (`-6` spills)**.
  - `Bytecode::build_from_ops`: **`13,420 -> 12,776i` (`-644i`), `61,056 -> 58,176 B` (`-2,880 B`), `subq 2,936 -> 2,520`, `rbp 2,723 -> 2,505`**.
- **Deterministic `QJS_PERF_COUNTERS` & directional `cgu=1` (`aarch64`, directional filter only)**:
  - Dev10 `in_dispatch_fast_calls`: **`+403,419`** (`meriyah +245,718`, `moment +143,999`, `js-yaml +6,097`, `diff +3,359`, `big.js +2,399`, `papaparse +1,433` — 100% of Dev10 `k0x05` calls admitted in-dispatch, bypassing `push_direct_leaf_frame` + `finalize_direct_leaf_push_cold` on every call). Dev10 `in_dispatch_fast_frame_materializations`: `+0` (elided `FunctionPrologueEnd` calls ran in already-materialized frames, saving `RegOp::FunctionPrologueEnd` dispatch exit + `enter_function_body()` + `link_frame_write_capabilities`).
  - Directional `cgu=1` Dev10 geomean: **`0.9932i`** (`10/10` `< 1.0000i`: `meriyah/parse 0.9640i`, `immutable/persistent 0.9898i`, `moment/dates 0.9913i`, `js-yaml 0.9953i`, `lodash 0.9967i`, `graphlib 0.9971i`, `diff 0.9990i`, `big.js 0.9995i`, `papaparse 0.9996i`, `matter-js 0.9999i`).
- **Protected-binding & correctness verification**:
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `./scripts/check-file-size.sh`, `cargo test -p qjs-runtime` (`2,476/2,476` pass).
  - Dual binding-model stress: `QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 cargo test -p qjs-runtime -- vm_binding_debug vm_call_fast fast_frame` (`14/14` pass) AND `QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_FORCE_EVAL_EXPOSURE=1 cargo test -p qjs-runtime -- vm_binding_debug vm_call_fast fast_frame` (`14/14` pass).
  - New/updated focused tests: `vm_call_fast::tests::direct_leaf_template_fast_call_metadata_and_flags` (unbound sloppy stays `0x85` off `IN_DISPATCH`, bound sloppy gets `0x75`, high-slot `>= 32` bound sloppy stays off `CLEAN_SIMPLE`/`IN_DISPATCH`), `reg_lower::tests::prologue_end_elision_respects_parameter_expressions` (`capParam`/`capRest` elided at `prologue_pc == 0`; `capDestruct`/`capDefault` retain `FunctionPrologueEnd`), `vm_binding_debug::tests::sloppy_direct_in_dispatch_and_prologue_elision_preserve_bindings_under_dual_policy` (sloppy-global fallback inside in-dispatch calls + parameter-expression `FunctionPrologueEnd` under both `force=false` and `force=true`).
  - `./scripts/compare-qjs.sh` (`352/352`), `./scripts/test262-subset.sh` (`5,176/5,176`).

### Lead Decision 4 — `S18.3` & `S18.4` Acceptance Receipts (`20261210T030231Z-t077-s1834-xlayout-screen`)
- **Adjudication method (lead-run iMac native 3-revision job `A=202152d2 -> B=28b22aa9 -> C=474a4bee`, 86 cases × 6 `layout_variants` offsets × 3 pairs)**: Per case, median over 3 pairs within each layout, then geomean across the 6 layouts; every case checked against its own `instruction_band` (floored at `1.01` by `layout_rule.py:56`) and its own `wall_band`. **Both `S18.3` and `S18.4` ACCEPTED.**

| Pre-committed gate (set before data) | Measured (iMac) | Verdict |
| --- | ---: | --- |
| `S18.3` `Dev10 <= 0.998i` (predicted `0.99739`) | **`0.99597`** | **PASS** |
| `S18.3` `moment/dates <= 0.995i` (predicted `0.99023`) | **`0.97982`** | **PASS** (2× better than predicted; accounted below) |
| `S18.3` `Ext <= 1.000i` | `0.99953` | **PASS** |
| `S18.3` `Broad+Sent <= 1.000i` (`±0.2%` unresolved allowance) | `1.00029` | **PASS** (within unresolved allowance) |
| `S18.3` `0/86` above own `instruction_band` | `0/86` | **PASS** |
| `S18.3` `0/86` above own `wall_band` | **`1/86`** (`broad/array_index_of` `1.0711w` vs `1.0501`) | **FAIL standalone**, resolved cumulatively (`1.0279`; adjudicated below) |
| `S18.4` `Dev10 <= 0.995i` (predicted `0.9937`) | **`0.99258`** | **PASS** |
| `S18.4` `meriyah/parse <= 0.985i` (predicted `0.988`) | **`0.96155`** | **PASS** (3× better than predicted; accounted below) |
| `S18.4` `Ext <= 1.000i` | `0.99439` | **PASS** |
| `S18.4` `Broad+Sent <= 1.000i` | `0.99849` | **PASS** |
| `S18.4` `0/86` above own `instruction_band` / `wall_band` | `0/86` / `0/86` | **PASS** |

- **Adjudicated iMac lane geomeans** (cumulative product of adjacent pairs is **diagnostic only**; the keepable stage figure comes from direct `35c690bd -> 474a4bee` job `20261210T045000Z-t077-s18-stage-xlayout`; cumulatively `0/86` cases exceed their own band on either metric):

| Lane | `S18.3` (`i / w`) | `S18.4` (`i / w`) | Cumulative product (`i / w`, diagnostic) |
| --- | ---: | ---: | ---: |
| Broad (25) | `1.00036` / `0.99906` | `0.99875` / `1.00068` | `0.99910` / `0.99974` |
| Sentinel (6) | `1.00000` / `0.99387` | `0.99741` / `0.98723` | `0.99741` / `0.98117` |
| Development (10) | **`0.99597`** / `0.99013` | **`0.99258`** / `0.99290` | `0.98857` / `0.98309` |
| External (45) | `0.99953` / `0.99606` | **`0.99439`** / `0.99622` | `0.99392` / `0.99229` |
| Portfolio (86) | `0.99939` / `0.99609` | `0.99565` / `0.99650` | `0.99505` / `0.99260` |

- **Adjudicated iMac Dev10 per-case instructions (`S18.3` / `S18.4`)**: `moment/dates 0.97982 / 0.98932`, `lodash/transform 0.99226 / 0.99506`, `big.js/arith 0.99696 / 0.99958`, `diff/compare 0.99704 / 1.00154`, `js-yaml/document 0.99744 / 0.99332`, `graphlib/paths 0.99819 / 0.99736`, `immutable/persistent 0.99868 / 0.98846`, `papaparse/csv 0.99975 / 1.00031`, `matter-js/simulate 0.99979 / 0.99992`, `meriyah/parse 0.99993 / 0.96155`.
- **Exact iMac native ASM gate (`out/layouts/{A,B,C}/variant0.{asm,nm}`, addresses normalized) — PASSED**:
  - `run_frame_dispatch::<false>`: `3,495i / 14,864 B / 261 rbp / subq 9` — **A = B = C identical**.
  - `Vm::dispatch::<false>`: `963i / 4,048 B / 227 rbp` — **A = B = C identical**.
  - `Vm::dispatch::<true>`: `2,313i / 8,128 B / 322 rbp` — **A = B = C identical**.
  - `try_binary_slow`: `1,145i / 4,816 B / 84 rbp / subq 1` — **A = B = C identical** (strictly stronger than the `subq <= 72 / rbp <= 80` bound).
  - `eval_fast_native_in_place`: `6,967i / 23,712 B / 601 rbp` — **A = B = C identical**.
  - `run_frame_dispatch::<true>`: `3,947i / 16,208 B` (`A=C`), `3,943i / 16,192 B` (`B`, `-4i`).
  - `eval_binary_without_env`: `708i / 2,528 B / 37 rbp` (`A`) → `586i / 2,160 B / 19 rbp` (`B`) → `608i / 2,208 B / 21 rbp` (`C`).
  - `eval_instanceof_without_env`: absent (`A`) → `888i / 3,504 B` (`B = C` identical).
  - `try_fast_call_or_resolved`: `434i / 1,936 B / 121 rbp` (`A = B`) → `428i / 1,888 B / 115 rbp` (`C`, `-6i / -6` spills confirmed).
- **Calibration note for future pre-gates**: On the exact same `rustc 1.95.0` and `build_cache.py` recipe, the local `aarch64 -> x86_64` cross-build produced `eval_fast_native_in_place = 5,173i / 17,046 B` while the native iMac build produced `6,967i / 23,712 B` (`+35%`). Local cross-builds are directional filters for **sizes and spill counts too**, never standalone gates; always quote a span with its host.

### Mechanism Accounting & Control Adjudications (Lead Decision 4 Items 1–5)
All per-execution `objdump` deltas below come from the native iMac `out/layouts/{A,B,C}/variant0.{asm,nm}` binaries, multiplied by deterministic instrumented execution counts:

1. **`external/sunspider-1.0/string-fasta` `0.82814i` (`-17.186%`) on `S18.4` (`B -> C`)**:
   - **Deterministic counts (`QJS_PERF_COUNTERS` + S18.4 probe, `B -> C`)**: `56,000` `FAST_CALL_SLOPPY_DIRECT` calls to `rand(1)` (`in_dispatch_fast_calls 2 -> 56,002`, `in_dispatch_fast_call_fallbacks 56,003 -> 3`, `in_dispatch_fast_returns 0 -> 55,999`, **`cold_frame_pool_requests 56,004 -> 1`**, `0` `FunctionPrologueEnd` elisions). Each `rand(1)` call has `5` locals (`280,032 / 56,003`): `1` `sloppy_global_fallback` (`last` → `56,003` `DynamicBindings::cell` lookups) + `3` received upvalues (`A, C, M` → `168,004` `Rc<BindingCell>` clones/drops), plus `4–5` captured reads inside `rand(1)`.
   - **iMac `objdump` per-call delta (`B -> C`)**: Old `B` path paid: (a) out-of-dispatch call miss & dispatch (`FastCtx::try_fast_call_local` miss `45i` + `break 'dispatch` `25i` + `Vm::dispatch` `110i` + `handle_call_or_return_miss` `140i` + `Vm::try_fast_call_local` `160i` + `flush_active_to_cold` `35i` = `~515i`), (b) `finalize_direct_leaf_push_cold` (`569i` symbol: `GeneralPool::take_cold` `~95i` + `5`-local loop `~70i` + `1 × DynamicBindings::cell` `~130i` + `3 × upvalue Rc::clone` `~45i` + `link_frame_write_capabilities` `~105i` + `ColdFrame`/`ActiveFrameCache` copy `~95i` = `~540i`), (c) out-of-dispatch return (`break 'dispatch` `30i` + `Vm::dispatch` `110i` + `try_fast_return_to_caller` `~230i` + `GeneralPool::put_cold` dropping `4` `Rc<BindingCell>`s `~340i` + `load_active_from_cold` `~115i` + re-enter dispatch `70i` = `~895i`), and (d) in-body `FAST_CAPTURED_CELLS == 0` bypass forcing `4–5` reads in `rand(1)` from `try_captured_cell_load` (`~35i`) into `try_captured_cell_load_slow` (`~120i`) = `~380i`; minus new `C` in-dispatch call+return (`FastCtx::try_fast_call_local` `~135i` + `FastCtx::try_fast_return` `~75i` = `~210i`) = **`~2,120i` saved / call**.
   - **Multiplication**: `56,000 × 2,120i = -118.7M` out of `~700M–744M` `x86_64` insns = **`-16.0%` to `-17.0%` (`0.830–0.840i`)** vs measured **`0.82814i` (`-17.186%`, `1.01×–1.07×`)**.
2. **`development/moment/dates` `0.97982i` (`-2.018%`, `-578M`) on `S18.3` (`A -> B`)**:
   - **Plain correction to Lead Decision 3 arithmetic (`0.99023i`)**: The earlier static derivation undercounted the old `eval_instanceof` path by ~2.5× because it did not expand leaf callees — specifically `with_context` (`~140i`), `symbol::well_known_symbol` (`314i` symbol, `~110i` taken), BOTH `AtomDomain::find_symbol` (`74i`) + `NamedStore::get` (`109i`) probes inside `symbol_property_value_with_receiver` (`394i`) + `ordinary_object_symbol_value` (`122i`) + `property_descriptor_value` (`118i`), and (for object-LHS) `JsString::from_utf8_str("prototype")` + `SizeClassAllocator` alloc/dealloc (`~310i`), `property_value_key_with_receiver` → `function_own_js_property_descriptor` → `Function::own_property_js` → `AtomDomain::find("prototype")` (`582i` symbol) + `NamedStore::get` (`~545i`), and `value_prototype_slot` (`260i` symbol) + `Prototype::to_value` + drop (`~230i`). Nothing outside `eval_instanceof` + `eval_binary_without_env` moved materially in `moment/dates`'s top-60 profile.
   - **Callee-expanded iMac `objdump` per-execution deltas (`A -> B`)**:
     - Primitive-LHS `instanceof` (`333,609` calls): old `~1,255i` vs new `~275i` → **`-980i` / call** → `-326.9M` (`-1.142%`).
     - 1-hop Object-LHS `instanceof` (`105,685` calls): old `~2,340i` vs new `~450i` → **`-1,890i` / call** → `-199.7M` (`-0.697%`).
     - Share A (`in_dispatch`) materialization/bounce bonus (`50,403 × -550i + 124,890 × -120i`): `-42.7M` (`-0.149%`).
     - Mechanism 2 (`eval_binary_without_env` cleanup on `2,258,379` non-`instanceof` calls): `-41.0M` (`-0.143%`).
   - **Multiplication**: **`-610.3M / 28,638M = -2.13%` (`0.9787i`)** vs measured **`0.97982i` (`-2.018%`, `1.06×`)**.
3. **`development/meriyah/parse` `0.96155i` (`-3.845%`, `-429M`) on `S18.4` (`B -> C`)**:
   - **Hypothesis correction**: Deterministic counters **refute** the suspicion that `167.7k` `FunctionPrologueEnd` elisions drove `meriyah/parse`: `s184_prologue_end_hits` dropped only **`201,517 -> 198,915` (`-2,602` elided)** because the remaining `198,915` executions are in functions with parameter defaults/destructuring (`prologue_pc > 0`). **`99.4%`** of the win came from **`245,718` `FAST_CALL_SLOPPY_DIRECT` calls** (`in_dispatch_fast_calls 1,774,604 -> 2,020,322`, `in_dispatch_fast_returns 1,219,496 -> 1,465,214`, **`cold_frame_pool_requests 399,130 -> 153,411`**; `2` locals/call = `1` `sloppy_global_fallback` `DynamicBindings::cell` + `0` received upvalues). The lead's `1.2%` estimate was `3.2×` low because `403k × (7.4% / 4.72M)` priced each call as a single fast-frame materialization rather than a full `ColdFrame` checkout + `DynamicBindings::cell` + `link_frame_write_capabilities` + out-of-dispatch return + `GeneralPool::put_cold` lifecycle.
   - **iMac `objdump` per-execution deltas (`B -> C`)**:
     - `245,718` sloppy-direct calls × **`~1,730i`** (`515i` miss/bounce + `460i` `finalize_direct_leaf_push_cold` + `845i` return/`put_cold`/`load_active_from_cold` + `120i` in-body `FAST_CAPTURED_CELLS` bypass − `210i` in-dispatch) = **`-425.1M` (`-3.808%`)**.
     - `2,602` `FunctionPrologueEnd` elisions × **`~950i`** (`break 'dispatch` + `Vm::dispatch` + `enter_function_body` `493i` + `link_frame_write_capabilities` `153i` + re-enter; independently cross-checked by `immutable/persistent`, where `187,616` elisions + `13` sloppy calls produced `-181M` = `965i`/elision) = **`-2.5M` (`-0.022%`)**.
   - **Multiplication**: **`-427.6M / 11,164M = -3.83%` (`0.9617i`)** vs measured **`0.96155i` (`-3.845%`, `1.004×`)**.
4. **`broad/array_allocation` `1.00860i` on `S18.3` (`1.00001i` on `S18.4`, cumulative `1.00861i`)**:
   - **`GcVisitor::visit_array` hypothesis REFUTED**: In iMac `variant0.asm`, `GcVisitor::visit_array`'s body is **`375` lines / `1,504 B` identical** across `A`, `B`, and `C` (`7` `callq`s, zero outlining). The apparent `3,008 -> 1,504 -> 3,008 B` swing in collapsed `nm` was pure CGU duplication (`A` had 2 identical copies `visit_array` + `.5229`, `B` had 1 copy, `C` had 2 copies `visit_array` + `.3347`). Moreover, `broad/array_allocation` creates `[1, 2, 3]` (numbers only, immediately dropped, zero Cycle-GC invocations) and **did not revert** in `S18.4`: `C / B = 1.00001i` (`C / A = 1.00861i`).
   - **True counted mechanism (also `cgu=16` pre-link drift, proven from iMac `variant0.asm`)**: Every iteration (`2,883,584` iters) calls `ArrayRef::with_storage(seed, elements, 3, BTreeSet::new())` (`array.rs:366-386`), which drops the empty `holes: BTreeSet<usize>` on return via `BTreeMap<usize, SetValZST>::drop` (`1` call/iter = `2,883,584` calls). In `A`, `BTreeMap<usize, SetValZST>::drop` (`768 B`, `211i`) early-returns on `movq (%rdi), %rbx; testq %rbx, %rbx; je epilogue` in **`19` insns**. In **both `B` and `C`**, `cgu=16` drift compiled it (`800 B`, `231i`, identical in `B` and `C`) without the early return (`setne %al; je; movq 0x8(%rdi), %r13; xorl %ebx, %ebx; movl $0x68, %r15d; jmp; testq %rsi, %rsi; je; testb $1, %al; je epilogue`), retiring **`29` insns** (**`+10i` / call**).
   - **Multiplication**: `2,883,584 × (+10i) = +28.84M` out of `~3.374B` (`~1,170i/iter`) = **`+0.855%` (`1.00855i`)** vs measured **`1.00860i`** in `S18.3`, and `0i` delta `B -> C` vs measured **`1.00001i`** in `S18.4` (`0.994×` exact match).
5. **`broad/array_index_of` wall `1.0711` on `S18.3` at `1.00007i` (`0.9596` on `S18.4`, cumulative `1.0279`)**:
   - Hot loop (`sample` `78.5%` CPU) lives in the dispatch CGU cluster (`run_frame_dispatch::<false>`, `try_fast_get_method_named`, `try_fast_native_slice_call_in_regs`) plus `named_property_cache::Entry::matches`, calling `eval_fast_native_in_place` → `ArrayRef::with_dense_readable_elements` (`indexOf` closure `sk_0`/`sm_0`/`so_0`/`sp_0`).
   - **Exact iMac addresses & `(mod 32, mod 64)` across `A / B / C` × `v0..v5`**:

| Variant | `S18.3` / `S18.4` wall | `run_frame_dispatch::<false>` (`A / B / C`) | `try_fast_get_method_named` (`A / B / C`) | `try_fast_native_slice_call_in_regs` (`A / B / C`) | `Entry::matches` (`A / B / C`) | `eval_fast_native_in_place` (`A / B / C`) |
| --- | :---: | --- | --- | --- | --- | --- |
| `v0` | `1.0324` / `0.9774` | `0x10030c0a0(0,32)` / `0x1002df150(16,16)` / `0x10021c660(0,32)` | `0x100314e70(16,48)` / `0x1002e7f20(0,32)` / `0x100225430(16,48)` | `0x1003191f0(16,48)` / `0x1002ec2a0(0,32)` / `0x1002297b0(16,48)` | `0x10002be40(0,0)` / `0x100028ef0(16,48)` / `0x100028f40(0,0)` | `0x1001ff130(16,48)` / `0x100265bf0(16,48)` / `0x1002112a0(0,32)` |
| `v1` | `1.1175` / `0.9265` | `0x10030c0b0(16,48)` / `0x1002df160(0,32)` / `0x10021c670(16,48)` | `0x100314e80(0,0)` / `0x1002e7f30(16,48)` / `0x100225440(0,0)` | `0x100319200(0,0)` / `0x1002ec2b0(16,48)` / `0x1002297c0(0,0)` | `0x10002be50(16,16)` / `0x100028f00(0,0)` / `0x100028f50(16,16)` | `0x1001ff140(0,0)` / `0x100265c00(0,0)` / `0x1002112b0(16,48)` |
| `v2` | `1.0315` / `0.9828` | `0x10030c0e0(0,32)` / `0x1002df190(16,16)` / `0x10021c6a0(0,32)` | `0x100314eb0(16,48)` / `0x1002e7f60(0,32)` / `0x100225470(16,48)` | `0x100319230(16,48)` / `0x1002ec2e0(0,32)` / `0x1002297f0(16,48)` | `0x10002be80(0,0)` / `0x100028f30(16,48)` / `0x100028f80(0,0)` | `0x1001ff170(16,48)` / `0x100265c30(16,48)` / `0x1002112e0(0,32)` |
| `v3` | `1.1150` / `0.9463` | `0x10030c190(16,16)` / `0x1002df240(0,0)` / `0x10021c750(16,16)` | `0x100314f60(0,32)` / `0x1002e8010(16,16)` / `0x100225520(0,32)` | `0x1003192e0(0,32)` / `0x1002ec390(16,16)` / `0x1002298a0(0,32)` | `0x10002bf30(16,48)` / `0x100028fe0(0,32)` / `0x100029030(16,48)` | `0x1001ff220(0,32)` / `0x100265ce0(0,32)` / `0x100211390(16,16)` |
| `v4` | `1.0190` / `0.9854` | `0x10030c2a0(0,32)` / `0x1002df350(16,16)` / `0x10021c860(0,32)` | `0x100315070(16,48)` / `0x1002e8120(0,32)` / `0x100225630(16,48)` | `0x1003193f0(16,48)` / `0x1002ec4a0(0,32)` / `0x1002299b0(16,48)` | `0x10002c040(0,0)` / `0x1000290f0(16,48)` / `0x100029140(0,0)` | `0x1001ff330(16,48)` / `0x100265df0(16,48)` / `0x1002114a0(0,32)` |
| `v5` | `1.1170` / `0.9409` | `0x10030c490(16,16)` / `0x1002df540(0,0)` / `0x10021ca50(16,16)` | `0x100315260(0,32)` / `0x1002e8310(16,16)` / `0x100225820(0,32)` | `0x1003195e0(0,32)` / `0x1002ec690(16,16)` / `0x100229ba0(0,32)` | `0x10002c230(16,48)` / `0x1000292e0(0,32)` / `0x100029330(16,48)` | `0x1001ff520(0,32)` / `0x100265fe0(0,32)` / `0x100211690(16,16)` |

   - **Verdict**: Every function in `ArrayRef::with_dense_readable_elements` (`indexOf`) stayed at identical `(mod 32, mod 64)` between `A` and `B`, whereas the entire dispatch CGU cluster (`run_frame_dispatch::<false>`, `try_fast_get_method_named`, `try_fast_native_slice_call_in_regs`) and `Entry::matches` flipped `mod 32` parity by `+16 B` in `S18.3` (`v0/v2/v4`: `~1.03`; `v1/v3/v5`: `~1.116`) and **`S18.4` (`C`) restored `A`'s exact `mod 32` and `mod 64` alignment on all four across 6/6 variants** (`v0/v2/v4`: `0.9774–0.9854`; `v1/v3/v5`: `0.9265–0.9463`), leaving a `1.0279` cumulative residual where `eval_fast_native_in_place` shifted `+16 mod 32` in `C`. Pure placement; no fix needed since `C` ships cleanly below band (`1.0501`).

### Local Correctness Suite at `474a4bee` (Lead Decision 4 Item 6)
- `cargo fmt --check`: pass (`0` diffs).
- `cargo clippy --workspace --all-targets -- -D warnings`: pass (`0` warnings).
- `./scripts/check-file-size.sh`: pass.
- `cargo test -p qjs-runtime`: **`2,476/2,476` pass** (`0` failed, `0` ignored).
- `QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 cargo test -p qjs-runtime`: **`2,476/2,476` pass** (and dual policy with `QJS_FORCE_EVAL_EXPOSURE=1` on `vm_binding_debug`/`vm_call_fast`/`fast_frame`: **`14/14` pass**).
- `./scripts/compare-qjs.sh`: **`352/352` pass**.
- `./scripts/test262-subset.sh`: **`5,176/5,176` pass**.
- `./scripts/check-touched.sh --base 202152d2 --explain`: pass (`check-context: ok`, `fmt`, `clippy`, `check-file-size`, `2,476/2,476` `qjs-runtime`, `65/65` focused Test262 slices across `eval-code`, `block`, `function`).

### Stage 19 Tools Follow-up (Lead Decision 4 Item 8)
- **`tools/benchmark/symbols.py` reports CGU copies as size changes**: `size_diff` treats CGU-hash renames (trailing `.NNNN`, e.g. `.5229` vs `.3347`) as separate `0 -> N` and `N -> 0` symbols, making `--symbols 25` unreadable on `cgu=16` builds (`560` reported changes on `S18.3`/`S18.4`, `295` once `.NNNN` is collapsed). **Collapsing the suffix is necessary but not sufficient, and summing the collapsed sizes is itself wrong**: `cgu=16` instantiates the same function into several CGUs, so summing copies reads a duplication change as a size change. That is how the lead mis-attributed `broad/array_allocation`'s `+0.86%` to `GcVisitor::visit_array` (`1,504 B`, byte-identical in all three revisions, with **two** copies in `A` and `C` and **one** in `B`, which summed to an apparent `3,008 -> 1,504 -> 3,008 B` swing) before `<BTreeMap<usize, SetValZST> as Drop>::drop` turned out to be the real cause. A correct `size_diff` must key on the collapsed name *and* report per-copy sizes with a copy count, never a sum. Filed as a Stage 19 tools item — **intentionally not modified during Stage 18** while the stage measurement is in flight.

---

## 9. Lead Decisions 5 & 6 — Independent Review, Cross-Realm Fast-Native Fix (`6314c1a6`), & Clean Sloppy-Frame Proof

### Independent Review Record (`35c690bd..474a4bee -- crates/`) & Lead Decision 6 Acceptance (`6314c1a6`)
- **Method & coverage**: Conducted by an independent model (not the author) with differential probes against both a `35c690bd` base build and QuickJS-NG: `~56` natives × `33` `this` values × `37` argument values byte-identical to base; `2,026` fresh-realm objects through `Object.prototype.toString`; `9,988` own-key pairs through `hasOwnProperty`; a `200`-deep `Symbol.hasInstance` prototype chain; and the sloppy-global / prologue-elision matrix re-run under `QJS_FORCE_EVAL_EXPOSURE=1`, `QJS_DISABLE_IC=1`, and `QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1`. Areas 2 (`eval_instanceof_without_env`), 3 (widened `FAST_CALL_SLOPPY_DIRECT` admission & `FunctionPrologueEnd` elision), and 4 (zero new `unsafe`) came back clean.
- **Regression found & reproduced by lead**: Cross-realm `Object.prototype.toString` on a primitive receiver via a **direct** (non-`.call`) call read `realm.primitive_prototype(..)` from the caller's frame realm instead of the callee's creation realm (`(1).ts()` returned `"[object Number]"` instead of `"[object OTHERNUM]"`). Verified fixed by the lead at `6314c1a6` (`direct`, `reflect`, and `dotcall` all return `"[object OTHERNUM]"`).
- **Pre-existing cross-realm `Array.isArray` bug (partial fix only)**: In `35c690bd`, cross-realm `Array.isArray` failed in two distinct ways. Stage 18's Invariant 3 fixes **only the foreign-callee route** (`o.Array.isArray(o.Array.prototype)` now returns `true` because the foreign callee fails same-realm admission and falls through). The underlying defect in `NativeFunction::ArrayIsArray` (`vm_fast_native.rs:692-698`) **survives at `6314c1a6`**: calling the **same-realm** `Array.isArray(otherRealm.Array.prototype)` passes admission, receives the foreign `Array.prototype` as a `ValueView::Object` that is not *this* realm's `array_prototype()`, and returns a definitive `Some(false)` instead of consulting an object-level array-exotic predicate. Because this defect predates Stage 18 and `crates/` is frozen at `6314c1a6` for the queued stage measurement, it is filed in [T080](../archive/T080-object-tostring-hasown-conformance.md) and intentionally not fixed in Stage 18.
- **Five pre-existing conformance divergences catalogued (NOT fixed in Stage 18)**:
  1. `Object.create(argumentsObj)` tagged `"[object Arguments]"` — filed in [T080](../archive/T080-object-tostring-hasown-conformance.md).
  2. Proxy prototype under a primitive receiver getting no `get` trap in `Object.prototype.toString` — filed in [T080](../archive/T080-object-tostring-hasown-conformance.md).
  3. `Object.hasOwn(revokedProxy, k)` returning `false` instead of throwing `TypeError` — filed in [T080](../archive/T080-object-tostring-hasown-conformance.md).
  4. Same-realm `Array.isArray(otherRealm.Array.prototype)` returning `false` via `vm_fast_native.rs:692-698` — filed in [T080](../archive/T080-object-tostring-hasown-conformance.md).
  5. `RegExp.prototype.test` ignoring a user-defined `exec` in both paths — already filed in [T079](../archive/T079-regexp-test-exec-override.md).
- **Stage measurement queued (Lead Decision 6)**: `6314c1a6` is accepted and `20261210T053635Z-t077-s18-final-xlayout` (`35c690bd -> 6314c1a6`, 86 cases × 6 layouts) is queued under lead control (`crates/` frozen at `6314c1a6`). Note that `try_fast_native_slice_call_in_regs` grew `+16 B` (a `mod 32` parity flip), so tight-loop wall figures will be read by parity class.

### Items 1–3: Fail-Closed Same-Realm Admission & Regression Tests (`crates/qjs-runtime/src/bytecode/vm_fast_native.rs`, `6314c1a6`)
- **Single-site enforcement**: Introduced a module-private proof token `struct AdmittedNative(NativeFunction)` constructed by `admit_fast_native_callee(func: &crate::Function, realm: &Realm) -> Option<AdmittedNative>`, which checks `func.bound.is_none() && !func.is_class_constructor && func.native_entry.is_some()`, extracts `let callee_realm = func.realm()?;` (**fail-closed** on `None`), requires `std::rc::Rc::ptr_eq(callee_realm, realm)`, and wraps `func.native`. Changing `eval_fast_native_in_place` to take `AdmittedNative` enforces the precondition across all three direct routes (`try_fast_native_slice_call_in_regs`, `try_fast_native_borrowed_args_values`, `Vm::try_fast_native_borrowed_args`) and `Function.prototype.call` forwarding, paid once per fast-native call. Note that `AdmittedNative` is sealed to `vm_fast_native.rs` (module-private, not absolute — code inside `vm_fast_native.rs` could still write `AdmittedNative(x)` directly, which is the right scope since that module owns admission and Invariant 3; the header wording will state module-private scope plainly on the next touch under [T080](../archive/T080-object-tostring-hasown-conformance.md) without perturbing frozen `6314c1a6`).
- **Module invariant**: Recorded as **Invariant 3 (Same-realm admission, fail-closed)** in `vm_fast_native.rs`'s module header (`vm_fast_native.rs:24-33`).
- **Tests**: Added `cross_realm_object_prototype_to_string_matches_direct_call_and_reflect` (verifying direct admission bails with `None` and `(1).ts()`, `.call(1)`, and `Reflect.apply` all return `"[object OTHERNUM]"`) and `cross_realm_array_is_array_matches_direct_call_and_reflect` (covering **only the foreign-callee routes** `other.Array.isArray(other.Array.prototype)` via `try_fast_native_borrowed_args_values`, direct method call, direct local call, `.call`, and `Reflect.apply` — **not** the same-realm `Array.isArray(other.Array.prototype)` route, which remains broken and is tracked in [T080](../archive/T080-object-tostring-hasown-conformance.md), where the test name/body will also be updated once `crates/` is unfrozen), alongside the existing `Function.prototype.call` cross-realm test.

### Item 4: Written Soundness Proof — Clean `FAST_CALL_SLOPPY_DIRECT` Frames on the Protected Binding Boundary
The reviewer noted that a clean sloppy frame built by widened `FAST_CALL_SLOPPY_DIRECT` admission populates neither `cold.local_upvalues[s]` nor `active.realm_binding_slots` bit `s` for a `sloppy_global_fallback` slot `s`, whereas the old non-clean path (`vm_frame_init.rs:943-948`, `vm_frame_bindings.rs:222-225`) populates both by calling `realm.cell(&local.name)`. Both representations are observationally identical, and omitting them preserves the protected slot-indexed-locals + shared-upvalue-cells boundary:

1. **Creation & opcode reachability of `sloppy_global_fallback` slots**:
   - The sole site setting `sloppy_global_fallback = true` is `Compiler::assignment_slot` (`compiler_lexical.rs:123-144`), called solely by `emit_store_unresolved_identifier` (`compiler_assign.rs:486-504`) for an identifier that is neither a local nor a hoisted global `var`.
   - Reads never target `s`: `resolve_local_slot` (`compiler_lexical.rs:107`) filters out `!sloppy_global_fallback`, so reads emit `Op::LoadGlobal(name)` rather than `LoadLocal(s)` / `LoadLocalOrUndefined(s)`.
   - Only `StoreLocalOrGlobalSloppy { slot: s, name }` (and `UpdateGlobal` via `cache.sloppy_fallback_slot`) references `s`.
   - Every local/captured fast mask and static proof excludes `s`: `authoritative_slots` (`ir.rs:1055`, `vm_frame_bindings.rs:313, 346`), `fast_read_locals`/`fast_store_locals`/`fast_assign_locals` (`ir.rs:1066-1067, 1182, 1198`), `binding_plan.indexed_cells` (`binding_metadata.rs:68`), `fast_received_index` (`reg_lower/single_op.rs:721`), static-local stamping (`static_locals.rs:194`, `operand_resolve.rs:155-172, 446`, `verify.rs:181`), and `tpl.local_init_mask` (bit `s == 0` at entry). Admitted `FAST_CALL_SLOPPY_DIRECT` frames also enforce `s < 32` (`ir.rs:1089`), `!has_dynamic_scope_tree`, `!contains_direct_eval`, `HAS_GLOBAL_ROOT == 0`, and `REFERENCE_HOOKS == 0`.
2. **Frame-lifetime invariant (`local_init_mask` bit `s` remains `0`)**:
   - **Fast path** (`vm/inline_data.rs:153-171`): `RegOp::StoreLocalOrGlobalSloppy` checks `!is_local_initialized(s)` and calls `GlobalBindingCache::try_store(..., NO_REG)` directly against the canonical realm/`globalThis` binding without setting bit `s`.
   - **Slow path** (`vm_bindings.rs:849-899`): Because `is_local_initialized(s)` is `false`, `store_local_or_global_sloppy` skips lines 876–896 and calls `store_bound_global(Some(s), name, value, false)` (`vm_props.rs:645-663`). `try_store_realm_var_cell` (`vm_props.rs:105-135`) returns `None` (`!slot_is_realm_binding(s)`), so `store_global_binding(name, value, false)` writes the canonical realm/`globalThis` binding; `refresh_global_slot_copy` (`vm_bindings.rs:385-405`) observes `local_upvalue_cell(s).is_none()` and `!is_local_initialized(s)` and leaves bit `s == 0`.
   - **Materialization** (`fast_frame.rs:1692-1771`): `materialize_fast_frames` copies `active` verbatim (`local_init_mask` bit `s == 0`, `realm_binding_slots` bit `s == 0`, `cold.local_upvalues[s] == None`). `refresh_active_binding_masks` (`vm_bindings.rs:237-245`) recomputes `initial_authoritative_slots` (still excluding `s`) and `initial_realm_binding_slots` (still `0` for `s`).
3. **Exhaustive audit of every `local_upvalues[s]` and `realm_binding_slots` bit `s` consumer**:
   - The old `vm_frame_init.rs:943-948` lookup existed **solely** as an optional shortcut for `try_store_realm_var_cell` (`vm_props.rs:105-135`) when `GlobalBindingCache` misses.
   - `vm_props.rs:112` (`try_store_realm_var_cell`): returns `None` when `!slot_is_realm_binding(s)`, falling through directly to `store_global_binding` (the canonical global authority).
   - `vm/inline_data.rs:327, 469, 916` and `fast_frame.rs:156, 943`: bit `s == 0` disables the optional realm-cell read shortcut (unreachable for `s` because `s` is never read as a local; even if `load_local_slow` at `vm_bindings.rs:491` were reached, it checks `if local.sloppy_global_fallback { return self.load_global(&name); }` before `slot_is_realm_binding` at line 513).
   - `vm_bindings.rs:365-374` (`is_global_mirror_slot`) and `global_binding_cache.rs:456-460` (`clear_mirror_slot_cold`): both explicitly OR `slot_is_realm_binding(s)` with `local.sloppy_global_fallback` (and bit `s` in `local_init_mask` is `0` regardless).
   - `vm_with.rs:125-126` (`with_name_needs_live_lookup`): explicitly ORs `locals[s].sloppy_global_fallback || slot_is_realm_binding(s)`.
   - `vm_binding_debug.rs:24`: explicitly excludes `sloppy_global_fallback` from authoritative local slots.
4. **Protected boundary preserved**: A `sloppy_global_fallback` slot is neither a local variable nor a captured upvalue — it routes directly to the canonical global binding via `GlobalBindingCache` / `store_global_binding` with no per-call name-keyed snapshot (in fact removing a per-call `realm.cell(&local.name)` lookup from `finalize_direct_leaf_push_cold`), while genuine received upvalues still carry their exact shared `BindingCell`s and `func.realm_upvalue_slots & tpl.received_upvalue_mask` bits.

### Item 5: Cost Control — Local `aarch64 -> x86_64` `cgu=16` Harness-Recipe ASM Check vs `474a4bee`
Built with the exact `tools/benchmark/build_cache.py` recipe (`--locked --release -p qjs-cli --features agents`, `lto="fat"`, `codegen-units=16`, `-Csymbol-mangling-version=v0 -Cllvm-args=-align-all-functions=4`) on `local aarch64 -> x86_64 cross-build, rustc 1.95.0 / LLVM 22.1.2`, clean `git archive 474a4bee` vs fixed working tree:

| Symbol | `474a4bee` | Fixed head | Delta / identity |
| --- | --- | --- | --- |
| `run_frame_dispatch::<false>` | `3,466i / 14,864 B / subq 152 / rbp 253` | `3,466i / 14,864 B / subq 152 / rbp 253` | **`0i / +0 B / ident=True`** |
| `run_frame_dispatch::<true>` | `3,586i / 15,232 B / subq 120 / rbp 236` | `3,586i / 15,232 B / subq 120 / rbp 236` | **`0i / +0 B / ident=True`** |
| `Vm::dispatch::<false>` | `959i / 4,048 B / subq 376 / rbp 227` | `959i / 4,048 B / subq 376 / rbp 227` | **`0i / +0 B / ident=True`** |
| `Vm::dispatch::<true>` | `802i / 3,552 B / subq 328 / rbp 191` | `802i / 3,552 B / subq 328 / rbp 191` | **`0i / +0 B / ident=True`** |
| `try_binary_slow` | `1,137i / 4,816 B / subq 72 / rbp 80` | `1,137i / 4,816 B / subq 72 / rbp 80` | **`0i / +0 B / ident=True`** |
| `try_fast_call_or_resolved` | `428i / 1,888 B / subq 184 / rbp 115` | `428i / 1,888 B / subq 184 / rbp 115` | **`0i / +0 B / ident=True`** |
| `eval_fast_native_in_place` | `5,174i / 17,056 B / subq 184 / rbp 279` | `5,174i / 17,056 B / subq 184 / rbp 279` | **`0i / +0 B / +0 rbp / norm_ident=True`** |
| `try_fast_native_slice_call_in_regs` | `174i / 624 B / subq 40 / rbp 23` | `179i / 640 B / subq 40 / rbp 23` | **`+5i / +16 B / +0 rbp`** (the exact fail-closed `func.realm()?` + `Rc::ptr_eq` check) |
| `FastCtx::try_fast_native_values_in_frame` | `69i / 208 B / rbp 0` | `76i / 256 B / rbp 0` | `+7i / +48 B / +0 rbp` (inlined `admit_fast_native_callee`) |

### Item 6: Full Local Correctness Suite at Fixed Head
- `cargo fmt --check`: pass (`0` diffs).
- `cargo clippy --workspace --all-targets -- -D warnings`: pass (`0` warnings).
- `./scripts/check-file-size.sh`: pass.
- `./scripts/check-context.py`: pass (`check-context: ok`).
- `cargo test -p qjs-runtime`: **`2,478/2,478` pass** (`+2` cross-realm tests vs `474a4bee`, `0` failed, `0` ignored).
- `QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 cargo test -p qjs-runtime`: **`2,478/2,478` pass**.
- `QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_FORCE_EVAL_EXPOSURE=1 cargo test -p qjs-runtime -- vm_binding_debug vm_call_fast fast_frame vm_fast_native`: **`26/26` pass**.
- `./scripts/compare-qjs.sh`: **`352/352` pass**.
- `./scripts/test262-subset.sh`: **`5,176/5,176` pass**.
- `./scripts/check-touched.sh --staged --explain` and `--base 474a4bee --explain`: pass (`check-context: ok`, `fmt`, `clippy`, `check-file-size`, `2,478/2,478` `qjs-runtime`, `65/65` focused Test262 slices across `eval-code`, `block`, `function`).

## 10. Stage acceptance (lead) — certified measurement, held-out, and a measurement-hygiene failure

### 10.1 The figures of record

Job `20261210T065429Z-t077-s18-recert`, `35c690bd -> 6314c1a6`, built once and used for both
gates: 86 cases x 6 `layout_variants` offsets x 3 pairs, then the held-out panel at 30 pairs.
Queued with `--timing`, so the disturbance monitor ran: `3` samples of light background activity,
below the threshold, all of them this harness's own `otool-classic` during the build phase.
Adjudicated by the lead from the raw bundle: per case, median over the pairs within each layout,
then geomean across the six layouts, each case against **its own** band.

| lane | instructions | wall | `w` at `0 mod 32` | `w` at `16 mod 32` |
| --- | ---: | ---: | ---: | ---: |
| broad (25) | `0.99931` | `0.99638` | `0.99565` | `0.99712` |
| sentinel (6) | `0.99740` | `0.99397` | `0.99842` | `0.98954` |
| development (10) | **`0.98165`** | `0.98161` | `0.97979` | `0.98344` |
| external (45) | `0.99134` | `0.99276` | `0.99370` | `0.99182` |
| **portfolio (86)** | **`0.99294`** | **`0.99259`** | | |

`0/86` cases above their own `instruction_band`, `0/86` above their own `wall_band`.

Development, by instructions: `js-yaml/document 0.95021`, `moment/dates 0.95319` (`0.92760w`),
`meriyah/parse 0.95921`, `lodash/transform 0.97872`, `immutable/persistent 0.98839`,
`graphlib/paths 0.99537`, `big.js/arith 0.99668`, `diff/compare 0.99677`,
`matter-js/simulate 0.99980`, `papaparse/csv 1.00007`. Largest single-case wins:
`external/sunspider-1.0/string-fasta 0.82500`, `external/jetstream3-js-subset/cdjs 0.86363`.

Largest instruction regressions, all under the verdict code's `1.01` floor and all in cases
dominated by fast-native calls, which is where the admission guard's cost belongs:
`broad/string_slice 1.00816`, `broad/array_index_of 1.00801`,
`external/sunspider-1.0/3d-morph 1.00578`, `external/kraken-1.1/audio-oscillator 1.00375`.

### 10.2 Held-out acceptance

Same job, rule `six-layout-persistence-v4`, 9 programs x 6 layouts x 30 pairs. Lane
**`0.97979w`** against its **`1.01869`** ceiling; per-layout lanes `0.97341`–`0.98559`;
**`9/9` programs pass**; `0` failures, `0` missing, `0` events. Pooled over 6x30 the lane is
`0.97361i / 0.98026w`. Best programs: `crypto-js/hash 0.94127i`, `handlebars/render 0.96515i`,
`acorn/parse 0.96538i`. `mustache/render` moved on wall only (`1.02248`, band `1.06781`) at
`0.98460i`.

### 10.3 What the same-realm admission guard cost

Two measurements against the same base `35c690bd` price it directly:

| | `474a4bee` (no guard) | `6314c1a6` (guard) | guard |
| --- | ---: | ---: | ---: |
| development | `0.98118` | `0.98168` | `+0.051%` |
| external | `0.99073` | `0.99128` | `+0.055%` |
| broad+sentinel | `0.99860` | `0.99895` | `+0.035%` |
| portfolio | `0.99244` | `0.99292` | `+0.048%` |

`+0.05%` portfolio-wide for `5` extra instructions per fast-native call, in exchange for a
cross-realm correctness regression and half of a pre-existing one. Not a close call.

### 10.4 Measurement-chain consistency

Three independent routes to the same Dev10 number. `S18.1` alone measured `0.9925`; the two
adjacent sub-step pairs multiplied to `0.98857`; `0.9925 x 0.98857 = 0.98123` against the direct
`35c690bd -> 474a4bee` stage measurement's `0.98118` — agreement to `0.005%`. The certified
re-run then reproduced the shipping figure to `0.003%` (`0.98168 -> 0.98165`) and every per-case
instruction ratio to about `0.001%` (`string-fasta 0.82501 -> 0.82500`, `cdjs 0.86381 -> 0.86363`,
`moment/dates 0.95320 -> 0.95319`).

### 10.5 Lead process failure: three jobs queued without the disturbance monitor

`imac-bench.sh run --timing` does not only reserve a quiet slot; it starts the sampler that writes
`intruders.log`. The lead queued `20261210T045000Z-t077-s18-stage-xlayout`,
`20261210T053635Z-t077-s18-final-xlayout` and `20261210T063517Z-t077-s18-heldout` **without it**,
breaking the practice every Stage 17 and `S18.1` screen had followed.

The held-out job failed loudly and usefully: `layout_panel` reads `intruders.log`, all four layout
shards raised `FileNotFoundError` on their first read, and the run aborted after `923 s` with
`4/54` case-variant measurements and `no conclusion`. It produced no `panel.json` and is void —
neither a pass nor a fail.

The two stage jobs failed silently, which is worse. Their **instruction** figures were never at
risk, since retired instructions are immune to background load, but their **wall** figures came
from unwatched runs and were reported as if certified. The re-run above is what replaced them. In
the event nothing had been disturbed — wall agreed to `0.04%` — but that could not have been known
without re-running, and "it turned out fine" is not a method.

Two rules follow. `--timing` is required for any job whose output includes a wall figure, not only
for one whose primary metric is time. And a wait condition is not a success condition:
`imac-bench.sh status` prints `done` for a failed job too (`done 1`), so the exit code must be read
before the data is.
