# T077 Stage 3 Fresh Attribution (`main` `1ad0109c`) and Stage 2 Call/Recursion Regression Analysis (`64b59cad` vs `a41830c1`)

Quiet iMac profiling, hardware instruction counts, IPC (`insns/ns`), and x86_64 release disassembly driving the frozen [Stage 3 implementation brief](../../proposals/T077-exec-core-stage3.md). Raw `.sample` captures, receipts, and `.asm` dumps remain in `outputs/imac-bench/<job>/out/`; compact parsed data lives beside this report in [summary.json](summary.json).

---

## 1. Provenance & Method

- **Measured `main` revision**: `1ad0109cc0d579652edc768d84127cd35aa65141` (`1ad0109c`), canonical release binary via `qjs_build_revision` (`opt-level=3`, `lto="fat"`, `codegen-units=16`, `panic="abort"`, `-Csymbol-mangling-version=v0`, `-Cllvm-args=-align-all-functions=4`).
- **Binary identity**: `SHA-256 = ea4cd8609f120035271013b282e949528e496b8e2d29b98dc438674cefae6c88` (`5,922,884` bytes; down from `6,279,692` B at Phase 1 `427b8714`), `rustc 1.95.0 (59807616e 2026-04-14)`.
- **Host**: iMac (`Intel(R) Core(TM) i7-10700 CPU @ 2.90GHz`, x86_64, 32 KiB L1i, macOS 12.6 `21.6.0`).
- **Quiet iMac job IDs** (`--timing`, **0 intruders** in `intruders.log` for both):
  - `20261202T094914Z-t077-s3-main-profile-r2` (exit 0, 85 s; 20 cases: all 10 development cases + 4 open regressions + 6 diagnostic property/call cases, receipts, symbol table, 21 key VM/IC disassemblies). *(First submission `20261202T094529Z-t077-s3-main-profile` exited 1 on a Python f-string quote typo before sampling; replaced by `-r2`.)*
  - `20261202T094607Z-t077-s2-call-regr-attr` (exit 0, 136 s; 3-pair alternating hardware insns/wall/IPC + paired `sample` profiles + x86_64 disassemblies comparing Stage 1 `64b59cad` vs Stage 2 `a41830c1`, plus `1ad0109c` check).
- **Sampling & conservation**: `/usr/bin/sample <pid> 30 1 -mayDie`, strictly parsed over the `qjs-main` thread with 100.00% self-sample conservation verified on every case (`24,261` total development samples vs `27,937` at Phase 1 `427b8714` = −13.2%, matching the formal wall reduction from `2.65×` to `2.243×` NG). Short external cases (`json-parse-financial` ×25, `controlflow-recursive` ×45, `string-unpack-code` ×18) use unlooped single runs for hardware insns/wall and repeat wrappers for `sample`.
- **Deterministic counters**: local `cargo build --release -p qjs-cli --features perf-counters` at `1ad0109c` (zero local timing). Held-out benchmarks were never read, run, or profiled.

---

## 2. Bucket Share on `main` (`1ad0109c`) and Shift Since Phase 1 (`427b8714`)

### 2.1 Bucket Table (% of `qjs-main` Self Samples; rows sum to 100.0%)

| Case | Samples | Dispatch Body | Call/Return/ Frame | Named Prop IC | Keyed/ Array | Value Clone/Drop | String Ops | Builtins/ Natives | Alloc | GC/ Weak | Parser/ Compile | Other* |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `dev/lodash/transform` | 1,333 | 41.9 | 21.8 | 4.4 | 0.8 | 7.5 | 0.3 | 1.4 | 2.7 | 0.9 | 2.5 | 15.7 |
| `dev/meriyah/parse` | 1,745 | 34.1 | 12.0 | **19.7** | 1.8 | 5.6 | 2.5 | 1.2 | 4.8 | 4.1 | 0.6 | 13.8 |
| `dev/immutable/persistent` | 2,197 | 37.3 | 17.5 | 10.6 | 2.5 | 8.1 | 0.2 | 2.4 | 4.6 | 0.4 | 0.9 | 15.6 |
| `dev/moment/dates` | 6,774 | 27.8 | 10.2 | **25.1** | 0.9 | 6.5 | 1.7 | 10.3 | 5.4 | 0.1 | 0.3 | 11.8 |
| `dev/diff/compare` | 2,912 | 29.7 | 7.5 | **21.4** | 4.6 | 7.0 | 1.3 | 3.9 | 7.2 | 0.0 | 0.0 | 17.4 |
| `dev/papaparse/csv` | 1,871 | 14.3 | 6.8 | **16.3** | 1.9 | 4.5 | 3.1 | **32.8** | 6.1 | 0.9 | 0.1 | 13.2 |
| `dev/js-yaml/document` | 2,234 | 39.9 | 10.0 | 12.8 | 0.5 | 4.7 | 1.9 | 16.9 | 2.8 | 0.0 | 0.4 | 10.2 |
| `dev/big.js/arith` | 1,509 | **83.8** | 0.1 | 2.1 | 3.2 | 6.9 | 0.3 | 0.9 | 1.2 | 0.0 | 0.0 | 1.5 |
| `dev/matter-js/simulate` | 2,935 | **62.6** | 2.5 | **25.1** | 1.1 | 5.3 | 0.2 | 0.2 | 0.4 | 0.0 | 0.3 | 2.2 |
| `dev/graphlib/paths` | 751 | 32.2 | 14.1 | **16.5** | 5.7 | 7.5 | 0.9 | 2.1 | 3.5 | 0.9 | 0.5 | 16.0 |
| **Dev Mean (`1ad0109c`)** | **24,261** | **40.4%** | **10.3%** | **15.4%** | **2.3%** | **6.4%** | **1.2%** | **7.2%** | **3.9%** | **0.7%** | **0.6%** | **11.7%** |
| **Phase 1 Mean (`427b8714`)** | 27,937 | 32.3% | 14.5% | 12.8% | 4.9% | 6.5% | 3.4% | 6.0% | 4.3% | 0.8% | 0.2% | 14.3% |
| **Share Δ (pp, `1ad0 - 427b`)** | −13.2% | **+8.1** | **−4.2** | **+2.6** | **−2.6** | −0.1 | **−2.1** | +1.2 | −0.5 | −0.0 | +0.3 | **−2.5** |
| **Dev Pooled (`1ad0109c`)** | **24,261** | **38.0%** | **9.6%** | **18.3%** | **1.9%** | **6.3%** | **1.3%** | **8.0%** | **4.2%** | **0.5%** | **0.4%** | **11.4%** |
| `kraken/json-parse-financial` | 908 | 0.2 | 0.6 | **18.1** | 0.4 | 7.3 | **13.0** | **34.6** | **19.7** | 0.0 | 0.1 | 6.1 |
| `ss/controlflow-recursive` | 1,150 | **60.7** | **26.2** | 0.0 | 0.0 | 2.4 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 10.7 |
| `sentinel/recursive_call_tree` | 1,225 | **66.7** | **21.7** | 0.0 | 0.0 | 2.2 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 9.4 |
| `ss/string-unpack-code` | 1,273 | 6.5 | **19.3** | **16.9** | 1.3 | 4.2 | 4.3 | **27.9** | 9.0 | 0.0 | 0.2 | 10.4 |
| `js3/hash-map` | 876 | 44.9 | 16.2 | **17.8** | 1.6 | 5.2 | 0.6 | 0.7 | 2.7 | 0.0 | 0.1 | 10.2 |
| `broad/property_read` | 1,483 | 74.4 | 0.0 | **25.6** | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| `broad/property_write` | 1,428 | 57.2 | 0.0 | **38.7** | 0.0 | 4.1 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| `broad/plain_function_call` | 1,515 | 70.1 | 28.4 | 0.0 | 0.0 | 1.5 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| `broad/method_call` | 1,702 | 49.8 | 24.7 | **22.0** | 0.0 | 3.5 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| `sentinel/heterogeneous_property_read` | 1,406 | 51.9 | 0.0 | **29.4** | 0.0 | 4.5 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 14.2 |

\* **`Other` sub-breakdown (Dev Mean / Pooled vs Phase 1 Mean)**:
- `bindings_cells_globals`: **5.87% / 5.68%** (Phase 1: 5.03%) — dominated by `try_captured_cell_load` (**2.20% mean / 2.43% pooled**, #6 symbol overall; `diff` 5.08%, `moment` 2.51%, `meriyah` 2.46%, `controlflow-recursive` 12.80%, `recursive_call_tree` 10.38%).
- `vm_ool_arith_cmp_unary`: **2.46% / 2.40%** (Phase 1: 4.36% — cut nearly in half by Stage 2 inline compares).
- `run_general_rare_dispatch`: **0.39% / 0.41%** (Phase 1: 1.83% — cut −79% by Stage 0 prologue/rare elision).
- `true_misc`: **3.00% / 2.95%** (Phase 1: 3.05%).

### 2.2 How the Profile Moved Since Phase 1 (`427b8714` -> `1ad0109c`)

- **Stages 0–2 delivered massive cuts where targeted**:
  - `string_ops`: 3.4% -> **1.2%** (−69% absolute; `papaparse/csv` 24.2% -> 3.1%).
  - `keyed_array_access`: 4.9% -> **2.3%** (−59% absolute; `big.js/arith` 23.8% -> 3.2%).
  - `call_return_frame_setup`: 14.5% -> **10.3%** (−46% absolute; `plain_function_call` 56.8% -> 28.4%; `_platform_memmove` dropped from 2.57% to 0.73%).
  - `vm_ool_arith_cmp_unary` + `run_general_rare_dispatch`: 6.19% -> **2.85%** (−54% share).
- **What is now #1 untouched runtime bucket**: **`named_property_ic` rose from 12.8% -> 15.4% equal-weight mean (18.3% pooled!)**, touching 8 of 10 dev cases heavily (`moment` 25.1%, `matter-js` 25.1%, `diff` 21.4%, `meriyah` 19.7%, `graphlib` 16.5%, `papaparse` 16.3%, `js-yaml` 12.8%, `immutable` 10.6%) plus `property_write` 38.7%, `heterogeneous_property_read` 29.4%, `property_read` 25.6%, `method_call` 22.0%, `json-parse-financial` 18.1%, `hash-map` 17.8%.
- **`dispatch_loop_body` (40.4% mean / 38.0% pooled)** rose in share because Stage 2 moved dense-array, compare, and `GetPropNamed` work inline while shrinking out-of-line buckets; its remaining cost is split between (1) inline `GetPropNamed` `RefCell::borrow()` + 6× `sret` copies (**Stage 3**) and (2) redundant register-shuffling ops (`35.9%` of 1.407B executed ops -> **Stage 4** `reg_lower.rs`).

### 2.3 Top 15 Symbols Overall (10 Dev Cases, Ranked by Equal-Weight Mean Self%)

| Rank | Symbol | Self Mean % | Self Pooled % | Samples | Incl Mean % | Bucket |
|---:|---|---:|---:|---:|---:|---|
| 1 | `Vm::dispatch::<false>` | **39.59%** | 37.41% | 9,075 | 92.93% | Dispatch Body |
| 2 | `NamedTarget::load_matched_shared_data` | **3.83%** | 3.94% | 955 | 4.34% | Named Prop IC |
| 3 | `<Value as Clone>::clone` | **2.72%** | 2.74% | 665 | 2.72% | Value Clone/Drop |
| 4 | `drop_in_place::<Value>` | **2.42%** | 2.27% | 550 | 2.42% | Value Clone/Drop |
| 5 | `Vm::try_fast_direct_leaf_call` | **2.30%** | 2.22% | 538 | 2.44% | Call/Frame |
| 6 | `inline_data::try_captured_cell_load` | **2.20%** | 2.43% | 589 | 2.96% | Other (Bindings/Cells) |
| 7 | `allocator::Pool::with::<allocate>` | **1.66%** | 1.79% | 435 | 1.87% | Allocation |
| 8 | `FirstMatcher::match_pattern` | **1.60%** | 1.65% | 400 | 4.66% | Builtins (RegExp) |
| 9 | `Vm::try_fast_call_local` | **1.49%** | 1.55% | 375 | 1.77% | Call/Frame |
| 10 | `regexp::matcher::atom_end` | **1.01%** | 1.07% | 260 | 1.07% | Builtins (RegExp) |
| 11 | `AtomDomain::find` | **0.98%** | 1.01% | 246 | 1.23% | Named Prop IC |
| 12 | `inline_props::try_fast_get_method_named` | **0.89%** | 1.06% | 258 | 1.77% | Named Prop IC |
| 13 | `vm_frame_init::prepare_full_frame_into_storage` | **0.86%** | 0.73% | 178 | 1.98% | Call/Frame (Stage 5a) |
| 14 | `FirstMatcher::match_group_once_to` | **0.83%** | 0.96% | 234 | 2.46% | Builtins (RegExp) |
| 15 | `core::str::converts::from_utf8` | **0.77%** | 0.82% | 200 | 0.77% | Named IC (85.5%) / String (14.5%) |

### 2.4 x86_64 Disassembly Smoking Guns on `main` (`1ad0109c`)

1. **`GetPropNamed` monomorphic hit (`disasm/01-_b0__.asm:1765-1796`, `disasm/18-load_matched_shared_data.asm`)**:
   - Every one of the `120.64M` `ic_object_hits` executes: (a) `RefCell::borrow()` increment + `i64::MAX` overflow check + decrement (`32(%r14)`), (b) out-of-line closure call `callq NamedTarget::load_matched_shared_data::{closure}` (272 B, 40 B frame), (c) `Weak::as_ptr` sentinel adjustment + `Rc<Layout>` dereference, (d) indirect jump table over `ValueSlots`, and (e) **six overlapping 15-byte `Value` / `Option<Option<Value>>` / `Option<Value>` stack copies** (`-23(%rbp)` -> `-40(%rbp)` -> `sret -72(%rbp)` -> `-440(%rbp)` -> `-104(%rbp)` -> `regs[dst]`), which also pins `Vm::dispatch::<false>`'s stack frame at **440 B**!
2. **Megamorphic misses (`16.88M` `ic_object_misses`: `moment/dates` `15.34M` / 48.3% miss rate, `meriyah/parse` `1.24M` / 18.3%)**:
   - On `Entries::Mega`, `get_hot_own_shared` -> `get_slow` -> `data_value_other` -> `data_value_slow` returns `None`, **breaking `'dispatch`** into `handle_segment_miss` -> `clone_current_bytecode` -> `op_get_prop_named` (9.40% incl in `moment`, 5.44% incl in `meriyah`) -> `read_key_slow` (6.55% incl) -> `read_target` -> `resolve` -> `probe_js` (calls `as_ascii()` -> `from_utf8`!) -> `NamedStore::probe_slot` -> `LayoutData::borrow()`.
3. **Latin-1 atom lookup (`14.92M` `property_text_probes`: `diff` 7.67M, `papaparse` 2.90M, `moment` 1.73M, `meriyah` 1.04M)**:
   - `AtomTable::ascii_entries` is keyed by `Box<str>`, forcing `JsString::as_ascii()` -> `std::str::from_utf8` on every Latin-1 `find_js_string`, `probe_js`, `virtual_index_property_js`, and `json/parser/objects.rs` key lookup (`85.5%` of all `from_utf8` dev samples + `10.97%` self of `json-parse-financial`).

---

## 3. Attribution of the Stage 2 Call/Recursion Regressions (`64b59cad` vs `a41830c1`)

Quiet 3-pair alternating comparison (`20261202T094607Z-t077-s2-call-regr-attr`):

| Case | Formal 30b S2/S1 | Attr Wall S2/S1 | Attr Insns S2/S1 | Attr IPC S2/S1 | `main` (`1ad0`) / S2 Wall | Root Cause (Verified by Disassembly + `sample`) | Owning Stage |
|---|---:|---:|---:|---:|---:|---|---|
| `kraken/json-parse-financial` | **1.189×** | 1.1332× | **0.9955×** | **0.8785×** | **0.9485×** | **NOT a VM/call regression** (0.2% dispatch, 0.6% call). Pure code-layout IPC shift on `JsonParser::{scan_string,object_sequence}` + `from_utf8` (+3.47pp) + `memcmp` (+2.01pp) when `dispatch` shrank 31.7 KiB (`main` already recovered half from unrelated `ArrayRef` edits!). Genuine hot work is `from_utf8` (**10.97% self**) + `AtomDomain::find` (1.72%). | **Stage 3** (Latin-1 `find_latin1`/`intern_latin1` removes the real `from_utf8` work; case is already 0.324× NG) |
| `ss/controlflow-recursive` | **1.094×** | 1.0870× | **1.0583×** | 0.9736× | 1.0013× | **Real +5.83% instruction regression**: Stage 2 routed `RegOp::Call` into `#[inline(never)] handle_call_or_return_miss` (**14,784 B, `subq $520, %rsp`**). On every `Call`, it pushes 6 callee-saved regs, subtracts 520 B, dispatches an indirect jump table, unpacks args, adds 520 B, pops 6 regs, and tail-calls `call_with_discard` (**+2.23pp** self; ~28 wasted insns/call). Compounded by `try_captured_cell_load` (12.03% -> 12.80%) + `drop_value_cold`/`clone_heap_value_cold` hops on `Value::Function` callees (+1.26pp) and `try_fast_direct_leaf_call` growth (4,656 -> 5,040 B). | **Stage 3** (direct `'frame` dispatch of `Call`/`CallResolved`, `pop_header` prefix drop, `try_captured_cell_load` tightening) |
| `sentinel/recursive_call_tree` | **1.050×** | 1.0433× | **1.0391×** | 0.9960× | 1.0018× | **Same +3.91% instruction regression**: `handle_call_or_return_miss` trampoline (**+2.04pp**), `drop_value_cold` + `drop_in_place::<Value>` on `prefix[0]` (**+0.98pp**), `try_captured_cell_load` (**10.38% self**). | **Stage 3** (same repair) |
| `broad/method_call` | 1.024× | 1.0268× | 1.0124× | 0.9859× | 1.0381× | Same `handle_call_or_return_miss` trampoline on `CallResolved` (**+1.93pp**) + out-of-line `try_fast_get_method_named` (11.33%) + `load_matched_shared_data` (7.27%). | **Stage 3** (IC flattening + direct `CallResolved`) |
| `js3/hash-map` | 1.036× | 1.0465× | 1.0010× | 0.9566× | 0.9967× | `handle_call_or_return_miss` (**+1.80pp**) + `drop_in_place::<Value>` (+1.72pp) + named IC (17.8% total). | **Stage 3** |
| `ss/string-unpack-code` | 1.021× | 1.0179× | 1.0118× | 0.9940× | 0.9932× | `handle_call_or_return_miss` (**+1.78pp**) + `AtomDomain::find` (**4.95% self**); core `81,467 nested_vm_constructions` from `String.prototype.replace` callbacks remain **Stage 5a**. | **Stage 3** (partial: trampoline + Latin-1 atoms) & **Stage 5a** (nested callback VMs) |
| `dev/moment/dates` | 1.025× | 1.0354× | 1.0033× | 0.9690× | 0.9981× | IPC placement drift + 25.1% `named_property_ic` (15.34M megamorphic misses). | **Stage 3** (megamorphic cache) |

**Exact assembly proof of `handle_call_or_return_miss` (`disasm/02-handle_call_or_return_miss.asm:1000dec00-1000dec5c`)**:
```asm
pushq %rbp; movq %rsp, %rbp; pushq %r15..%rbx; subq $520, %rsp
movzbl (%rdx), %eax; addl $-70, %eax; cmpl $51, %eax; ja ...
leaq 14354(%rip), %rcx; movslq (%rcx,%rax,4), %rax; addq %rcx, %rax; jmpq *%rax
; RegOp::Call / RegOp::CallResolved arm: unpack 4 fields, IMMEDIATELY tear down 520 B frame:
addq $520, %rsp; popq %rbx..%r15; popq %rbp; jmp call_with_discard  ; (or call_resolved_with_discard)
```
Calling the already-`#[inline(never)]` `call_with_discard` (184 B frame) and `call_resolved_with_discard` (264 B frame) directly in `Vm::dispatch`'s `'frame` match eliminates this entire 28-instruction / 520 B trampoline while keeping `Vm::dispatch`'s stack frame and debug recursion depth intact.

---

## 4. Stage 3 Scope Recommendation

1. **Named-property IC flattening** (`NamedStore` lock-free `Cell<ValueSlots>` + `shared_layout_token: Cell<*const Layout>`, zero `RefCell`/closure/`sret`, 96 B `ObjectData` preserved; `SharedOwnPoly` parallel pointer match; monomorphic writable fast path respecting `PROTOTYPE_VALUE_WATCHED`).
2. **Bounded megamorphic cache on `AtomDomain`** (lazily allocated 1,024-entry direct-mapped `MegaTable`, keyed by monotonic never-reused `LayoutId(NonZeroU64)` + dictionary `epoch` + `KeyId` — no raw `Rc` address! — checked in-segment without breaking `'dispatch`).
3. **Direct Latin-1 atom lookup** (`AtomTable::latin1_entries: NameMap<Box<[u8]>, Weak<KeyRecord>>` + `find_latin1`/`intern_latin1`, removing `from_utf8` on Latin-1 property, array-index, and JSON-key paths).
4. **Stage 2 call/recursion regression repair & captured-cell tightening** (direct `'frame` dispatch of `Call`/`CallResolved`, `FrameStorage::pop_header` direct `prefix[0]` drop, `try_captured_cell_load` direct slot-store without double `u128` shifts or closure `sret`).
5. **Deferred cleanly**: redundant register-shuffling ops (`dispatch_loop_body` 40.4%, 35.9% of executed ops) stay in **Stage 4** (`reg_lower.rs`); `1.50M` nested callback VMs (`lodash`, `immutable`, `string-unpack-code`) stay in **Stage 5a**; RegExp matcher (4.7% pooled) stays an orthogonal non-VM unit.
