# T077 Structural NG-Gap Diagnostic Inventory (`64bb7ac5`)

- **Base revision**: `64bb7ac5fe96a4cc044589c57fe0900dca8f1d07` (`main`, post-Stage 19 S19.1/S19.2 screen adjudication; `crates/` identical to Stage 19 baseline `88c9eee2` / `a5ff9891`).
- **Companion design draft**: [T077-structural-ng-gap.md](../../proposals/T077-structural-ng-gap.md) (**DRAFT**, not frozen).
- **Provenance & hard disclaimers**:
  - All profiling and instruction counts below were measured locally on macOS `aarch64` (`Apple Silicon`) at `64bb7ac5` using the exact `tools/benchmark/build_cache.py` `RUST_RECIPE` (`codegen-units=1`, `lto="fat"`, `opt-level=3`, `panic="abort"`, `--features agents`, `CARGO_ENCODED_RUSTFLAGS="-Csymbol-mangling-version=v0\x1f-Cllvm-args=-align-all-functions=4"`), compared against QuickJS-NG (`third_party/quickjs-ng/build/qjs`).
  - **All `aarch64` timings, cycles, and instruction attributions are directional only.** No acceptance gate is derived from M1 profiles; all formal acceptance gates live exclusively in [imac-x86_64-rust1.95-fat1-layout-v7.json](../../../benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v7.json) (T081).
  - All `x86_64` ASM measurements were cross-compiled locally for `x86_64-apple-darwin` at `64bb7ac5` with the exact same v7 `RUST_RECIPE` and verified to match Stage 19's `88c9eee2` x86_64 baseline (`run_frame_dispatch::<false>` `14,880 B`, `subq 152`, `(%rbp) 230`).
  - Zero iMac jobs were submitted. `benchmarks/held-out*` was neither read nor profiled.
  - Repeatable local script: `/Users/qingyingliu/Code/co-work-space/tmp/qjs-ng-gap/profile_gap.py` (`--perf-counters` and `--profile --sample-repeats 3`).

---

## 1. Call, Method, `new`, and Return Path Inventory (Task 1a)

### 1.1 Call Tiers (5 distinct JS→JS tiers)

| Tier | Entrypoint (`file:line`) | Admission Predicates | Fallback Trigger & Destination | Fallback / Per-Call Cost |
| --- | --- | --- | --- | --- |
| **T0** In-dispatch `FastFrame` trampoline | `dispatch.rs:495-617` → `FastCtx::{try_fast_call_local, try_fast_call_global, try_fast_call_or_resolved}` (`fast_frame.rs:758, 999, 1358`) | `!SLOW` (`vm.rs:443`: `allow_fast_calls = !SLOW`), `FAST_CALL_IN_DISPATCH` (`vm_call_fast.rs:28, 90`: `CLEAN_SIMPLE`, `contiguous_param_base != NO_REG`, `!has_dynamic_high_locals`, `!needs_ref_hooks`, `!lexical_this \|\| !uses_this`, `lexical_scope_proof == 0`, not `FAST_CALL_UNKNOWN`, not class ctor, no `arguments`/`super`/`capturing_closures`/`has_name_binding`/`eval`/`with`), `js_frames < max_js_frames`, `frame_ptr < frame_limit`, `avail_slots` sufficient; plain call requires `!uses_this \|\| (strict && !lexical_this)`, method call requires `strict \|\| !uses_this \|\| is_fast_object_receiver`. **`RegOp::New` (`dispatch.rs:568`) is never admitted.** | Any predicate failure returns `None` → `FastCtx::materialize_fast_frames` (`fast_frame.rs:1692`) flushes all shadow frames onto `active_storage` and exits `run_frame_dispatch` to outer `Vm::dispatch` (`vm.rs:420`). | Even on hit: `try_fast_call_local` (`404i`, `subq 120`, `61 rbp`), `try_fast_call_or_resolved` (`428i`, `subq 184`, `115 rbp`), `try_fast_call_global` (`542i`, `subq 120`, `131 rbp`), `install_owned_callee_active` copies 136-byte `ActiveFrameCache`. On fallback: materializes entire fast stack (`~199i` + per-frame `FrameHeader` flush + outer loop re-entry). |
| **T1** Outer-loop `CLEAN_SIMPLE` direct-leaf push | `vm.rs:519-567` → `Vm::try_fast_call_local` (`vm_call_fast.rs:328`), `Vm::handle_call_global`, `Vm::try_fast_direct_construct` (`vm_call_fast.rs:597`) | `DirectLeafTemplate` present (incl. `FAST_CALL_UNKNOWN` lazy resolve, non-contiguous params, sloppy `this` coercion, `FAST_CALL_SLOPPY_DIRECT`, ordinary `new`, base-class `new` with direct/constant fields, `Function.prototype.call` in-place forwarding at `vm_call.rs:358-408`). | Missing `DirectLeafTemplate`, `has_dynamic_high_locals` (`k0x03`), `needs_ref_hooks`, derived ctor / `reads_new_target` / `creates_closures` ctor, native callee, proxy/non-callable → falls to `dispatch_call_slice` (`vm_call.rs:829`) or `dispatch_construct_slice` (`vm_call.rs:1086`). | Exits inner dispatch (`Vm::dispatch::<false>` `975i / subq 376`), calls `Vm::try_fast_call_local` (`852i / subq 264 / 179 rbp`) or `try_fast_direct_leaf_call_ool` (`799i / subq 184`), pushes 64-byte `FrameHeader` via `push_clean_direct_leaf` (`frame_bank.rs:203`), installs `ActiveFrameCache`, re-enters `run_frame_dispatch`. |
| **T2** Outer-loop indexed cold-frame push | `vm_call.rs:1026, 1190, 1234` (`enter_indexed_function_activation`) → `prepare_full_frame_into_storage` (`vm_frame_init.rs:63`) | Indexed-only function with `has_dynamic_high_locals`, `needs_ref_hooks`, or constructor with `reads_new_target`/`creates_closures`. | Functions needing lexical/captured/arguments/super/eval env → T3. | `dispatch_call_slice` (`2,206i / subq 856 / 599 rbp`) or `dispatch_construct_slice` (`1,698i / subq 1,016 / 445 rbp`) + `prepare_full_frame_into_storage` (`3,850i / subq 648 / 745 rbp`) + `Box<ActivationContext>` + pooled `Box<ColdFrame>`. |
| **T3** Outer-loop generic full-frame push | `vm_call.rs:1053, 1275, 1339` (`enter_function_activation`) → `prepare_full_frame_into_storage` (`vm_frame_init.rs:63`) | Capturing closures (`k0x01`, `75.8%` of `k0x01` in Stage 19 attribution), `arguments` (`14.6%`), `super` (`9.3%`), derived constructors, `eval`/`with`, rest/pattern params, `has_name_binding`. | None (general fallback). | Same `dispatch_call_slice` + `prepare_full_frame_into_storage` (`3,850i`) + upvalue `Vec` clone + `local_upvalues` / `ArgumentsRecipe` + `Box<ColdFrame>`. |
| **T4** Re-entrant shared-stack Rust→JS callback | `function/call.rs:42-395` → `eval_shared_stack_direct_leaf` (`vm.rs:159, 196`) or `prepare_bytecode_call` → nested `Vm::run_completion` (`frame_stack.rs:119`) | Native builtin (`Array.prototype.{map,forEach,sort}`, `String.prototype.replace`, `JSON.parse` reviver, etc.) calling a JS callback. | Non-direct-leaf callbacks take generic `eval_call_bytecode`. | Pushes onto `active_storage` at `boundary_depth > 0`, runs nested `Vm::run_completion` (`521i / subq 200`), `eval_shared_stack_direct_leaf` (`103i / subq 320`). **1,503,289** entries on Dev10 (`lodash 562.5k`, `immutable 362.3k`, `meriyah 134.0k`). |

### 1.2 Return Tiers (3 distinct return tiers)

| Tier | Entrypoint (`file:line`) | Admission Predicates | Fallback & Cost |
| --- | --- | --- | --- |
| **R0** In-dispatch fast return | `dispatch.rs:1171` → `FastCtx::try_fast_return` (`fast_frame.rs:689`) | `fast_depth > 0`, `!SLOW`, `CLEAN_SIMPLE`, non-`CONSTRUCT`, `src` passes `fast_read_slot_hot`. | `190i / subq 40 / 14 rbp`. Clears `written_ranges` + prefix, pops shadow `FastFrame`, writes return slot into caller, stays in `run_frame_dispatch`. Fallback materializes fast frames → R1/R2. |
| **R1** Outer-loop fast return | `vm.rs:512` → `Vm::try_fast_return_to_caller` (`frame_stack.rs:64`) | `frames.len() > boundary_depth + 1`, `CLEAN_SIMPLE`, `!CONSTRUCT_DERIVED`, `src` passes `fast_read_slot_hot`. | `642i / subq 184 / 92 rbp`. Handles `CONSTRUCT` object-return check, clears `written_ranges`, pops `FrameHeader`, calls `load_active_from_top()`, re-enters `run_frame_dispatch`. |
| **R2** Generic completion settle | `vm.rs:606` → `Vm::run_completion` (`frame_stack.rs:119`) → `Vm::settle_return_to_caller` (`frame_stack.rs:255`) | Any cold/generic frame, `CONSTRUCT_DERIVED`, `boundary_depth` return, or non-fast-read `src`. | `settle_return_to_caller` (`725i / subq 184 / 112 rbp`) + `run_completion` (`521i`). Clears full register window, recycles `Box<ColdFrame>`, reloads active cache. |

### 1.3 `64bb7ac5` Measured Event Counts (`--features agents,perf-counters`, `QJS_PERF_COUNTERS=1`)

Command: `python3 /Users/qingyingliu/Code/co-work-space/tmp/qjs-ng-gap/profile_gap.py --perf-counters` at `64bb7ac5`.

| Case | Ops (M) | `FastCall` (T0) | `FC_FB` (T0→T1) | `DLF` (T0+T1) | `GenFrm` (T2+T3) | `MatEv` | `MatFrm` | `Native` | `ShStk` (T4) | `ArgMat` | `CellAl` | `BindBnd` | `TxtPrb` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `lodash/transform` | 86.94 | 4,273,546 | 123,509 | 4,917,018 | 41,094 | 685,229 | 1,369,662 | 245,978 | 562,520 | 58 | 42,276 | 240,615 | 155,946 |
| `meriyah/parse` | 76.01 | 2,020,322 | 143,064 | 2,290,859 | 13,002 | 477,120 | 555,108 | 563,965 | 133,971 | 0 | 8,094 | 936,086 | 16,827 |
| `immutable/persistent` | 103.51 | 4,140,955 | 579,695 | 5,191,848 | 237,618 | 880,196 | 1,921,891 | 952,622 | 362,254 | 50,001 | 196,275 | 986,342 | 32,986 |
| `moment/dates` | 172.15 | 7,392,843 | 12,184 | 7,702,634 | 55,424 | 1,488,031 | 3,287,883 | 5,706,967 | 86,400 | 43,200 | 55,781 | 1,068,026 | 802,933 |
| `js-yaml/document` | 105.76 | 3,507,780 | 68,709 | 3,526,705 | 39,293 | 244,752 | 463,256 | 2,564,266 | 171 | 3 | 98,363 | 18,425 | 336,439 |
| `graphlib/paths` | 31.11 | 821,514 | 99,445 | 947,210 | 53,560 | 117,729 | 138,834 | 161,600 | 75,480 | 33,503 | 36,479 | 8,021 | 65,865 |
| `diff/compare` | 166.17 | 2,315,248 | 51,211 | 2,389,905 | 72,285 | 56,650 | 58,245 | 1,348,500 | 70,753 | 2 | 18,230 | 2,288,119 | 4,147,536 |
| `big.js/arith` | 206.46 | 20,701 | 1,519 | 31,235 | 2 | 17,404 | 18,302 | 136,502 | 0 | 0 | 98 | 11,411 | 126,398 |
| `papaparse/csv` | 46.31 | 910,924 | 89 | 1,076,991 | 61 | 294,899 | 516,055 | 2,223,927 | 91,443 | 0 | 763 | 1,236,754 | 2,588,292 |
| `matter-js/simulate` | 238.79 | 591,194 | 374 | 711,660 | 357 | 39,902 | 77,631 | 342,475 | 120,297 | 207 | 923 | 959 | 43,927 |
| **Dev10 Total** | **1,233.22** | **25,995,027** | **1,079,799** | **28,786,065** | **512,696** | **4,301,912** | **8,406,867** | **14,246,802** | **1,503,289** | **126,974** | **457,282** | **6,794,758** | **8,317,149** |
| `ext/bitops-bitwise-and` | 7.80 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1,800,013 | 1,256 |
| `ext/math-partial-sums` | 3.17 | 0 | 5 | 5 | 0 | 0 | 0 | 63,488 | 0 | 0 | 0 | 761,986 | 1,436 |
| `ext/crypto-md5` | 3.13 | 112,092 | 9 | 112,100 | 0 | 41 | 122 | 15,858 | 0 | 0 | 0 | 18 | 9,419 |
| `ext/controlflow-recursive` | 2.66 | 245,470 | 19 | 245,489 | 0 | 16 | 1,603 | 0 | 0 | 0 | 0 | 10 | 1,260 |
| `ext/3d-raytrace` | 4.94 | 38,997 | 1,360 | 56,627 | 1 | 15,294 | 16,224 | 5,533 | 0 | 0 | 0 | 51,438 | 8,236 |
| `ext/cdjs` | 100.38 | 2,510,993 | 36,081 | 2,860,039 | 18,038 | 284,737 | 408,431 | 650,926 | 0 | 0 | 0 | 17 | 1,664 |
| `ext/raytrace-pub-fields` | 91.50 | 1,231,983 | 27 | 2,209,859 | 180 | 717,095 | 782,564 | 20,820 | 0 | 0 | 0 | 8 | 1,698 |
| `broad/top_level_fn_call` | — | **0** | 1 | **100,002** | 0 | 0 | 0 | 3 | 0 | 0 | 0 | 21 | 1,521 |
| `broad/closure_alloc_call` | — | 2 | **100,001** | 100,004 | 0 | 1 | 1 | 3 | 0 | 0 | 0 | 16 | 1,511 |
| `broad/captured_write` | — | 100,001 | 3 | 100,004 | 1 | 1 | 1 | 3 | 0 | 0 | 0 | **300,016** | 1,511 |
| `sentinel/recursive_tree` | — | 1,270,000 | 3 | 1,270,004 | 0 | 1 | 1 | 3 | 0 | 0 | 0 | 21 | 1,436 |

Key observation on `broad/top_level_function_call`: top-level scripts execute in `run_frame_dispatch::<true>` (`SLOW = true`), which hard-disables in-dispatch calls (`allow_fast_calls = false` at `vm.rs:443`), producing `FastCall = 0` and `100,002` outer-loop `DLF` bounces for 100k iterations (`3.71×` instructions vs NG).

---

## 2. Inner Dispatch Loop Exits & Frame Materializations (Task 1b)

Every exit from `run_frame_dispatch::<SLOW>` (`dispatch.rs:76`) either calls `fast.materialize_fast_frames(...)` (`fast_frame.rs:1692`) when `fast.depth() > 0` or returns `FrameExit::SlowInst(pc)` to `Vm::dispatch` (`vm.rs:420`), which executes one instruction in the outer `match` and re-enters `run_frame_dispatch`.

### 2.1 Complete Exit Taxonomy (`file:line`)

| Exit Category | `dispatch.rs` Lines | Condition Causing Exit | Dev10 `MatEv` / Stage 19 Probe 1 & 2 Counts |
| --- | --- | --- | --- |
| **Unconditional `RegOp::New`** | `dispatch.rs:568-571` | `New` has no in-dispatch path; always exits to `Vm::dispatch` → `try_fast_direct_construct` / `dispatch_construct_slice`. | `337,085` Dev10 `mat_ev` + `971,210` Ext45 (`raytrace-public-class-fields 717k`, `cdjs 254k`) = **`1.31M` materializations** (Stage 19 [attribution](../T077-stage19-attribution/README.md) §3.2). |
| **Call fallbacks (`Call`, `CallLocal`, `CallGlobal`, `CallResolved`, `CallMethod*`)** | `dispatch.rs:495-617` | `SLOW = true` (`allow_fast_calls = false`), native callee not in `vm_fast_native`, `FAST_CALL_UNKNOWN` (`k0x00`), capturing/arguments/super callee (`k0x01`), `has_dynamic_high_locals` (`k0x03`), sloppy non-object method receiver, or frame/slot limit. | **`1,079,799`** Dev10 `FC_FB` (`immutable 579.7k`, `meriyah 143.1k`, `lodash 123.5k`, `graphlib 99.4k`, `js-yaml 68.7k`, `diff 51.2k`) + `14.25M` `Native` (unadmitted natives exit). |
| **Binary / Compare slow paths** | `dispatch.rs:778-975` | Non-number or captured-cell operands failing `try_binary_slow` / `try_compare_jump_false_general` (e.g. captured `StrictEq`/`StrictNe`, `Instanceof`, `In`, non-number relational, `BigInt`, object `ToPrimitive`). | **`2,569,020`** Dev10 bounces (`1,101,636 mat_ev` + `1,467,384 seg0`), dominated by captured `StrictEq`/`StrictNe` (`S19.2`) and `Instanceof` (`S19.3`). |
| **Property IC misses & non-object reads/writes** | `dispatch.rs:620-775` (`inline_props.rs`) | `GetProp` / `SetProp` / `GetPropNamed` / `SetPropNamed` / `GetMethodNamed` on string/number/prototype-getter/accessor/IC miss/proxy/out-of-bounds/dynamic-append shape miss. | `537k` `GetProp` + `153k` `GetPropNamed` (`String`/`Number`) + `SetPropNamed` dynamic-append misses (`S19.4`/`S19.5`). |
| **Rare / general ops routed out** | `dispatch.rs:1020-1170` | `EnumerateKeys`, `ForInKeyIsEnumerable`, `NewObject`/`NewArray` cold forms, `DefineProperty`, `DeleteProp`, `Typeof` non-fast, `Throw`, `Try`/`Catch`, `Iterator*`, `Yield`/`Await`, `Super*`, `With*`, `Eval`, `NewClass`, `Rest`, `Spread`. | `EnumerateKeys` alone = **`228,571`** Dev10 `mat_ev` (`meriyah`, `lodash`, `js-yaml`); total Dev10 **`4,301,912` `MatEv` materializing `8,406,867` frames** (avg `1.95` frames flushed per exit!). |
| **Return fallback (`RegOp::Return`)** | `dispatch.rs:1171-1189` | `fast.depth() == 0` (outer `Vm::dispatch` frame), `CONSTRUCT` / `CONSTRUCT_DERIVED`, `SLOW`, or non-fast-read return slot. | Every T1/T2/T3/T4 call (`~2.8M` non-T0 DLF + `513k` GenFrm + `1.50M` ShStk) + every materialized T0 frame (`8.41M` `MatFrm`) must return via R1 (`try_fast_return_to_caller`) or R2 (`settle_return_to_caller`). |
| **Binding slow paths** | `dispatch.rs:121-250` | `LoadLocal`/`StoreLocal`/`AssignLocal` on TDZ/sloppy-global/direct-eval/`with`/module-import, `BindingBoundary` in `SLOW` failing inline elision, `GlobalOp` miss in `try_fast_global_op`. | Drives `6,794,758` Dev10 `BindBnd` events + `1.80M` on `bitops-bitwise-and` + `762k` on `math-partial-sums` + `300k` on `captured_write`. |

**Amplification effect**: Each time a leaf function exits dispatch at depth `d` (e.g., for `New`, `EnumerateKeys`, or a native call), `materialize_fast_frames` flushes all `d` ancestor `FastFrame`s (`8.41M` frames across `4.30M` events on Dev10). Every one of those `8.41M` frames can no longer take `R0` (`try_fast_return`) and must bounce out through `Vm::dispatch` + `R1` (`try_fast_return_to_caller`), multiplying loop-exit cost by the call depth!

---

## 3. Compile-Time-Known Runtime Checks in Hot Ops (Task 1c)

All facts below are already known by `qjs-runtime`'s compiler (`BindingPlan` / `RegLowering` / `static_locals.rs`) when emitting bytecode, yet are re-checked dynamically at runtime:

| Op Family | File:Line | Runtime Check Performed Today | Static Fact Known at Compile Time |
| --- | --- | --- | --- |
| **Local / Captured Load & Store** (`LoadLocal`, `StoreLocal`, `AssignLocal`, `StoreConstLocal`) | `dispatch.rs:199-245`, `inline_data.rs:310-490`, `vm_bindings.rs:480-567` | (1) Tests `(flags & FLAG_*_STATIC) != 0` on every op. (2) Same opcode handles private local, received upvalue, own captured cell, global-root script var, sloppy-global fallback, and module import. (3) `try_captured_cell_load` → `try_captured_cell_load_slow` → `load_local_slow` tests up to 12 flags: `FAST_CAPTURED_CELLS`, `HAS_GLOBAL_ROOT`, `DIRECT_EVAL_WITH_STACK`, `has_binding_scope()`, `contains_direct_eval()`, `scope_cursor_is_none()`, `initialized_mutable_slots`, `realm_binding_slots` + generation, `indexed_cell_slots`, `sloppy_global_fallback`, `is_direct_eval_code()`, `local.name != "this"`, `module_import_value`. | `BindingPlan` statically classifies every binding as exactly one of: (a) private register slot, (b) own cell slot (fixed index, TDZ vs hoisted), (c) received upvalue (fixed upvalue index), (d) script lexical/var global binding, or (e) dynamic lookup (ONLY when `contains_direct_eval \|\| has_with`). |
| **Global Read / Write** (`LoadGlobal`, `StoreGlobal`, `StoreGlobalSloppy`) | `inline_data.rs:107-265`, `frame_meta.rs:163-191` | `try_fast_global_op` (`2,776i`, `subq 120`, `253 rbp`, **10 scalar args** pushing 4 onto the x86_64 stack) re-checks `has_binding_scope`, `active_reference_count`, `direct_eval_with_stack`, `scope_cursor_is_none`, `has_module_imports`, `has_global_binding_root`, `sloppy_fallback_slot`, and `has_global_hoist_slot` on every global op. | In functions/scripts free of `eval`, `with`, and module imports, global resolution depends only on global-object shape/generation (1 guard, not 8). |
| **`BindingBoundary`** | `dispatch.rs:121-163` | Emitted in loops inside `SLOW = true` scripts (`bitops-bitwise-and 1.80M` = `23.1%` of all ops; `math-partial-sums 762k` = `24.0%`) and capturing functions (`captured_write 300k` = `23.1%`, `diff 2.29M`, `papaparse 1.24M`). In `SLOW = true`, constructs `AdmissionContext` and calls `try_elide_event_inline` on every iteration. | When a loop body creates no closures capturing loop-scoped `let`/`const` bindings and contains no `eval`/`with`, per-iteration `BindingBoundary` is dead at compile time. |
| **Binary / Compare / Unary** (`Binary`, `BinaryConst`, `CompareJumpFalse`, `CompareConstJumpFalse`, `Unary`) | `dispatch.rs:778-975`, `inline_data.rs:972-1350` | Lack static-operand flags; dynamically inspect `active.fast_read_*_hot` / `ALL_LOCALS_FAST_READ` bitmasks on every op, even when operands are provably private locals or known cell slots. | Operand storage class (private slot vs cell slot vs upvalue) is fixed per register at compile time. |
| **Property Get / Set / Method** (`GetPropNamed`, `SetPropNamed`, `GetMethodNamed`) | `inline_props.rs:266, 541, 706-765` | `GetPropNamed` checks `site.is_length` on every named access; `GetMethodNamed` checks `fast_read_slot_hot` dynamically; `SetPropNamed` branches on 5 static flags (`discard_res`, `obj_is_local`, `obj_is_this`, `val_is_local`, `is_static`) + `is_global_object` at runtime. | `is_length` (known from static property atom), `obj_is_this`, `discard_res`, and local/cell operand class are compile-time constants. |
| **Call & Return** (`Call`, `CallResolved`, `CallLocal`, `Return`) | `dispatch.rs:477-618, 1171`, `fast_frame.rs:707, 795` | `Call`/`CallResolved` probes `native_entry.is_some()` inline before JS fast call; `CallLocal`/`Return` re-check `fast_read_slot_hot` and callee `FAST_CALL_*` bitmasks + `contiguous_param_base` + `uses_this` + `is_strict` on every dynamic call. | Caller `src` storage class is compile-time fixed; callee entry descriptor (`FrameTemplate`) can be pre-resolved to a single entry-kind tag or function pointer at compile time / first call. |

---

## 4. `x86_64-apple-darwin` Dispatch Loop ASM Anatomy (`64bb7ac5`, Task 1d)

Cross-compiled at `64bb7ac5` with exact v7 `RUST_RECIPE` (`rustc 1.95.0 / LLVM 22.1.2`, `cgu=1`, `lto="fat"`, `-Csymbol-mangling-version=v0 -Cllvm-args=-align-all-functions=4`), disassembled with `/opt/homebrew/opt/llvm/bin/llvm-objdump`.

### 4.1 Hot VM Function Size & Spill Table

| Symbol (`qjs_runtime::`) | Padded B | Insns | `subq` (B) | `(%rbp)` refs | `callq` | Notes |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| `bytecode::vm::dispatch::run_frame_dispatch::<false>` | 14,880 | 3,158† | **152** | **229**† | **86**† | †Code `0x100405a50..0x100409184`: **3,158 insns (`14,132 B`), `229` `(%rbp)`, `86` direct `callq`** + `748 B` (187-entry) jump table (`14,880 B` padded). Raw objdump over jump-table bytes adds 1 spurious `(%rbp)` (`230` in Stage 19's grep metric) and 2 spurious `callq` (`88`). |
| `bytecode::vm::dispatch::run_frame_dispatch::<true>` | 15,232 | 3,566 | 120 | 198 | 95 | Top-level script & `eval`/`with` slow dispatch (`allow_fast_calls = false`). |
| `bytecode::vm::Vm::dispatch::<false>` | 4,384 | 975 | 376 | 169 | 23 | Outer bounce loop. |
| `bytecode::vm::Vm::run_completion` | 2,256 | 521 | 200 | 125 | 26 | Frame completion loop. |
| `FastCtx::try_fast_call_local` | 1,664 | 404 | 120 | 61 | 7 | T0 local callee push. |
| `FastCtx::try_fast_call_or_resolved` | 1,888 | 428 | 184 | 115 | 4 | T0 generic/method callee push. |
| `FastCtx::try_fast_call_global` | 2,288 | 542 | 120 | 131 | 18 | T0 global callee push. |
| `FastCtx::try_fast_return` | 656 | 190 | 40 | 14 | 7 | R0 fast return. |
| `FastCtx::materialize_fast_frames` | 800 | 199 | 88 | 31 | 8 | Shadow stack flush on exit. |
| `FastCtx::push_owned_borrowed_args_frame` | 864 | 205 | 104 | 48 | 4 | Helper inside T0. |
| `FastCtx::push_owned_values_frame` | 1,008 | 236 | 88 | 48 | 7 | Helper inside T0. |
| `Vm::try_fast_call_local` | 3,792 | 852 | 264 | 179 | 35 | T1 outer local call. |
| `Vm::try_fast_direct_leaf_call_ool` | 3,568 | 799 | 184 | 151 | 36 | T1 outer direct-leaf call. |
| `Vm::try_fast_return_to_caller` | 2,928 | 642 | 184 | 92 | 33 | R1 outer fast return. |
| `Vm::settle_return_to_caller` | 3,344 | 725 | 184 | 112 | 59 | R2 generic return settle. |
| `Vm::dispatch_call_slice` | 10,352 | 2,206 | **856** | **599** | 89 | T2/T3/native call router. |
| `Vm::dispatch_construct_slice` | 8,144 | 1,698 | **1,016** | **445** | 86 | T2/T3/native construct router. |
| `vm_frame_init::prepare_full_frame_into_storage` | **17,904** | **3,850** | **648** | **745** | **185** | T2/T3 frame construction. |
| `inline_data::try_fast_global_op` | 12,224 | 2,776 | 120 | 253 | 79 | **10 scalar args** (4 pushed on stack at call site!). |
| `inline_data::try_binary_slow` | 4,816 | 1,137 | 72 | 80 | 16 | **8 scalar args** (2 on stack; S19.2 Part B sibling tail-call wall). |
| `inline_data::try_compare_jump_false_general` | 1,632 | 449 | 56 | 23 | 13 | **8 scalar args** (all 5 callee-saved GPRs + `%rbp` saturated). |
| `vm_bindings::Vm::load_local_slow` | 4,864 | 1,097 | 168 | 113 | 43 | Slow local/captured/global loader. |
| `gc::collect_cycles_and_sweep_inner` | 13,664 | 3,037 | 440 | 519 | 175 | 3-pass cycle collector. |

### 4.2 Why `run_frame_dispatch::<false>` Spills on `x86_64`

Inspection of `run_frame_dispatch::<false>` disassembly (`0x100405a50..0x100409184`) exposes the exact structural cause of the 4 historical spill regressions (`S12.0`, `S12.2`, `S13.4`, Stage 11) and the larger x86_64 vs M1 wall gap (`lodash` M1 cycles `1.11×` vs iMac wall `1.60×`):

1. **Only 2 of 5 callee-saved GPRs hold loop-carried state**: `%rbx = regs_ptr` (4 writes) and `%r12 = pc` (6 writes).
2. **`%r13`, `%r14`, `%r15` are NOT loop-carried**: LLVM repurposes them as call-surviving scratch temporaries across the `86` `callq` sites inside inline arms (`%r13`: 21 writes, `%r14`: 101 writes, `%r15`: 60 writes).
3. **Hot loop pointers are ALREADY spilled to the stack**: `active_ref` lives at `-0x38(%rbp)` (**80 memory refs**), and `frame` lives in caller-saved `%r11` + spilled at `-0x30(%rbp)` (**66 memory refs**) — **`146 / 229 = 63.8%`** of all `(%rbp)` references in the dispatch loop!
4. **Inlined drops and high-arity calls explode live ranges**: The `86` `callq` sites in `run_frame_dispatch::<false>` break down into:
   - **`27×` `value::heap_rc::drop_erased_header`** (inlined refcount-drop slow paths scattered across register-overwriting arms — 31.4% of all calls in the dispatch function!),
   - **`8×` panic/abort stubs** (`5× panic_fmt`, `1× abort_refcount_overflow`, `1× expect_failed`, `1× panic_already_mutably_borrowed`),
   - **`10×` `RawValue`/conversion helpers** (`3× is_truthy_bigint_cold`, `2× RawValue::view`, `2× strict_eq`, `2× strict_eq_distinct_heap_cold`, `1× to_int32_number_slow` ×2),
   - **`4×` `FastCtx` call/return trampolines** (`try_fast_call_local`, `try_fast_call_global`, `try_fast_call_or_resolved`, `try_fast_return`),
   - **`37×` out-of-line `inline_data` / `inline_props` / `vm_call` / `vm_fast_native` / `frame_meta` helpers**, many taking **6–10 scalar arguments** (e.g., `try_fast_global_op` emits `4× pushq` + `callq` + `addq $0x20, %rsp`; `try_binary_slow` and `try_compare_jump_false_general` take 8 scalar args, forcing 2 stack args and killing sibling tail calls).

**Inline vs out-of-line summary**:
- **Inline inside `run_frame_dispatch::<false>`**: `LoadConst`, `LoadLocal`/`StoreLocal`/`AssignLocal`/`StoreConstLocal` (static private slots), `Add`/`Sub`/`Mul`/`AddConst`/`StrictEqConst` (int32/f64 fast paths), `CmpLtJumpFalse`/`CmpConstStrictEqJumpFalse` (number/const fast paths), `Jump`/`JumpIf*`, `UpdateLocal`, `GetPropNamed` (monomorphic `FLAG_GET_NAMED_STATIC` fast path via `#[inline(always)] fast_get_named_hot_into`), plus `27×` inlined `RawValue` overwrite-drop paths.
- **Out-of-line (staying in dispatch)**: `FastCtx::try_fast_call_*` / `try_fast_return`, `try_fast_native_slice_call_in_regs`, `try_fast_global_op`, `try_captured_cell_load`/`assign`, `try_binary_slow`/`miss`/`const_*`, `try_compare_*_general`, `try_fast_{get,set}_{prop,named,index}`, `try_fast_get_method_named`, `try_fast_new_function`, `try_inline_general_op`.
- **Exits dispatch completely**: `RegOp::New`, all T0 call/return fallbacks, all binary/compare/property slow misses, `EnumerateKeys`, `ForInKeyIsEnumerable`, and ~40 rare/general ops (`dispatch.rs:1020-1170`).

---

## 5. Directional Rust-vs-NG Attribution (`64bb7ac5`, Task 2)

Measured locally on macOS `aarch64` (`RUST_RECIPE`, 3× macOS `sample` repeats + `/usr/bin/time -l` retired instructions & cycles; **directional only**). Command: `python3 /Users/qingyingliu/Code/co-work-space/tmp/qjs-ng-gap/profile_gap.py --profile --sample-repeats 3`.

### 5.1 Dev10 Aggregate & Top-5 Slower Dev Cases

**Dev10 Aggregate**: Rust `119,461.1M` vs NG `103,338.5M` retired insns (**`1.156×` insns**, `0.992×` cycles on M1; net gap **`+16,122.6M`**).
**Top-5 Slower Dev (`lodash`, `meriyah`, `immutable`, `moment`, `js-yaml`)**: Rust `65,100.8M` vs NG `49,107.3M` (**`1.326×` insns**, `1.181×` cycles on M1; net gap **`+15,993.5M`** — `99.2%` of the entire Dev10 net gap!).

> **Cross-engine bucket comparability**: QuickJS-NG executes dispatch, inline JS→JS calls (`OP_call`), and returns (`OP_return`) inside one `JS_CallInternal` function (`quickjs.c:17550-18160`), so leaf-symbol sampling attributes nearly all of NG's call/return work to `dispatch_core` (leaving NG `call_return` at `1.7%` and `loop_exits` at `0.0%`). Therefore, **only the combined Execution Core (`dispatch_core + call_return + loop_exits`) is comparable across engines**. The three sub-rows indented beneath it are **Rust-side internal cost pools** (non-comparable cross-engine deltas omitted).

| Category | Dev10 Rust (M / %) | Dev10 NG (M / %) | Dev10 `R − NG` (M) | Top-5 Rust (M / %) | Top-5 NG (M / %) | Top-5 `R − NG` (M) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| **Execution Core** (`dispatch + call_ret + loop_exits`) | **82,743.0 (69.3%)** | **66,513.3 (64.4%)** | **+16,229.7** | **44,894.5 (69.0%)** | **32,640.0 (66.5%)** | **+12,254.5** |
| &nbsp;&nbsp;↳ `dispatch_core` *(sub-bucket, non-comparable)* | 62,513.3 (52.3%) | 64,717.7 (62.6%) | *(non-comparable)* | 28,323.6 (43.5%) | 31,245.3 (63.6%) | *(non-comparable)* |
| &nbsp;&nbsp;↳ `call_return` *(sub-bucket, non-comparable)* | 12,705.2 (10.6%) | 1,795.6 (1.7%) | *(non-comparable)* | 10,974.1 (16.9%) | 1,394.7 (2.8%) | *(non-comparable)* |
| &nbsp;&nbsp;↳ `loop_exits` *(sub-bucket, non-comparable)* | 7,524.5 (6.3%) | 0.0 (0.0%) | *(non-comparable)* | 5,596.8 (8.6%) | 0.0 (0.0%) | *(non-comparable)* |
| `binding_slow` | 7,953.0 (6.7%) | 1,797.3 (1.7%) | **+6,155.8** | 4,615.7 (7.1%) | 610.0 (1.2%) | **+4,005.7** |
| `property_ic` | 11,485.0 (9.6%) | 8,014.8 (7.8%) | **+3,470.2** | 5,459.0 (8.4%) | 3,471.9 (7.1%) | **+1,987.1** |
| `strings_keys` | 4,787.4 (4.0%) | 1,749.8 (1.7%) | **+3,037.6** | 2,974.4 (4.6%) | 670.2 (1.4%) | **+2,304.2** |
| `gc` | 1,518.7 (1.3%) | 663.4 (0.6%) | **+855.2** | 1,141.4 (1.8%) | 541.5 (1.1%) | **+599.9** |
| `builtins` | 4,251.0 (3.6%) | 4,460.9 (4.3%) | -209.9 | 2,212.1 (3.4%) | 1,393.2 (2.8%) | +818.9 |
| `parse_compile`† | 0.0 (0.0%) | 0.0 (0.0%) | +0.0† | 0.0 (0.0%) | 0.0 (0.0%) | +0.0† |
| `other` | 443.4 (0.4%) | 2,503.1 (2.4%) | -2,059.7 | 343.7 (0.5%) | 756.8 (1.5%) | -413.1 |
| `allocation` | 6,279.7 (5.3%) | 17,635.8 (17.1%) | **-11,356.2** | 3,460.1 (5.3%) | 9,023.7 (18.4%) | **-5,563.6** |

- †**Direct `parse_compile` / library-load measurement** (`sample` attaches after startup ~5–15ms, so `parse_compile` reads `0.0%` in sampling): measuring the 5 standalone library-load bundles (`/Users/qingyingliu/Code/co-work-space/tmp/qjs-ng-gap/lib-*.js`) directly with `/usr/bin/time -l` at `64bb7ac5` gives: `lib-lodash` `601.4M` vs `171.2M` (`3.51×`, `+430.2M`), `lib-meriyah` `345.8M` vs `146.4M` (`2.36×`, `+199.4M`), `lib-immutable` `344.5M` vs `117.5M` (`2.93×`, `+227.0M`), `lib-moment` `183.3M` vs `113.6M` (`1.61×`, `+69.7M`), `lib-js-yaml` `134.0M` vs `78.1M` (`1.72×`, `+55.9M`); empty script baseline `33.0M` vs `23.3M` (`+9.6M`). Total Top-5 library load = **`+982.2M`** (`2.57×`), which is **`6.1%`** of the Top-5 total gap (`+15,993.5M`). Steady-state execution is ~94% of the gap.
- **Rust-side absolute removable-cost pools (key cases, M retired insns, `64bb7ac5` arm64 directional)** — used by the design draft to derive per-stage reach without subtracting non-comparable cross-engine sub-buckets:
  - `lodash/transform` (`9,587.7M`): `call_return 2,384.1M (24.9%)`, `loop_exits 1,258.6M (13.1%)`, `binding_slow 880.0M (9.2%)`.
  - `meriyah/parse` (`9,122.2M`): `gc 1,141.4M (12.5% leaf / ~14.2% inclusive stack)`, `strings_keys 847.1M (9.3%)`, `call_return 731.2M (8.0%)`, `loop_exits 713.4M (7.8%)`, `property_ic 972.0M (10.7%)`.
  - `immutable/persistent` (`13,251.8M`): `call_return 2,417.1M (18.2%)`, `binding_slow 1,849.6M (14.0%)`, `loop_exits 1,324.1M (10.0%)`.
  - `moment/dates` (`24,256.2M`): `call_return 3,668.9M (15.1%)`, `loop_exits 2,070.8M (8.5%)`, `strings_keys 2,079.3M (8.6%)`, `binding_slow 1,331.8M (5.5%)`.
  - `diff/compare` (`17,456.5M`): `binding_slow 2,519.7M (14.4%)`, `loop_exits 1,105.8M (6.3%)`, `call_return 1,024.2M (5.9%)`, `strings_keys 842.9M (4.8%)`.
  - Outliers: `bitops-bitwise-and` (`856.3M`: `binding_slow 517.5M = 60.4%`), `math-partial-sums` (`347.3M`: `binding_slow 135.8M = 39.1%`), `controlflow-recursive` (`174.1M`: `call_return 77.8M = 44.7%`), `top_level_function_call` (`16,173.1M`: `binding_slow 7,339.1M = 45.4%`, `loop_exits 3,921.9M = 24.2%`, `call_return 2,485.2M = 15.4%`), `global_read` (`10,277.5M`: `binding_slow 5,729.1M = 55.7%`), `captured_write` (`7,908.3M`: `call_return 2,697.9M = 34.1%`, `binding_slow 1,500.7M = 19.0%`), `recursive_call_tree` (`8,951.9M`: `call_return 3,080.7M = 34.4%`).

### 5.2 Comparable Cross-Engine Per-Case Deltas (23 Cases, `Rust − NG` in M Retired Insns, Directional)

*(Consistent with §5.1, `dispatch_core`, `call_return`, and `loop_exits` are summed into one comparable **ExecCore** column; per-case Rust internal sub-buckets live strictly in §5.3.)*

| Case | Rust (M) | NG (M) | `R/N` ins | `R/N` cyc | Net Gap (M) | **ExecCore** | `binding` | `prop_ic` | `alloc` | `gc` | `str_key` | `builtin` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `lodash/transform` | 9,587.7 | 6,422.3 | 1.49 | 1.11 | +3,165.4 | **+2,760.3** | +472.0 | -154.5 | -36.2 | +0.0 | -105.1 | +266.0 |
| `meriyah/parse` | 9,122.2 | 6,046.9 | 1.51 | 1.38 | +3,075.3 | **+1,429.7** | +276.4 | +622.1 | -920.9 | **+814.3** | **+847.1** | +44.6 |
| `immutable/persistent` | 13,251.8 | 8,471.1 | 1.56 | 1.37 | +4,780.7 | **+3,630.0** | **+1,849.6** | +8.1 | -852.4 | -39.1 | +0.0 | +223.7 |
| `moment/dates` | 24,256.2 | 20,909.7 | 1.16 | 1.13 | +3,346.5 | **+2,983.4** | +1,163.5 | +1,081.2 | -3,211.0 | -175.4 | **+1,588.3** | +148.0 |
| `js-yaml/document` | 8,882.9 | 7,257.3 | 1.22 | 1.02 | +1,625.6 | **+1,451.2** | +244.2 | +430.3 | -543.2 | +0.0 | -26.2 | +136.6 |
| `graphlib/paths` | 4,285.7 | 4,367.6 | 0.98 | 0.85 | -81.9 | +57.5 | +424.7 | +89.8 | -608.8 | +0.0 | +0.0 | -45.2 |
| `diff/compare` | 17,456.5 | 16,354.6 | 1.07 | 0.96 | +1,101.9 | +314.3 | **+2,426.4** | +1,005.1 | -3,258.2 | -121.9 | +764.0 | +310.1 |
| `big.js/arith` | 8,630.4 | 9,794.0 | 0.88 | 0.75 | -1,163.6 | +1,045.1 | +0.0 | -1,489.8 | -10.1 | +0.0 | +0.0 | +0.0 |
| `papaparse/csv` | 8,677.1 | 9,902.4 | 0.88 | 0.83 | -1,225.3 | +802.0 | +133.3 | +573.5 | -1,915.5 | +377.3 | -30.6 | -739.0 |
| `matter-js/simulate` | 15,310.7 | 13,812.5 | 1.11 | 0.75 | +1,498.2 | +1,756.3 | -834.4 | +1,304.5 | +0.0 | +0.0 | +0.0 | -554.6 |
| `ext/bitops-bitwise-and` | 856.3 | 243.4 | **3.52** | 2.00 | +612.9 | +80.6 | **+517.5** | +14.8 | +0.0 | +0.0 | +0.0 | +0.0 |
| `ext/math-partial-sums` | 347.3 | 163.4 | **2.12** | 1.45 | +183.8 | +41.6 | **+135.8** | +13.4 | +0.0 | +0.0 | +0.0 | -2.9 |
| `ext/crypto-md5` | 186.8 | 113.2 | **1.65** | 1.23 | +73.6 | **+71.2** | +2.4 | +0.0 | +0.0 | +0.0 | +0.0 | +0.0 |
| `ext/controlflow-rec` | 174.1 | 119.4 | **1.46** | 1.25 | +54.7 | **+40.8** | +13.8 | +0.0 | +0.0 | +0.0 | +0.0 | +0.0 |
| `ext/3d-raytrace` | 346.6 | 273.5 | 1.27 | 1.03 | +73.1 | +59.8 | -11.8 | +40.2 | -9.6 | +0.0 | +0.0 | -5.5 |
| `ext/access-bin-trees` | 246.2 | 273.5 | 0.90 | 0.91 | -27.3 | +24.8 | +5.8 | +17.2 | -70.4 | +0.0 | +0.0 | +0.0 |
| `ext/cdjs` | 5,454.6 | 6,577.8 | 0.83 | 0.89 | -1,123.2 | +452.1 | +0.0 | +325.5 | -2,001.5 | +432.2 | -296.4 | +58.2 |
| `ext/raytrace-pub-flds` | 5,437.5 | 6,992.7 | 0.78 | 0.72 | -1,555.2 | +1,092.7 | -47.8 | -342.5 | -2,085.4 | +0.0 | +0.0 | +0.0 |
| `broad/top_level_fn` | 16,173.1 | 4,357.0 | **3.71** | 2.76 | +11,816.1 | **+5,016.8** | **+6,929.6** | +0.0 | +194.2 | +0.0 | +0.0 | -324.5 |
| `broad/global_read` | 10,277.5 | 6,866.2 | **1.50** | 0.68 | +3,411.3 | -2,317.8 | **+5,729.1** | +0.0 | +0.0 | +0.0 | +0.0 | +0.0 |
| `broad/captured_write` | 7,908.3 | 5,677.1 | **1.39** | 1.08 | +2,231.2 | **+1,887.5** | +909.5 | +0.0 | +0.0 | +0.0 | +0.0 | -565.8 |
| `broad/closure_alloc` | 2,292.9 | 4,831.2 | 0.47 | 0.52 | -2,538.3 | +809.5 | +0.0 | -634.4 | -2,290.5 | -130.1 | +0.0 | +0.0 |
| `sentinel/rec_call_tree` | 8,951.9 | 6,494.2 | **1.38** | 1.19 | +2,457.7 | **+2,103.6** | +354.1 | +0.0 | +0.0 | +0.0 | +0.0 | +0.0 |

### 5.3 Rust-Side Absolute Removable Cost Pools (23 Cases, M Retired Insns, Directional)

*(All per-case reach ranges in [T077-structural-ng-gap.md](../../proposals/T077-structural-ng-gap.md) are derived exclusively from these Rust-side absolute pools.)*

| Case | Rust Total (M) | `dispatch_core` | `call_return` | `loop_exits` | `binding_slow` | `property_ic` | `gc` | `strings_keys` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `lodash/transform` | 9,587.7 | 4,625.0 | 2,384.1 | 1,258.6 | 880.0 | 0.0 | 0.0 | 0.0 |
| `meriyah/parse` | 9,122.2 | 3,985.9 | 731.2 | 713.4 | 276.4 | 972.0 | 1,141.4 | 847.1 |
| `immutable/persistent` | 13,251.8 | 6,210.8 | 2,417.1 | 1,324.1 | 1,849.6 | 641.0 | 0.0 | 0.0 |
| `moment/dates` | 24,256.2 | 8,480.6 | 3,668.9 | 2,070.8 | 1,331.8 | 3,213.5 | 0.0 | 2,079.3 |
| `js-yaml/document` | 8,882.9 | 5,021.2 | 1,772.8 | 230.0 | 277.9 | 632.4 | 0.0 | 47.9 |
| `graphlib/paths` | 4,285.7 | 2,683.4 | 231.7 | 0.0 | 424.7 | 849.4 | 0.0 | 0.0 |
| `diff/compare` | 17,456.5 | 6,770.5 | 1,024.2 | 1,105.8 | 2,519.7 | 2,583.1 | 0.0 | 842.9 |
| `big.js/arith` | 8,630.4 | 8,547.1 | 0.0 | 0.0 | 0.0 | 41.7 | 0.0 | 0.0 |
| `papaparse/csv` | 8,677.1 | 2,964.2 | 296.4 | 821.9 | 229.1 | 808.4 | 377.3 | 970.1 |
| `matter-js/simulate` | 15,310.7 | 13,224.6 | 178.8 | 0.0 | 163.9 | 1,743.4 | 0.0 | 0.0 |
| `ext/bitops-bitwise-and` | 856.3 | 324.0 | 0.0 | 0.0 | 517.5 | 14.8 | 0.0 | 0.0 |
| `ext/math-partial-sums` | 347.3 | 194.4 | 0.0 | 0.0 | 135.8 | 13.4 | 0.0 | 0.0 |
| `ext/crypto-md5` | 186.8 | 147.2 | 37.2 | 0.0 | 2.4 | 0.0 | 0.0 | 0.0 |
| `ext/controlflow-rec` | 174.1 | 82.4 | 77.8 | 0.0 | 13.8 | 0.0 | 0.0 | 0.0 |
| `ext/3d-raytrace` | 346.6 | 230.4 | 28.8 | 12.1 | 5.6 | 65.0 | 0.0 | 0.0 |
| `ext/access-bin-trees` | 246.2 | 78.5 | 41.3 | 44.4 | 5.8 | 47.5 | 0.0 | 0.0 |
| `ext/cdjs` | 5,454.6 | 2,791.3 | 1,093.2 | 430.3 | 0.0 | 372.2 | 581.5 | 58.2 |
| `ext/raytrace-pub-flds` | 5,437.5 | 2,589.9 | 1,411.5 | 994.2 | 0.0 | 441.9 | 0.0 | 0.0 |
| `broad/top_level_fn` | 16,173.1 | 2,232.8 | 2,485.2 | 3,921.9 | 7,339.1 | 0.0 | 0.0 | 0.0 |
| `broad/global_read` | 10,277.5 | 4,548.4 | 0.0 | 0.0 | 5,729.1 | 0.0 | 0.0 | 0.0 |
| `broad/captured_write` | 7,908.3 | 3,709.7 | 2,697.9 | 0.0 | 1,500.7 | 0.0 | 0.0 | 0.0 |
| `broad/closure_alloc` | 2,292.9 | 580.1 | 718.2 | 828.7 | 0.0 | 0.0 | 0.0 | 0.0 |
| `sentinel/rec_call_tree` | 8,951.9 | 5,517.0 | 3,080.7 | 0.0 | 354.1 | 0.0 | 0.0 | 0.0 |

*(Note: on `sentinel/recursive_call_tree`, Rust spends `61.6%` in `run_frame_dispatch::<false>`, `20.6%` in `FastCtx::try_fast_call_*`, `12.1%` in `FastCtx::try_fast_return`, and `4.0%` in `try_captured_cell_load` — proving that even Tier-0 in-dispatch calls are ~34% of total runtime.)*

---

## 6. GC & Property-Key / Enumeration Attribution

### 6.1 Cycle GC Attribution (`meriyah/parse` `12.5%` leaf / `~14.2%` inclusive stack vs NG ~5%)

In fresh `64bb7ac5` `sample` stacks (`dev-meriyah-rust.r0..r2.txt`, ~470 samples/run), GC accounts for **`1,141.4M` (`12.5%` leaf-symbol attribution; ~64–68 / 470 samples = `~14.2%` inclusive of GC call-stack frames)** on `meriyah/parse` (`+814.3M` vs NG), plus `377.3M` on `papaparse` and `581.5M` (`+432.2M` vs NG) on `cdjs`. Two independent defects combine:

1. **Back-to-back double full-heap GC on exit**:
   - At the end of `Realm::eval_with_resolver`, `drain_promise_jobs_with_mode` (`promise/jobs.rs:172-176`) sees `js_frames == 0` and checks `should_collect_for_debt()` against the fixed constant `AUTO_GC_DEBT_THRESHOLD = 32_768` (`gc.rs:148`, independent of live heap size). Because `meriyah` allocates >32k AST nodes, **full GC #1 runs while the entire parsed AST is still live**, reclaiming nearly nothing (**37–42 samples = ~8.3%** of the whole run).
   - Milliseconds later, `RuntimeServices::drop` (`context/services.rs:270`) calls `teardown_when_orphaned()` → `collect_cycles_and_sweep_orphaned()` (`gc.rs:1141`), running **full GC #2 on the exact same heap** (**26–30 samples = ~5.9%** of the whole run).
2. **Per-node algorithmic overhead vs QuickJS-NG**:
   - **QuickJS-NG** (`third_party/quickjs-ng/quickjs.c:1583-1602, 7078`): triggers proportionally to live bytes (`malloc_gc_threshold = live + live / 2`, floor `256 KiB`). `JS_RunGC` walks intrusive doubly-linked lists (`JSGCObjectHeader.link`) with inline `mark` / `ref_count` fields — **zero hash tables, zero auxiliary allocations, zero `Weak::upgrade`**.
   - **quickjs-rust** (`gc.rs:251-304, 1198-1540`): every Object/Array/Function/Proxy/Map/Set allocation pushes a `Weak` handle into 6 `RefCell<WeakBucket>` Vecs. Each `collect_cycles_and_sweep_inner` (`13,664 B`, `3,037i`, `subq 440`, `519 rbp`) runs **3 full graph passes** (`Discover`, `TrialDelete`, `MarkStrong`), cloning `GcNode`s and probing a `hashbrown::HashMap<(u8, usize), usize>` (`GcIdentityMap`) on every visited edge (`3*E` hash probes + `3*N` `Rc` clones + `N` `Weak::upgrade`s + table rehashes).

### 6.2 Property-Key & Enumeration Attribution (`strings_keys`: `+3,037.6M` Dev10, `+847.1M` `meriyah`, `+1,588.3M` `moment`, `+764.0M` `diff`)

1. **`EnumerateKeys` / `for..in` (`meriyah` ~10% combined `hashbrown<JsString>` + `enumerable_keys`)**:
   - `EnumerateKeys` (`vm_ops.rs:214`) unconditionally exits dispatch (`228,571` Dev10 materializations). Its `EnumerateKeysCache` is 1-entry monomorphic, so polymorphic AST/node shapes miss continuously.
   - On miss, `enumerable_keys` (`vm_props.rs:1397-1491`) calls `own_string_keys_with_enumerability` (`key_order.rs:19-47`, allocating a `BTreeMap` + `Vec` + cloning `JsString`s) and inserts every key into a brand-new `NameSet<JsString>` (`hashbrown` hashing raw string bytes instead of reusing the `Layout`'s `KeyId(NonZeroU32)` atoms — even when `Object.prototype` has 0 enumerable keys!).
   - On every `for..in` step, `ForInKeyIsEnumerable` (`dispatch.rs:1156`, `vm.rs:732`, `vm_ops.rs:280`) hashes the `JsString` back through `AtomTable` to check enumerability.
2. **Dynamic `obj[str]` probes (`8,317,149` `property_text_probes` on Dev10)**:
   - `diff/compare` (`4.15M`), `papaparse/csv` (`2.59M`), `moment/dates` (`803k`), `js-yaml` (`336k`), `lodash` (`156k`) probe `AtomTable` by raw string bytes on every keyed access because `JsString` carries no cached `KeyId` / atom tag (unlike NG's `JSString.atom_type` + cached inline `hash`).

---

## 7. Block-Scoped `let`/`const`, Top-Level Scripts & `REFERENCE_HOOKS` Audit (86 Portfolio Cases)

### 7.1 Controlled Micro-Reproduction (`64bb7ac5`, local `aarch64` `RUST_RECIPE`, directional)

Measured with `/usr/bin/time -l` and `--features agents,perf-counters` on `/Users/qingyingliu/Code/co-work-space/tmp/qjs-ng-gap/{u,t}-*.js` (300k-iteration loops).

**Ordinary function-body loops (`u-*.js`, zero top-level code involved; lead's `64bb7ac5` measurement net of `~22M` startup)**:

| Script (inside `function run()`) | Rust (M insns) | Rust `i/it` | NG (M insns) | `R/NG` | Primary Overhead Mechanism |
| --- | ---: | ---: | ---: | ---: | --- |
| `u-var.js` (`var s=0; for (var i=0;...) s+=i;`) | 73.2 | ~171 | 94.2 | **0.78×** | Baseline — **22% faster than NG** (0 exits). |
| `u-let.js` (`var s=0; for (let i=0;...) s+=i;`) | 176.9 | ~516 | 110.1 | **1.61×** | **61% slower** — 1 no-op `FreshIterationScope` exit/iter. |
| `u-let-closure.js` (unexecuted closure capturing `i`) | 216.7 | ~649 | 133.9 | **1.62×** | Only `+26%` over `u-let` — confirms near-full per-iter env penalty even with zero capture! |
| `u-const.js` (`for (let i=0;...) { const k=i; s+=k; }`) | 284.3 | ~874 | 123.7 | **2.30×** | **2.30× slower** — `FreshIterationScope` exit (`~299 i/it`) + `ClearLocal` killing `FLAG_LOCAL_OP_STATIC` (`try_fast_clear_local ~77 i/it` + `try_private_store_local_src ~151 i/it` + dispatch `~347 i/it`, verified via `sample` on 10M iters). |

**Top-level vs function-body loops (`t-*.js`, `c = c + i` / `v = v & i` × 300k; `~33.0M` startup subtracted)**:

| Script | Rust (M insns) | Rust `i/it` | NG (M insns) | `R/NG` | `BindBnd` | `GlobOps` | Seg Exits/it | Dispatch Mode (`sample`) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | :---: | --- |
| `t-fn.js` (`var c, var i`, in fn) | 58.2 | ~84 | 90.4 | **0.644×** | 0 | 0 | 0 | `run_frame_dispatch::<false>` |
| `t-fn-let.js` (`let c, let i`, in fn) | 174.8 | ~473 | 125.6 | **1.39–1.50×** | 0 | 0 | **1** | `run_frame_dispatch::<false>` (`FreshIterationScope` exit) |
| `t-fn-bit.js` (bitwise, in fn) | 81.2 | ~161 | 63.1 | 1.286× | 0 | 0 | 0 | `run_frame_dispatch::<false>` |
| `t-top.js` (`var c, var i`, top level) | 471.9 | ~1,463 | 164.5 | **2.868×** | 900,005 | 600,000 | 0 | `run_frame_dispatch::<false>` (`HAS_GLOBAL_ROOT`) |
| `t-top-bit.js` (bitwise, top level) | 474.0 | ~1,470 | 131.5 | **3.603×** | 900,005 | 600,000 | 0 | `run_frame_dispatch::<false>` (`HAS_GLOBAL_ROOT`) |
| `t-mix2.js` (`let c, var i`, top level) | 1,012.1 | ~3,264 | 162.2 | **6.24×** | 0 | 300,000 | **2** | `run_frame_dispatch::<false>` (realm-lexical `c` exits) |
| `t-mix1.js` (`var c, let i`, top level) | 1,412.4 | ~4,598 | 136.3 | **10.37×** | 900,003 | 300,000 | **4** | `run_frame_dispatch::<false>` (block `let i` exits) |
| `t-top-block.js` (`{ let c, let i }`, top) | 1,592.9 | ~5,310 | 121.8 | **13.08×** | 0 | 0 | **5** | `run_frame_dispatch::<false>` (block `let c, i` exits) |
| `t-top-let.js` (`let c, let i`, top level) | 1,663.4 | ~5,435 | 133.7 | **12.44×** | 0 | 0 | **5** | `run_frame_dispatch::<false>` (realm `c` + block `i` exits) |

*(Lead's independent measurement at `64bb7ac5` matched within run noise: `t-top-let` `1,659.6M vs 137.4M = 12.06×`, `t-mix1` `1,407.4M` scaling linearly across `n = 50k/100k/200k/400k` at `4,637/4,620/4,619/4,616 i/it`, proving a constant per-iteration defect.)*

### 7.2 Five Verified Root Causes (`file:line`) & Per-Iteration Budgets

1. **Cause 1 (`vm_frame_init.rs:140-142`, `reference_admission.rs:285-307`) — `REFERENCE_HOOKS` pins frames with any configurable/undeclared global write to `SLOW = true`**:
   - `!bytecode.binding_plan.references.can_skip(&*env)` sets `REFERENCE_HOOKS` (NOT `has_binding_scope()` and NOT `DIRECT_EVAL_WITH_STACK`) whenever *even one* checked `ReferenceTarget::Name` write (`x = expr`) is not already a non-configurable (`IMMUTABLE`) own property on `globalThis` at `PC = 0`.
   - That sets `must_slow = true` (`vm.rs:433-434`), routing the **entire frame** to `run_frame_dispatch::<true>` (`SLOW = true`), compiling out `!SLOW && FLAG_*_STATIC`, disabling `allow_fast_calls` (`vm.rs:443`), and running `AdmissionContext` + `try_elide_event_inline` on every `BindingBoundary`. Purely conservative (`env-model-rewrite.md:84-87`, `static_locals.rs:19-72`).
2. **Cause 2 (`static_locals.rs:153`, `inline_data.rs:107`) — Top-level `var`s (`HAS_GLOBAL_ROOT`) bypass register fast paths even when `SLOW = false`** (`t-top.js`: `~1,463 i/it`, 0 exits):
   - `try_fast_global_op` (`2× StoreGlobalSloppy`): `~408 i/it` (`27.9%`); `read_captured_number_cold` + `try_binary_slow` + `try_compare_numbers_slow` + `try_binary_miss`: `~498 i/it` (`34.0%`); `run_frame_dispatch::<false>` (incl. `3× BindingBoundary`): `~346 i/it` (`23.6%`); `try_captured_cell_load_{cold,slow}` (`LoadLocal`): `~201 i/it` (`13.8%`). **Total: `1,463 / 1,463 i/it` (`100%`).**
3. **Cause 3 (`vm_frame_bindings.rs:340-353`) — Blanket exclusion of block-scoped `let`/`const` from `authoritative_slots` in `global_scope == true`** *(primary driver of the `10.4–13.1×` blowup!)*:
   - `initial_authoritative_slots` tests `(local.compiler_temporary || !bytecode.global_scope && env.permits_owned_slots())`, zeroing `authoritative_slots` for **every** non-temporary local in a global script — including block-scoped `let`/`const` bindings (`for (let i...)`, `{ let c = 0; ... }`) that are neither hoisted `var`s nor realm lexicals (`realm_lexical_slots[slot] == false`) and live solely in `regs[slot]`!
   - Because `reg_lower.rs:505` sets `local_global_caches[slot] = None` for non-hoisted locals and `inline_data.rs:883,923` reject `(flags & HAS_GLOBAL_ROOT) != 0`, **every** `CmpLtJumpFalse`, `Add`, `UpdateLocal`, and (in `t-top-block`) `AssignLocal` exits `run_frame_dispatch::<false>` into `Vm::dispatch` → `handle_segment_miss` → `load_local_slow` (walking 10 guards down to `self.get_local(slot)` at `vm_bindings.rs:557`) / `store_local_slow` / `assign_local_slow` + futile `populate_local_global_{load,store}_cache`!
4. **Cause 4 (`inline_data.rs:425, 710, 862, 883, 923`) — `HAS_GLOBAL_ROOT` locks top-level realm lexicals (`let c = 0`) out of inline `BindingCell` fast paths**:
   - Top-level `let c` already has its canonical `BindingCell` in `local_upvalues[slot]` (`vm_frame_bindings.rs:197-200`) and `realm_binding_slots`, yet `HAS_GLOBAL_ROOT` skips `warm_captured_cell` and rejects `try_captured_cell_assign` (`inline_data.rs:710`), forcing every read/write of `c` out to `Vm::dispatch` → `load_local_slow` / `assign_local_slow` + `hashbrown::HashMap<String, BindingCell>::get` (`~101 i/it` on `t-mix2`).
5. **Cause 5 (`compiler_control.rs:142,215,299`, `static_locals.rs:105`, `vm_bindings.rs:1111`) — Unconditional `RegOp::FreshIterationScope` + per-iteration `ClearLocal` TDZ resets in ANY function body**:
   - `FreshIterationScope` is emitted and exits `run_frame_dispatch` on every `for (let ...)` even when no closure/class/`eval`/`with` in the loop body can capture the loop binding (pure no-op costing `+345–389 i/it` on `u-let`/`t-fn-let`, flipping function loops from `0.78×` to `1.61×` NG!).
   - Declaring `const k = i;` inside a loop body (`u-const.js`, `874 i/it`, **`2.30×` NG**) additionally emits per-iteration `ClearLocal` (`try_fast_clear_local ~77 i/it`), which kills `FLAG_LOCAL_OP_STATIC` (`static_locals.rs:105`) and forces `const k = i` through out-of-line `try_private_store_local_src` (`~151 i/it`, recomputing `fast_*_locals` masks on every iteration) even when `k` is unconditionally initialized before any read and never escapes!

**JS-thread per-iteration instruction budgets (`64bb7ac5` arm64 `sample` on JS worker thread, adding to 100%)**:

| Component | `t-mix1` (`var c, let i`, 4 exits/it) | `t-top-let` (`let c, let i`, 5 exits/it) | `t-mix2` (`let c, var i`, 2 exits/it) | `t-fn-let` (in fn, 1 exit/it) |
| --- | ---: | ---: | ---: | ---: |
| `load_local_slow` + `upvalue_slot_value` + `eval_load_local_op` + `param_crosses_body` | ~1,259 (27.4%) | ~1,315 (24.2%) | ~387 (11.9%) | 0 (0.0%) |
| `store_local_slow` + `assign_local_slow` + `op_assign_local` + `op_compare_jump_false` | ~412 (9.0%) | ~1,057 (19.4%) | ~655 (20.1%) | 0 (0.0%) |
| Outer `Vm::dispatch::<false>` + `handle_segment_miss` bounce | ~754 (16.4%) | ~976 (18.0%) | ~320 (9.8%) | ~226 (47.8%) |
| `populate_local_global_{load,store}_cache` (futile global probes) | ~480 (10.4%) | ~447 (8.2%) | ~203 (6.2%) | 0 (0.0%) |
| `run_frame_dispatch::<false>` (inner dispatch + `BindingBoundary`) | ~412 (9.0%) | ~529 (9.7%) | ~415 (12.7%) | ~140 (29.7%) |
| Inline slow helpers (`try_binary_slow`, `try_fast_global_op`, `read_captured_number_cold`, `try_compare_numbers_slow`, `try_update_captured_number`) | ~606 (13.2%) | ~285 (5.2%) | ~571 (17.5%) | 0 (0.0%) |
| Remaining callees (`fresh_iteration_scope`, `hashbrown<String, BindingCell>`, `BindingCell::read`, `run_general_op`, `fast_number_binary_numbers`, `FrameBytecode` drop) | ~675 (14.7%) | ~826 (15.2%) | ~713 (21.8%) | ~107 (22.5%) |
| **Total per iteration (`(300k total − 33M) / 300k`)** | **~4,598 (100%)** | **~5,435 (100%)** | **~3,264 (100%)** | **~473 (100%)** |

### 7.3 86-Portfolio Case Audit & ES2015+ Measurement-Validity Blind Spot

Measured by source audit + `--features agents,perf-counters` + saved `64bb7ac5` profiles across all 86 non-held-out portfolio cases (`25` Broad + `6` Sentinel + `10` Dev + `45` External; zero held-out accessed):
- **ES2015+ loop idioms (`for (let ...)` or `const` declared inside a loop body) across the 86-case portfolio**:
  - **Broad 25**: **`0 / 25`** (zero `let`/`const` anywhere in `broad-micro.js`).
  - **Sentinel 6**: **`0 / 6`** (zero `let`/`const` anywhere in `generic-sentinels.js`).
  - **Dev 10**: Only **`4 / 10`** contain any `for (let` or `const`-in-loop (`meriyah/parse` [5 `for(let)`, 93 `const`-in-loop], `diff/compare` [25 `for(let)`, 45 `const`-in-loop], `graphlib/paths` [6 `for(let)`, 7 `const`-in-loop], `papaparse/csv` [1 `for(let)`, 0 `const`-in-loop]); **`6 / 10`** (`lodash`, `immutable`, `moment`, `js-yaml`, `big.js`, `matter-js`) contain **zero `let`/`const` anywhere** (2010-era `var` bundles).
  - **External 45**: Only **`3 / 45`** (`jetstream3-js-subset/{gaussian-blur, stanford-crypto-aes, raytrace-public-class-fields}`); **`42 / 45`** (all SunSpider, Kraken, Octane, and `cdjs`) contain **zero** `for (let` or `const`-in-loop.
  - **Total**: Only **`7 / 86` (`8.1%`)** contain any `for (let` or `const`-in-loop in source, and in saved `64bb7ac5` samples only **`4 / 86`** (`diff`, `meriyah`, `graphlib`, `raytrace-public-class-fields`) show any hot-path hits (`fresh_iteration_scope`: 3 samples on `diff`, 0 elsewhere; `try_fast_clear_local`: 26 total samples across those 4).
- **Top-level hot loops & `REFERENCE_HOOKS` (`SLOW = true`)**:
  - Hot loop body directly at top level (`global_scope = true`): **`4 / 86`** (`broad/top_level_function_call`, `sunspider-1.0/bitops-bitwise-and`, `kraken-1.1/json-parse-financial`, `sunspider-1.0/regexp-dna`; plus `10/10` Dev10 and `19/45` External outer driver loops). **All 4 use legacy `var`; `0 / 86` use top-level `let`/`const`.**
  - Hot execution pinned to `SLOW = true` by `REFERENCE_HOOKS` (`ref_chk > 0`): **`14 / 86`** (`broad/top_level_function_call` + **`13 / 45` External**: `sunspider-1.0/{bitops-bitwise-and, math-partial-sums, 3d-raytrace, 3d-cube, 3d-morph, bitops-3bit-bits-in-byte, date-format-tofte, date-format-xparb, string-validate-input}` and `kraken-1.1/{audio-beat-detection, audio-dft, audio-fft, audio-oscillator}`; `0/10` Dev10, `0/6` Sentinel).
  - `broad/global_read` (`broad-micro.js:161`) runs inside a function (`SLOW = false`), paying pure `try_fast_global_op` overhead (`5,729.1M = 55.7%`).
- **CRITICAL MEASUREMENT-VALIDITY BLIND SPOT**: The 86-case portfolio measures quickjs-rust overwhelmingly on **2010-era `var` JavaScript** (where we already beat NG by 22% on tight loops) and is **nearly blind to the dominant 2015+ `for (let ...)` + `const`-in-loop idioms** where we lose by **`1.61×` to `2.30×` inside ordinary functions** (`u-let`, `u-const`) and **`10.4×` to `13.1×` at top level** (`t-mix1`, `t-top-let`, `t-top-block`). **Recommendation (left strictly to lead decision)**: evaluate adding representative modern ES2015+ workloads (both function-body `for (let)`/`const`-in-loop and top-level/module `let`/`const`) to the development or held-out lane to close this measurement blind spot. **Justification rule**: fixing block-scoped `let`/`const` and `FreshIterationScope` is justified strictly because these are the universal idioms of modern JavaScript, never by adding cases to move a benchmark score.
