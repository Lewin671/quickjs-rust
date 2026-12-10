# T077 Execution-Core Stage 19 — Fresh Attribution (`a5ff9891`, v7 `cgu=1` Recipe)

- **Frozen base**: `a5ff989174ffec22fda089fc079779404dcd8699` (`main` carrying T077 Stage 18, T081 `codegen-units=1` recipe + layout policy v7 `ae81b4fb`, and the revision-build cache-key cleanup `a5ff9891`).
- **Recipe & binding policy**: `codegen-units=1`, `lto="fat"`, `opt-level=3`, `panic="abort"`, `--features agents` (`tools/benchmark/build_cache.py` `RUST_RECIPE`), governed by `benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v7.json`. **No Stage `<= 18` number converts across the recipe boundary** (the T081 bridge priced `cgu=1 / cgu=16` at `+0.37%` instructions portfolio-wide, wall-neutral, with `13/86` cases moving `> 1%` on identical source). Every comparison in this record is strictly within this `a5ff9891` sweep.
- **Measurement scope (strictly non-timed, local, zero iMac jobs, zero held-out access)**:
  1. Isolated `x86_64-apple-darwin` ASM-only baseline (`git archive a5ff9891`, exact `tools/benchmark/build_cache.py` `RUST_RECIPE`, **`cgu=1` only — no `cgu=16` control**) built on **local `aarch64-apple-darwin` cross-compiling `x86_64-apple-darwin` (`rustc 1.95.0 / LLVM 22.1.2`)**. Verified `copies = 1` for every symbol reported.
  2. Complete 86-case local `--features agents,perf-counters` sweep (`86/86` OK, 147 counters/case: Dev10 + Ext45 + Broad25 + Sentinel6; internal cases at fixed deterministic iterations: `100,000`, `sentinel/recursive_call_tree` at `10,000`).
  3. Complete 86-case local `--features agents,alloc-counters` sweep (`86/86` OK, 7 counters/case, built with `cgu=1` `lto="fat"`).
  4. Provenance-verified throwaway probes in `/tmp/t077-s19-attr/probe-src` (copied from `git archive a5ff9891`, repo working tree untouched): Probe 1 (`86/86` OK) and Probe 2 (`15/15` OK: Dev10 + top 5 Ext45) measuring exact `slow_inst.op` for both `fast_depth > 0` materializations and `fast_depth == 0` segment exits, `CallResolved`/`FunctionPrototypeCall` targets, `New` constructor kinds and arities, `Binary`/`CompareJumpFalse` `BinaryOp` + `fast_ok` + operand kinds, `fast_call_kind` fallback reasons (`k0x00`/`k0x01`/`k0x03`), `moment/dates` monomorphic IC non-shared object layout state, `ArrayRef::with_storage` empty vs non-empty `holes`, and `eval_instanceof_without_env` / `realm_has_instance_symbol` / `well_known_symbol` call counts.
  5. Directional local `aarch64` `sample` leaf-stack check on Dev10 (`a5ff9891`, canonical `cgu=1` build; directional only, never substituted for `x86_64` timing) and deterministic non-timed `proc_pid_rusage` `ri_instructions` on `aarch64` as a directional per-case denominator for reach pricing (internal cases measured by `I(2N) - I(N)` increment).
  6. Machine-readable data: [summary.json](summary.json).

---

## 1. ASM-Only Baseline at `a5ff9891` (Exact v7 `build_cache.py` `cgu=1` Recipe)

Measured on **local `aarch64-apple-darwin` host cross-compiling `x86_64-apple-darwin` (`rustc 1.95.0 / LLVM 22.1.2`)** from clean `git archive a5ff9891` (`67.83 s`, `5,973,080 B` binary). Same 21-symbol table as Stage 18 for side-by-side readability — **numbers are not comparable across the Stage 18 (`cgu=16`) to v7 (`cgu=1`) recipe boundary**. Every symbol below was checked for CGU copy count before measuring: **`copies = 1` for all 21 symbols** (and for all extra Stage 19 symbols).

| Symbol (`copies = 1` for all rows) | `insns` | Exact code B | Padded span B | `subq` / `(%rbp)` / `pbc` |
| --- | ---: | ---: | ---: | :---: |
| `run_frame_dispatch::<false>` | `3,468` | `14,872` | `14,880` | `152` / `230` / `0` |
| `run_frame_dispatch::<true>` | `3,564` | `15,220` | `15,232` | `120` / `198` / `1` |
| `Vm::dispatch::<false>` | `974` | `4,380` | `4,384` | `376` / `169` / `3` |
| `inline_data::try_binary_slow` | `1,136` | `4,808` | `4,816` | `72` / `80` / `3` |
| `prepare_full_frame_into_storage` | `3,850` | `17,904` | `17,904` | `648` / `745` / `41` |
| `can_use_direct_mutable_full_upvalues` | `64` | `209` | `224` | `None` / `1` / `0` |
| `SizeClassAllocator::alloc` | `55` | `198` | `208` | `16` / `3` / `0` |
| `SizeClassAllocator::alloc_zeroed` | `86` | `316` | `320` | `16` / `3` / `1` |
| `SizeClassAllocator::dealloc` | `50` | `191` | `192` | `48` / `10` / `0` |
| `SizeClassAllocator::realloc` | `180` | `665` | `672` | `56` / `16` / `0` |
| `FastCtx::try_fast_call_or_resolved` | `427` | `1,883` | `1,888` | `184` / `115` / `0` |
| `FastCtx::try_fast_call_local` | `403` | `1,657` | `1,664` | `120` / `61` / `0` |
| `FastCtx::try_fast_return` | `189` | `646` | `656` | `40` / `14` / `0` |
| `Vm::try_fast_return_to_caller` | `640` | `2,914` | `2,928` | `184` / `92` / `10` |
| `try_fast_get_method_named` | `441` | `1,764` | `1,776` | `72` / `28` / `5` |
| `try_fast_get_named_same_reg` | `168` | `651` | `656` | `24` / `8` / `1` |
| `CacheData::get_slow_into` | `407` | `1,560` | `1,568` | `None` / `0` / `0` |
| `ObjectLiteralShape::linked_layout` | `377` | `1,524` | `1,536` | `120` / `43` / `0` |
| `try_fast_global_op` | `2,776` | `12,224` | `12,224` | `120` / `253` / `19` |
| `inline_data::try_fast_clear_local` | `76` | `221` | `224` | `None` / `0` / `1` |
| `typed_array_is_out_of_bounds` | `140` | `453` | `464` | `None` / `0` / `0` |

Key Stage 19 candidate symbols (`copies = 1` for all): `eval_fast_native_in_place` (`4,604i` / `16,816 B` exact / `16,816 B` padded, `subq 184`, `rbp 279`, `pbc 0`), `eval_binary_without_env` (`583i` / `2,208 B` padded), `eval_instanceof_without_env` (`925i` / `3,712 B` padded), `try_compare_jump_false_general` (`449i` / `1,632 B` padded), `materialize_fast_frames` (`198i` / `800 B` padded), `ArrayRef::with_storage` (`224i` / `1,015 B` exact / `1,024 B` padded), `try_new_dense_array_in_regs` (`108i` / `410 B` exact / `416 B` padded), `realm_has_instance_symbol` (`18i` / `56 B` exact / `64 B` padded), `well_known_symbol` (`304i` / `1,264 B` padded), `CacheData::data_value_slow` (`193i` / `704 B`), `CacheData::resolve_read` (`493i` / `1,888 B`), `CacheData::record_resolution` (`1,334i` / `5,552 B`).

---

## 2. Pricing the Five Carried Candidates on `a5ff9891`

### 2.1 Candidate 1 — `ArrayRef::with_storage` Always-Empty `holes: BTreeSet`

- **Mechanism verified by Probe 1 + `x86_64` disassembly**: Across all 86 cases, `ArrayRef::with_storage` is called **`1,718,660` times with `holes.is_empty() == true`** and **`1` time with `!holes.is_empty()`** (`99.99994%` empty). Disassembly of `try_new_dense_array_in_regs` (`0x1004032e9`), `ArrayRef::with_storage` (`0x100175aa0`), and `core::ptr::drop_in_place::<BTreeMap<usize, SetValZST>>` (`0x100081f70`) proves every empty-holes array creation retires **exact `31` `x86_64` instructions** for the dead `BTreeSet`:
  - Caller (`3i`): `movq $0, -0x78(%rbp); movq $0, -0x68(%rbp); leaq -0x78(%rbp), %rcx`.
  - `ArrayRef::with_storage` (`9i`): saves `%rcx` to `%r12`, tests `0x10(%r12)` twice, branches to `0x100175d4c`, calls `BTreeMap::drop`, jumps back.
  - `BTreeMap::drop` (`19i`): saves 6 callee-saved regs + `%rbp` (`8i`), loads `(%rdi)` and tests null (`3i`), restores all 6 regs + `%rbp` + `retq` (`8i`).
- **Reach across all 86 cases** (`31i` × `property_array_seed_headers` against directional `aarch64` instruction denominators):
  - `broad/array_allocation`: `31 / 1,089.62` = **`-2.845%`** (`1/25` broad cases `> 0.08%`; all other 24 broad cases have `0` increment array allocs). Broad lane geomean: **`-0.115%`** (`0.99885`).
  - External (`6/45` cases `> 0.08%`): `3d-cube -0.260%`, `crypto-aes -0.230%`, `json-parse-financial -0.161%`, `stanford-crypto-ccm -0.116%`, `3d-raytrace -0.095%`, `string-tagcloud -0.086%`. External lane geomean: **`-0.026%`** (`0.99974`).
  - Development (`0/10` cases `> 0.08%`, peak `meriyah/parse -0.063%`, `papaparse -0.048%`): **`-0.025%`** (`0.99975`).
  - Sentinel (`0/6` cases): **`0.000%`**.
  - **86-case portfolio geomean: `-0.050%` (`0.99950`)**.
- **Verdict**: Too small on instructions to justify a standalone stage, **but free to remove** (`with_storage` -> split dense `with_dense_storage` without `holes: BTreeSet`), touches zero `dispatch.rs` bytes, and removes the exact `BTreeMap::drop` call that creates `broad/array_allocation`'s `0.894–1.263` cross-offset wall spread and sets the `broad` lane wall ceiling (`1.0276`) under v7. Bundle as a zero-risk housekeeping sub-step inside Stage 19.

### 2.2 Candidate 2 — `realm_has_instance_symbol` Linear Search (**CONTRADICTED / FALSIFIED BY DISASSEMBLY**)

- **Mechanism verified by `x86_64` disassembly (`0x1003b6820`)**: The carried claim that `realm_has_instance_symbol` executes a string-keyed linear search over `WELL_KNOWN_SYMBOL_NAMES` on every ordinary `instanceof` is **false in compiled code**. LLVM 22.1.2 under `opt-level=3` **already constant-folds** `WELL_KNOWN_SYMBOL_NAMES.iter().position(|name| *name == "hasInstance")` to constant index `3`:
  ```asm
  1003b6820: xorl %eax, %eax
  1003b6822: cmpq 0x338(%rdi), %rax       ; RefCell borrow check
  1003b6829: jo   0x1003b684b
  1003b682b: cmpq $0x4, 0x348(%rdi)       ; vec.len() > 3
  1003b6833: jb   0x1003b684c
  1003b6835: movq 0x340(%rdi), %rax       ; vec.ptr
  1003b683c: movq 0x18(%rax), %rax        ; vec[3] (3 * 8 = 0x18)
  1003b6840: movl (%rax), %ecx            ; HeapRc strong_count++
  1003b6842: cmpl $-0x1, %ecx
  1003b6845: je   0x1003b684f
  1003b6847: incl %ecx
  1003b6849: movl %ecx, (%rax)
  1003b684b: retq
  ```
- **Call counts & priced reach (Probe 1, all 86 cases)**: `eval_instanceof_without_env` and `realm_has_instance_symbol` are each called **`466,150` times** (`moment/dates 439,294`, `big.js 21,034`, `js-yaml 5,623`, `lodash 198`, `papaparse 1`).
  - Replacing the `.position(...)` expression with a constant index saves **exact `0` instructions** (it is already index `3`).
  - Even inlining + borrowing without cloning the `HeapRc` saves at most `~15i × 439k = 6.59M` insns = **`0.027%`** of `moment/dates`, **`0.003%`** Dev10, **`0.0003%`** portfolio (`0/86` cases `> 0.08%`).
- **Sibling check (`well_known_symbol(&Context, &str)`)**: The non-constant-folded runtime-string sibling (`symbol.rs:366`, `304i / 1,264 B` in `qjs-x86_64`) IS called **`850,829` times** across all 86 cases (`species 248,894`, `isConcatSpreadable 144,758`, `iterator 133,870`, `match 110,889`, `replace 109,851`, `toPrimitive 96,591`). Disassembly at `0x1001626c0` shows LLVM compiles it to a length jump-table + single 64-bit XOR string compare (**exact `17–20i`/call**, central `18i` — not a linear scan), capping savings at **`-0.009%` (`[-0.008%..-0.010%]`)** Dev10 / **`-0.004%` (`[-0.004%..-0.004%]`)** portfolio (`date-format-xparb -0.11%`).
- **Verdict**: **DEMOTED / DROPPED** from Stage 19.

### 2.3 Candidate 3 — In-Dispatch `RegOp::New`

- **Mechanism verified by Probe 1 + `dispatch.rs:568-571`**: `RegOp::New` unconditionally executes `break 'dispatch;`. Across all 86 cases, `RegOp::New` causes **`1,315,745` fast-frame materializations** (`1,095,854` in Ext45 = **`79.98%` of ALL Ext45 materializations**, plus `219,891` in Dev10) and **`560k+` additional `seg0.op.New` bounces** (`moment 180k`, `raytrace 82k`, `immutable 76k`, `cdjs 74k`, `access-binary-trees 21k`, `crypto-aes 16k`, `pbkdf2 16k`).
- **Exact constructor breakdown of all `1,315,745` `mat.op.New` events**:
  - `class_base_fields`: **`717,093`** (`561,336` `argc=3`, `155,757` `argc=0`) — `external/jetstream3-js-subset/raytrace-public-class-fields` (`100%` of its `717,093` `New` materializations).
  - Ordinary direct-leaf JS functions (`leaftrue`, all currently `k0x00`!): **`492,343`** (`argc=2`: `217,349`, `argc=3`: `140,181`, `argc=1`: `108,783`, `argc=0`: `26,010`, `argc>=5`: `20`) — `cdjs 217k`, `immutable 103k`, `hash-map 90k`, `moment 84k`, `access-binary-trees 21k`, `big.js 8.4k`.
  - Native constructors: **`106,309`** (`Array 62,311`, `Date 23,999`, `String 19,999`).
- **Priced reach** (derived ASM+sample depth-weighted model, §5.1; **upper bound assuming BOTH ordinary direct-leaf JS constructors `492k` AND `class_base_fields` `717k` are handled inline**):
  - **External**: **`-0.470%` (`[-0.301%..-0.627%]`)**, `6/45` cases `> 0.08%` (`access-binary-trees -8.29%`, `raytrace-public-class-fields -7.32%`, `cdjs -2.77%`, `hash-map -1.02%`, `crypto-aes -0.81%`, `pbkdf2 -0.12%`).
  - **Development**: **`-0.092%` (`[-0.060%..-0.122%]`)**, `2/10` cases `> 0.08%` (`immutable -0.44%`, `moment -0.42%`).
  - **Broad / Sentinel**: `0.000%` / `-0.002%`.
  - **86-case portfolio: `-0.257%` (`[-0.165%..-0.343%]`)** — **#2 overall on central portfolio reach (overlapping #1 and #3), #1 in External**.
  - *Sensitivity (ordinary direct-leaf JS only, excluding `717k` `raytrace` `class_base_fields`)*: External **`-0.302%`**, Development **`-0.092%`**, **86-case portfolio `-0.169%` (`[-0.108%..-0.225%]`)** — still strictly Tier 1 (`#2` or `#3`).
- **Risk**: The **only** top candidate that modifies `dispatch.rs` (`run_frame_dispatch::<false>`). Must stay behind one `#[inline(never)]` trampoline (`FastCtx::try_fast_new`) and hold `run_frame_dispatch::<false>` `subq <= 152`, `(%rbp) <= 230`, and callee-saved register pinning on `x86_64` `objdump` before any iMac run.

### 2.4 Candidate 4 — `moment/dates` `Entries::Mono` `stale_ver` Thrash

- **Exact root cause verified by Probe 1 + Probe 2 + `crates/qjs-runtime/src/value/layout/edit.rs:190-195`**:
  - In `moment.js:690-704`, `normalizeObjectUnits(inputObject)` constructs `var normalizedInput = {};` and writes one property via computed string key `normalizedInput[normalizedProp] = inputObject[prop];`.
  - `data_write.rs:126` routes computed-key creation to `lookup.define_dynamic(...)`, whose condition at `layout/edit.rs:190-195` is:
    ```rust
    dynamic && self.store.layout.append_misses.get() > 8
        && !self.store.layout.has_transition(Transition::Append { key, attrs })
    ```
  - Once the empty `{}` root shape has seen `> 8` distinct appended keys anywhere in the realm (always true after startup), every computed-key append whose key has no pre-existing static transition on `{}` forces the object into a **private dictionary layout**. Probe 2 confirms **`719,980 / 719,980` (`100.0%`)** of the thrashing `moment/dates` objects are **`obj_dicttrue_props1_prototrue`** (1-property dictionary objects with `Object.prototype`).
  - Immediately afterward, `Duration(duration)` (`moment.js:3222-3230`) executes 10 static named reads (`year`, `quarter`, `month`, `week`, `isoWeek`, `day`, `hour`, `minute`, `second`, `millisecond` — **exact `71,998` overwrites each = `719,980` total `stale_ver` overwrites**, **`1,295,977` `shared_false` mono misses**, **`1,368,057` total `ic_misses_mono_site`** in `moment/dates` = `99.97%` of all Dev10 mono misses). Every iteration allocates a private dictionary `Layout` and misses all 10 monomorphic ICs (`CacheData::get_slow_into` is **`2.51%`** of `moment/dates` directional active leaf samples before `resolve_read` `493i` + `record_resolution` `1,334i` + dictionary allocation).
- **Priced reach** (derived from `moment/dates` directional `aarch64` sample leaf breakdown, §5.1: low `300i`/miss + `120i`/dict, central `435i`/miss + `200i`/dict, high `550i`/miss + `340i`/dict; upper bound assuming bounded promotion captures all 10 `Duration` keys on `{}` without regressing map-churn cases):
  - **`moment/dates`: `-2.92%` (`[-1.96%..-3.95%]`)** (`708M / 24.26B` central directional `aarch64` insns).
  - **Development**: **`-0.296%` (`[-0.198%..-0.402%]`)**, `1/10` cases.
  - **External / Broad / Sentinel**: `0.000%`. **86-case portfolio: `-0.034%` (`[-0.023%..-0.047%]`)**.
- **Verdict**: Clean, completely general mechanism (bounded promotion of repeated dynamic keys on root/small shapes to shared transitions, zero `dispatch.rs` touch), strong Dev10 leverage (`-2.92%` central on the heaviest Dev10 case), pairs naturally with multi-lane payers.

### 2.5 Candidate 5 — `k0x03` / `k0x01` Call Fallbacks (Split + Newly Uncovered `k0x00`)

Probe 1 classifies **every single** `try_fast_call_or_resolved` fallback across all 86 cases (`703,172` total across plain + resolved):

| Fallback Bucket | All-86 Events | Verified Root Cause (`fast_frame.rs` / `vm_call_fast.rs`) | Top Cases | Priced Central Reach (`Dev` / `Ext` / `Broad` / `Portfolio [low..high]`) |
| --- | ---: | --- | --- | --- |
| **`k0x00` (`FAST_CALL_UNKNOWN`)** *(new finding!)* | **`160,174`** | `fast_frame.rs:810,1396` reads `func.fast_call_kind.get()` and bails on `0` instead of seeding at `NewFunction` or resolving lazily (unlike `vm_call_fast.rs:225`) | `broad/closure_allocation_call` **`100,001`** (`100%` of calls!), `lodash 40,130`, `cdjs 18,043` | `-0.035%` / `-0.006%` / **`-1.131%`** (`closure_allocation_call -24.72% [-17.66%..-31.78%]`) / **`-0.338%` (`[-0.231%..-0.454%]`)** |
| **`k0x01` (`FAST_CALL_INELIGIBLE`)** | **`402,408`** | **`capturing_closures`: `305,216` (`75.8%`)**, `needs_arguments`: `58,754` (`14.6%`), `super`: `37,439` (`9.3%`), `no_tpl`: `999` | `immutable 208.6k`, `graphlib 51.4k`, `diff 48.1k`, `lodash 40.8k`, `js-yaml 19.6k`, `cdjs 18.0k` | `capturing_closures` only: `-0.208%` / `-0.005%` / `0%` / **`-0.027%` (`[-0.017%..-0.035%]`)** |
| **`k0x03` (`READONLY_UPVALUES`, no `IN_DISPATCH`)** | **`140,590`** | **`100.0%` (`140,590/140,590`)** rejected solely by `tpl.has_dynamic_high_locals` (`ir.rs:1087`, uninitialized local at `slot >= 32` exceeds `FrameHeader.written: u32`) | `meriyah 139,102`, `diff 1,488` | `-0.086%` (`meriyah -0.86%`) / `0%` / `0%` / **`-0.010%` (`[-0.006%..-0.013%]`)** |
| Other (`lextrue`, sloppy `uses_this`, `needs_ref_hooks`) | `22,245` | `k0x62`/`k0x73` `lextrue` (`15.5k`), `k0x62` non-strict plain (`5.4k`), `k0x85` `needs_ref_hooks` (`1.3k`) | `date-format-xparb 8k`, `string-tagcloud 7.5k`, `3d-cube 5.4k` | `< 0.005%` portfolio |

- **Verdict**: **Split Candidate 5.** **`k0x00` (`FAST_CALL_UNKNOWN`) rises to #1 overall on central portfolio reach (`-0.338%` `[-0.231%..-0.454%]`, #1 in Broad at `-1.131%`)** once the full `seg0.Call + seg0.Return` round-trip cost (`400–720i`, central `560i`, §5.1) is priced, and touches zero `dispatch.rs` bytes. Both **`k0x01` (`capturing_closures`, high complexity for `-0.027%` portfolio)** and **`k0x03` (`has_dynamic_high_locals`, single case `-0.010%` portfolio)** are **demoted** below the fresh discoveries below.

---

## 3. Fresh 86-Case Sweep & Discovery on `a5ff9891`

All `86/86` cases completed `OK` under both `--features agents,perf-counters` (`147` counters/case) and `--features agents,alloc-counters` (`7` counters/case). Lane totals:
- **Dev10**: `1,094,379,922` `executed_ops`, **`4,301,911` `in_dispatch_fast_frame_materializations`** (`8,406,866` materialized frames), `25,995,026` fast calls, `1,079,800` fast-call fallbacks, `33,023,741` `block_allocs`, `24,429,513` `seg0` segment exits.
- **Ext45**: `4,401,671,633` `executed_ops`, **`1,370,461` `in_dispatch_fast_frame_materializations`** (`1,750,749` materialized frames), `17,101,687` fast calls, `65,667` fast-call fallbacks, `17,311,600` `block_allocs`, `7,375,604` `seg0` segment exits.
- **Broad25** (`100k` iters/case): `26,504,427` `executed_ops`, `17` materializations, `100,091` fast-call fallbacks (`100,001` in `closure_allocation_call`), `1,379,061` `block_allocs`.
- **Sentinel6** (`100k` iters; `recursive_call_tree` `10k`): `17,957,129` `executed_ops`, `6` materializations, `34` fast-call fallbacks, `129,719` `block_allocs`.

Directional local `aarch64` `sample` on Dev10 (`4,467` active leaf samples across all 10 cases, idle wait frames excluded): `run_frame_dispatch::<false>` **`55.34%`**, outer-dispatch bounce (`Vm::dispatch::<false>` `3.63%` + `try_fast_return_to_caller` `3.02%` = **`6.65%`**, peaking at `16.5%` in `lodash`, `16.0%` in `immutable`, `9.45%` in `moment`), in-dispatch `FastCtx` trampolines **`6.28%`** (`try_fast_call_or_resolved 2.44%`, `try_fast_return 2.08%`, `try_fast_call_local 1.07%`, `push_owned_borrowed_args_frame 0.69%`), allocator + TLS **`3.61%`** (`_tlv_get_addr 1.50%`, `Pool::with(allocate) 1.28%`, `dealloc 0.83%`), `CacheData::get_slow_into` **`1.10%`** (`diff/compare 3.73%`, `moment/dates 2.51%`).

### 3.1 #1 Development Discovery — Captured-Local Non-Number `Binary` + `CompareJumpFalse` (`inline_data.rs:972, 1269`)

Probe 2 exposed the single largest Dev10 bottleneck remaining after Stage 18 — and it touches **zero bytes of `dispatch.rs`**:
- **Exact mechanism verified (`inline_data.rs:972-1040` and `1269-1316`)**: When either operand of `RegOp::Binary` or `RegOp::CompareJumpFalse` is a non-`fast_read` (captured) local (`fast_ok == false`), `dispatch.rs` calls out-of-line `#[inline(never)]` `try_binary_slow` or `try_compare_jump_false_general -> try_compare_numbers_slow`. **Both helpers only call `read_captured_number_inline` and return `false`/`None` on any non-number value**, forcing a full fast-frame materialization + `Vm::dispatch` bounce!
- **Exact counts verified by Probe 2**:
  - **`mat.Bin` in Dev10**: **`927,689` events — `100.00%` `fokfalse`!** Includes `562,517` `StrictNe` (`lodash/transform`), **`264,197` `Instanceof` (`moment/dates` — missed by Stage 18 S18.3 because `Moment` is a captured upvalue!)**, `99,989` `StrictEq` (`immutable/persistent`), `923` `In` (`graphlib`).
  - **`mat.CmpJF` in Dev10**: **`173,947` events — `100.00%` `fokfalse`!** Includes `150,926` `StrictNe` (`immutable/persistent`), `23,021` `StrictEq` (`js-yaml 19,611`, `big.js 3,408`).
  - **`seg0.Bin` (`fokfalse`) + `seg0.CmpJF` (`fokfalse`) in Dev10**: **`732,336` + `735,048` = `1,467,384`** additional depth-0 segment exits!
  - **Total Dev10 dispatch bounces eliminated: `2,569,020`** (`1,101,636` full materializations = **`25.6%` of ALL Dev10 materializations** + `1,467,384` `seg0` exits).
  - **Bonus External win**: In `external/sunspider-1.0/3d-raytrace`, `12,598` `mat.Bin` (`op16` `<`) + `13,296` `seg0.Bin` (`op16`/`op18` `<`/`>`) are `foktrue` `Number` vs `Undefined` (declined by `eval_binary_without_env` because relational `<`/`>` on `Number` vs `Undefined` isn't handled inline). Handling primitive relational `<`/`>`/`<=`/`>=` in `eval_binary_without_env` saves **`-2.67%`** central on `3d-raytrace` (`-0.060%` `[-0.041%..-0.080%]` Ext45).
- **Priced reach** (derived ASM+sample depth-weighted model, §5.1; **upper bound assuming captured non-number `StrictNe` `713k`, `StrictEq` `123k`, `Instanceof` `264k` [heavier than strict equality], `In` `1k`, plus `3d-raytrace` `Number < Undefined` `13k` are all handled inline**):
  - **Development: `-1.087%` (`[-0.713%..-1.448%]`)** — **`7/10` cases `> 0.08%`** (`lodash -6.23%`, `immutable -2.22%`, `moment -0.97%`, `papaparse -0.56%`, `graphlib -0.34%`, `js-yaml -0.17%`, `big.js -0.17%`).
  - **External**: `-0.060%` (`[-0.041%..-0.080%]`) with `3d-raytrace` relational (`0.000%` strict `fokfalse` only).
  - **86-case portfolio**: **`-0.158%` (`[-0.104%..-0.211%]`)**.
  - *Sensitivity (`StrictEq`/`StrictNe` only, excluding `264k` `Instanceof`, `1k` `In`, and `3d-raytrace`)*: **Development `-0.981%` (`[-0.646%..-1.308%]`)**, **86-case portfolio `-0.115%` (`[-0.075%..-0.153%]`)** — `90.2%` of the Dev10 reach comes from trivial strict equality/inequality alone.

### 3.2 Complete `slow_inst.op` Breakdown of All Materializations (`a5ff9891`)

| Exiting `slow_inst.op` | Dev10 (`4,301,911`) | Ext45 (`1,370,131`) | Exact Verified Cause (Probe 1 + Probe 2) |
| --- | ---: | ---: | --- |
| `New` | `219,891` (`5.1%`) | **`1,095,854` (`80.0%`)** | `717k` `class_base_fields` (`raytrace`), `492k` ordinary direct-leaf JS (`cdjs 217k`, `immutable 103k`, `hash-map 90k`, `moment 84k`), `106k` native |
| `CallResolved` | **`1,014,815` (`23.6%`)** | `77,900` (`5.7%`) | Dev10: **`743,933` `FunctionPrototypeCall` -> `ArrayPrototypeSome`** (`moment`, callback-taking native — excluded by `vm_fast_native` Invariant 1!), `75,001` `FPCall` -> JS `k0x72`/`k0x74` (`immutable`), `71,630` JS `k0x01`, `51.8k` `RegExpExec`, `42.6k` `StringReplace`. Ext45: `72.3k` `ArrayConcat` (`pbkdf2`) |
| `Binary` | **`927,689` (`21.6%`)** | `13,349` (`1.0%`) | Dev10 **`100% fokfalse`**: `562.5k` `StrictNe` (`lodash`), `264.2k` `Instanceof` (`moment`), `100.0k` `StrictEq` (`immutable`). Ext45: `12.6k` `foktrue` `Number < Undefined` (`3d-raytrace`) |
| `GetProp` | **`445,477` (`10.4%`)** | `92,231` (`6.7%`) | `papaparse 221k` `Boolean[num/str]`, `immutable 127k` `Obj/Arr[str]`, `hash-map 90k` `Arr[hole]`, `lodash 80k` `Obj[int]` |
| `Call` | `330,468` (`7.7%`) | `2,226` (`0.2%`) | `k0x01` `capturing_closures` (`immutable 159k`), `k0x03` `dyn_high_locals` (`meriyah 112k`), `k0x00` (`lodash 40k`) |
| `EnumerateKeys` | `228,571` (`5.3%`) | `0` | `moment 144k`, `meriyah 84.5k` (`for..in` enumeration) |
| `CompareJumpFalse` | **`173,947` (`4.0%`)** | `0` | Dev10 **`100% fokfalse`**: `150.9k` `StrictNe` (`immutable`), `23.0k` `StrictEq` (`js-yaml`, `big.js`) |
| `FunctionPrologueEnd` | `168,818` (`3.9%`) | `0` | `meriyah 167.7k` (`imm=0`, retained by `ir.rs:961` because `cached_creates_capturing_closures && prologue_pc > 0`) |
| `GetPropNamed` | `158,108` (`3.7%`) | `21` | `82.1k` `Number` primitive receiver + `70.7k` `String` primitive receiver (`immutable 121k`, `papaparse 32k`) |
| `Add` | `155,614` (`3.6%`) | `0` | `112.1k` `String + String`, `43.5k` `String + Number` (`js-yaml 84k`, `moment 43k`, `graphlib 28k`) |
| `Unary` / `TypeofGlobal` / `CallGlobal` / `SetPropNamed` | `396,841` (`9.2%`) | `1,849` (`0.1%`) | `Unary 122.8k` (`+str 72k` `moment`, `-captured 42k` `immutable`), `TypeofGlobal 114.6k` (`moment`), `CallGlobal 80.1k` (`78.8k` `String(x)` in `graphlib`/`js-yaml`), `SetPropNamed 79.4k` (`meriyah`) |
| `StoreLocal` / `GetMethodNamed` / other | `81,672` (`1.9%`) | `86,701` (`6.3%`) | Ext45: `cdjs 67.6k` `StoreLocal`, `10.8k` `GetMethodNamed`, `5.2k` `NewRegExp` |

### 3.3 Non-Materialization Sweep Observations

- **`binding_boundary_events`**: `6,794,788` Dev10 (`diff 2.29M`, `papaparse 1.24M`, `meriyah 936k`), `7,757,102` Ext45 (`gaussian-blur 4.68M`, `bitops-bitwise-and 1.80M` [`23.1%` of ops], `math-partial-sums 762k` [`24.0%` of ops]), `300,355` Broad (`captured_write 300k` [`23.1%` of ops]). `S17.2` (segment-level reference elision) remains closed per T077 standing rules — nothing in Stage 18 changed its precondition.
- **`property_text_probes` / `property_id_probes`**: `8,317,354` text probes in Dev10 (`diff/compare 4.15M`, `papaparse 2.59M`, `moment 803k`) and `2,565,704` in Ext45. In `diff/compare`, `CacheData::get_slow_into` (`3.73%` directional active samples) reflects `96.7k` megamorphic lookups with `38.2k` hash-table conflict evictions (`ic_mega_misses_conflict = 38,179`, `ic_misses_mega_site = 80,111`) alongside `4.15M` dynamic string-key map probes.

---

## 4. Binding Policy Audit (`imac-x86_64-rust1.95-fat1-layout-v7.json`)

Direct inspection of `benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v7.json` (`offsets = [0, 16, 32, 240, 512, 1008]`):
- **Per-case `instruction_band`**: **`73/86` cases sit at `1.0008`** (`median = 1.0008`), **`85/86` sit at or below the `1.01` floor** (`tools/benchmark/layout_rule.py:56`), and **`1/86` exceeds `1.01`** (`external/kraken-1.1/json-stringify-tinderbox = 1.0127`; next highest `string-unpack-code = 1.0043`, `cdjs = 1.0026`, `audio-beat-detection = 1.0019`, `meriyah/parse = 1.0013`). Any per-case instruction ratio off `1.000` by `> 0.08%` is now visible signal rather than CGU drift.
- **Per-case `wall_band`**: min **`1.0268`** (`broad/array_read`), median **`1.0342`** (`external/sunspider-1.0/math-spectral-norm`), max **`1.2760`** (`broad/array_allocation`, driven by its `0.894–1.263` cross-offset spread).
- **Lane wall ceilings**: `development 1.0062`, `external 1.0097`, `held-out 1.0128`, `portfolio 1.0149`, `sentinel 1.0167`, `broad 1.0276` (set by `broad/array_allocation`).

---

## 5. Per-Event Price Derivations & Ranked Shortlist

### 5.1 Per-Event Instruction Price Derivations (No Unverified Round Constants)

What is **verified** in this record is strictly: (a) the exact 86-case event counts (`perf-counters`, `alloc-counters`, Probe 1/2), and (b) static `x86_64` taken-path instruction counts from `llvm-objdump` on the v7 `cgu=1` binary for the three `exact ASM` items (`#5`, `#11`, `#12`). All other per-event prices are **derived ranges** (`low .. central .. high`) backed by empirical sample-weighted anchors cross-checked against static `x86_64` taken paths, evaluated against deterministic directional `aarch64` `ri_instructions` denominators (`summary.json` -> `per_event_price_derivations`):

1. **86-case OLS regression check (tested and rejected as primary estimator due to collinearity)**: Regressing `aarch64_insns / executed_ops` on `(mat_ev/ops, seg0/ops, block_allocs/ops)` fits well overall (`n = 83` cases with `ops >= 100k` excl. `json-parse-financial` 14k-op native outlier: `R² = 0.914`, `RMSE = 32.6 i/op`, `intercept = 67.8 ± 3.9`; `n = 52` Dev10+Ext45: `R² = 0.966`, `RMSE = 25.1 i/op`), yielding `seg0 = 1,011 ± 144 i/exit` (`1,075 ± 189`) and `block_allocs = 694 ± 62 i/alloc` (`785 ± 73`), **but cannot isolate `mat_ev` alone** (`390 ± 983 i/event` on `n = 83`, `-1,219 ± 941` on `n = 52`). Every materialized frame becomes a depth-0 `FrameHeader` and later generates a `seg0.Return` (`8.41M / 11.71M = 71.8%` of Dev10 `seg0.Return`), making `mat_ev` structurally collinear with `seg0`, while native/RegExp work confounds per-case residuals. **Lead note on the size of that confounding, because the reported coefficient invites a comparison it cannot carry**: the identifiable `seg0 = 1,011 i/exit` is `5x` the price §5.1.2 adopts (`195i`), and collinearity alone does not account for the gap — charging Dev10's *entire* adopted `seg0` + `mat_ev` cost (`24.43M x 195` + `4.30M x 810` = `8.25B i`) to `seg0` events alone would give only `338 i/exit`. The regression therefore sits about `3x` above even full absorption of the collinear term, so it is biased upward by other per-case correlated work and is recorded as a **rejected estimator, not as an upper bound**. Nothing below rests on it; the adopted prices are the sample anchor and its independent static `x86_64` taken-path cross-check, which agree within `+-15%`.
2. **Derived `seg0` bounce cost (`derived ASM+sample`: low `150i` / central `195i` / high `260i`)**:
   - *Dev10 `aarch64` sample-weighted leaf anchor* (`119.45B` insns across Dev10; `28,731,424` total exits = `24.43M` `seg0` + `4.30M` `mat_ev`, `17.02M` non-return exits): `Vm::dispatch::<false>` leaf `5.008B / 28.73M` = **`174.3 i/exit`** + `handle_segment_miss`/`handle_call_or_return_miss` leaf `0.331B / 17.02M` = **`19.4 i/exit`** -> **`~194 i/exit`**.
   - *Static `x86_64` cross-check (`Vm::dispatch::<false>` `0x10036902a..0x100369f53`)*: outer loop re-entry `~130–180i` + `fast_depth==0` unpack `15i` + miss dispatch `13i` + switch `~15–20i` = **`175–230i`**.
3. **Derived `mat_ev` cost at exact per-case depth `d_case = mat_frames / mat_ev` (`derived ASM+sample`)**:
   - *Dev10 sample anchor* (`8,406,866` materialized frames across `4,301,911` `mat_ev`, avg `d = 1.954`; `11.71M` `seg0.Return` vs `17.59M` `fast_returns`): `materialize_fast_frames` leaf = **`57.2 i/frame`** (static `x86_64` `0x10047ce80`: `65i` fixed + `74–99i/frame` loop) + lost `FastCtx::try_fast_return` (`142.2i`) replaced by `Vm::dispatch` (`174.3i`) + `Vm::try_fast_return_to_caller` (`332.3i`) = **`+364.4 i/frame`** -> **`~422 i/frame`** full avoidance (`194 + 422 × d_case`).
   - *Partial-amortization uncertainty*: if another op in the same materialized frame later forces materialization anyway, the frame-return delta is not avoided on that event. We therefore adopt a 3-point range parameterized by exact per-case `d_case` (`1.09` `raytrace`, `1.43` `cdjs`, `1.50` `hash-map`, `1.75` `papaparse`, `2.00` `lodash`, `2.18` `immutable`, `2.21` `moment`, `1.16` `meriyah`):
     - **Low (`0.5×` return amortization)**: `150 + 180 × d_case` (`330i` at `d=1`, `502i` at `d=1.95`).
     - **Central (`0.75×` amortization)**: `195 + 315 × d_case` (`510i` at `d=1`, `811i` at `d=1.95`).
     - **High (`1.0×` full empirical anchor)**: `250 + 420 × d_case` (`670i` at `d=1`, `1,071i` at `d=1.95`).
4. **Derived `broad/closure_allocation_call` `k0x00` cost (`derived ASM+sample`: low `400i` / central `560i` / high `720i`)**: Every iteration executes a depth-0 `seg0.Call` + `seg0.Return` round trip (`2 × Vm::dispatch 348i` + `(try_fast_return_to_caller - FastCtx::try_fast_return) 190i` + `resolve_fast_call_kind ~60i` ≈ **`598i`**), cross-checked against `closure_allocation_call` `2,265 i/iter` minus `plain_function_call` `440i` minus `NewFunction` `~1,100–1,300i` = **`525–725i`**.
5. **Derived `moment/dates` `Entries::Mono` `stale_ver` cost (`derived sample`: low `300i/120i`, central `435i/200i`, high `550i/340i`)**: From `moment/dates` raw leaf samples (`24.26B` insns, `995` active samples, `1.368M` mono misses + `3.91M` mega lookups = `5.28M` slow-path lookups, mono share `25.9%`): `get_slow_into` mono share (`158M`) + `read_target_after_data_miss` (`146.3M`) + `resolve_read` (`121.9M`) + `record_resolution` (`170.7M`) = `597M / 1.368M` = **`436.4 i/miss`**; plus `PropertyOwner::new` / dictionary `Layout` alloc (`122–244M / 720k` = **`170–340 i/dict`**).
6. **Exact static `x86_64` taken-path prices (`exact ASM`)**: `ArrayRef::with_storage` empty `BTreeSet` = **exact `31i`** (`3 + 9 + 19`); `well_known_symbol(&Context, &str)` (`0x1001626c0` length switch + 64-bit XOR compare) = **exact `17–20i`** (central `18i`); `realm_has_instance_symbol` linear search = **exact `0i`** (folded to index `3`, `11i` hot path).

### 5.2 Ranked Shortlist (Ordered by Central 86-Case Portfolio Instruction Reach)

Every row below reports its **central** gross instruction reduction and full **`[low..high]`** range across the §5.1 price model (with directional `aarch64` per-case instruction denominators) and tags its price provenance (`exact ASM` vs `derived ASM+sample` vs `derived sample`).

| Rank | Candidate & Status | Price Basis | Portfolio Reach `Central [low..high]` | Lane Central Reaches (`Dev` / `Ext` / `Broad` / `Sent`) | Peak Cases (`> 0.08%`, central) | Touches `dispatch.rs`? | Worth a Stage If... | Cheapest Falsifier |
| ---: | --- | :---: | ---: | :---: | --- | :---: | --- | --- |
| **1** | **`k0x00` (`FAST_CALL_UNKNOWN`) eager/in-dispatch resolution** *(New from #5 audit; swapped up from #2)* | `derived ASM+sample` | **`-0.338%`** `[-0.231%..-0.454%]` (`3/86`) | `-0.035%` / `-0.006%` / **`-1.131%`** / `-0.002%` | **`broad/closure_allocation_call -24.72%`** (`[-17.66%..-31.78%]`), `lodash -0.34%`, `cdjs -0.21%` | **No** (`fast_frame.rs` / `NewFunction`) | Resolving `FAST_CALL_UNKNOWN` in `try_fast_call_or_resolved` (or seeding at `NewFunction`) adds zero cold cost on uncalled closures and keeps `try_fast_call_or_resolved` spill-neutral | Local `perf-counters` (`closure_allocation_call` `fc_fb: 100k -> 0`) + `x86_64` `objdump` of `try_fast_call_or_resolved` |
| **2** | **In-dispatch `RegOp::New`** *(Carried #3; swapped down from #1)* | `derived ASM+sample` | **`-0.257%`** `[-0.165%..-0.343%]` *(JS-only: `-0.169%` `[-0.108%..-0.225%]`; `8/86`)* | `-0.092%` / **`-0.470%`** *(JS-only `-0.302%`)* / `0.000%` / `-0.002%` | `access-binary-trees -8.29%`, `raytrace-public-class-fields -7.32%`, `cdjs -2.77%`, `hash-map -1.02%`, `crypto-aes -0.81%`, `immutable -0.44%`, `moment -0.42%` | **Yes** (one `try_fast_new` call arm) | One out-of-line `try_fast_new` trampoline holds `run_frame_dispatch::<false>` `subq <= 152` & `rbp <= 230` with no non-target instruction regression | Local `x86_64` `objdump` diff of `run_frame_dispatch::<false>` + `aarch64` `ri_instructions` check on `raytrace`/`cdjs`/`recursive_call_tree` |
| **3** | **Captured-local non-number `Binary` + `CompareJumpFalse`** (+ `Number < Undefined` in `eval_binary_without_env`) *(New #1 Dev10 discovery)* | `derived ASM+sample` | **`-0.158%`** `[-0.104%..-0.211%]` *(`StrictEq/Ne` only: `-0.115%` `[-0.075%..-0.153%]`; `8/86`)* | **`-1.087%`** *(`StrictEq/Ne` `-0.981%`; `7/10`!)* / `-0.060%` / `0.000%` / `0.000%` | **`lodash -6.23%`**, `3d-raytrace -2.67%`, **`immutable -2.22%`**, `moment -0.97%`, `papaparse -0.56%`, `graphlib -0.34%`, `js-yaml -0.17%`, `big.js -0.17%` | **No** (`try_binary_slow` & `try_compare_jump_false_general` are `#[inline(never)]`) | `run_frame_dispatch::<false>` stays byte-identical and `try_binary_slow` does not regress numeric-only captured binary ops | Local `x86_64` `objdump` confirming `run_frame_dispatch::<false>` byte-identical + `perf-counters` Dev10 `mat_ev` drop `>= 835k` (`StrictEq/Ne`) / `>= 1.0M` (full) + `aarch64` `ri_instructions` on `lodash`/`immutable`/`moment` |
| **4** | **Out-of-line `GetProp` + `GetPropNamed` primitive/hole/object-key fast paths** *(New sweep discovery)* | `derived ASM+sample` | **`-0.067%`** `[-0.041%..-0.088%]` (`5/86`) | **`-0.468%`** / `-0.023%` / `0.000%` / `0.000%` | `papaparse -2.18%`, `immutable -1.65%`, `hash-map -1.02%`, `lodash -0.69%`, `meriyah -0.14%` | **No** (`inline_props.rs` cold paths) | Handled strictly in out-of-line slow branches without adding branches to hot dense `GetProp`/`GetPropNamed` fast paths | Local `x86_64` `objdump` of `run_frame_dispatch::<false>` and `try_fast_get_named_same_reg` byte-identical + `perf-counters` `mat_ev` drop `>= 500k` |
| **5** | **`ArrayRef::with_storage` remove empty `holes: BTreeSet`** *(Carried #1)* | **`exact ASM`** (`31i`) | **`-0.050%`** `[-0.050%..-0.050%]` (`7/86`) | `-0.025%` / `-0.026%` / `-0.115%` / `0.000%` | **`broad/array_allocation -2.85%`**, `3d-cube -0.26%`, `crypto-aes -0.23%`, `json-parse-financial -0.16%`, `stanford-crypto-ccm -0.12%` | **No** (`value/array.rs`) | Bundled as zero-risk housekeeping inside Stage 19 (not standalone); also removes `broad/array_allocation`'s `BTreeMap::drop` placement sensitivity | Local `x86_64` `objdump` confirming zero `BTreeMap::drop` call in `ArrayRef::new` / `try_new_dense_array_in_regs` + `aarch64` `ri_instructions` on `broad/array_allocation` (`~-2.8%`) |
| **6** | **Residual Dev10 out-of-line materialization bundle** (`PrologueEnd`, `CallGlobal("String")`, `Unary`, `Add(str)`, `TypeofGlobal`) *(New sweep discovery)* | `derived ASM+sample` | **`-0.050%`** `[-0.031%..-0.066%]` (`5/86`) | **`-0.426%`** / `0.000%` / `0.000%` / `0.000%` | `meriyah -1.10%`, `js-yaml -1.02%`, `graphlib -1.00%`, `moment -0.84%`, `immutable -0.28%` | **No** (lowering / `vm_fast_native` / `inline_data`) | Worth picking off selectively only after Ranks 1–5 + 7, starting with `CallGlobal("String")` (`79k`) and `Unary` `+str`/`-captured` (`123k`) | Local `perf-counters` `mat_ev` drop per sub-op + `x86_64` `objdump` dispatch byte-identity |
| **7** | **`moment/dates` dynamic-append shared transition / `Entries::Mono` `stale_ver` thrash** *(Carried #4)* | `derived sample` | **`-0.034%`** `[-0.023%..-0.047%]` (`1/86`) | **`-0.296%`** (`[-0.198%..-0.402%]`) / `0.000%` / `0.000%` / `0.000%` | **`moment/dates -2.92%`** (`[-1.96%..-3.95%]`) | **No** (`value/layout/edit.rs:190-195`) | Bounded promotion of repeated dynamic keys on root/small shapes eliminates `720k` dictionary allocs + `1.30M` mono misses without regressing `sentinel/string_key_map_churn` or `diff/compare` | Local `perf-counters` (`moment` `ic_misses_mono_site: 1.37M -> < 50k`, `string_key_map_churn` & `diff/compare` `property_transition_misses` neutral) + `aarch64` `ri_instructions` on `moment` (`~-2.0%..-4.0%`) |
| **8** | **`k0x01` (`capturing_closures`) in-dispatch calls** *(Carried #5 — DEMOTED)* | `derived ASM+sample` | `-0.027%` `[-0.017%..-0.035%]` (`5/86`) | `-0.208%` / `-0.005%` / `0%` / `0%` | `immutable -1.22%`, `lodash -0.35%`, `graphlib -0.24%`, `cdjs -0.21%` | No (but high `fast_frame.rs` complexity) | **Not worth Stage 19**: requires fast-frame captured-cell creation/detachment for `< 0.035%` portfolio reach | Arithmetic ceiling already falsifies standalone value (`305k` calls) |
| **9** | **`k0x03` (`has_dynamic_high_locals`) in-dispatch calls** *(Carried #5 — DEMOTED)* | `derived ASM+sample` | `-0.010%` `[-0.006%..-0.013%]` (`1/86`) | `-0.086%` / `0%` / `0%` / `0%` | `meriyah -0.86%` only | No (`FrameHeader.written` widening) | **Not worth Stage 19**: single-case `<= 0.013%` portfolio reach | Arithmetic ceiling (`140.6k` calls, 1 case) |
| **10** | **`Function.prototype.call` -> in-dispatch JS target** *(New sweep discovery; swapped up from #11)* | `derived ASM+sample` | `-0.006%` `[-0.004%..-0.008%]` (`1/86`) | `-0.050%` / `0%` / `0%` / `0%` | `immutable -0.50%` only (`75k`; the `744k` `moment` `FPCall` is `ArrayPrototypeSome`, blocked by VM re-entry) | No | Too small alone | Arithmetic ceiling (`75k` calls) |
| **11** | **`well_known_symbol(&Context, &str)` constant-index specialization** *(New from #2 audit; swapped down from #10)* | **`exact ASM`** (`17–20i`) | `-0.004%` `[-0.004%..-0.004%]` (`1/86`) | `-0.009%` / `-0.004%` / `-0.002%` / `-0.001%` | `date-format-xparb -0.11%` | No (`symbol.rs`) | Cleanup only — too small to carry a stage | Exact ASM ceiling (`851k` calls × `17–20i`) |
| **12** | **`realm_has_instance_symbol` linear search** *(Carried #2 — FALSIFIED)* | **`exact ASM`** (`0i`) | **`0.000%`** (`[-0.0002%..-0.0004%]` if no-clone inlined) | `0.000%` (`-0.003%` max) / `0%` / `0%` / `0%` | **None (`0/86` cases `> 0.08%`)** | No | **Drop completely**: LLVM already folds `.position(...)` to constant index `3` (`18i / 56 B`, `11i` hot path) | Already falsified by `llvm-objdump` at `0x1003b6820` |

### 5.3 Rank Stability Across the `[low..high]` Range

- **Orderings that strictly survive the entire price range** (`summary.json` -> `rank_stability_summary`):
  - **Tier 1 (`#1 k0x00`, `#2 RegOp::New`, `#3 captured non-number Binary/CmpJF`) strictly beats Tier 2 (`#4..#7`) and Tier 3 (`#8..#12`)** (`#3` low `-0.104%` exceeds `#4` high `-0.088%`). Even under the conservative **`StrictEq`/`StrictNe`-only** restriction, `#3` (`-0.075%..-0.153%`) strictly beats exact-ASM `#5 ArrayRef::with_storage` (`-0.050%`), overlapping only `#4`'s high end (`-0.088%`).
  - **`#1 k0x00`** (`[-0.231%..-0.454%]`) strictly beats `#3..#12` (overlapping only `#2 RegOp::New`).
  - **`#5 ArrayRef::with_storage`** (`-0.050%` exact) strictly beats `#7 moment mono IC` (`[-0.023%..-0.047%]`) and `#8..#12` on 86-case portfolio reach (while `#7` beats `#5` by `~12×` on Development: `-0.296%` vs `-0.025%`).
  - **Tier 3 (`#8..#12`)** sits strictly below Tier 1 and below `#5 ArrayRef::with_storage`.
- **Overlapping pairs that can swap within the price range**:
  - `#1 k0x00` (`[-0.231%..-0.454%]`) vs `#2 RegOp::New` (`[-0.165%..-0.343%]`);
  - `#2 RegOp::New` (`[-0.165%..-0.343%]`, or JS-only `[-0.108%..-0.225%]`) vs `#3 captured Binary/CmpJF` (`[-0.104%..-0.211%]`);
  - `#4 GetProp/GetPropNamed` (`[-0.041%..-0.088%]`) vs `#5 ArrayRef::with_storage` (`-0.050%` exact) vs `#6 residual Dev10 bundle` (`[-0.031%..-0.066%]`);
  - `#6 residual Dev10 bundle` (`[-0.031%..-0.066%]`) vs `#7 moment mono IC` (`[-0.023%..-0.047%]`) vs `#8 k0x01` (`[-0.017%..-0.035%]`);
  - `#9 k0x03` (`[-0.006%..-0.013%]`) vs `#10 FPCall->JS` (`[-0.004%..-0.008%]`) vs `#11 well_known_symbol` (`[-0.004%..-0.004%]`).

### 5.4 Upper-Bound & Op-Coverage Caveats

Every "bounces eliminated" figure above is an **upper bound** assuming the candidate implementation handles all listed sub-ops inline:
- **#3 Captured non-number `Binary`/`CompareJumpFalse`** (`927,689` `mat.Bin` + `173,947` `mat.CmpJF` + `1,467,384` `seg0` in Dev10): assumes inline handling of **`StrictNe` (`713k` mat + `668k` seg0)**, **`StrictEq` (`123k` mat + `374k` seg0)**, **`Instanceof` (`264k` mat + `21k` seg0 — `moment/dates`)**, **`In` (`923` mat + `4.1k` seg0)**, plus `3d-raytrace` `Number < Undefined` (`12.6k` mat + `13.3k` seg0). `StrictEq`/`StrictNe` on captured values are trivial tag/value comparisons (`~10i`) and alone deliver **`-0.981%` (`[-0.646%..-1.308%]`) Dev10** and **`-0.115%` (`[-0.075%..-0.153%]`) portfolio** (`90.2%` of the Dev10 win); `Instanceof` on a captured RHS (`Moment`) must reuse `eval_instanceof_without_env`'s prototype-walk / `Symbol.hasInstance` guard and is materially more work (less certain to keep clean inside `try_binary_slow`), contributing the remaining `0.106%` Dev10 (`moment/dates -0.97%`).
- **#2 In-dispatch `RegOp::New`** (`1,209,436` non-native `mat.op.New` + non-native `seg0.op.New`): assumes **both** ordinary direct-leaf JS constructors (`492,343` `mat`: `cdjs`, `immutable`, `hash-map`, `moment`, `access-binary-trees`) **and** base class constructors with public fields (`717,093` `mat`: `raytrace-public-class-fields`). Covering ordinary direct-leaf JS constructors alone is simpler and already delivers **`-0.169%` (`[-0.108%..-0.225%]`) portfolio** and **`-0.302%` Ext45**; adding `class_base_fields` (field-initializer list execution without materializing) adds the remaining `0.088%` portfolio (`raytrace -7.32%`) and carries higher complexity.
- **#4 Out-of-line `GetProp` + `GetPropNamed`**: assumes all 5 sub-cases are handled inline (`Boolean[num/str]` `221k` `papaparse`, `Obj/Arr[str]` `142k` `immutable`, `Arr[hole]` `90k` `hash-map`, `Obj[int]` `80k` `lodash`, `Number`/`String` primitive `GetPropNamed` `153k` `immutable`/`papaparse`). Each sub-case is independent and can be landed selectively.
- **#6 Residual Dev10 bundle**: composite upper bound across 5 unrelated ops (`FunctionPrologueEnd` `169k`, `Add(str)` `156k`, `Unary` `123k`, `TypeofGlobal` `115k`, `CallGlobal("String")` `79k`), never priced as a single mechanism.
- **#7 `moment/dates` dynamic-append promotion**: assumes bounded promotion on `{}` captures all 10 `Duration` keys without widening polymorphic/map-churn shapes (`sentinel/string_key_map_churn`, `diff/compare`).

### Recommended Stage 19 Composition

Build Stage 19 in **two risk tiers** against `a5ff9891` under layout policy v7:
1. **Zero-`dispatch.rs` Core (Ranks 3 + 1 + 7 + 4 + 5)** — guaranteed byte-identical `run_frame_dispatch::<false>`, targeting every selection lane:
   - **S19.1 (Rank 3)**: Captured-local non-number `Binary` + `CompareJumpFalse` in `try_binary_slow` / `try_compare_jump_false_general` (prioritizing `StrictEq`/`StrictNe`, which alone deliver `-0.98%` Dev10, plus `Instanceof` if clean and primitive relational `<`/`>` in `eval_binary_without_env`; full upper bound `Dev10 -1.09% [-0.71%..-1.45%]`, `Ext45 -0.06%`).
   - **S19.2 (Rank 1)**: Eager/in-dispatch `k0x00` (`FAST_CALL_UNKNOWN`) resolution (`Broad -1.13% [-0.78%..-1.52%]`, `closure_allocation_call -24.7% [-17.7%..-31.8%]`, `lodash -0.34%`, `cdjs -0.21%`).
   - **S19.3 (Rank 7)**: Bounded shared-transition promotion for repeated dynamic appends on small/root shapes (`moment/dates -2.92% [-1.96%..-3.95%]`, `Dev10 -0.30%`).
   - **S19.4 (Rank 4)**: Out-of-line `GetProp` (Boolean primitive, Array hole, Object int/str) + `GetPropNamed` (Number/String primitive) fast paths (`Dev10 -0.47% [-0.29%..-0.62%]`, `hash-map -1.02%`).
   - **S19.5 (Rank 5)**: Remove always-empty `holes: BTreeSet` from dense `ArrayRef::with_storage` (`31i` exact, `broad/array_allocation -2.85%`, `Broad -0.12%`, removes the `broad` wall-ceiling noise site).
2. **Gated `dispatch.rs` Payer (Rank 2 — S19.6)**: In-dispatch `RegOp::New` behind one `#[inline(never)]` `FastCtx::try_fast_new` trampoline (`Ext45 -0.47%` full / `-0.30%` ordinary-JS-only, `Portfolio -0.26% [-0.17%..-0.34%]`), **gated on holding `run_frame_dispatch::<false>` spills/pinning clean on `x86_64` `objdump` and passing a 6-layout screen** (revert S19.6 independently if it perturbs dispatch IPC).

Combined upper-bound projected reach across all 86 cases (assuming full op coverage across S19.1–S19.6): **Dev10 `-1.99%` (`[-1.30%..-2.64%]`)**, **Ext45 `-0.59%` (`[-0.39%..-0.77%]`)**, **Broad25 `-1.25%` (`[-0.89%..-1.63%]`)**, **Portfolio `-0.90%` (`[-0.61%..-1.19%]`)**.

---

## 6. Traceable Command Provenance

Every table above is reproducible from `a5ff989174ffec22fda089fc079779404dcd8699` without touching the working tree:
1. **Clean `x86_64` ASM baseline (`cgu=1`)**: `git archive a5ff989174ffec22fda089fc079779404dcd8699 | tar -x -C /tmp/t077-s19-attr/src`, built with exact `tools/benchmark/build_cache.py` `RUST_RECIPE` and `CARGO_BUILD_TARGET=x86_64-apple-darwin`, inspected via `nm -n -C --defined-only` and `/opt/homebrew/opt/llvm/bin/llvm-objdump -d --demangle`.
2. **86-case counter sweeps**: Clean archive built on `aarch64-apple-darwin` with `--features agents,perf-counters` and `--features agents,alloc-counters` (`cgu=1`, `lto="fat"`), swept over `tools.benchmark.screen.resolve_cases(["broad", "sentinel", "external", "development"], ...)` verifying `_check_output` on all `86/86` cases.
3. **Throwaway probes**: `/tmp/t077-s19-attr/probe-src` copied from `/tmp/t077-s19-attr/src` (`git archive a5ff9891`), instrumented strictly with thread-local counters (`QJS_PROBE_STATS_BEGIN..END`) in `vm.rs`, `fast_frame.rs`, `named_property_cache.rs`, `misses.rs`, `array.rs`, `symbol.rs`, and `operations.rs`.
4. **Directional `aarch64` `sample` & `ri_instructions`**: Canonical `aarch64-apple-darwin` `cgu=1` build run through `sample <pid> 10 1 -file <out>` on Dev10 (idle wait frames excluded) and `tools.benchmark.counters.read_zombie` (`ri_instructions` only, non-timed) on all 86 cases.
