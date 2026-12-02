# T077 Stage 2 Regression Attribution (`f65bacf6` vs `0f2c0502`)

Quiet iMac hardware-instruction, wall-time, IPC (`insns/ns`), `sample` (`qjs-main`), and x86_64 release disassembly attribution of the Stage 1 formal 30-block local regressions (`20261202T014046Z-t077-s1-formal-b30`), driving the frozen [Stage 2 implementation brief](../../proposals/T077-exec-core-stage2.md).

- **Exact binaries compared**: Stage 0 accepted HEAD `f65bacf6e819a52ba51e61c8d51207e53062957a` (`f65bacf6`) vs Stage 1 formal candidate `0f2c0502e67945d470f48a356691045cafbce715` (`0f2c0502`; Stage 1 doc head `fafd5d15` has identical runtime code).
- **Jobs**: formal 30-block `20261202T014046Z-t077-s1-formal-b30` (dev **0.9310×** / 2.351× NG, ext **0.9851×** / 1.627× NG, broad+sentinel **0.9449×**); quiet attribution `20261202T022831Z-t077-s2-regression-attr` (`--timing`, 24 cases, 22 `sample` pairs, full x86_64 `objdump -d`). Machine-readable data: [summary.json](summary.json).

---

## 1. x86_64 Release Disassembly Comparison (`Vm::dispatch`)

| Metric (`objdump -d`, release x86_64) | Stage 0 `f65bacf6` (`<false>` / `<true>`) | Stage 1 `0f2c0502` (`<false>` / `<true>`) | Structural Cause |
| --- | ---: | ---: | --- |
| Code size (bytes) | 40,912 / 41,632 (82,544 B) | **35,552 / 37,264 (72,816 B)** | Still exceeds 32 KiB L1i per loop (71.1 KiB pair) |
| Instructions | 9,318 / 9,457 | 8,006 / 8,464 | Outlined `GetMethodNamed` & `try_inline_general_op`, still 8k+ insns |
| Stack frame (`subq $N, %rsp`) | 1,016 / 1,032 B | **1,000 / 1,016 B** | Escaped 80 B `SegmentFrame` (`-400..-328(%rbp)`) + spilled live values |
| `(%rbp)` stack loads (density) | 1,018 (10.9%) / 1,038 (11.0%) | **1,039 (13.0%) / 1,116 (13.2%)** | **+19% spill-load density** (`regs.len` 144 refs, `regs.ptr` 114 refs, `inst` 158 refs) |
| Fetch loop (`pc` -> `jmpq *`) | `next_pc` in `%r10`, jump table in `%r15` | **Spills `next_pc` to `-64(%rbp)`**, recomputes jump table via `leaq (%rip)` every op | Register starvation from escaped `&mut seg` |
| `shldq` (`u128` local-mask shifts) | 13 / 13 | 14 / 14 | 28 x86_64 insns per `CompareLocalsJumpFalse`/`BinaryLocals` mask test |
| `poll_interrupt_slow` calls | 3 / 3 | **8 / 8** | LLVM stopped merging the 8 backedge poll + `RuntimeError` tails |
| `drop_in_place` + `Rc::drop_slow` | 69 / 69 | **88 / 90** | `53× drop_in_place::<Value>` + `4×8` inline `Rc::drop_slow` ladders |
| `to_int32`/`to_uint32_number_slow` | 37 / 37 | 37 / 37 | `#[inline(always)] fast_number_binary_numbers` expanded 3× (+3 `rem`, +3 `pow`) |
| `named_property_cache`/`NamedTarget` | 47 / 47 | 29 / 29 | Still 4× duplicated IC expansion (`GetPropNamed` ×2, `GetThisPropNamed`, `SetPropNamed`) |

---

## 2. Three-Bucket Separation of Stage 1 Local Regressions

All 22 regressed cases from `20261202T014046Z-t077-s1-formal-b30` (plus 2 development references `matter-js` and `big.js`) separate cleanly into three measured mechanisms:

- **(a) Per-op work & segment-miss re-entry added by Stage 1** (`attr_insn_ratio > 1.0`, `handle_segment_miss` / `'frame` 45-insn re-entry prologue / `SegmentFrame` 12-store setup):
  1. **`eval_binary_without_env` gap on `Eq`/`Ne` (`ai-astar` 1.139× formal, 1.152× insns)**: `(Object, Null/Undefined)` and `(Object, Object)` `==`/`!=` miss `try_non_number_compare` (+1.6pp) -> break `'segment` -> `handle_segment_miss` (+2.1pp) -> `op_compare_jump_false` (+1.1pp) -> 45-insn `'frame` re-entry (+8.4pp `dispatch::<false>`).
  2. **Sparse/holey `new Array(n)` first-write segment break (`access-nsieve` 1.088× formal, 1.094× insns)**: `try_fast_set_prop` (+2.2pp) misses on unmaterialized elements -> `handle_segment_miss` (+1.2pp) -> `array_prototype_chain_has_index_hazard` (+1.4pp) -> `'frame` re-entry (+7.7pp `dispatch::<false>`).
  3. **Out-of-line `try_fast_get_prop` / `try_fast_set_prop` & root/global-frame segment re-entry**: `top_level_function_call` (1.051× formal, 1.084× insns: `load_local_slow` +4.7pp, `parameter_binding_crosses_body` +2.5pp, `load_active_from_cold` +2.1pp, `dispatch` +8.7pp), `3d-morph` (1.069× formal, 1.053× insns: `try_read_captured_number` +3.1pp, `GlobalBindingCache` slow paths +3.1pp), `3d-cube` (1.046× formal, 1.039× insns: `dispatch` +5.7pp, `try_fast_get_prop` +1.3pp, `handle_segment_miss` +1.1pp), `closure_allocation_call` (1.039× formal, 1.080× insns: `CreateClosure` segment break -> `dispatch` +7.2pp, `clone_current_bytecode` +2.5pp, `handle_segment_miss` +1.9pp), `string_key_map_churn` (1.136× formal, 1.063× insns: string-key `SetProp` segment breaks + out-of-line `try_fast_get_prop`).
- **(b) Code layout / L1i / 1,000 B stack-frame / spill IPC loss** (`attr_wall_ratio > attr_insn_ratio`, `attr_ipc_ratio < 1.0` — several cases execute *fewer* instructions than Stage 0 yet run slower solely due to IPC loss inside `Vm::dispatch::<false>`):
  - `broad/local_read`: **1.155×** formal (1.148× attr wall, 1.018× insns, **0.887× IPC** — 100% of samples in `dispatch::<false>`).
  - `broad/property_dynamic_read`: **1.058×** formal (1.070× attr wall, **0.971× insns**, **0.908× IPC** — +7.2pp `dispatch::<false>`).
  - `kraken/imaging-gaussian-blur` & `jetstream3/gaussian-blur`: **1.039× / 1.032×** formal (1.043× / 1.037× attr wall, **0.985× / 0.992× insns**, **0.944× / 0.956× IPC**).
  - `kraken` & `jetstream3/stanford-crypto-aes`: **1.064× / 1.062×** formal (1.057× / 1.064× attr wall, 1.012× insns, **0.951–0.958× IPC** — +5.5pp `dispatch::<false>`).
  - `broad/branch_arithmetic`: **1.062×** formal (1.045× attr wall, 1.005× insns, **0.962× IPC** — 97.6% in `dispatch::<false>`).
  - `broad/empty_loop`: **1.025×** formal (1.011× attr wall, **0.982× insns**, **0.972× IPC** — 100% in `dispatch::<false>`).
- **(c) Other (outlined `GetMethodNamed`, plus Stage 5a `nested_vm_constructions` boundary)**:
  1. **Outlined `try_fast_get_method_named` / `try_fast_get_this_method_named` (`0f2c0502`)**: added to stay below Stage 1's 1,016 B `sub_rsp` ceiling; directly accounts for `string_slice` (**+6.9pp**, 0.996× insns, 0.960× IPC), `string-base64` (**+5.2pp**, plus `detach_matching_local_string` +2.7pp), `string-validate-input` (**+5.5pp**, plus `detach_matching_local_string` +2.2pp), and `date-format-xparb` (**+2.3pp** `try_fast_get_this_method_named`).
  2. **Nested VM construction on native->JS callbacks & `eval()` (Stage 5a shared-stack boundary)**:
     - `string-unpack-code` (1.046× formal, 1.080× insns): **81,467 `nested_vm_constructions`** (`String.prototype.replace` callbacks -> `prepare_full_frame` +1.6pp, `Vm::with_frame_bytecode` +1.4pp, `StackPool::put` +1.2pp, `eval_direct_call_fallback` +1.1pp).
     - `development/papaparse/csv` (1.029× formal, 1.068× insns): **91,444 `nested_vm_constructions`** (Stage 5a) plus `load_local_slow` (+2.1pp) and `dispatch::<true>` (+1.1pp).
     - `date-format-tofte` (1.089× formal, 1.142× insns): **5,501 `nested_vm_constructions`** via `eval()`, driving `instantiate_scope` (+2.3pp), `prepare_scope_cursor_at` (+2.3pp), `GcVisitor` (+3.2pp), and `dispatch::<false>` (+3.8pp).

---

## 3. Full 24-Case Attribution Table (`f65bacf6` -> `0f2c0502`)

| Case | Formal 30b | Attr Wall | Insns | IPC (`insns/ns`) | `nvm` | Bucket | Measured Dominant Delta (`sample` self-time / insns) |
| --- | ---: | ---: | ---: | ---: | ---: | :---: | --- |
| `broad/local_read` | 1.1545× | 1.1483× | 1.0184× | **0.8869×** | 1 | **(b)+(a)** | 100% `dispatch::<false>`; fetch `next_pc` spill + spill density + `u128` masks |
| `sentinel/string_key_map_churn` | 1.1356× | 1.0982× | 1.0628× | 0.9678× | 1 | **(a)+(b)** | String-key `SetProp` segment breaks + out-of-line `try_fast_get_prop` + IPC |
| `broad/branch_arithmetic` | 1.0618× | 1.0448× | 1.0047× | **0.9616×** | 1 | **(b)** | 97.6% `dispatch::<false>`; IPC loss from spills/L1i + `u128` masks |
| `broad/property_dynamic_read` | 1.0583× | 1.0699× | **0.9714×** | **0.9079×** | 1 | **(b)** | Fewer insns, -9.2% IPC in `dispatch::<false>` (+7.2pp) |
| `broad/top_level_function_call` | 1.0514× | 1.1083× | 1.0837× | 0.9778× | 1 | **(a)+(b)** | Root-global `load_local_slow` (+4.7pp), `load_active_from_cold` (+2.1pp), `dispatch` (+8.7pp) |
| `broad/closure_allocation_call` | 1.0393× | 1.0498× | 1.0802× | 1.0289× | 1 | **(a)+(c)** | `CreateClosure` segment break (`dispatch` +7.2pp, `clone_current_bytecode` +2.5pp, `handle_segment_miss` +1.9pp) |
| `broad/string_slice` | 1.0362× | 1.0383× | **0.9963×** | **0.9596×** | 1 | **(c)+(b)** | Outlined `try_fast_get_method_named` (+6.9pp) + -4.0% IPC |
| `broad/empty_loop` | 1.0250× | 1.0108× | **0.9822×** | **0.9718×** | 1 | **(b)** | 100% `dispatch::<false>`; fewer insns, -2.8% IPC + duplicated backedge poll |
| `kraken/ai-astar` | 1.1390× | 1.1290× | **1.1524×** | 1.0208× | 1 | **(a)** | `Object==null` misses `try_non_number_compare` (+1.6pp) -> `handle_segment_miss` (+2.1pp) -> `dispatch` (+8.4pp) |
| `sunspider/date-format-tofte` | 1.0890× | 1.0951× | **1.1421×** | 1.0430× | **5,501** | **(c)+(a)** | `eval()` nested VMs + `instantiate_scope` (+2.3pp) + `prepare_scope_cursor_at` (+2.3pp) + `dispatch` (+3.8pp) |
| `sunspider/string-base64` | 1.0880× | 1.0905× | 1.0949× | 1.0040× | 1 | **(c)+(a)** | Outlined `try_fast_get_method_named` (+5.2pp) + `detach_matching_local_string` (+2.7pp) |
| `sunspider/access-nsieve` | 1.0880× | 1.0973× | 1.0940× | 0.9970× | 1 | **(a)** | Sparse `new Array(n)` misses `try_fast_set_prop` (+2.2pp) -> `handle_segment_miss` (+1.2pp) -> `dispatch` (+7.7pp) |
| `sunspider/date-format-xparb` | 1.0710× | 1.0731× | **1.1432×** | 1.0654× | 3 | **(c)+(a)** | Outlined `try_fast_get_this_method_named` (+2.3pp) + `eval_binary_without_env` (+1.3pp) + `dispatch` (+2.5pp) |
| `sunspider/3d-morph` | 1.0690× | 1.0621× | 1.0529× | 0.9914× | 1 | **(a)** | Top-level global loop: `try_read_captured_number` (+3.1pp) + `GlobalBindingCache` slow (+3.1pp) |
| `kraken/stanford-crypto-aes` | 1.0640× | 1.0570× | 1.0125× | **0.9579×** | 1 | **(b)+(a)** | `dispatch::<false>` (+5.5pp, 3× bitwise + spills) + `try_fast_get_prop` (+1.4pp) |
| `jetstream3/stanford-crypto-aes` | 1.0620× | 1.0636× | 1.0117× | **0.9512×** | — | **(b)+(a)** | Same dense-array + bitwise `dispatch::<false>` IPC drop (-4.9%) |
| `sunspider/3d-cube` | 1.0460× | 1.0507× | 1.0387× | 0.9886× | 1 | **(a)+(b)** | `dispatch::<false>` (+5.7pp) + `try_fast_get_prop` (+1.3pp) + `handle_segment_miss` (+1.1pp) |
| `sunspider/string-unpack-code` | 1.0460× | 1.0407× | 1.0803× | 1.0382× | **81,467** | **(c)** | Native callback nested VMs (`prepare_full_frame` +1.6pp, `with_frame_bytecode` +1.4pp, `StackPool::put` +1.2pp; Stage 5a) |
| `jetstream3/gaussian-blur` | 1.0320× | 1.0374× | **0.9920×** | **0.9562×** | 1 | **(b)** | Fewer insns, -4.4% IPC inside `dispatch::<false>` (+2.4pp) |
| `kraken/imaging-gaussian-blur` | 1.0390× | 1.0429× | **0.9848×** | **0.9443×** | — | **(b)** | Fewer insns, -5.6% IPC inside `dispatch::<false>` |
| `sunspider/string-validate-input` | 1.0310× | 1.0035× | 1.0524× | 1.0487× | 1 | **(c)+(a)** | Outlined `try_fast_get_method_named` (+5.5pp) + `detach_matching_local_string` (+2.2pp) |
| `development/papaparse/csv` | 1.0290× | 1.0268× | 1.0684× | 1.0405× | **91,444** | **(c)+(a)** | Native callback nested VMs (Stage 5a) + `load_local_slow` (+2.1pp) + `dispatch::<true>` (+1.1pp) |
| `development/matter-js/simulate` | 0.9960× | 0.9925× | 0.9712× | 0.9785× | 120,298 | ref | Reference: +3.7pp `dispatch::<false>` offset by Stage 1 call/frame gains |
| `development/big.js/arith` | 0.9470× | 0.9489× | 0.9307× | 0.9808× | 1 | ref | Reference: +1.3pp `dispatch::<false>` offset by Stage 1 call/frame gains |
