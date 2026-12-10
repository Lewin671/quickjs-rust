# T077 Execution-Core Stage 19 — Frozen Proposal (`88c9eee2`)

- **Status**: **FROZEN PROPOSAL (no runtime code written)** — awaiting lead go-ahead to execute `S19.1 -> S19.2 -> S19.3 -> S19.4 -> S19.5 -> S19.6` under layout policy v7 (`imac-x86_64-rust1.95-fat1-layout-v7.json`).
- **Frozen base**: `88c9eee23780e3c79f7650f92275ec0625f7b5b` (`main` after merging the T077 Stage 19 fresh attribution; zero `crates/` diff vs `a5ff989174ffec22fda089fc079779404dcd8699`, `git diff a5ff9891..88c9eee2 -- crates/` empty).
- **Branch**: `agent/t077-exec-core-s19/agy`.
- **Fresh attribution**: [Stage 19 fresh attribution](../diagnostics/T077-stage19-attribution/README.md) and [summary.json](../diagnostics/T077-stage19-attribution/summary.json).
- **Binding policy & recipe**: `codegen-units=1`, `lto="fat"`, `opt-level=3`, `panic="abort"`, `--features agents` (`tools/benchmark/build_cache.py` `RUST_RECIPE`), governed by [imac-x86_64-rust1.95-fat1-layout-v7.json](../../benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v7.json) ([T081](../archive/T081-cgu1-layout-policy-v7.md)).

---

## 1. Strategic Objective & Findings Governing Stage 19

Stage 18 landed `S18.1` (`vm_fast_native` expansion), `S18.3` fallback V4 (`Binary::Instanceof` + single-`match` `eval_binary_without_env`), `S18.4` (`FAST_CALL_SLOPPY_DIRECT` + `FunctionPrologueEnd`), and Invariant 3 (`AdmittedNative` proof token) at `Dev10 0.98165i / 0.98161w`, `Ext45 0.99134i / 0.99276w`, `Portfolio 0.99294i / 0.99259w`, and `Held-out 0.97979w / 0.97361i` (`9/9` pass). T081 subsequently migrated the build recipe to `codegen-units=1` and qualified `fat1-layout-v7` (median per-case `instruction_band = 1.0008`; binding floor `max(1.01, instruction_band)` in `tools/benchmark/layout_rule.py:56` is unchanged from v6 — v7 buys attribution resolution, not a tighter gate).

Fresh 86-case counter + ASM attribution at `a5ff9891` (`88c9eee2` code-identical) establishes five findings governing Stage 19:

1. **Correction to Attribution Rank #3 — Stage 18 `S18.3` Retry (Not a Discovery) + New `seg0` Finding**:
   - The Stage 19 attribution framed captured-local non-number `Binary`/`CompareJumpFalse` as a "New #1 Dev10 discovery" and stated a falsifier (`run_frame_dispatch::<false>` byte-identical + Dev10 `mat_ev` drop `>= 1.0M`) that would have passed Stage 18 `S18.3` V2.
   - **Record correction**: Stage 18 [S18.3](T077-exec-core-stage18.md) already attempted captured `StrictEq`/`StrictNe` inside `try_binary_slow` and `try_compare_jump_false_general`. Its V2 already measured `-995,829` Dev10 materializations (`-22.87%`), and `run_frame_dispatch::<false>` was `ident=True` in all four variants — **what killed S18.3 V1/V2/V3 was `try_binary_slow` spill growth** against the hard local ASM gate `subq <= 72 && rbp <= 80`: V1 `104 / 123`, V2 `88 / 102`, V3 `72 / 98` (falling back to V4 `Binary::Instanceof` only at `72 / 80`).
   - **What is genuinely new in Stage 19**: (a) `1,467,384` additional Dev10 **depth-0 `seg0` exits** (`732,336` `seg0.Bin` + `735,048` `seg0.CmpJF`) hit the exact same bottleneck, bringing total Dev10 bounces to `2,569,020`; (b) **`CompareJumpFalse` (`891,263` `StrictEq`/`StrictNe` bounces = `173,947 mat_ev + 717,316 seg0`) does not go through `try_binary_slow` at all** — it runs through `try_compare_jump_false_general`, where all 8 arguments are already live across `try_compare_numbers_slow`; and (c) **`RegOp::Binary` can avoid S18.3 V1/V2/V3's live-range growth structurally** via a **pre-prologue entry sibling tail-call split** (`try_binary_slow` becomes a zero-frame `subq None / rbp 0` router tail-calling `try_binary_slow_strict_eq` vs `try_binary_slow_numeric`, and `try_binary_miss` for `Add`/`Sub`/`Mul` calls `try_binary_slow_numeric` directly), leaving `try_binary_slow_numeric`'s interference graph identical to baseline (`subq <= 72 / rbp <= 80`).
   - **Operator split (Lead Decision 5)**: `StrictEq`/`StrictNe` (`90.2%` of Rank #3's Dev10 reach) lands in `S19.2`, completely separated from captured `Binary::Instanceof` (`S19.3`, `moment/dates`-only), so `Instanceof` is independently gated and droppable without losing `S19.2`'s cheap bulk.
   - **Prior art on `eval_binary_without_env`**: Stage 18 V4 folded `Lt|Le|Gt|Ge` into the single `match op` and inlined `IsHtmlDda`, shrinking `eval_binary_without_env` from `608i / 2,220 B` (`subq 40 / rbp 23`) to `584i / 2,148 B` (`subq 40 / rbp 19`, now `583i / 2,208 B` `subq 40 / rbp 20` under v7 `cgu=1`). `S19.2`'s primitive relational (`Number < Undefined`, etc.) starts directly from that measured state and carries an explicit `subq <= 40 / rbp <= 20` ASM pre-gate.

2. **Carried-Candidate Re-Ranking & Demotions**:
   - **`k0x00` (`FAST_CALL_UNKNOWN`)** (`160,174` calls: `broad/closure_allocation_call 100,001`, `lodash 40,130`, `cdjs 18,043`) is #1 on central portfolio reach (`-0.338% [-0.231%..-0.454%]`, Broad `-1.131%`) with zero `dispatch.rs` changes.
   - **`ArrayRef::with_storage` always-empty `holes: BTreeSet`** (`1,718,660` empty vs `1` non-empty, exact `31i`/call = `-0.050%` portfolio, `broad/array_allocation -2.85%`) is too small to stand alone and is **bundled into `S19.1`** as a general dense-array split (`ArrayRef::with_dense_storage` serving all `ArrayRef::new`/`new_with_length` callers, not an array-literal special case; Lead Decision 6), stabilizing `broad/array_allocation`'s `0.894–1.263` wall spread before `S19.2`–`S19.6` screen.
   - **`realm_has_instance_symbol` linear search is falsified** (`0i` saved; LLVM already constant-folds `.position(...)` to index `3`), and `k0x01` (`-0.027%`) / `k0x03` (`-0.010%`) are demoted (§4).

3. **Zero-`dispatch.rs` First, Gated `RegOp::New` Last (Lead Decision 1)**:
   - T077 has four recorded `dispatch.rs` `regs_ptr` evictions (`S12.0`, `S12.2`, `S13.4`, Stage 11). Every zero-`dispatch.rs` sub-step (`S19.1`–`S19.5`) lands and is adjudicated before `S19.6` (`RegOp::New`, Ext45 `-0.470%` / Portfolio `-0.257%` central) touches `dispatch.rs`, so an `S19.6` failure cannot sink `S19.1`–`S19.5`.

4. **`GetPropNamed(Number)` Scope Boundary**:
   - Inspection of `inline_props.rs:410-440` and `reg_code.rs:90` shows `82,058` `GetPropNamed(Number)` materializations have `FLAG_GET_NAMED_STATIC = 0x01` and flow through `#[inline(always)] fast_get_named_hot_into` inside `run_frame_dispatch::<false>`. Adding a `Number` match arm there would mutate `run_frame_dispatch::<false>`, so `S19.5` explicitly excludes non-captured `Number` `GetPropNamed` and restricts itself strictly to `#[inline(never)]` `try_fast_get_prop` (`537k` `GetProp`) and `fast_get_named_non_object_into` (`70.7k` `String` `GetPropNamed`).

5. **Exact `x86_64` v7 `cgu=1` Baseline Bounds (`88c9eee2` / `a5ff9891`, `copies = 1` for all rows)**:

| Symbol (`x86_64-apple-darwin`, v7 `cgu=1`, `rustc 1.95.0 / LLVM 22.1.2`) | `insns` (non-pad) | Padded B | `subq` | `(%rbp)` | `pbc` |
| --- | ---: | ---: | :---: | ---: | ---: |
| `run_frame_dispatch::<false>` | `3,465` | `14,880` | `152` | `230` | `0` |
| `Vm::dispatch::<false>` | `972` | `4,384` | `376` | `169` | `3` |
| `inline_data::try_binary_slow` | `1,136` | `4,816` | `72` | `80` | `3` |
| `inline_data::try_binary_miss` | `73` | `224` | `None` | `0` | `0` |
| `inline_data::try_non_number_binary_fast` | `109` | `368` | `24` | `9` | `3` |
| `inline_data::try_compare_jump_false_general` | `448` | `1,632` | `56` | `23` | `3` |
| `inline_data::try_compare_numbers_slow` | `880` | `3,680` | `40` | `42` | `2` |
| `operations::eval_binary_without_env` | `583` | `2,208` | `40` | `20` | `0` |
| `operations::eval_instanceof_without_env` | `926` | `3,712` | `136` | `158` | `0` |
| `FastCtx::try_fast_call_or_resolved` | `428` | `1,888` | `184` | `115` | `0` |
| `FastCtx::try_fast_call_local` | `404` | `1,664` | `120` | `61` | `0` |
| `FastCtx::try_fast_return` | `189` | `656` | `40` | `14` | `0` |
| `frame_meta::try_fast_new_function` | `171` | `688` | `136` | `20` | `1` |
| `ArrayRef::with_storage` | `225` | `1,024` | `152` | `37` | `0` |
| `vm_literals::try_new_dense_array_in_regs` | `108` | `416` | `88` | `25` | `2` |
| `inline_props::try_fast_get_prop` | `415` | `1,712` | `72` | `62` | `3` |
| `inline_props::try_fast_get_named_same_reg` | `169` | `656` | `24` | `8` | `1` |
| `inline_props::fast_get_named_non_object_into` | `166` | `576` | `32` | `6` | `0` |
| `value::layout::Lookup::define_impl` | `825` | `3,552` | `312` | `121` | `6` |
| `CacheData::get_slow_into` | `407` | `1,568` | `None` | `0` | `0` |

---

## 2. Frozen Sub-Step Plan & Ordering

**Execution order**: **`S19.1 -> S19.2 -> S19.3 -> S19.4 -> S19.5 -> S19.6`**.
- **Zero-`dispatch.rs` core (`S19.1`–`S19.5`)** lands and is adjudicated completely before **`S19.6` (`dispatch.rs`)** begins (Lead Decision 1).
- **Zero new `unsafe`** in `S19.1`–`S19.5`; `S19.6` stays strictly inside the existing audited `bytecode/vm/unchecked/fast_frame.rs` module and runs under Miri.
- **Protected binding boundary**: every sub-step preserves the slot-indexed local + shared upvalue-cell model ([env-model-rewrite.md](../../docs/design/env-model-rewrite.md)) and introduces **zero benchmark-shape recognizers** (Lead Decision 7).
- **Attempt budget**: **`1 + 1` per sub-step** (one initial implementation + at most one repair round; revert cleanly in-branch and record on exhaustion; Lead Decision 4).
- **No forecast-derived acceptance gates (Lead Decision 3)**: reach ranges below justify work selection only. Every screen gate uses strictly the binding v7 policy thresholds (`max(1.01, policy['cases'][name]['instruction_band'])`, per-case `wall_band`, binding lane wall ceilings `development <= 1.0062`, `external <= 1.0097`, `broad <= 1.0276`, `sentinel <= 1.0167`, `portfolio <= 1.0149`) plus measured improvement (`< 1.000` instructions) on the targeted lane(s). Under v7's `1.0008` median `instruction_band`, any unexpected non-target case exceeding its own `policy['cases'][name]['instruction_band']` is flagged and diagnosed before advancing, while the binding reject gate remains `max(1.01, instruction_band)`.

---

### `S19.1` — `k0x00` (`FAST_CALL_UNKNOWN`) In-Dispatch Resolution + General Dense `ArrayRef::with_dense_storage` Bundle

- **Files**:
  - Part A (`k0x00`): `crates/qjs-runtime/src/bytecode/vm/unchecked/fast_frame.rs`, `crates/qjs-runtime/src/bytecode/vm/frame_meta.rs`, `crates/qjs-runtime/src/bytecode/reg_code.rs` (optional `Cell<u8>` template cache on `FunctionTemplate`), plus focused unit tests.
  - Part B (General dense array bundle, Lead Decision 6): `crates/qjs-runtime/src/value/array.rs`, plus focused unit tests covering dense vs sparse arrays across `ArrayRef::new`, `ArrayRef::new_with_length`, `ArrayRef::new_sparse`, `Array.prototype.slice`, `Object.keys`, `String.prototype.split`, and literals.
- **Mechanism**:
  1. **Part A (`k0x00`)**: In `FastCtx::try_fast_call_or_resolved` (`fast_frame.rs:1396`) and `FastCtx::try_fast_call_local` (`fast_frame.rs:810, 883`), when `func.fast_call_kind.get() == FAST_CALL_UNKNOWN`, invoke the existing `#[cold] #[inline(never)] crate::bytecode::vm_call_fast::resolve_fast_call_kind(func)` (pure read-only inspection + `Cell::set`, zero VM re-entry) before checking admission. Optionally seed `fast_call_kind` from a cached `Cell<u8>` on `FunctionTemplate` inside `try_fast_new_function` when `creation.imports().is_empty()` and `!needs_scope_proof` (single-byte read; zero work on closures allocated and never called).
  2. **Part B (General dense `ArrayRef::with_dense_storage`, bundled per Lead Decision 6)**: Split `ArrayRef::with_dense_storage(seed, elements, length)` out of `ArrayRef::with_storage` so **every** dense array constructor in the engine (`ArrayRef::new`, `ArrayRef::new_with_length`, `new_in_domain`, `new_with_length_in_domain`, and `sparse_with_seed` on `all_holes` — covering array literals, `Array()`, `slice`, `concat`, `splice`, `sort`, `Object.keys`, `String.split`, `RegExp.exec`, `JSON.parse`, `Map`/`Set` iterators, and rest parameters) initializes `ArrayData` with `cold: OnceCell::new()` without ever constructing or dropping a `BTreeSet<usize>`. Retain `with_storage` strictly for `sparse_with_seed` when `!holes.is_empty()`.
- **Counted evidence, price range & provenance (`a5ff9891` `summary.json`)**:
  - Part A (`derived ASM+sample`, `400–720i` central `560i` per `seg0.Call + seg0.Return` round trip): `160,174` `k0x00` call fallbacks (`broad/closure_allocation_call 100,001` [`100%` of calls], `lodash 40,130`, `cdjs 18,043`). Reach: **Portfolio `-0.338%` `[-0.231%..-0.454%]`** (`3/86` cases `> 0.08%`), **Broad `-1.131%` (`closure_allocation_call -24.72% [-17.66%..-31.78%]`)**, Dev10 `-0.035%` (`lodash -0.34%`), Ext45 `-0.006%` (`cdjs -0.21%`).
  - Part B (`exact ASM`, exact `31i`/call): `1,718,660` empty-holes calls (`99.99994%` empty vs `1` non-empty across all 86 cases). Reach: **Portfolio `-0.050%` exact** (`7/86` cases `> 0.08%`), **Broad `-0.115%` (`broad/array_allocation -2.85%`)**, Ext45 `-0.026%` (`3d-cube -0.26%`, `crypto-aes -0.23%`, `json-parse-financial -0.16%`, `stanford-crypto-ccm -0.12%`, `3d-raytrace -0.10%`, `string-tagcloud -0.09%`), Dev10 `-0.025%`. Also eliminates the `BTreeMap::drop` placement-sensitive site in `broad/array_allocation` (`0.894–1.263` spread) before `S19.2`–`S19.6` screen.
- **Hard local `x86_64` ASM pre-gate (v7 `cgu=1`, MUST pass before iMac screen)**:
  - `run_frame_dispatch::<false>`: **`ident=True` (`+0 B`)**;
  - `FastCtx::try_fast_call_or_resolved`: **`subq <= 184`, `rbp <= 115`** (baseline `428i / 1,888 B`, `184 / 115`), hot already-resolved path adds at most a single `testb; je cold` check;
  - `FastCtx::try_fast_call_local`: **`subq <= 120`, `rbp <= 61`** (baseline `404i / 1,664 B`, `120 / 61`);
  - `frame_meta::try_fast_new_function`: **`subq <= 136`, `rbp <= 20`** (baseline `171i / 688 B`, `136 / 20`, if template-seeded);
  - `ArrayRef::with_dense_storage` / `ArrayRef::new` / `vm_literals::try_new_dense_array_in_regs`: **zero `call`/`jmp` to `drop_in_place::<BTreeMap<usize, SetValZST>>`**; `try_new_dense_array_in_regs` **`subq <= 88`, `rbp <= 25`**, `with_dense_storage` **`subq <= 152`, `rbp <= 37`** (`insns < 225`).
- **Pre-screen counter check**: `QJS_PERF_COUNTERS` confirms `broad/closure_allocation_call` `in_dispatch_fast_call_fallbacks: 100,001 -> 0` and `lodash` drops `~40k`.
- **Screen gate (`1 + 1` budget, binding v7 policy)**:
  - 6-layout × 3-pair iMac screen (`--timing`, including `broad/closure_allocation_call`, `broad/array_allocation`, `broad/plain_function_call`, `broad/function_call_two_args`, `sentinel/recursive_call_tree`, Dev10, and the 7 target External cases):
  - `0` cases above binding `max(1.01, policy['cases'][name]['instruction_band'])`; `0` cases with persistent 6-layout wall cost above `policy['cases'][name]['wall_band']`; all lane wall ceilings within v7 policy; measurable instruction reduction (`< 1.000`) on Broad and the targeted cases (`closure_allocation_call`, `array_allocation`, `lodash`, `cdjs`, `3d-cube`, `crypto-aes`) with `broad/plain_function_call` and `sentinel/recursive_call_tree` within their v7 `instruction_band` (`1.0008`).
- **Written falsification fallback**:
  - Part A (`k0x00`) and Part B (`ArrayRef::with_dense_storage`) touch disjoint files and disjoint benchmark cases. If only one part fails its ASM pre-gate or regresses a control on screen, drop that half in the repair round and keep the passing half; if both fail after `1 + 1`, revert `S19.1` cleanly to `88c9eee2`.

---

### `S19.2` — Captured-Operand `StrictEq`/`StrictNe` (`CompareJumpFalse` + Pre-Prologue Tail-Call Split of `try_binary_slow`) + Primitive Relational (`eval_binary_without_env`)

*(Stage 18 `S18.3` retry on the `mat_ev` half with a register-allocation redesign + new Stage 19 `seg0` finding; split from `Instanceof` per Lead Decision 5.)*

- **Files**: `crates/qjs-runtime/src/bytecode/vm/inline_data.rs`, `crates/qjs-runtime/src/operations.rs` (+ focused unit tests for captured `StrictEq`/`StrictNe` on all value types including `NaN`/`-0`/strings/objects/symbols, temp-slot clearing, captured `assign_dst`, and primitive relational `<`/`<=`/`>`/`>=` including `Number`/`Undefined`/`Null`/`Boolean`/`String`/`BigInt`/`Symbol` TypeError).
- **Mechanism & exact register-allocation delta vs Stage 18 `S18.3` V1/V2/V3**:
  1. **Part A — `CompareJumpFalse` `StrictEq`/`StrictNe` (does NOT touch `try_binary_slow` at all)**:
     - In `try_compare_jump_false_general` (`inline_data.rs:1295-1302`), the `!fast_read_opt_two_hot` `else` branch **already keeps all 8 arguments `(regs, active, meta, left_reg, right_reg, lhs_local, rhs_local, op_code)` live** to call `try_compare_numbers_slow`.
     - Branch on `op_code == 10 || op_code == 12` (`StrictEq` / `StrictNe`) to `#[cold] #[inline(never)] try_compare_captured_strict_eq(regs, active, meta, left_reg, right_reg, lhs_local, rhs_local, op_code)` returning `(cond, /* prim = */ false)` (so lines 1304–1311 still run `clear_slot` on non-local temp slots). `try_compare_numbers_slow` and `try_binary_slow` are untouched.
  2. **Part B — `RegOp::Binary` `StrictEq`/`StrictNe` via pre-prologue entry sibling tail-call split (NOT a post-read fallback like S18.3 V1/V2/V3)**:
     - In Stage 18 `S18.3`, V1 (`104/123`), V2 (`88/102`), and V3 (`72/98`) all ran `read_captured_number_inline` / `as_number()` first and placed cold exits on `None` — keeping `dst` (V1), `left_reg`/`right_reg` across `read_captured_number_cold` (V2), and `meta` (`%rcx -> %rbx`) across fast-read misses (V3) live through `try_binary_slow`'s saturated 5-GPR numeric body.
     - Instead, `try_binary_slow(regs, active, meta, dst, left_reg, right_reg, flags) -> bool` becomes a pure 2-way entry sibling tail-call router inspecting `flags & FLAG_BIN_OP_MASK` from `0x10(%rsp)` in caller-saved `%eax`:
       - If `op_code == 10 || op_code == 12`: tail-call (`jmp`) `#[inline(never)] try_binary_slow_strict_eq` (identical 7-argument ABI — resolves captured/fast operands via `with_captured_local_ref`, evaluates `Value::strict_eq` for both numeric and non-numeric operands, clears non-local temp slots, and stores/assigns `dst`).
       - Otherwise: tail-call (`jmp`) `#[inline(never)] try_binary_slow_numeric` (exact baseline numeric body!).
     - Additionally, `try_binary_miss` (`inline_data.rs:1180`, called by specialized `RegOp::Add`/`Sub`/`Mul` — `broad/captured_read`, `broad/top_level_function_call`, `3d-morph`) calls `try_binary_slow_numeric` **directly**, paying `+0` instructions and `+0` branches on those numeric loops.
     - **Which values stop being live**: inside `try_binary_slow_numeric`, NO non-number fallback exists anywhere. `left_reg` and `right_reg` die immediately upon `read_captured_number_inline`, `meta` (`%rcx`) is dead on fast-read failure edges, and `dst`/`flags` have zero new failure edges — preserving baseline `subq <= 72 / rbp <= 80` by construction.
     - *Why `seg0` and `mat_ev` move together*: both `fast_depth == 0` (`seg0`) and `fast_depth > 0` (`mat_ev`) execute the exact same `RegOp::Binary` / `RegOp::CompareJumpFalse` arms in `run_frame_dispatch::<false>`. Handling the helper fixes both halves together, while Part A (`CompareJumpFalse`) gives an `891k`-bounce `try_binary_slow`-free subset if Part B falls back.
  3. **Part C — Callback-free primitive relational (`<`/`<=`/`>`/`>=`) in `operations::eval_binary_without_env`**:
     - Starts from Stage 18 V4's measured single-`match` layout (`583i / 2,208 B`, `subq 40 / rbp 20`, inlined `IsHtmlDda`). Inside the existing `BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge` arm (`operations.rs:440`), handle `(Undefined, Number|Boolean|Null|Undefined|String|BigInt)` and `(Number|Boolean|Null|String|BigInt, Undefined)` -> `Some(Value::boolean(false))`, plus `(Number|Boolean|Null, Number|Boolean|Null)` via direct `f64` comparison (`Null -> 0.0`, `Boolean -> 0.0/1.0`). Strictly exclude `Object` (which includes `Symbol` primitives, preserving `ToNumber(Symbol)` `TypeError`, and objects with `ToPrimitive`).
- **Counted evidence, price range & provenance (`a5ff9891` `summary.json`, `derived ASM+sample`, priced separately for `mat_ev` vs `seg0` and by component)**:
  - **Part A (`CompareJumpFalse` `StrictEq`/`StrictNe`, zero `try_binary_slow` touch)**: `173,947 mat_ev` (`~151.7M` central insns: `immutable 150.9k`, `js-yaml 19.6k`, `big.js 3.4k`) + `717,316` depth-0 `seg0` exits (`~139.9M` central insns) = **`891,263` Dev10 bounces** (`~291.6M` central insns, `~-0.30%` Dev10, `~-0.035%` portfolio).
  - **Part B (`Binary` `StrictEq`/`StrictNe`, pre-prologue tail-call split)**: `662,506 mat_ev` (`~552.3M` central insns: `lodash 562.5k`, `immutable 100.0k`) + `705,809` depth-0 `seg0` exits (`~137.6M` central insns) = **`1,368,315` Dev10 bounces** (`~689.9M` central insns, `~-0.68%` Dev10, `~-0.080%` portfolio).
  - **Combined Parts A + B (`summary.json` `sensitivity_strict_eq_ne_only`)**: `836,453 mat_ev` (`71.7%` of saved insns) + `1,423,125 seg0` (`28.3%` of saved insns) = **`2,259,578` Dev10 bounces** -> **Dev10 `-0.981%` `[-0.646%..-1.308%]`** (`6/10` cases `> 0.08%`: `lodash -6.23%`, `immutable -2.22%`, `papaparse -0.56%`, `graphlib -0.31%`, `js-yaml -0.18%`, `big.js -0.13%`), **Portfolio `-0.115%` `[-0.075%..-0.153%]`** (`90.2%` of Rank #3's Dev10 reach).
  - **Part C (Primitive relational in `eval_binary_without_env`)**: `12,598 mat_ev` + `13,296 seg0` = `25,894` bounces. **Single-case transparency (Lead Decision 7)**: in the 86-case suite, Part C helps **ONLY ONE named case (`external/sunspider-1.0/3d-raytrace`, `-2.67%` central)** -> **Ext45 `-0.060%` `[-0.041%..-0.080%]`**, **Portfolio `-0.031%` `[-0.021%..-0.042%]`**.
- **Hard local `x86_64` ASM pre-gate (v7 `cgu=1`, MUST pass before iMac screen — directly tests the exact S18.3 failure mode)**:
  - `run_frame_dispatch::<false>`: **`ident=True` (`+0 B`)**;
  - `inline_data::try_binary_slow` (router): **`subq == None` (0 B), `rbp == 0`, `<= 15` insns, zero `callq` instructions** (verified pure `jmp` sibling tail calls to `try_binary_slow_strict_eq` and `try_binary_slow_numeric`);
  - `inline_data::try_binary_slow_numeric`: **`subq <= 72` and `rbp <= 80`**, `insns <= 1,136` (`+0` numeric insns vs baseline `try_binary_slow`);
  - `inline_data::try_binary_miss`: **`subq == None`, `rbp == 0`, `insns <= 73`**, calls `try_binary_slow_numeric` directly;
  - `inline_data::try_compare_numbers_slow`: **`ident=True`** (`880i / 3,680 B`, `subq 40 / rbp 42`);
  - `inline_data::try_compare_jump_false_general`: **`subq <= 56`, `rbp <= 23`** (baseline `448i / 1,632 B`, `56 / 23`);
  - `operations::eval_binary_without_env`: **`subq <= 40`, `rbp <= 20`** (baseline `583i / 2,208 B`, `40 / 20`), single `match op` preserved, zero out-of-line `is_html_dda` symbol.
- **Pre-screen counter check**: `QJS_PERF_COUNTERS` confirms Dev10 `in_dispatch_fast_frame_materializations` drops `~836k` (and `3d-raytrace` `-12.6k`).
- **Screen gate (`1 + 1` budget, binding v7 policy)**:
  - 6-layout × 3-pair iMac screen (`--timing`, explicitly including S17.0's numeric regression controls **`broad/global_read`, `broad/captured_read`, `broad/captured_write`, `broad/top_level_function_call`, `external/sunspider-1.0/3d-morph`**, plus Dev10 and `3d-raytrace`):
  - `0` cases above binding `max(1.01, policy['cases'][name]['instruction_band'])`; `0` persistent 6-layout wall regressions above `wall_band`; all lane wall ceilings within v7 policy; measurable instruction reduction (`< 1.000`) on Dev10 and `3d-raytrace`; and numeric controls (`broad/global_read`, `broad/captured_read`, `broad/top_level_function_call`, `3d-morph`) within their v7 `instruction_band` (`1.0008`).
- **Written falsification fallback**:
  - **Fallback A (Part B `try_binary_slow` fails its tail-call/spill ASM pre-gate OR any numeric control regresses on screen)**: Drop Part B completely (restoring `try_binary_slow` to byte-identical `1,136i / 72 / 80`), **keep Part A (`CompareJumpFalse` `StrictEq`/`StrictNe`, `891,263` Dev10 bounces) + Part C (`eval_binary_without_env`, `3d-raytrace`)**, and **skip `S19.3` immediately** (zero iMac time spent on `S19.3`).
  - **Fallback B (Part C breaches `eval_binary_without_env` `subq <= 40 / rbp <= 20` or slows `lodash`)**: Drop Part C in the repair round and keep Parts A + B.
  - If the chosen fallback still fails after `1 + 1`, revert `S19.2` cleanly to the `S19.1` head (`S19.1` survives intact).

---

### `S19.3` — Captured-Operand `Binary::Instanceof` via Tail-Call Split

*(Separated from `S19.2` per Lead Decision 5 so `Instanceof` is independently gated and droppable without losing `S19.2`'s `90.2%` `StrictEq`/`StrictNe` bulk.)*

- **Precondition**: `S19.2` Part B (`try_binary_slow` tail-call router) landed. If `S19.2` took Fallback A, `S19.3` is **skipped immediately** with zero iMac time spent.
- **Files**: `crates/qjs-runtime/src/bytecode/vm/inline_data.rs` (+ focused unit tests for captured RHS `instanceof` with custom `Symbol.hasInstance`, Proxies/revoked proxies in all positions, module namespaces, typed arrays, cross-realm `Array`/`Date`, non-object LHS step order, temp-slot clearing, and captured `assign_dst`).
- **Mechanism**:
  - Add one sibling tail-call arm (`if op_code == 21 { return try_binary_slow_instanceof(regs, active, meta, dst, left_reg, right_reg, flags); }`) to `S19.2`'s `try_binary_slow` router.
  - `#[cold] #[inline(never)] try_binary_slow_instanceof` reads captured/fast operands via `with_captured_local_ref` and delegates directly to Stage 18 V4's callback-free `operations::eval_instanceof_without_env(left, right)` (preserving all Lead Decision 1 fail-closed bail invariants: every bail returns `false` to `Vm::dispatch` -> `eval_instanceof`, never JS `false`), clears non-local temp slots, and stores/assigns `dst`.
- **Counted evidence, price range & provenance (`a5ff9891` `summary.json`, `derived ASM+sample`)**:
  - `264,197 mat_ev` (`228,001` primitive LHS + `36,196` object LHS, `d = 2.21` -> `~231.1M` central insns) + `21,051` depth-0 `seg0` exits (`~4.1M` central insns) = **`285,248` bounces**.
  - **Single-case transparency (Lead Decision 7)**: in the 86-case suite, `S19.3` helps **ONLY ONE named case (`development/moment/dates`, `-0.97%` central)** -> **Dev10 `-0.106%` `[-0.067%..-0.141%]`**, **Portfolio `-0.012%` `[-0.008%..-0.016%]`** (`1/86` cases `> 0.08%`).
- **Hard local `x86_64` ASM pre-gate (v7 `cgu=1`, MUST pass before iMac screen)**:
  - `run_frame_dispatch::<false>`: **`ident=True` (`+0 B`)**;
  - `inline_data::try_binary_slow_numeric`: **`ident=True`** vs `S19.2` (`subq <= 72`, `rbp <= 80`, `+0` numeric insns);
  - `inline_data::try_binary_slow` (router): **`subq == None` (0 B), `rbp == 0`, `<= 20` insns, zero `callq` instructions** (verified pure `jmp` sibling tail calls to `try_binary_slow_strict_eq`, `try_binary_slow_instanceof`, and `try_binary_slow_numeric`);
  - `inline_data::try_binary_miss`: **`ident=True`** vs `S19.2`;
  - `operations::eval_instanceof_without_env`: **`ident=True`** (`926i / 3,712 B`, `subq 136 / rbp 158`).
- **Pre-screen counter check**: `QJS_PERF_COUNTERS` confirms `moment/dates` `in_dispatch_fast_frame_materializations` drops `~264k` with zero count change on `lodash`, `immutable`, or `broad/captured_read`.
- **Screen gate (`1 + 1` budget, binding v7 policy)**:
  - 6-layout × 3-pair iMac screen (`--timing`, Dev10 + numeric controls `broad/global_read`, `broad/captured_read`, `broad/top_level_function_call`, `3d-morph`):
  - `0` cases above binding `max(1.01, instruction_band)`; `0` persistent 6-layout wall regressions above `wall_band`; all lane wall ceilings within v7 policy; measurable instruction reduction (`< 1.000`) on `moment/dates` and Dev10; and numeric controls within their v7 `instruction_band` (`1.0008`).
- **Written falsification fallback**:
  - If the router loses pure tail-call codegen (`subq != None`, `rbp > 0`, or any `callq`), if `moment/dates` fails to improve measurably, or if any control regresses after `1 + 1`: **revert `S19.3` cleanly in-branch to the `S19.2` head — `S19.1` and `S19.2` (`90.2%` of the captured-operand Dev10 win) survive completely intact.**

---

### `S19.4` — Bounded Dynamic-Append Shared-Transition Promotion (`value/layout/edit.rs`)

- **Files**: `crates/qjs-runtime/src/value/layout/edit.rs`, `crates/qjs-runtime/src/value/layout/links.rs`, `crates/qjs-runtime/src/value/layout/mod.rs` (+ focused unit tests covering repeated dynamic appends promoting to shared layouts, unique-key map-churn remaining dictionary with bounded shape nodes, attribute mismatches, deletion/reconfigure, and monomorphic IC hit rates).
- **Mechanism**:
  - General, workload-agnostic frequency-gated promotion (no key-name or shape-template recognition): when `Lookup::define_impl` (`layout/edit.rs:190-195`) sees `dynamic && self.store.layout.append_misses.get() > 8 && !self.store.layout.has_transition(label)` on a small non-dictionary layout (`self.store.len() < DYNAMIC_PROMOTE_MAX_LEN`, e.g., `<= 4`), invoke a `#[cold] #[inline(never)]` helper `LayoutLinks::should_promote_dynamic_append(label)` backed by a tiny bounded filter on `LayoutLinks` (e.g., 8-slot `(Transition, u8)` table + hard cap `<= 32` promoted dynamic transitions per layout).
  - Only once the exact same `(key, attrs)` repeats `>= PROMOTE_THRESHOLD` times (e.g., `3` or `4`) on that layout — and while below the per-layout promotion cap — take the shared transition `layout.append(...)` so subsequent dynamic appends hit `has_transition(label) == true` directly and downstream named-property ICs hit monomorphically instead of thrashing `Entries::Mono` `stale_ver`.
  - Unique-key hash maps (`hits == 1`, e.g. `sentinel/string_key_map_churn`, `diff/compare`) never reach `PROMOTE_THRESHOLD` and stay in dictionary mode with zero transition bloat.
- **Counted evidence, price range & provenance (`a5ff9891` `summary.json`, `derived sample`)**:
  - `719,980 / 719,980` (`100%`) of thrashing `moment/dates` objects are 1-property dictionary objects; `1,368,057` mono misses (`1,295,977` `shared_false`, `719,980` `stale_ver` overwrites — `99.97%` of all Dev10 mono misses).
  - **Single-case transparency (Lead Decision 7)**: in the 86-case suite, `S19.4` helps **ONLY ONE named case (`development/moment/dates`, `-2.92%` `[-1.96%..-3.95%]`)** -> **Dev10 `-0.296%` `[-0.198%..-0.402%]`**, **Portfolio `-0.034%` `[-0.023%..-0.047%]`** (`1/86` cases `> 0.08%`).
- **Hard local `x86_64` ASM pre-gate (v7 `cgu=1`, MUST pass before iMac screen)**:
  - `run_frame_dispatch::<false>`: **`ident=True` (`+0 B`)**;
  - `CacheData::get_slow_into`: **`ident=True`** (`407i / 1,568 B`, `subq None / rbp 0`);
  - `value::layout::Lookup::define_impl`: **`subq <= 312`, `rbp <= 121`** (baseline `825i / 3,552 B`, `312 / 121` — promotion filter stays out-of-line in `#[cold] #[inline(never)] LayoutLinks::should_promote_dynamic_append`).
- **Pre-screen counter & memory check**: `QJS_PERF_COUNTERS` confirms `moment/dates` `ic_misses_mono_site: 1.37M -> < 50k`, AND **`sentinel/string_key_map_churn` and `development/diff/compare` show zero growth in `property_cached_shape_nodes` and `property_transition_misses`** (with RSS `<= 1.02×`).
- **Screen gate (`1 + 1` budget, binding v7 policy)**:
  - 6-layout × 3-pair iMac screen (`--timing`, explicitly including **`sentinel/string_key_map_churn`, `development/diff/compare`, `broad/object_allocation`, `broad/property_write`**, plus Dev10):
  - `0` cases above binding `max(1.01, instruction_band)`; `0` persistent 6-layout wall regressions above `wall_band`; all lane wall ceilings within v7 policy; measurable instruction reduction (`< 1.000`) on `moment/dates` and Dev10; and `sentinel/string_key_map_churn` / `diff/compare` within their v7 `instruction_band` (`1.0008`).
- **Written falsification fallback**:
  - If `sentinel/string_key_map_churn` or `diff/compare` shows shape/transition bloat or regresses on screen, tighten `PROMOTE_THRESHOLD` / cap once in the repair round; if still failing after `1 + 1`, revert `S19.4` cleanly in-branch to the `S19.3` (or `S19.2`) head — all prior sub-steps survive intact.

---

### `S19.5` — Out-of-Line `GetProp` + `GetPropNamed` (String/Captured) Fast Paths (`inline_props.rs`)

- **Files**: `crates/qjs-runtime/src/bytecode/vm/inline_props.rs` (plus read-only helper in `crates/qjs-runtime/src/value/array.rs` if needed, and focused unit tests covering primitive `Boolean`/`String` prototype mutations, accessors, Proxies, Array holes with/without `Array.prototype`/`Object.prototype` index properties, `Object[u32]` numeric keys, multi-hop prototype chains, and typed-array/module-namespace exotics).
- **Mechanism (strictly inside `#[inline(never)]` slow helpers — NEVER modifies `#[inline(always)] try_fast_get_prop_dense_hot` or `#[inline(always)] fast_get_named_hot_into`)**:
  1. In `#[inline(never)] try_fast_get_prop` (`inline_props.rs:1530`, passing `meta.realm()` into `read_computed_prop_refs`):
     - **Array in-bounds hole (`89,999` `hash-map`)**: when `elements.direct_dense_index_value(index)` returns `None`, return `Some(Value::undefined())` when `realm_array_has_no_index_hazard(realm, elements)` (`inline_props.rs:612`) and `!elements.has_property_at_index(index)`.
     - **Ordinary `Object[u32]` (`79,999` `lodash`)**: format `u32` index onto a stack `[u8; 10]` buffer (zero heap allocation) and read via `receiver.own_data_property_read_text(...)` (+ clean 1–2-hop missing-property check returning `undefined`, bailing on exotics/accessors/Proxies).
     - **`Boolean[num/str]` (`221,153` `papaparse`)**: `#[cold] #[inline(never)]` helper checking `realm.boolean_prototype_ref()` -> `realm.object_prototype_ref()` (clean prototype chain, bailing on Proxies/exotics/accessors), returning own data property or `undefined` if missing on both prototypes.
     - **Multi-hop `Object[str]` (`92,082` `immutable`) & `Array[str]` (`50,005` `immutable`)**: extend `read_computed_prop_refs`'s `String`-key path to walk up to 4 ordinary `Object` prototype hops (`string_data().is_none()`, bailing on Proxies/exotics/accessors) and support `Array` non-index string keys over own named storage + clean `Array.prototype` -> `Object.prototype`.
  2. In `#[inline(never)] fast_get_named_non_object_into` (`inline_props.rs:1569`):
     - Extend `ValueView::String(_) if site.is_non_index` (`70,695` `GetPropNamed` mat_ev in `immutable`/`papaparse`) beyond `get_hot_own_shared_into` to `get_hot_method_into` / prototype-chain data lookup on `realm.string_prototype_ref()`.
     - **Explicit exclusion**: statically non-captured `Number` `GetPropNamed` (`82,058` `local_c_Some(Number).f0x01`) is **excluded** from `S19.5` so `#[inline(always)] fast_get_named_hot_into` — and therefore `run_frame_dispatch::<false>` — remains `ident=True`.
- **Counted evidence, price range & provenance (`a5ff9891` `summary.json`, `derived ASM+sample`)**:
  - Full Attribution Rank #4 (`696k` events incl. `82k` non-captured `Number`): Dev10 `-0.468% [-0.29%..-0.62%]`, Ext45 `-0.023%` (`hash-map -1.02%`), Portfolio `-0.067% [-0.041%..-0.088%]` (`5/86` cases: `papaparse -2.18%`, `immutable -1.65%`, `hash-map -1.02%`, `lodash -0.69%`, `meriyah -0.14%`).
  - Adjusted `S19.5` scope (excluding the `82,058` non-captured `Number` `GetPropNamed` events, `~11.8%` of Rank #4): **Dev10 `~-0.40%` `[-0.25%..-0.54%]`**, **Ext45 `-0.023%` (`hash-map -1.02%`)**, **Portfolio `~-0.059%` `[-0.036%..-0.078%]`**.
- **Hard local `x86_64` ASM pre-gate (v7 `cgu=1`, MUST pass before iMac screen)**:
  - `run_frame_dispatch::<false>`: **`ident=True` (`+0 B`)** (proves `try_fast_get_prop_dense_hot` and `fast_get_named_hot_into` did not change);
  - `inline_props::try_fast_get_named_same_reg`: **`ident=True`** (`169i / 656 B`, `subq 24 / rbp 8`);
  - `inline_props::try_fast_get_prop`: **`subq <= 72`, `rbp <= 62`** (baseline `415i / 1,712 B`, `72 / 62` — new cold primitive/hole/multi-hop helpers remain `#[cold] #[inline(never)]`);
  - `inline_props::fast_get_named_non_object_into`: **`subq <= 48`, `rbp <= 12`** (baseline `166i / 576 B`, `32 / 6`).
- **Pre-screen counter check**: `QJS_PERF_COUNTERS` confirms `in_dispatch_fast_frame_materializations` drops across `papaparse` (`~221k`), `immutable` (`~142k`+`String`), `hash-map` (`~90k`), and `lodash` (`~80k`) (`>= 500k` total across Dev10+Ext45).
- **Screen gate (`1 + 1` budget, binding v7 policy)**:
  - 6-layout × 3-pair iMac screen (`--timing`, explicitly including hot property controls **`broad/array_read`, `broad/array_dynamic_read`, `broad/property_read`, `broad/property_dynamic_read`, `sentinel/heterogeneous_property_read`**, plus Dev10 and `jetstream3/hash-map`):
  - `0` cases above binding `max(1.01, instruction_band)`; `0` persistent 6-layout wall regressions above `wall_band`; all lane wall ceilings within v7 policy; and measurable instruction reduction (`< 1.000`) on Dev10 and `hash-map`.
- **Written falsification fallback**:
  - The 5 sub-cases (`Array[hole]`, `Object[u32]`, `Boolean[num/str]`, `Object/Array[str]`, `GetPropNamed(String)`) are mutually independent. If any sub-case spills `try_fast_get_prop` or regresses a property control (`broad/array_dynamic_read` / `broad/property_dynamic_read`), drop that sub-case in the repair round and keep the clean ones; if still failing after `1 + 1`, revert `S19.5` cleanly in-branch to the `S19.4` head.

---

### `S19.6` — Gated `dispatch.rs` Payer: In-Dispatch `RegOp::New` Trampoline (`FastCtx::try_fast_new`)

*(**STRICTLY LAST per Lead Decision 1** — begins only after `S19.1`–`S19.5` are completely adjudicated; **the ONLY sub-step that touches `dispatch.rs`**.)*

- **Files**: `crates/qjs-runtime/src/bytecode/vm/dispatch.rs` (only the `RegOp::New` arm, lines 568–571), `crates/qjs-runtime/src/bytecode/vm/unchecked/fast_frame.rs` (`FastCtx::try_fast_new`, `CONSTRUCT` return handling in `FastCtx::try_fast_return`), `crates/qjs-runtime/src/function/call.rs` (expose callback-free `ConstantFieldSegments::try_install_all_without_env` helper if needed), plus comprehensive unit tests (constructor returning object vs primitive vs symbol primitive vs `undefined`, throw inside in-dispatch constructor, recursion depth limit, `new.target`, base class constant public fields vs non-constant thunk field bail, derived constructor bail, Proxy constructor bail, non-constructable arrow/method bail) and Miri on `bytecode::vm::unchecked`.
- **Mechanism**:
  1. Replace `RegOp::New => { break 'dispatch; }` (`dispatch.rs:568-571`) with the exact `!SLOW && ctx.allow_fast_calls()` pattern already used by `CallLocal`/`CallGlobal`: call one `#[inline(never)]` trampoline `ctx.try_fast_new(frame, pc.after_pc(), pc.inst_ref())`, and on `Some(nf)` run `apply_frame_switch` + `continue 'frame`.
  2. Inside `FastCtx::try_fast_new`:
     - **Ordinary direct-leaf JS constructors** (`!func.is_class_constructor`, `func.constructable`, `bound.is_none()`, `native.is_none()`, `!is_derived_constructor`, `!is_generator`, `!is_async`, lazily resolving `FAST_CALL_UNKNOWN` via `resolve_fast_call_kind`, `(raw_kind & FAST_CALL_IN_DISPATCH) != 0`, `lexical_scope_proof == 0`, `!tpl.reads_new_target && !tpl.creates_closures && !bc.has_dynamic_scope_tree()`): allocate `func.direct_instance_receiver(cur.domain())` (zero VM re-entry).
     - **Base class constructors with constant/no-initializer public fields** (`is_class_constructor && !is_derived_constructor && is_direct_construct_class(func) && lexical_scope_admits_entry(func)`): allocate `func.direct_instance_receiver(cur.domain())` and install all `instance_elements()` callback-free via `ConstantFieldSegments` **strictly when** `installed == elements.len()`; bail (`return None`) immediately if any field initializer has a non-constant thunk.
     - Store `Value::object(instance)` in `prefix[1]` with `header_flags = callee_flags | CONSTRUCT | RECEIVER` (matching `vm_call_fast.rs:720-721` so `materialize_fast_frames` preserves full `CONSTRUCT` semantics on any subsequent exit or exception).
  3. Inside `FastCtx::try_fast_return` (`fast_frame.rs:699-754`): when `(cur.header_flags & CONSTRUCT) != 0`, return `ret_val` and clear `prefix[1]` if `ret_val` is an ES object (`Object` excluding symbol primitives, `Function`, `Array`, `Map`, `Set`, `Proxy`); otherwise drop `ret_val` and move `prefix[1]` (`instance`) to `caller.regs_ptr[dst]`. Update `fast_frame.rs:699`'s safety comment to cover `CONSTRUCT` `FastFrame`s.
- **Counted evidence, price range & provenance (`a5ff9891` `summary.json`, `derived ASM+sample`)**:
  - `1,315,745` `mat.op.New` (`1,095,854` Ext45 = `79.98%` of all Ext45 materializations + `219,891` Dev10) + `560k+` `seg0.op.New`: `717,093` `class_base_fields` (`raytrace-public-class-fields`) + `492,343` ordinary direct-leaf JS (`cdjs 217k`, `immutable 103k`, `hash-map 90k`, `moment 84k`, `access-binary-trees 21k`, `big.js 8.4k`); `106,309` native constructors stay on the existing path.
  - Full reach (ordinary JS + constant-field base classes): **Ext45 `-0.470%` `[-0.301%..-0.627%]`** (`6/45` cases: `access-binary-trees -8.29%`, `raytrace-public-class-fields -7.32%`, `cdjs -2.77%`, `hash-map -1.02%`, `crypto-aes -0.81%`, `pbkdf2 -0.12%`), **Dev10 `-0.092%` `[-0.060%..-0.122%]`** (`immutable -0.44%`, `moment -0.42%`), **Portfolio `-0.257%` `[-0.165%..-0.343%]`** (`8/86` cases).
  - Ordinary direct-leaf JS only (fallback scope excluding `class_base_fields`): **Ext45 `-0.302%` `[-0.194%..-0.402%]`**, **Dev10 `-0.092%`**, **Portfolio `-0.169%` `[-0.108%..-0.225%]`**.
- **Hard local `x86_64` ASM pre-gate (v7 `cgu=1`, MUST pass before iMac screen — Lead Decision 2 exact bounds)**:
  - `run_frame_dispatch::<false>`: **`subq <= 152` and `rbp <= 230`**, `pbc == 0`, and **`regs_ptr` + `pc` remain callee-saved** (zero `regs_ptr` eviction; baseline `3,465i / 14,880 B`, `152 / 230`);
  - `Vm::dispatch::<false>`: **no worse than baseline** (`subq <= 376`, `rbp <= 169`, `insns <= 972`, `padded <= 4,384 B`);
  - `FastCtx::try_fast_return`: **`subq <= 40`, `rbp <= 14`** (baseline `189i / 656 B`, `40 / 14` — `CONSTRUCT` object-vs-instance check stays cold so ordinary non-`CONSTRUCT` calls add at most one `testl; jne cold`);
  - Miri strict-provenance test suite passes on `bytecode::vm::unchecked`.
- **Pre-screen counter check**: `QJS_PERF_COUNTERS` confirms Ext45 `in_dispatch_fast_frame_materializations` drops `~1.09M` (`raytrace 717k -> 0`, `cdjs -198k`, `hash-map -90k`, `immutable -103k`, `moment -84k`).
- **Screen gate (`1 + 1` budget, binding v7 policy)**:
  - 6-layout × 3-pair iMac screen (`--timing`, explicitly including non-`New` dispatch/call IPC controls **`broad/plain_function_call`, `broad/method_call`, `broad/empty_loop`, `broad/local_read`, `sentinel/recursive_call_tree`, `sentinel/heterogeneous_property_read`**, plus Dev10 and target External cases):
  - `0` cases above binding `max(1.01, instruction_band)`; `0` persistent 6-layout wall regressions above `wall_band`; all lane wall ceilings within v7 policy; measurable instruction + wall improvement on External (`access-binary-trees`, `raytrace-public-class-fields`, `cdjs`, `hash-map`); and non-`New` dispatch controls within their v7 `instruction_band` (`1.0008`).
- **Written falsification fallback**:
  - **Fallback A (if `class_base_fields` causes complexity/bloat while `run_frame_dispatch::<false>` is clean)**: Drop `class_base_fields` in the repair round and keep ordinary direct-leaf JS constructors alone (`-0.302%` Ext45, `-0.169%` portfolio).
  - **Fallback B (if `run_frame_dispatch::<false>` breaches `subq <= 152` or `rbp <= 230` or evicts `regs_ptr`, OR if non-`New` controls regress IPC on the 6-layout screen after `1 + 1`)**: **Revert `S19.6` cleanly in-branch to the already-adjudicated `S19.1`–`S19.5` zero-`dispatch.rs` head — every zero-`dispatch.rs` sub-step survives intact and ships cleanly as Stage 19.**

---

## 3. Stage-Level Acceptance Contract & Binding Policy Gates

All Stage 19 acceptance measurements are owned and serialized by the lead on the iMac against frozen base `88c9eee2` (`a5ff9891` code-identical) under [imac-x86_64-rust1.95-fat1-layout-v7.json](../../benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v7.json) (`offsets = [0, 16, 32, 240, 512, 1008]`), using `--timing` on every job whose output includes a wall figure:

1. **Full 86-case portfolio per-case instruction gate (mandatory for stage acceptance, never a screen subset)**: **`0/86`** cases above binding `max(1.01, policy['cases'][name]['instruction_band'])` (`1.01` for `85/86` cases; `1.0127` for `external/kraken-1.1/json-stringify-tinderbox`; `tools/benchmark/layout_rule.py:56`). Ratios in `(policy['cases'][name]['instruction_band'], 1.01]` are visible changed work under v7 (`median band = 1.0008`) and are diagnosed and reported transparently; they are not auto-fails unless persistent wall or hard-cap rules trigger.
2. **Per-case wall & lane ceilings (binding v7 policy)**:
   - **`0/86`** cases with persistent 6-layout wall cost above `policy['cases'][name]['wall_band']` (`1.0268` min, `1.0342` median, `1.2760` max `broad/array_allocation`).
   - All selection lanes (`development`, `external`, `broad`, `sentinel`) and the 86-case `portfolio` improve (`< 1.000` on instructions where targeted, non-regressing on untouched lanes, 86-case portfolio `< 1.000` instructions), with 6-layout wall geomean and all-6 persistence within binding v7 lane ceilings: **`development <= 1.0062`**, **`external <= 1.0097`**, **`broad <= 1.0276`**, **`sentinel <= 1.0167`**, **`portfolio <= 1.0149`**.
3. **Held-out acceptance (promotion only — untouched by author, never run per sub-step)**:
   - Adjudicated under `six-layout-persistence-v4` (9 programs × 6 layouts × 30 pairs) against binding v7 held-out lane ceiling **`1.0128`** (`1.0128335588199728`) and per-program `wall_band` (`1.0268–1.1142`), `9/9` pass, zero failures, zero events. Held-out instructions are reported for diagnostics and only combine with a wall excess above `wall_band` (`layout_rule.py:173-175`).
4. **Correctness, safety & process**:
   - `./scripts/check.sh`, `./scripts/check-context.py`, debug + release + ASan `./scripts/compare-qjs.sh` (`352/352`), Miri (`bytecode::vm::unchecked`), dual debug binding/poisoning stress (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1` with and without `QJS_FORCE_EVAL_EXPOSURE=1`), recursion depth probe, complete configured Test262 (`QJS_CLI_PROFILE=release QJS_AGENTS=1 --exact --all`: `0` gaps / `0` lost passes), and independent review (different model, not the author).
   - Exact iMac `nm`/disassembly check closing the ASM gates on the shipped head (`copies = 1` verified via `tools/benchmark/symbols.py`).

---

## 4. Explicitly Dropped / Deferred Items & S18.3 Register-Allocation Comparison

### 4.1 Why `S19.2`/`S19.3`'s `try_binary_slow` Design Is Structurally Different From Stage 18 `S18.3` V1/V2/V3

Stage 18 `S18.3` failed the hard `try_binary_slow` `subq <= 72 / rbp <= 80` gate in three consecutive variants because **every variant placed non-number cold exits after `read_captured_number_inline` / `as_number()` returned `None`**:

| Variant | Placement of non-number exit | Live ranges forced across `try_binary_slow` numeric body | `try_binary_slow` `subq / rbp` | Outcome |
| --- | --- | --- | :---: | --- |
| `S18.3` V1 | Single 4-arg packed cold exit after numeric reads | `dst`, `left_reg`, `right_reg`, `flags`, `meta` live across both `read_captured_number_cold` calls | `104 / 123` | **FAIL** (spilled `dst` at entry) |
| `S18.3` V2 | Split left/right 4-arg cold exits after numeric reads | `left_reg` live across `read_captured_number_cold(left)`, `right_reg` live across `read_captured_number_cold(right)` | `88 / 102` | **FAIL** (+2 stack slots; measured `-995.8k` mat_ev) |
| `S18.3` V3 | Fast-read `as_number()` misses only (dropped captured-left/right) | `meta` (`%rcx`) live on fast-read failure edges -> `movq %rcx, %rbx` in prologue | `72 / 98` | **FAIL** (stole `%rbx`, lost `lodash -562.5k`) |
| **`S19.2` / `S19.3`** | **Pre-prologue entry sibling tail-call router (`try_binary_slow`) dispatching `StrictEq`/`StrictNe` (`S19.2`) and `Instanceof` (`S19.3`) BEFORE entering `try_binary_slow_numeric`; `try_binary_miss` calls `try_binary_slow_numeric` directly** | **NONE — `try_binary_slow_numeric` contains zero non-number fallbacks, so `left_reg`, `right_reg`, `meta`, `dst`, and `flags` stop having extended live ranges; `CompareJumpFalse` (`891k` bounces) never enters `try_binary_slow` at all** | Router: **`None / 0`**; Numeric: **`<= 72 / <= 80`** | **Pre-gated before any iMac run; Fallback A drops `Binary` completely and keeps `CompareJumpFalse` + relational** |

### 4.2 Explicitly Dropped or Deferred Candidates

| Candidate | Disposition | Evidence & Reason (`a5ff9891` / `88c9eee2`) |
| --- | --- | --- |
| `realm_has_instance_symbol` linear search | **Dropped (falsified)** | `llvm-objdump` (`0x1003b6820`) proves LLVM 22.1.2 already constant-folds `.position(...)` to index `3` (`18i / 56 B`, `11i` hot path, `0i` saved; `0/86` cases `> 0.08%`). |
| `well_known_symbol(&Context, &str)` specialization | **Dropped** | `llvm-objdump` (`0x1001626c0`) proves length switch + 64-bit XOR compare (`17–20i`/call exact ASM), capping savings at `-0.004%` portfolio (`date-format-xparb -0.11%`). |
| `k0x01` (`capturing_closures`) in-dispatch calls | **Demoted / Deferred** | `305,216` calls; requires fast-frame captured-cell creation/detachment for only `-0.027%` `[-0.017%..-0.035%]` portfolio reach. |
| `k0x03` (`has_dynamic_high_locals`) in-dispatch calls | **Demoted / Deferred** | `140,590` calls (`99.0%` in single case `meriyah/parse`); requires widening `FrameHeader.written: u32` for only `-0.010%` `[-0.006%..-0.013%]` portfolio reach. |
| `Function.prototype.call` -> in-dispatch JS target | **Deferred** | `75,001` calls in `immutable/persistent` (`-0.006%` portfolio; `moment/dates`'s `743,933` calls target `ArrayPrototypeSome`, blocked by `vm_fast_native` Invariant 1 zero-VM-re-entry). |
| Residual Dev10 materialization bundle (`FunctionPrologueEnd` `169k`, `Add(str)` `156k`, `Unary` `123k`, `TypeofGlobal` `115k`, `CallGlobal("String")` `79k`) | **Deferred to Stage 20** | Five unrelated mechanisms totaling `-0.050%` `[-0.031%..-0.066%]` portfolio; evaluate individually after Stage 19 settles. |
| `GetPropNamed` on statically non-captured `Number` primitives (`82,058` `local_c_Some(Number).f0x01`) | **Excluded from `S19.5` / Deferred** | Flows through `#[inline(always)] fast_get_named_hot_into` inside `run_frame_dispatch::<false>`; adding a `Number` arm would violate `S19.5`'s zero-`dispatch.rs` / `ident=True` invariant. |
| `S17.3` `unsafe` library-level `HeapRc<T>` slab | **Remains Deferred** | Reaches only `29.72%` of Dev10 allocs (`~106i`/pair -> `~1.1%` gross / `~0.5–0.8%` net Dev10 ceiling) against `unsafe`/Miri/ASan/Cycle-GC/RSS cost. |
| `S17.2` segment-level reference elision | **Remains Closed** | Standing T077 rule; nothing in Stage 18 changed its precondition. |
| Post-read fallback inside `try_binary_slow` (Stage 18 `S18.3` V1/V2/V3) | **Rejected / Superseded** | All three variants failed `try_binary_slow` `subq <= 72 / rbp <= 80` (§4.1); replaced by pre-prologue sibling tail-call split in `S19.2`/`S19.3`. |

---

## 5. Lead Decision 1 — `S19.2` Part B Pre-Gate Failure (`try_binary_slow`'s Second Structural Wall)

`S19.2` Parts A + B + C were built and Part B's router failed its hard
`x86_64` ASM pre-gate on the first trial. **Fallback A was taken as written,
with zero repair rounds spent on Part B**, per §2 `S19.2` and the
implementation brief.

| Symbol (Part B trial, `x86_64-apple-darwin`, `cgu=1`) | copies | insns | padded B | `subq` | `(%rbp)` | `callq` | Gate |
| --- | ---: | ---: | ---: | :---: | ---: | ---: | --- |
| `inline_data::try_binary_slow` (router) | 1 | 24 | 80 | `None` | 2 | **2** | `<= 15` insns, `rbp == 0`, **0 `callq`** — **FAIL** |
| `inline_data::try_binary_slow_numeric` | 1 | 1,135 | 4,816 | 72 | 80 | 16 | `subq <= 72`, `rbp <= 80`, `insns <= 1,136` — PASS |

**The mechanism, and why it is a second wall and not the first one again.**
§4.1 argued the pre-prologue sibling tail-call split escapes S18.3
V1/V2/V3's register pressure, and on that count it was **right**:
`try_binary_slow_numeric` landed at exactly the baseline `72 / 80`, which
is what S18.3 could never reach. The design did not fail on spills. It
failed on the calling convention: `try_binary_slow` takes **8 scalar
arguments**, so on the `x86_64` SysV ABI `right_reg` arrives at
`0x10(%rbp)` and `flags` at `0x18(%rbp)`. After zero-extending `flags`
(`movzbl 0x18(%rbp), %r10d`) to test `op_code`, LLVM 22.1.2 re-pushed both
stack arguments (`pushq %r10; pushq %rax`) and emitted **real `callq`
instructions instead of sibling `jmp` tail calls** — a router that was
supposed to be a pure dispatch jump became two real calls.

This is a genuinely new finding and it is **the gate working as designed**:
the pre-gate required `0 callq` precisely because "a different helper
signature" was not accepted as an answer, and the signature is what broke.

**Consequences, recorded as lead decisions:**

1. **`S19.3`'s precondition is unmet.** §2 makes `S19.3` conditional on
   `S19.2` Part B landing; Part B did not land, so **`S19.3` is skipped**
   and no host time is spent on it. `RegOp::Binary` `StrictEq`/`StrictNe`
   and `Binary::Instanceof` remain on baseline `try_binary_slow`.
2. **`try_binary_slow` now carries two documented structural walls**: five
   saturated callee-saved GPRs on `x86_64` (Stage 18 `S18.3`), and 8 scalar
   arguments of which 2 are stack-passed, defeating sibling tail calls
   (Stage 19 `S19.2` Part B). Both walls are consequences of the same root
   cause — **the function's argument count** — so any future attempt on this
   path must *reduce* `try_binary_slow`'s arity before it adds anything to
   it. Carried to Stage 20; it is not a Stage 19 item.
3. §4.1 stands as written but is now **incomplete, not wrong**: it compared
   the designs at the register-allocation level and omitted the ABI level.
   A future pre-gate on a router must bound arity, not only `subq`/`rbp`.

## 6. Lead Decision 2 — `S19.1` / `S19.2` Cross-Layout Screen & Adjudication

Job `20261210T210507Z-t077-s19ab-screen-r2`, exit `0` after `5,812 s`,
guard `S19_GUARD ok`, all 12 per-offset screens `SCREEN_EXIT 0=complete`.
`A = 94b170ba` (branch base, tree `9c17f986`, identical to main's merge
commit `d21bdd6f`), `B = d6616133` (`S19.1`), `C = ecef608f` (`S19.2`
Fallback A). 6 v7 offsets `(0, 16, 32, 240, 512, 1008)` x 3 pairs x 86
cases, `--timing`. A 3-pair screen is below `layout_rule.evaluate`'s
5-pair minimum and is **directional**; the rule's shape is applied here,
and stage acceptance is a separate certified run.

**A queueing error of the lead's, recorded for the workflow.** The first
attempt died in 1 s: it named `d21bdd6f`, which is main's merge commit and
exists only on main, never on the ref pushed to the runner.
`layout_variants` fails at `git rev-parse --verify`, which is the correct
place to fail. The requeue uses full 40-char shas with
`BASE=94b170baa94ce159248eb9e898dca129c1774f99`. **An iMac job may only
name revisions reachable from the ref pushed to the runner**; a
tree-identical substitute must be stated with its equivalence evidence.

### 6.1 Both sub-steps met every declared target

| `S19.1` (A->B) | instructions | wall |
| --- | ---: | ---: |
| `broad/closure_allocation_call` | **0.6457** | 0.6185 |
| `broad/array_allocation` | **0.9722** | 0.9666 |
| `development/lodash/transform` | 0.9975 | 0.9953 |
| `external/sunspider-1.0/3d-cube` | 0.9976 | 0.9856 |
| `external/sunspider-1.0/crypto-aes` | 0.9981 | 0.9953 |
| `external/jetstream3-js-subset/cdjs` | 0.9991 | — |
| Broad lane instruction geomean | **0.98183** | 0.9846 |
| Portfolio instruction geomean | **0.99466** | 0.9953 |

| `S19.2` (B->C) | instructions | wall |
| --- | ---: | ---: |
| `external/sunspider-1.0/3d-raytrace` | **0.9075** | 0.9127 |
| `development/immutable/persistent` | **0.9660** | 0.9702 |
| `development/graphlib/paths` | 0.9892 | 0.9765 |
| `development/lodash/transform` | 0.9936 | 0.9934 |
| Dev10 lane instruction geomean | **0.99508** | 0.9929 |
| Portfolio instruction geomean | 0.99865 | 0.9975 |

Composed A->C: portfolio instructions **0.99333**, wall **0.99281**; Broad
`0.98218 / 0.98335`, Dev10 `0.99469 / 0.99344`, External
`0.99822 / 0.99735`, Sentinel `1.00124 / 0.99738`. Every lane wall geomean
is inside its v7 ceiling. **No case rejects**: nothing reaches the
three-tier hard cap (`median > 1.03`), and no case shows persistent
six-layout wall cost.

### 6.2 Both sub-steps breach their pre-declared controls — repair round spent

| `S19.1` control | measured | v7 `instruction_band` | |
| --- | ---: | ---: | --- |
| `broad/plain_function_call` | 1.0000 | 1.0008 | OK |
| `sentinel/recursive_call_tree` | **1.0024** | 1.0008 | **BREACH** |

Seven more cases sit above band, and all seven are calls that are **not**
plain: `function_call_two_args 1.0027`, `method_call 1.0025`,
`controlflow-recursive 1.0024`, `polymorphic_call_site 1.0024`,
`capturing_closure_call 1.0019`, `dynamic_method_call 1.0019`,
`crypto-sha1 1.0009`. Sentinel is the only lane whose instruction geomean
exceeds `1.0` (`1.00125`). `plain_function_call` at exactly `1.0000` is the
diagnostic: the cost is on the two edges the `FAST_CALL_UNKNOWN` test was
added to, not in the plain-call fast path. `FAST_CALL_UNKNOWN = 0` and
`FAST_CALL_IN_DISPATCH = 0x20`, so for *admission* the new test is
redundant with a check that already excluded it; it is load-bearing only
for *resolution*. At `fast_frame.rs:1426` it sits ahead of the `resolved`
split, so every `Call`/`CallResolved` through the trampoline runs it (agy
measured it as a single `testb; je`); at `:809` it sits on the
`!plain_call_admits_in_dispatch` edge, which is cold for a plain strict
call but taken on **every** call for a non-strict method call.

| `S19.2` control | measured | v7 `instruction_band` | |
| --- | ---: | ---: | --- |
| `broad/global_read` | 1.0000 | 1.0008 | OK |
| `broad/captured_read` | 1.0000 | 1.0008 | OK |
| `broad/captured_write` | 1.0000 | 1.0008 | OK |
| `broad/top_level_function_call` | **1.0089** | 1.0008 | **BREACH** |
| `external/sunspider-1.0/3d-morph` | **1.0107** | 1.0008 | **BREACH** |

Plus `bitops-bitwise-and 1.0127i / 1.0354w` (4 of 6 offsets above its
`wall_band 1.0351`), `imaging-gaussian-blur 1.0028`,
`papaparse/csv 1.0026`, `diff/compare 1.0021`,
`string-validate-input 1.0015`. `bitops-bitwise-and` and `3d-morph` are
**control events** under `layout_rule.py` — `min > max(1.01, band)` at all
six offsets, so consistent and not placement.

**The mechanism was predicted by the implementer and priced by the
measurement.** agy's handoff flagged that Fallback A's
`try_compare_slow_dispatch` "adds a small 31-insn non-tail-call wrapper on
the `!fast_read_opt_two_hot` `CompareJumpFalse` path" and left it to the
screen. The screen priced that hop at `+0.9%` to `+1.3%`: the three
captured/global read controls at exactly `1.0000` rule out the new captured
helper and `with_operand_value_ref`, and every breaching case is a
top-level loop whose counter is a global-root slot, so `!fast_read` holds
and *every* loop comparison pays the added call layer and its 8-argument
marshalling. `bitops-bitwise-and` is `i < 600000` over 600k iterations.

**The lead's own pre-screen risk call was wrong, and the record should say
so.** I flagged Part C growing `eval_binary_without_env` from `583` to
`691` insns as the danger, because Stage 18 recorded that function growing
and regressing `lodash/transform` to `1.0022i`. It did not: the relational
block grew one arm of the outer `match op`, which adds no instructions to
the `BitAnd` arm, and `lodash/transform` **improved** to `0.9936`. The
`+108` instructions cost nothing measurable; the dispatch hop cost
everything.

### 6.3 Decision

Each sub-step's written fallback for a control regression is to drop the
regressing half. **I am not invoking it yet**, and the reason is on the
record: the `1 + 1` budget is one implementation *and one repair round*,
then the fallback — not the fallback instead of the repair. Both breaches
have a diagnosed, local, behaviour-preserving mechanism, and the fallbacks
would discard `-35.4%` on `closure_allocation_call` and `-9.25%` on
`3d-raytrace` to avoid costs of `+0.24%` and `+1.27%`. The single repair
round is spent on both sub-steps, with the requirement that a resolved
callee pay **zero** extra hot-path instructions and that the non-`StrictEq`
compare path reach `try_compare_numbers_slow` with no added call layer.
`try_compare_jump_false_general`'s `subq <= 56 / rbp <= 23` pre-gate still
binds; if the repair clears the controls but breaches it, that is a result
to report, not a trade to make unilaterally. If the repair fails, the
written fallbacks apply as frozen.
