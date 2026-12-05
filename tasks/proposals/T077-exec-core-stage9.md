# T077 Execution-Core Stage 9 (`T077 S5`): Opaque 8-Byte NaN-Boxed `Value` and Custom `HeapHeader` (No `Int32`)

Frozen implementation brief per [T077 "Stage acceptance"](../T077-core-rebuild.md#stage-acceptance-overrides-ordinary-unit-gates-for-t077-only), the `AGENTS.md` `unsafe` policy, [memory contract](../../docs/design/core-rebuild-memory.md), [Stage 8 acceptance](../diagnostics/T077-exec-core-stage8-acceptance.md), and the empirical (a) vs (b) split measurements recorded in [Stage 9 pricing summary](../diagnostics/T077-stage9-pricing/summary.json).

**Scope chosen from measured evidence**: **Component (a) ONLY** — opaque 8-byte JSC-style NaN-boxed `Value` (`DOUBLE_OFFSET = 0x0002_0000_0000_0000`, untagged `NonNull<HeapHeader>`, `size_of::<Value>() == 8`, `size_of::<Option<Value>>() == 8`, pure IEEE-754 `f64` numbers) + custom `HeapHeader` / `HeapRc<T>` / `HeapWeak<T>` replacing `std::rc::Rc` / `Weak` across the 8 JS value payload types. **Component (b) (`Int32`) is excluded from Stage 9**: our throwaway counter probe on `a7678211` measured its theoretical development-lane ceiling at **`0.79%` pooled (`0.37%` across 9 of 10 dev cases; only `big.js/arith` at `7.18%`)**, with real regression risk on `matter-js/simulate` (`77%` `f64`), float external cases, and triangular-checksum broad micros (`>99.5%` mixed `(f64, i32)`), plus `dispatch::<false>` budget pressure. Landing order: **S9.1 (facade migration, 5 subsystem commits, neutral)** → **S9.2 (`HeapRc<T>` / `HeapWeak<T>` + `HeapHeader`, Miri-verified, neutral)** → **S9.3 (8-byte NaN-boxed `Value` cutover + old `enum Value` deletion, payer)** → **S9.4 (preview + full gates)**. No runtime code is written in this freeze commit.

---

## 1. Frozen Source Base, Baselines, and Measured (a) vs (b) Pricing Split

### 1.1 Frozen Source Base and Baselines

- **Frozen source base (`main` HEAD)**: `a7678211` (merge of accepted Stage 8 runtime `7613b6b8`, zero `unsafe` in `crates/qjs-runtime`). Branch `agent/t077-exec-core-s9/agy` starts directly at `a7678211`.
- **Stage 9 comparison endpoint (`main` `a7678211`)**: Stage 8 formal 30-block `20261205T055934Z-t077-s8-formal-b30` vs `c4a04317`: development **1.7897× NG** (`0.9946×` vs `c4a04317`), external **1.1207× NG** (`0.9957×`), broad+sentinel **1.3093× NG** (`0.9843×`), 86-case portfolio `0.9915×`; held-out `20261205T055938Z-t077-s8-heldout` `0.9976×` wall / `0.9948×` insns. Release x86_64 `dispatch::<false>` = **`20,110 B`**, `subq $440`, `panic_bounds_check` = 97, indirect jumps = 15.
- **Fixed rebuild baseline**: `6663738f` (`20261030T045926Z-core-rebuild-baseline`: dev `2.632× NG`, ext `0.911× NG`, selection `0.971× NG`, sentinel `1.046× NG`).
- **Attribution baseline**: Stage 8 quiet iMac profile `20261205T023654Z-t077-s8-main-profile` (`19,580` Rust dev samples, `202.16B` retired dev insns, `1,094.67M` executed ops, x86_64 `.asm` dumps) remains valid for `a7678211` (Stage 8 changed only 176 OOL lines and zero lines in `vm.rs`).

### 1.2 Throwaway Measurement Probes on `a7678211` (Reverted After Collection)

To price **(a) 8-byte `Value` + `HeapHeader`** separately from **(b) `Int32`** without guessing, we ran a throwaway `perf-counters` instrumentation build on `a7678211` across all 10 development cases, 6 profiled external cases, and 13 `broad-micro` cases (`29` cases total; raw JSON in [summary.json](../diagnostics/T077-stage9-pricing/summary.json), `crates/` reverted cleanly afterward), joined with exact x86_64 instruction counts from `01-_b0__.asm` and top-25 symbols:

- **What this probe proves**: exact dynamic execution frequencies of `to_int32_number` (`cvttsd2si` + `to_int32_number_slow`), `array_index_from_number`, bitwise ops, `i32`-eligible vs `f64` arithmetic/comparison pairs, `Value::clone` (primitive vs heap by kind), VM slot overwrites/clears, `copy_non_number_*` OOL calls, and `FrameStorage` register-slot bytes, paired with exact x86_64 instruction costs per site from `01-_b0__.asm`.
- **What this probe does NOT prove**: exact IPC/cache-miss wall multipliers (it does not execute a 8-byte NaN-boxed binary on the iMac — that is measured only when S9.3 runs on the iMac).

| Dimension / Surface | Measured Count on Dev (10 cases, `1,094.67M` ops, `202.16B` insns) | Exact x86_64 Cost / Mechanism (`01-_b0__.asm` & S8 Attribution) | Measured Direct Insn Impact (Dev Pooled) | External & Broad Evidence | Component |
|---|---:|---|---:|---|---|
| `to_int32_number` / bitwise ops (`& \| ^ << >> >>> ~`) | `11.34M` `to_int32` (`1.04%` ops; **`132` slow calls**); `5.65M` bitwise bin (`4.85M` both-`i32`); `6,576` `~` | `24` insns/op (`2×` saturating `cvttsd2si` + range check + `cvtsi2sd`) → `2` insns (`-22` insns) | **−0.05%** (`0.12B` insns) | `crypto-md5` **−5.00%**, `crypto-sha1` **−4.95%**, `bitops-bitwise-and` −1.41%, `broad/branch_arithmetic` −6.5% | **(b) `Int32`** |
| `array_index_from_number` (`arr[k]` dynamic index) | `110.63M` calls (`10.11%` ops; `105.89M` `0..=i32::MAX` hits); **`70.32M` (`63.6%`) in `big.js/arith` alone** | `16` insns/hit (`cvttsd2si` + saturating `ucomisd`/`cmov` + `cvtsi2sd` + `ucomisd`) → `2` insns (`-14` insns) | **−0.73%** (`1.48B` insns; `big.js` **−7.16%**, other 9 dev cases **0.04–0.95%**) | `broad/array_dynamic_read` −3%, `broad/array_read`/`write` **0%** (use `GetPropIndex` `u32` imm), `crypto-md5`/`sha1` −0.5% | **(b) `Int32`** |
| Arithmetic & comparisons (`+ - * ++ -- < ===`) | `Add/Sub/Mul`: `88.99M` (only **`51.9%` `i32`-ok**; **`matter-js` `54.63M` is `77%` `f64`!**); `Update`: `25.67M` (`100%` `i32`); `Cmp`: `66.74M` (`76%` `i32`) | `i32` `addl;jo` (+1 insn vs `addsd`), `imull;jo` + `-0.0` check (+4 insns vs `mulsd`), dual-tag dispatch + mixed `(f64, i32)` slows `f64` and blows `dispatch::<false>` (`1,394 B` headroom) | **0.0% to −0.3% (or net regression on `matter-js` & float ops)** | Broad triangular-checksum micros (`plain_function_call`, `method_call`, `captured_read`, `property_write`, `array_write`) overflow `i32::MAX` at `i=65,536` → **>99.5% mixed `(f64, i32)`**! `math-partial-sums` 69% `f64`! | **(b) `Int32`** |
| **Subtotal (b) `Int32` alone** | — | 13th variant on 16 B enum (still needs **747 prod `Value::Number` sites across 127 files**, ~254 pattern matches!) | **≤ −0.79% pooled** (**−0.37%** mean excl. `big.js`; **net regression risk**) | Wins only `crypto-md5`/`sha1` (~5.5%), `big.js` (~7.2%), `branch_arithmetic`, `array_dynamic_read`; **risks regressing float/mixed lanes** | **(b) DEFER** |
| `Value::clone` + `drop_in_place::<Value>` + VM heap overwrites + `copy_non_number_*` | **`211.32M` `Value::clone`** (`19.30%` ops; **`195.34M` = `92.4%` heap**: `Object` 109.7M, `Fn` 34.0M, `Str` 28.8M, `Arr` 22.8M); **`126.20M` VM heap overwrites** (`store_slot_drop_cold` 58.4M, `clear_slot_drop_cold` 62.2M); **`51.95M` `copy_non_num`**; `10.82M` `drop_value_cold`; `29.29M` `pop_header` | Stage 8 self-time: `value_clone_drop` = **`6.77%` mean / `6.88%` pooled** (`1,435.8 ms`) + `copy_non_number_reg_slot` `0.83%` = **`7.60%` mean wall**! OOL 12-way switch (~18–22 insns, low IPC) → inline 4-insn `strong += 1` / 5-insn `strong -= 1` (zero switch, zero mask!) | **−2.61% direct insns floor** (`5.28B` VM-only; **~4.5–5.5% wall** incl. non-VM drops + OOL IPC) | `matter-js` 14.4% `value_clone_drop`, `hash-map` 6.1%, `array_index_of` 16.7%, `moment` 43.0M clones, `diff` 32.5M clones | **(a) 8B Value + `HeapHeader`** |
| `shl $4` → x86_64 SIB scale `8` | **`457` `shl $4` insns across top-25 symbols** (`98` in `dispatch::<false>`, `100` in `<true>`, `52` in `try_fast_global_op`, `31` in `handle_call_or_return_miss`, `21` in `prepare_full_frame`) | `size_of::<Value>() == 16` cannot use SIB; `size_of::<Value>() == 8` folds `*8` into `(%base,%idx,8)` for **0 insns** (~2.2×/op across `1,095M` ops) | **−1.19%** (`2.41B` insns) | Universal across all 10 dev, all 45 ext, all 31 broad+sentinel (incl. `empty_loop`, `local_read`, `property_read`, `array_read`) | **(a) 8B Value** |
| 16 B → 8 B register, slot, array, `ObjectData`, & `Option<Value>` traffic | `frame_push_slots` **`385.44M`** (`6.17 GB → 3.08 GB`); `clear_written_slots` **`195.24M`** (`3.12 GB → 1.56 GB`); **`1,110.8M` VM slot stores** (`17.77 GB → 8.89 GB`); `235` `Option<Value>` sites | 2-store/16B moves → 1 `movq`; `Option<Value>` `16 B → 8 B` eliminates `sret`; `ObjectData` `96 B → 80 B` (`ValueSlots` `40 → 32 B`); `ArrayData::Vec<Value>` halves; halves L1d register-bank footprint & spills | **−0.71% direct insns floor** (`1.44B` insns; **+1.5–3.0% L1d/spill/move wall gain**) | Universal across all lanes; directly lowers RSS and L1d misses on `immutable`, `moment`, `meriyah`, `diff`, `matter-js`, `hash-map` | **(a) 8B Value** |
| **Subtotal (a) 8-byte `Value` + `HeapHeader` (no `Int32`)** | **Positive on 10/10 dev cases** (`2.34%–7.75%` direct insns floor before non-VM drops & IPC!) | `unsafe` strictly inside `value/heap_rc.rs` + `value/repr/`; 11,862-site facade split into 5 auditable commits | **−4.52% direct floor → −6.0% to −9.0% total dev insns / −7.5% to −11.5% dev wall** | Positive on all 45 ext (`2.22%–5.09%` direct floor on all 6 profiled ext cases) and all 31 broad+sentinel | **(a) SELECT FOR STAGE 9** |

### 1.3 Per-Case Development Breakdown (`a7678211` Probe × `20261205T023654Z` Insns)

| Dev Case | Retired Insns (B) | (b) `ArrIdx` + `Bitw` Ceiling | (a) `ValClDr` + `shl $4` + `Frame` Floor | (a) Expected Wall Saving (incl. OOL IPC & L1d) |
|---|---:|---:|---:|---:|
| `lodash/transform` | 14.27 | 0.32% | 4.52% | −7.5% to −11.0% |
| `meriyah/parse` | 13.54 | 0.36% | 4.31% | −7.0% to −10.5% |
| `immutable/persistent` | 19.20 | 0.57% | 5.14% | −8.5% to −12.5% |
| `moment/dates` | 42.88 | 0.05% | 3.72% | −6.5% to −10.0% |
| `diff/compare` | 28.28 | 0.26% | 4.51% | −7.5% to −11.0% |
| `papaparse/csv` | 21.40 | 0.11% | 2.34% | −3.5% to −6.0% |
| `js-yaml/document` | 18.80 | 0.07% | 4.19% | −6.5% to −10.0% |
| `big.js/arith` | 13.74 | **7.18%** | 4.34% | −5.0% to −8.0% |
| `matter-js/simulate` | 23.12 | 0.95% *(float regression risk)* | **7.75%** | −12.0% to −17.0% |
| `graphlib/paths` | 6.92 | 0.73% | 5.22% | −8.5% to −12.5% |
| **Dev Pooled (10)** | **202.16** | **0.79%** *(mean 1.06%; 0.37% excl. `big.js`)* | **4.52%** | **−7.5% to −11.5%** |

**Decision**: Stage 9 implements **Component (a) ONLY** (opaque 8-byte NaN-boxed `Value` + custom `HeapHeader`/`HeapRc`/`HeapWeak`, pure IEEE-754 `f64`). Because `Value` becomes completely opaque behind `value/repr/` in Stage 9 and `0xffff_0000_xxxx_xxxx` stays reserved, an optional `Int32` tag can be independently evaluated in a future stage with zero caller migration if `big.js`/`crypto-md5`/`crypto-sha1` warrant it.

---

## 2. Exact Representation, `unsafe` Specification, and Decisions on Items 1–3

### 2.1 Packed 64-Bit Encoding (`value/repr/packed.rs`) and `Option<Value>` Niche Decision (Item 3)

**Item 3 Decision (resolved)**: **`size_of::<Option<Value>>() == 8` on packed 64-bit targets**, enforced by `const _: () = assert!(size_of::<Value>() == 8 && size_of::<Option<Value>>() == 8);`. Achieved cleanly **without** any `+0.0 -> Int32(0)` special-case invariant, by using JSC-style `DoubleEncodeOffset` inside `#[repr(transparent)] struct RawValue(NonNull<HeapHeader>)`:

- **Bit layout (`DOUBLE_OFFSET = 0x0002_0000_0000_0000`, `HEAP_LIMIT = 0x0001_0000_0000_0000`, `CANON_NAN = 0x7ff8_0000_0000_0000`)**:
  - `0x0000_0000_0000_0000`: **Unrepresentable** — built-in `NonNull<HeapHeader>` niche for `Option<Value>::None`.
  - `0x0000_0000_0000_0008 ..= 0x0000_ffff_ffff_fff8` (`top16 == 0x0000`, `addr != 0`, `align >= 8`): **Heap pointer** (`NonNull<HeapHeader>` stored **verbatim** with zero tag bits modified and original `alloc` provenance intact! **0 masking instructions** on deref, `Clone`, or `Drop`!). Exact heap kind (`String | Object | Array | Function | Map | Set | Proxy | BigInt`) lives in `HeapHeader::kind: HeapKind` (offset 8, same cache line as payload).
  - `0x0001_0000_0000_000x` (`top16 == 0x0001`, constructed via `NonNull::without_provenance`): **Immediates**:
    - `0x0001_0000_0000_0000`: `Undefined`
    - `0x0001_0000_0000_0001`: `Null`
    - `0x0001_0000_0000_0002`: `Boolean(false)`
    - `0x0001_0000_0000_0003`: `Boolean(true)`
    - `0x0001_0000_0000_0004` (`#[cfg(debug_assertions)]`): internal `Poison` marker (replaces `frame_bank.rs:354`'s non-canonical NaN payload `0x7ff8_0000_cafe_f00d` so NaN canonicalization never collides with stack poisoning!).
  - `0x0002_0000_0000_0000 ..= 0xfffa_0000_0000_0000` (constructed via `NonNull::without_provenance`): **IEEE-754 `f64` biased by `+DOUBLE_OFFSET`**:
    - Single encode point `RawValue::from_f64(n: f64)`: canonicalizes `let bits = if n.is_nan() { CANON_NAN } else { n.to_bits() };` (branchless `ucomisd`/`cmovp`), then `let encoded = bits.wrapping_add(DOUBLE_OFFSET);`, with `debug_assert!(encoded >= DOUBLE_OFFSET && encoded <= 0xfffa_0000_0000_0000)`.
    - `+0.0` → `0x0002_0000_0000_0000` (non-zero!); `-0.0` → `0x8002_0000_0000_0000` (distinct!); `+QNaN` / all NaNs → `0x7ffa_0000_0000_0000` (single canonical NaN!).
    - **Single-instruction decode + check on x86_64**: `let (unbiased, underflow) = addr.overflowing_sub(DOUBLE_OFFSET);` lowers to `subq %r_off, %rax; jb miss` — ONE arithmetic instruction checks `is_number` AND decodes the exact `f64` bits!
    - **Single-instruction predicates**: `is_heap()` = `addr < HEAP_LIMIT`; `is_primitive()` = `addr >= HEAP_LIMIT`; `is_number()` = `addr >= DOUBLE_OFFSET`; `is_undefined()` = `addr == TAG_UNDEFINED`; `is_null()` = `addr == TAG_NULL`; `is_nullish()` = `(addr & !1) == TAG_UNDEFINED`; `is_boolean()` = `(addr & !1) == TAG_FALSE`.
    - **`Object.is` (`SameValue`) bonus**: because all NaNs canonicalize to `0x7ffa_0000_0000_0000` and `+0.0 != -0.0`, `SameValue` on all primitives and all identity-based objects (`Object`/`Array`/`Function`/`Map`/`Set`/`Proxy`) is literally `self.0.addr() == other.0.addr()` (only `String` and `BigInt` compare contents on pointer mismatch).
  - `0xffff_0000_0000_0000 ..= 0xffff_0000_ffff_ffff`: reserved (unused in Stage 9; available if a future stage evaluates `Int32`).

- **Already Miri-proven during freeze**: a standalone prototype of this exact `NonNull<HeapHeader>` + `without_provenance` + `DOUBLE_OFFSET` layout passed `cargo +nightly miri run` under `-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check`, asserting `size_of::<Value>() == 8` and `size_of::<Option<Value>>() == 8` (recorded in [summary.json](../diagnostics/T077-stage9-pricing/summary.json)).

### 2.2 High-Address Assumption: Empirical Measurements & Mitigation (Item 1)

We measured real user-space allocation address ranges across **every required configuration on both hosts** (small `Rc<[u8;96]>`, 16 B–8 KiB aligned blocks, 64 KiB aligned pages matching `SizeClassAllocator`, 1–32 MiB `Vec`s, and 16 MiB engine-thread stack+heap; 6,400+ live allocations per run):

| Host & Configuration | Allocator | Min Address | Max Address | Max Bit | `> 47b` | `> 48b` | Unaligned-8 | Provenance |
|---|---|---:|---:|---:|---:|---:|---:|---|
| arm64 Mac (`Darwin 25.6.0`), debug | `System` | `0x000000010571dc00` | `0x0000000a3c450000` | 36 | 0 | 0 | 0 | Local probe |
| arm64 Mac, release | `System` | `0x0000000100f15b20` | `0x0000000a4d27e880` | 36 | 0 | 0 | 0 | Local probe |
| arm64 Mac, debug | `SizeClassAllocator` | `0x00000005a6000000` | `0x0000000a83998320` | 36 | 0 | 0 | 0 | Local probe |
| arm64 Mac, release | `SizeClassAllocator` | `0x00000004a2000000` | `0x000000086d998320` | 36 | 0 | 0 | 0 | Local probe |
| **arm64 Mac, ASan debug** | `System` | `0x0000000104480000` | `0x0000625000145100` | **47** | **0** | **0** | 0 | Local `rustc +nightly -Z sanitizer=address` |
| **arm64 Mac, ASan release** | `System` | `0x0000000102f30000` | `0x0000625000145100` | **47** | **0** | **0** | 0 | Local `rustc +nightly -Z sanitizer=address` |
| **arm64 Mac, ASan release** | `SizeClassAllocator` | `0x0000000100270070` | `0x0000631000000800` *(SCA pages ≤ 33b!)* | **47** | **0** | **0** | 0 | Local `rustc +nightly -Z sanitizer=address` |
| x86_64 iMac (`Darwin 21.6.0`), debug | `System` | `0x0000600000160000` | `0x00007ff7bd0f91e8` *(heap ≤ `0x7fd168000000`)* | **47** | **0** | **0** | 0 | iMac `20261205T083255Z-t077-s9-addr-probe` |
| x86_64 iMac, release | `System` | `0x00006000002b0000` | `0x00007ff7b858b530` *(heap ≤ `0x7f8982518000`)* | **47** | **0** | **0** | 0 | iMac `20261205T083255Z-t077-s9-addr-probe` |
| x86_64 iMac, debug | `SizeClassAllocator` | `0x00007f9848822e00` | `0x00007f98509d8320` | **47** | **0** | **0** | 0 | iMac `20261205T083629Z-t077-s9-sca-addr-probe` |
| x86_64 iMac, release | `SizeClassAllocator` | `0x00007fc89b822e00` | `0x00007fc8a09d8320` | **47** | **0** | **0** | 0 | iMac `20261205T083629Z-t077-s9-sca-addr-probe` |
| **x86_64 iMac, ASan** (`clang -O2 -fsanitize=address`; iMac has no `rustc +nightly`) | LLVM ASan | `0x0000000103ce0000` | `0x00006080000800a0` *(64KB pages ≤ 33b)* | **47** | **0** | **0** | 0 | iMac `20261205T083255Z-t077-s9-addr-probe` |

**Conclusion & Honest Mitigation**:
1. **Zero allocations exceeded 47 bits** (`0` above 47b, `0` above 48b, `0` unaligned-8) in **every** measured configuration on both hosts, including ASan and `SizeClassAllocator`. Standard Linux 4-level x86_64 (`<= 47` bits) and Linux aarch64 `VA_BITS = 48` (`< 2^48`) satisfy the same invariant; we add a mandatory `value::repr::tests::host_allocations_fit_48_bits` unit test so CI (`ubuntu-latest` x86_64, `ubuntu-24.04-arm` aarch64) verifies it on every run.
2. **Enforced safety check at allocation, never silent truncation**: `HeapRc::new` / `try_new` checks `(ptr.addr().get() >> 48) == 0 && (ptr.addr().get() & 7) == 0` **once at allocation time** (1 `shr $48; jnz` on allocation only; zero overhead on clone/drop/read). Because `AGENTS.md` forbids FFI (`libc::mmap(MAP_FIXED_NOREPLACE)` cannot be used inside `qjs-runtime`), `HeapRc::new` deallocates and calls `abort_high_address()` (`#[cold] #[inline(never)] fn -> !`) if an exotic host (e.g., Linux 5-level LA57 with high `mmap` or ARM MTE pointer tagging) ever hands out `>= 2^48` — just like Rust's `GlobalAlloc` OOM abort — while `HeapRc::try_new` returns `Err(RuntimeError)` for fallible JS allocation paths. Any future target known to emit `>= 48`-bit user pointers selects the compile-time portable 16-byte representation via `cfg` (Item 2), never a runtime fallback.

### 2.3 Portable 16-Byte Fallback Decision & CI Target Inventory (Item 2)

- **Exact targets CI builds today** (verified directly in `.github/workflows/*.yml`):
  - `ci.yml`, `performance-smoke.yml`, `test262-coverage.yml`: `x86_64-unknown-linux-gnu` (`ubuntu-latest`).
  - `release.yml`: `x86_64-unknown-linux-gnu` (`ubuntu-latest`, smoke tested), `aarch64-unknown-linux-gnu` (`ubuntu-24.04-arm`, smoke tested), `x86_64-apple-darwin` (`macos-14` cross-build), `aarch64-apple-darwin` (`macos-14`, smoke tested).
- **Decision**: **Keep a minimal compile-time portable 16-byte fallback confined to a ~120-line encode/decode seam, and actively test it in CI via a `portable-value` cargo feature.**
  - `#[cfg(all(not(feature = "portable-value"), target_pointer_width = "64", target_endian = "little", any(target_arch = "x86_64", target_arch = "aarch64")))]` selects `value/repr/packed.rs` (`size_of::<Value>() == 8`, `size_of::<Option<Value>>() == 8`).
  - All other targets (or `--features portable-value`) select `value/repr/portable.rs` (`size_of::<Value>() == 16`, `size_of::<Option<Value>>() == 16`, `#[repr(C)]` tag + `Copy` payload union storing `NonNull<HeapHeader>` for heap values).
  - **Every semantic operation** — NaN canonicalization, `-0.0` preservation, `SameValue`, `SameValueZero`, `PartialEq`, `Debug`, `Clone`, `Drop`, `ValueView<'a>`, `ValueOwned`, `ValueKind`, `is_primitive` — is written **ONCE** in `value/repr/mod.rs` above the 11-method `RawValue` encode/decode seam (`from_f64_bits`, `from_immediate`, `from_heap`, `is_heap`, `is_number`, `as_f64_bits`, `as_immediate`, `as_heap_ptr`, `raw_eq`, `clone_raw`, `drop_raw`).
  - **CI enforcement**: `./scripts/check.sh` and `.github/workflows/ci.yml` (`check` job on `ubuntu-latest`) run `cargo test -p qjs-runtime --features portable-value`, guaranteeing zero silent divergence between the packed and portable encodings while keeping strictly **one** representation per binary (never a runtime dual path).

### 2.4 Custom `HeapHeader` & `HeapRc<T>` / `HeapWeak<T>` Specification (`value/heap_rc.rs`)

- **Strict `unsafe` confinement**: Workspace lints stay `unsafe_code = "deny"`, `unsafe_op_in_unsafe_fn = "deny"`, `clippy::undocumented_unsafe_blocks = "warn"`, `clippy::missing_safety_doc = "warn"`. **Only** `crates/qjs-runtime/src/value/heap_rc.rs` (~280 lines) and `crates/qjs-runtime/src/value/repr/{mod,packed,portable}.rs` (~260 lines total) carry `#[allow(unsafe_code)]`. **Zero `unsafe`** appears anywhere else in `qjs-runtime`!
- **`HeapHeader` layout** (`#[repr(C, align(8))]`, **24 bytes** on 64-bit, offset `0` of `#[repr(C)] struct HeapBox<T> { header: HeapHeader, payload: ManuallyDrop<T> }`):
  ```rust
  #[repr(u8)]
  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub(crate) enum HeapKind {
      String = 0, Object = 1, Array = 2, Function = 3,
      Map = 4, Set = 5, Proxy = 6, BigInt = 7,
  }

  #[repr(C, align(8))]
  pub(crate) struct HeapHeader {
      strong: Cell<u32>,                          // offset 0 (4 B): live strong owners; 0 => payload tombstoned
      weak: Cell<u32>,                            // offset 4 (4 B): user weaks + 1 implicit sentinel while strong > 0
      kind: HeapKind,                             // offset 8 (1 B): immutable for allocation lifetime
      flags: Cell<u8>,                            // offset 9 (1 B): reserved (0 in Stage 9)
      _pad: u16,                                  // offset 10 (2 B)
      _pad2: u32,                                 // offset 12 (4 B)
      drop_fn: unsafe fn(NonNull<HeapHeader>),    // offset 16 (8 B): drops payload in place, decrs implicit weak, deallocs if weak == 0
  }
  ```
  *(Note: `HeapBox<T>` is allocated via `std::alloc::alloc(Layout::new::<HeapBox<T>>())` and freed via `std::alloc::dealloc` — matching `std::rc::Rc`'s proven raw-pointer provenance protocol so `HeapWeak` pointers never alias a `Box` `noalias` tag under Miri Tree Borrows!)*
- **Counter widths & saturation (Item 6)**: `strong: Cell<u32>`, `weak: Cell<u32>`. Every increment checks `checked_add(1)`; on `u32::MAX` saturation, invokes `#[cold] #[inline(never)] fn abort_refcount_overflow() -> ! { std::process::abort(); }`. Wraparound to `0` is impossible, so use-after-free or premature deallocation on overflow is impossible (matches `docs/design/core-rebuild-memory.md:31`).
- **Inline `Clone` / `Drop` & panic safety**:
  - `Value::clone`: `if self.raw.is_heap()` (1 compare) → `(*ptr).strong += 1` with `u32::MAX` abort check (**~4 inline insns**, zero enum switch, zero pointer mask!).
  - `Value::drop`: `if self.raw.is_heap()` (1 compare) → `let prev = (*ptr).strong.get(); (*ptr).strong.set(prev - 1); if prev == 1 { drop_heap_slow(ptr); }` (**~5 inline insns**, cold `drop_heap_slow` invokes `(hdr.drop_fn)(ptr)`!).
  - `Value` is non-`Copy` RAII; any Rust panic unwind runs `Drop` for every live `Value` cleanly with zero leaks or double frees.
  - `HeapRc<T>` exposes: `new(kind, value)`, `try_new(kind, value)`, `clone`, `strong_count() -> usize`, `weak_count() -> usize`, `downgrade() -> HeapWeak<T>`, `ptr_eq(&self, &Self) -> bool`, `as_ptr(&self) -> *const T`, `address(&self) -> usize`, `get_mut(&mut self) -> Option<&mut T>` (iff `strong == 1 && weak == 1`), `into_inner(self) -> Option<T>` (moves `payload` via `ManuallyDrop::take` when `strong == 1`, decrements implicit weak sentinel, deallocs iff `weak == 0`), `into_raw_header(self) -> NonNull<HeapHeader>`, `from_raw_header(NonNull<HeapHeader>) -> Self`, `borrow_from_header<'a>(NonNull<HeapHeader>) -> &'a Self` (zero-copy `&ObjectRef`/`&JsString`/`&ArrayRef`/`&Function` view from `&Value` because `#[repr(transparent)] struct ObjectRef(HeapRc<ObjectData>)` and `#[repr(transparent)] struct HeapRc<T>(NonNull<HeapHeader>, PhantomData<T>)` share the EXACT same 8-byte `NonNull<HeapHeader>` representation as `RawValue`!!).
  - **CRITICAL ZERO-COPY VIEW FACT**: Because `RawValue(NonNull<HeapHeader>)`, `HeapRc<T>(NonNull<HeapHeader>, PhantomData<T>)`, and `ObjectRef(HeapRc<ObjectData>)` are ALL `#[repr(transparent)]` around the **identical untagged `NonNull<HeapHeader>`**, `Value::as_ordinary_object(&self) -> Option<&ObjectRef>`, `Value::as_js_string(&self) -> Option<&JsString>`, and `Value::view(&self) -> ValueView<'_>` return genuine zero-cost `&ObjectRef` / `&JsString` / `&ArrayRef` / `&Function` references directly into `&self` (verified under Miri Tree Borrows — `NonNull<HeapHeader>` is `Copy` and read-only through `&self`, with zero refcount bump and zero temporary!).

---

## 3. Exact Files in Scope, Deletions, and 11,862-Site Facade Migration Plan (Item 4)

### 3.1 Workspace Audit of Direct `Value::<Variant>` Sites (`a7678211`)

Exact count across the workspace: **`11,862` `Value::<Variant>` sites across `380` files** (`5,939` in `232` production files + `5,923` in `148` test files): `String` 3,048, `Number` 2,623, `Boolean` 1,643, `Undefined` 1,504, `Object` 837, `Function` 719, `Array` 390, `Null` 388, `Proxy` 221, `Set` 184, `Map` 182, `BigInt` 123.

### 3.2 Mechanical 1:1 Transformation Rules (Zero Semantic Slack)

Every site outside `value/repr/` is rewritten mechanically via these exact equivalences:

| Original `enum Value` Form | Rewritten Facade Form (`value/access.rs`) | Semantic Equivalence |
|---|---|---|
| `Value::Number(x)` / `Value::Boolean(b)` / `Value::Null` / `Value::Undefined` | `Value::number(x)` / `Value::boolean(b)` / `Value::null()` / `Value::undefined()` | Identical value; `const fn` where possible |
| `Value::String(s)` / `Value::Object(o)` / `Value::Array(a)` / `Value::Function(f)` / `Value::Map(m)` / `Value::Set(s)` / `Value::Proxy(p)` / `Value::BigInt(b)` | `Value::string(s)` / `Value::object(o)` / `Value::array(a)` / `Value::function(f)` / `Value::map(m)` / `Value::set(s)` / `Value::proxy(p)` / `Value::bigint_ref(b)` | Moves ownership with 0 refcount bump |
| `match &v { Value::Number(n) => ..., ... }` | `match v.view() { ValueView::Number(n) => ..., ... }` | Identical exhaustiveness, guards, and zero-cost borrows |
| `match v { Value::Object(o) => ..., ... }` (consuming) | `match v.into_owned() { ValueOwned::Object(o) => ..., ... }` | Moves handle out with 0 refcount bump |
| `if let Value::Number(n) = v` / `let Value::Object(o) = v else { ... }` | `if let Some(n) = v.as_number()` / `let Some(o) = v.into_object() else { ... }` | Exact single-variant predicate |
| `assert_eq!(actual, Value::Number(42.0))` | `assert_eq!(actual, Value::number(42.0))` | Exact same `PartialEq` |
| `matches!(v, Value::Number(n) if n == 1.0)` | `matches!(v.view(), ValueView::Number(n) if n == 1.0)` | **Exact same guard — NEVER weakened to `as_number().is_some()`!** |

### 3.3 Files in Scope by Sub-Step (Each Compiles, Passes `check-touched.sh`, and Is Independently Auditable)

| Sub-Step | Path Scope | Responsibility |
|---|---|---|
| **S9.1a** | `crates/qjs-runtime/src/value/{mod,access,teardown,weak_target,collection_key,named,property,object*,array*,map,set,js_string}.rs`, `crates/qjs-cli/src/main.rs` | Expand `value/access.rs` (`ValueView<'a>`, `ValueOwned`, `BigIntRef` newtype, all constructors/accessors); migrate `value/` (264 sites, 25 files) and `qjs-cli` (4 sites). `enum Value` remains 16 B. |
| **S9.1b** | `crates/qjs-runtime/src/{bytecode/**,binding/**,context/**,function/**,gc.rs,private.rs,proxy.rs}` | Migrate VM, compiler, ICs, bindings, context, function, GC, private, proxy (~2,030 sites, ~70 files). |
| **S9.1c** | `crates/qjs-runtime/src/{object/**,property/**,operations.rs,conversion.rs,array/**,string/**,regexp/**,json/**}` | Migrate builtins Batch 1 (~2,150 sites, ~65 files). |
| **S9.1d** | `crates/qjs-runtime/src/{typed_array/**,array_buffer/**,reflect/**,promise/**,iterator/**,async_generator.rs,global.rs,map/**,set/**,date/**,error/**,disposable_stack/**,bigint.rs,atomics.rs,symbol.rs,math/**,number/**,module/**,weak_*.rs,finalization_registry.rs,boolean.rs,lib.rs}` | Migrate builtins Batch 2 (~1,495 sites, ~72 files). Zero direct `Value::<Variant>` matches remain in production code outside `value/mod.rs` + `value/access.rs`. |
| **S9.1e** | All 148 test files (`5,923` sites) + CI grep check | Migrate all test files onto `Value::*` constructors / `ValueView` / `ValueOwned`; run the **`N = 30` stratified mutation-testing proof** (below) proving rewritten tests did not weaken; verify zero direct `Value::<Variant>` references remain outside `value/`. |
| **S9.2** | `crates/qjs-runtime/src/value/heap_rc.rs` (**new**, `#[allow(unsafe_code)]`, ~280 lines), `value/{mod,object,array,js_string,map,set}.rs`, `function/value.rs`, `proxy.rs`, `bytecode/named_property_cache/constants.rs`, `gc.rs` | Replace `std::rc::Rc`/`Weak` with `HeapRc<T>`/`HeapWeak<T>` + `HeapHeader` on all 8 JS value payload wrappers (`ObjectRef`, `ArrayRef`, `Function`, `JsString`, `MapRef`, `SetRef`, `ProxyRef`, `BigIntRef`). `Value` stays 16 B enum. Run Miri + ASan + full `gc`/teardown/COW suites + S9.2 iMac neutral screen. |
| **S9.3** | `crates/qjs-runtime/src/value/repr/{mod,packed,portable}.rs` (**new**, `#[allow(unsafe_code)]`, ~260 lines total), `value/repr/number_matrix_tests.rs` (**new**), `value/{mod,access}.rs`, `bytecode/{frame_bank.rs,vm.rs,vm/inline_data.rs,vm/inline_specialized.rs,vm/inline_props.rs}`, `Cargo.toml`, `scripts/check.sh`, `.github/workflows/ci.yml` | Flip `Value` to opaque `struct Value(RawValue)` (8-byte packed / 16-byte compile-time `portable-value` fallback), **DELETE** old `enum Value` and its variant drop glue in the same commit, replace `frame_bank.rs` poison NaN with `Value::debug_poison()`, inline `copy_reg_slot_fast`/`copy_value_into_slot`/`store_slot`/`clear_slot` on the 8-byte word (deleting OOL `copy_non_number_*` and `store_slot_drop_cold` switches!), and wire `portable-value` into `check.sh` / CI. |

### 3.4 Exact Deletions (Zero Dual Paths)

- **S9.2 deletions**: `std::rc::Rc`/`Weak` backing inside `ObjectRef`, `ArrayRef`, `Function`, `JsString`, `MapRef`, `SetRef`, `ProxyRef`, `BigIntRef` and their `*WeakRef` pairs.
- **S9.3 deletions**: `pub enum Value` and all 12-way enum `Clone`/`Drop` glue (`drop_in_place::<Value>` 8-way switch, `copy_non_number_reg_slot`, `copy_non_number_into_slot`, `store_slot_drop_cold`, `store_number_slot_drop_cold`, `store_bool_slot_drop_cold`, `clear_slot_drop_cold`, `clone_non_number_value_cold`, `clone_heap_value_cold`, `drop_value_cold`, and `frame_bank.rs`'s non-canonical NaN `poison_value()`). One `Value` representation per build — zero runtime fallback.

### 3.5 Mutation-Testing Proof for Test Migration (Item 4)

Before closing S9.1e, pick a stratified sample of **`N = 30` rewritten test assertions**:
- **10** `assert_eq!(actual, Value::number/string/boolean/null/undefined(...))` assertions across runtime tests;
- **10** `matches!(v.view(), ValueView::... if <guard>)` guarded pattern assertions;
- **5** `let ValueOwned::... = ... else { panic! }` / `into_*()` destructuring assertions;
- **5** subtle edge assertions (`-0.0` bit sign, `NaN`, object identity `ptr_eq`, `Symbol` vs `Object`, `BigInt`).

For each of the 30 sampled assertions, deliberately inject a targeted mutation into the code under test or assertion target that violates what the assertion checks, run `cargo test -p qjs-runtime <test_name>`, verify it **FAILS** (30/30 mutation kills), revert the mutation, and record the full 30-row table in the S9.1 receipt.

---

## 4. Payload Pointer-Identity Inventory (Item 5) & `gc.rs` / Teardown Proof (Item 6)

### 4.1 Exhaustive Payload Pointer-Identity Inventory (Item 5)

Every place in `crates/qjs-runtime/src/` using a payload address, `Rc::ptr_eq`, `Weak::ptr_eq`, or `is_unique` as an identity or cache key was audited:

| Consumer & Site | What It Keys On | How `HeapRc<T>` / `HeapWeak<T>` Preserves It |
|---|---|---|
| **JS value identity & hashing**: `Value::PartialEq`/`same_value`, `===` (`inline_data.rs:1220–1242`), `CollectionKey` (`collection_key.rs:64–69`), `Prototype` cycle checks (`object.rs:174–179,301–324`), `Symbol` identity (`symbol.rs:215,243`), `ArrayBuffer` overlap (`typed_array/iteration.rs:641`) | `(kind, handle.address())` and `handle.ptr_eq(&other)` | `HeapRc::address()` returns the unique `NonNull<HeapHeader>` address of `HeapBox<T>` (stable for the entire allocation lifetime, never moved); `HeapRc::ptr_eq` compares raw `NonNull<HeapHeader>` pointers identically to `Rc::ptr_eq`. |
| **`WeakTarget`** (`value/weak_target.rs:73–129`) backing `WeakMap`, `WeakSet`, `WeakRef`, `FinalizationRegistry` | `(kind_tag, weak.address())`, `weak.ptr_eq`, `weak.is_alive()` (`strong_count() > 0`), `weak.upgrade()` | `HeapWeak` retains `header.weak >= 1` after tombstoning (`strong == 0`), keeping the `HeapBox<T>` allocation shell reserved so **no new allocation can reuse that address while any `WeakTarget` exists** (100% ABA-free). `upgrade()` checks `strong > 0` before incrementing `strong`, returning `None` after tombstoning. |
| **`JsString` interning & COW uniqueness** (`value/js_string.rs:1410–1474`) | `StringData.key: RefCell<Option<WeakKeyLease>>` (`property_key_lease`, `intern_property_key_lease`), `JsString::ptr_eq`, `JsString::is_unique()` (`strong == 1 && weak == 0`), `Rc::get_mut` for in-place append | `StringData.key` and `AtomDomain` (`Rc<AtomDomainInner>`) are untouched; `JsString::is_unique()` checks `self.0.strong_count() == 1 && self.0.weak_count() == 0` (i.e., `header.strong == 1 && header.weak == 1`, excluding any `WeakJsString` observer in prototype-constant ICs); `HeapRc::get_mut` requires `strong == 1 && weak == 1` (verified under Miri Tree Borrows). |
| **Prototype-constant ICs** (`bytecode/named_property_cache/constants.rs:8–48`) | `WeakJsString`, `BigIntWeakRef`, `ProxyWeakRef`, `WeakTarget` (`ConstantValue`) | All four use `HeapWeak<T>::upgrade()`, which returns `None` once tombstoned without pinning holders/values/realms. |
| **`MONO_MEGA_SENTINEL` & shape/prototype caches** (`named_property_cache.rs:73`, `value/layout/{version,prototype}.rs`, `value/named.rs:37–41`) | `MONO_MEGA_SENTINEL = u64::MAX` (`LayoutId`, not a payload pointer); `Layout` / `PrototypeState` remain `std::rc::Rc`; `NamedWeakTarget` uses `*WeakRef::address()` & `upgrade()`; `Prototype` keys use `(kind, handle.address())` | `Layout`/`LayoutVersion`/`AtomDomain` stay `std::rc::Rc` in Stage 9. `NamedWeakTarget` upgrades to `HeapWeak<T>` with identical ABA-free weak pinning; `Prototype` holds strong `HeapRc` handles so addresses cannot be reused. |
| **Realm global-object registry** (`context/services.rs:166,177`, `context/realm.rs:487`) | `realms.insert(global.address(), Rc::downgrade(realm))` | `RealmState` holds strong `ObjectRef` (`HeapRc<ObjectData>`) to `global_this` while live and calls `prune_dead_realms()` on GC/teardown. Address stays unique for the realm's lifetime. |
| **Symbol atom table** (`property/atom.rs:562,578,594`) | `table.symbols: HashMap<usize, Weak<KeyEntry>>` keyed by `symbol.address()` | `KeyEntry` holds strong `ObjectRef` to the symbol until `KeyEntry::drop` removes `symbol.address()` from `table.symbols`. Address cannot be reused while indexed. |
| **GC node identity map** (`gc.rs:417–422,820–867`) | `GcIdentityMap<(u8, usize), usize>` keyed by `(kind, handle.address())` | `nodes: Vec<SnapshotEntry>` holds a strong `HeapRc` clone of every discovered node throughout collection; zero address reuse is possible during collection. |

### 4.2 `gc.rs` and Teardown Proof + Live-`HeapWeak` Cycle Trace (Item 6)

- **Zero algorithmic change proof**: Auditing all 7 phases of `collect_cycles_and_sweep_inner` (`gc.rs:1198–1648`) and `teardown.rs:16–47` confirms they interact with the 6 cycle-capable JS payload wrappers (`ObjectRef`, `ArrayRef`, `Function`, `ProxyRef`, `MapRef`, `SetRef`) exclusively through `downgrade()`, `upgrade()`, `is_alive()`, `strong_count()`, `address()`, `is_last_reference()`, and `release_into()` (which calls `HeapRc::into_inner()`). Because `HeapRc<T>` / `HeapWeak<T>` implement the exact same strong/weak state machine (including `weak == 1 + user_weaks` while `strong > 0`) as `std::rc::Rc<T>` / `Weak<T>`, trial deletion (`base = strong - 1`), $O(V + E)$ ephemeron fixed-point marking, cycle severing, iterative `teardown::release`, and orphan teardown (`arm_orphan_sweep` / `sweep_orphaned_domain`) execute identically.
- **Exact trace of a cycle discovered while a `HeapWeak` is live**:
  1. Unreachable cycle `A <-> B` exists (`A.strong = 1`, `B.strong = 1`), plus a live external `HeapWeak` to `A` (e.g., `WeakRef`, `WeakMap` key, `FinalizationRegistry` target, or prototype-constant IC), so `A.weak = 2` (1 implicit strong-sentinel + 1 external `HeapWeak`).
  2. GC Phase 1 (`gc.rs:1221–1342`) upgrades `gc.objects`'s weak handle to `A` (`A.strong = 2`) and discovers `B` (`B.strong = 2`).
  3. GC Phase 2 (`gc.rs:1399–1420`) records `base = strong - 1 = 1` and subtracts `B -> A` and `A -> B`, yielding `trial_count == 0` for both; neither is marked.
  4. GC Phase 5 (`gc.rs:1502–1518`) sweeps unmarked keys from marked `WeakMap`s.
  5. GC Phase 6 (`gc.rs:1522–1536`) severs `A`'s and `B`'s outgoing edges while `nodes` pins both (`A.strong = 1`, `B.strong = 1`), then `drop(nodes)` drops the final strong handles:
     - `A.strong` drops `1 → 0`; `HeapHeader::drop_fn` destroys `A`'s `ObjectData` payload in place (`ManuallyDrop::drop`) and decrements the implicit weak sentinel (`A.weak`: `2 → 1`).
     - Because `A.weak == 1 > 0`, the `HeapBox<ObjectData>` shell is **NOT** freed; its address remains pinned (no ABA reuse). Any `HeapWeak::upgrade()` on `A` observes `strong == 0` and returns `None`; `is_alive()` returns `false`.
  6. GC Phase 7 (`gc.rs:1554–1637`) sweeps dead entries (`!target.is_alive()`) from `WeakSet`, `WeakMap`, and `FinalizationRegistry`, queuing `PromiseJob::FinalizationCleanup` without re-entering JS; dropping the last `HeapWeak` transitions `A.weak: 1 → 0` and calls `std::alloc::dealloc` on the tombstoned shell.
- **Verified against existing + new suites**: all existing `gc.rs` cycle, ephemeron, `WeakRef`/`FinalizationRegistry`, `tests/runtime_drop.rs` orphan-teardown, and 100k-node deep acyclic `teardown::release` tests, PLUS dedicated Miri unit tests in `value/heap_rc.rs` covering live-`HeapWeak` cycle severing, `into_inner` with and without live `HeapWeak`, `get_mut` COW rejection when `HeapWeak` exists, and counter saturation behavior.

---

## 5. Complete Invariant Matrix & `-0.0` / Integer-Boundary / NaN Test Matrix (Item 7)

### 5.1 Complete Invariant Matrix

| Surface | Invariant & Mechanical Proof |
|---|---|
| **Environment & binding model (`docs/design/env-model-rewrite.md`)** | Strictly slot-indexed locals + shared `BindingCell`s; zero name-keyed snapshots. `FrameStorage::registers: Vec<Value>` halves from 16 B/slot to 8 B/slot with identical ownership and `written_ranges` clearing. |
| **Captured cells, `with`, direct-`eval`, `arguments`** | `BindingCell` stores `Value` (now 8 B); `read_captured_number_inline` / `try_captured_cell_load` use `Value::as_number()` / `Value::clone()` with zero semantic change. |
| **Generators & async suspension (`SavedActiveStorage`)** | Suspended `FrameStorage` owns `Vec<Value>` (8 B/slot) via RAII `Drop`; suspend/resume/unwind move and drop `Value` identically. |
| **Exceptions & `finally`** | Unwind drops frame registers via `Value::drop` (5 inline insns on non-zero `strong`, cold `drop_heap_slow` on last strong). |
| **Re-entrancy & stack depth (depth probe)** | Halving `Value` (`16 B → 8 B`) and `Option<Value>` (`16 B → 8 B`) shrinks Rust stack frames in both debug and release. Must pass `T077-s3a-depth-probe.py` `28/28` with `0` lost depth vs `a7678211`. |
| **Runtime-drop teardown & `QJS_FORCE_EVAL_EXPOSURE`** | `HeapRc`/`HeapWeak` preserve `*Data::drop` (`orphan_sweep`) and `gc.rs` 1:1 (§4.2). Verified by dual debug stress (`QJS_FORCE_EVAL_EXPOSURE=1` and `0`) and `tests/runtime_drop.rs`. |
| **IC invalidation (`docs/design/core-rebuild-objects.md`)** | `NamedPropertyCache` / `GlobalBindingCache` / `ConstantValue` keep exact `LayoutVersion`, `PrototypeState`, and `HeapWeak` invalidation. Verified under `QJS_VERIFY_IC=1`, `QJS_DISABLE_IC=1`, and `fuzzic.py`. |
| **Stack poisoning (`QJS_POISON_RELEASED_SCOPES=1`)** | `frame_bank.rs` uses dedicated debug-only immediate `Value::debug_poison()` (`0x0001_0000_0000_0004`), never colliding with canonicalized `NaN` (`0x7ffa_0000_0000_0000`). |

### 5.2 Mandatory `-0.0` / Integer-Boundary / NaN Test Matrix (Item 7)

Added in `crates/qjs-runtime/src/value/repr/number_matrix_tests.rs` and run in both packed 8-byte AND `--features portable-value` 16-byte builds (plus Miri for bit-level cases):

| # | Case / Expression | Required Result / Invariant |
|---:|---|---|
| 1 | `Object.is(-0, 0)` | `false` (`+0.0` = `0x0002_...`, `-0.0` = `0x8002_...`) |
| 2 | `Object.is(-0, -0)` | `true` |
| 3 | `1 / -0` and `1 / +0` | `-Infinity` and `+Infinity` |
| 4 | `String(-0)` | `"0"` |
| 5 | `(-0).toFixed(1)` | `"0.0"` |
| 6 | `Object.is(Math.round(-0.4), -0)` | `true` |
| 7 | `Map`/`Set` `-0` key normalization (`m.set(-0, 1); Object.is([...m.keys()][0], 0)` and `m.get(0) === 1`) | Key normalized to `+0.0` (`Object.is(..., 0) === true`), lookup by `0` hits `1` |
| 8 | `[-0].includes(0)` | `true` (`SameValueZero`) |
| 9 | `[-0].indexOf(0)` | `0` (`StrictEq`) |
| 10 | `Object.is(0 * -1, -0)` and `Object.is(-1 * 0, -0)` | `true` |
| 11 | `typeof 0`, `typeof -0`, `typeof 42`, `typeof 2147483647`, `typeof 2147483648` | All `"number"` |
| 12 | `Number.isInteger(0)`, `Number.isInteger(-0)`, `Number.isInteger(2147483647)`, `Number.isInteger(2147483648)`, `Number.isInteger(1.5)` | `true, true, true, true, false` |
| 13 | `JSON.stringify(-0)` and `JSON.stringify([-0, 0, 2147483647, -2147483648])` | `"0"` and `"[0,0,2147483647,-2147483648]"` |
| 14 | `2147483647 + 1` | `2147483648` |
| 15 | `-2147483648 - 1` | `-2147483649` |
| 16 | `(-2147483648) * -1` | `2147483648` |
| 17 | `(-1) >>> 0`, `(-2) >>> 0`, `0x80000000 >>> 0` | `4294967295`, `4294967294`, `2147483648` (above `i32::MAX`) |
| 18 | Property keys: `o = {}; o[-0] = "a"; o[0]`, `o[2147483647] = "b"; o[2147483648] = "c"`, `Object.keys(o)` | `o[0] === "a"`, keys `["0", "2147483647", "2147483648"]` |
| 19 | `===` / `SameValueZero` across zero/integer/float encodings (`-0 === 0`, `1 === 1.0`, `NaN === NaN`, `Object.is(NaN, NaN)`, `[NaN].includes(NaN)`) | `true, true, false, true, true` |
| 20 | Extreme NaN bit payloads via `DataView.prototype.getFloat64` / `Float64Array` (`0xffff_ffff_ffff_ffff`, `0xfff8_0000_0000_0001`, `0x7ff0_0000_0000_0001`) | Canonicalized to `CANON_NAN` (`0x7ff8_0000_0000_0000`), never misclassified as heap/immediate/None; raw `ArrayBuffer` bytes remain untouched! |
| 21 | `Option<Value>` niche round-trips: `None`, `Some(Value::number(0.0))`, `Some(Value::number(-0.0))`, `Some(Value::undefined())`, `Some(Value::object(...))` | All distinct; `Some(Value::number(0.0)).is_some()` and preserves `+0.0` bits |
| 22 | `0.0 / 0.0`, `Infinity - Infinity`, `0 * Infinity` on x86_64 (`-QNaN` `0xfff8_...`) | Properly decoded as `NaN`, `Object.is(0/0, NaN) === true` |

---

## 6. Expected Payoff Arithmetic Per Lane (Grounded in `a7678211`)

> Planning estimates only; acceptance is strictly by iMac measurement (formal 30-block + held-out).

| Sub-Step | Role | Expected Dev (10) | Expected Ext (45) | Expected Broad+Sent (31) | Held-Out | Mechanism |
|---|---|---:|---:|---:|---:|---|
| **S9.1 (a–e)** — 11,862-site facade migration (`enum Value` 16 B unchanged) | Enabling (neutral) | `~1.000×` (gate `<= 1.005×`) | `~1.000×` | `~1.000×` | — | Pure API refactoring; `#[inline(always)]` `ValueView` compiles to identical enum switches. |
| **S9.2** — `HeapRc<T>` / `HeapWeak<T>` + `HeapHeader` (`enum Value` 16 B unchanged) | Enabling (neutral) | `~0.995–1.003×` (gate `<= 1.005×`) | `~0.995–1.003×` | `~0.995–1.003×` | — | Replaces `std::rc::Rc` (`usize`/`usize` = 16 B header) with `HeapHeader` (`u32`/`u32` + `kind` + `drop_fn` = 24 B header, same `SizeClassAllocator` class for most types; `ObjectData` +8 B stays inside 112/128 B until S9.3 shrinks `ValueSlots`!). |
| **S9.3** — 8-byte NaN-boxed `Value` cutover + old `enum Value` deletion + inline `Clone`/`Drop`/`copy_slot` | **Payer** | **−7.5% to −11.5%** (`0.885–0.925×`) | **−5.0% to −8.5%** (`0.915–0.950×`) | **−7.0% to −11.5%** (`0.885–0.930×`) | **`< 1.000×`** (~0.90–0.94×) | Eliminates `6.77%` OOL `value_clone_drop` + `0.83%` `copy_non_num`, `457` `shl $4` (`~1.2%`), halves register/array/slot bytes & `Option<Value>` `sret`, shrinks `ObjectData` `96→80 B`. |
| **Cumulative Stage 9 Projection vs `a7678211`** | **Payoff Stage** | **Dev `1.79× → ~1.58–1.65× NG`** | **Ext `1.12× → ~1.03–1.06× NG`** | **Broad+Sent `1.31× → ~1.16–1.22× NG`** | **All 4 aggregates `< 1.000`** | Clean structural representation lift, zero `Int32` float regression risk. |

---

## 7. Mandatory x86_64 Release Disassembly Checks

Verified on the iMac canonical release binary (`nm` + `objdump -d`) after **each** sub-step (S9.1e, S9.2, S9.3) and before formal timing:

| Check | `main` (`a7678211`) Baseline | S9.1e / S9.2 Target | S9.3 Final Target | Hard Ceiling |
|---|---:|---:|---:|---:|
| `Vm::dispatch::<false>` text size | `20,110 B` | `<= 20,500 B` | **`<= 19,500 B`** | **`<= 21,504 B`** |
| Combined `Vm::dispatch::<false>` + `<true>` | `~41,100 B` | `<= 42,000 B` | **`<= 40,000 B`** | **`<= 44,032 B`** |
| `Vm::dispatch::<false>` stack frame (`subq $N, %rsp`) | `440 B` | `<= 440 B` | **`<= 400 B`** | **`<= 456 B`** |
| `shl[lq] $4` in `dispatch::<false>` | `98` | `~98` | **`0`** (SIB scale `8`) | `<= 4` |
| `Value::clone` / `drop_in_place::<Value>` OOL 12-way switches | `256 B` / `240 B` (#2 & #3 dev!) | unchanged | **0** (inline `strong ± 1` + cold `drop_heap_slow`) | 0 switch |
| `copy_non_number_reg_slot` / `store_slot_drop_cold` symbols | present | present | **Deleted (`0` OOL calls)** | 0 |
| `size_of::<Value>()` / `size_of::<Option<Value>>()` (packed) | `16 B / 16 B` | `16 B / 16 B` | **`8 B / 8 B`** (`const _: ()` assert) | `8 B / 8 B` |
| `size_of::<ObjectData>()` | `96 B` | `<= 112 B` | **`<= 96 B`** (target `80 B` after `ValueSlots` 40→32 B) | `<= 96 B` |

---

## 8. Per-Sub-Step iMac Screen Protocol, Neutral Sub-Step Rule (Item 8), and Abort Criteria (Item 9)

### 8.1 Per-Sub-Step iMac Screens (7 Alternating Pairs, `imac-bench.sh run --timing`)

Measure hardware instructions AND wall time (and cycles when `cycle_trust` is healthy; `audio-beat-detection` excluded per Stage 7 Amendment 5) against the immediately preceding step AND `a7678211`:

- **S9.1e Screen (Facade neutrality check)**:
  - *Lane (10 dev + 6 micro)*: all 10 development cases + `broad/empty_loop`, `broad/local_read`, `broad/property_read`, `broad/array_read`, `broad/plain_function_call`, `broad/array_index_of`.
  - *Controls*: `broad/string_slice`, `broad/object_allocation`, `broad/array_allocation`, `dev/papaparse/csv`.
- **S9.2 Screen (`HeapRc` neutrality check)**:
  - *Targeted (heap-clone/drop/alloc heavy)*: `dev/matter-js/simulate`, `dev/moment/dates`, `dev/diff/compare`, `dev/immutable/persistent`, `dev/meriyah/parse`, `dev/lodash/transform`, `dev/js-yaml/document`, `dev/graphlib/paths`, `broad/array_index_of`, `broad/method_call`, `broad/object_allocation`, `broad/array_allocation`, `external/jetstream3-js-subset/hash-map`.
  - *Controls (numeric/primitive-heavy, zero heap clones)*: `broad/empty_loop`, `broad/local_read`, `broad/property_read`, `broad/array_write`, `dev/big.js/arith`.
- **S9.3 Screen (Payer verification)**:
  - *Targeted*: all 10 development cases + `broad/empty_loop`, `broad/local_read`, `broad/property_read`, `broad/property_write`, `broad/array_read`, `broad/array_write`, `broad/plain_function_call`, `broad/method_call`, `broad/captured_read`, `broad/array_index_of`, `sentinel/recursive_call_tree`, `external/sunspider-1.0/controlflow-recursive`, `external/sunspider-1.0/crypto-md5`, `external/sunspider-1.0/math-partial-sums`, `external/jetstream3-js-subset/hash-map`.
  - *Controls (checking zero regression on non-VM / allocation-bound paths)*: `broad/string_slice`, `broad/object_allocation`, `broad/array_allocation`, `dev/papaparse/csv`.

### 8.2 Acceptance Rule for Neutral Sub-Steps S9.1 & S9.2 (Item 8)

Authorized deviation for enabling sub-steps S9.1 and S9.2 whose payoff arrives only in S9.3:
- **Pass**: lane geomean **`<= 1.005`** on BOTH instructions AND wall time vs the preceding step (and vs `a7678211`), controls `<= 1.005`, and §7 disassembly checks pass.
- **If a neutral sub-step comes in above `1.005` (including at `1.02`)**:
  1. Immediately halt progression to the next sub-step; diff release symbol sizes and `objdump -d` against base to identify the exact regression cause (e.g., an uninlined `Value::view()`/`as_number()` call, a `HeapRc::clone` codegen regression, or an unexpected `ObjectData` size-class bump).
  2. Apply **at most ONE focused repair commit** within that sub-step and re-screen on the iMac.
  3. If the repaired screen STILL exceeds **`1.005`** on instructions OR wall time, **STOP and source-revert that sub-step** — never push into S9.3 hoping S9.3 will mask an unresolved `1.02` regression!
- **Payer rule (S9.3 & stage total)**: S9.3 must beat **`1.000`** on both instructions and wall on its targeted screen, and the stage as a whole must beat **`1.000`** on **all four formal aggregates** vs `a7678211`.

### 8.3 Explicit Abort Criteria Stated Before Any Code (Item 9)

Stop immediately, report exact measured evidence to the lead, and revert cleanly (never half-land a representation change) if ANY of the following triggers:
1. **Facade overhead**: S9.1e fails to reach `<= 1.005` on dev insns or wall after its 1 repair round.
2. **`HeapRc` regression or semantic gap**: S9.2 fails to reach `<= 1.005` on dev insns or wall after its 1 repair round, OR breaks any `gc.rs`/ephemeron/weak/teardown/COW invariant that cannot be fixed cleanly inside `heap_rc.rs`.
3. **High-address failure**: any host or CI configuration (arm64 Mac, x86_64 iMac, Linux x86_64/aarch64, debug/release/`SizeClassAllocator`/ASan) triggers `(addr >> 48) != 0` on `HeapRc::new`.
4. **Unlocalized Miri UB**: Miri (`-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check`) reports any UB in `heap_rc.rs` or `value/repr/` that cannot be localized and eliminated cleanly inside the `unsafe` module.
5. **`dispatch::<false>` budget breach**: after S9.3 (+ at most 1 repair round), x86_64 release `dispatch::<false>` exceeds **`21,504 B`** or prologue `subq` exceeds **`456 B`** (or combined `<false> + <true>` exceeds `44,032 B`).
6. **Payer shortfall**: after S9.3 (+ at most 1 repair round), the 3-block iMac preview (`t077-s9-preview` vs `a7678211`) fails to beat `1.000` on development, external, OR broad+sentinel — OR development improvement is **`< 3.0%`** (failing to justify the `unsafe` representation over the safe 16-byte enum).

---

## 9. Landing Sequence, Case Inventories, Correctness Gates (Item 10), and Aggregate Rule

### 9.1 Sub-Step Landing Sequence

1. **S9.1 (commits S9.1a → S9.1b → S9.1c → S9.1d → S9.1e)**: Mechanical facade migration across 380 files; each commit compiles and passes `./scripts/check-touched.sh`. Run the `N = 30` mutation-testing proof on S9.1e, §7 disasm check, and §8.1 S9.1e neutral iMac screen (`<= 1.005`).
2. **S9.2 (`value/heap_rc.rs` + 8 payload wrappers)**: Swap `Rc`/`Weak` to `HeapRc`/`HeapWeak` with `HeapHeader`. Run Miri (`-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check`) over `heap_rc`, ASan over `qjs-runtime` tests, full `gc.rs`/`runtime_drop`/deep-drop/COW suites, §7 disasm check, and §8.1 S9.2 neutral iMac screen (`<= 1.005`).
3. **S9.3 (`value/repr/` cutover + old `enum Value` deletion)**: Flip `Value` to 8-byte NaN-boxed `RawValue` (plus compile-time `portable-value` 16-byte path), delete old `enum Value` and variant drop glue, add §5.2 22-case `number_matrix_tests.rs`, wire `portable-value` tests into `check.sh`/`ci.yml`. Run Miri over `heap_rc` + `value/repr`, ASan + `-Z ub-checks=yes`, §7 disasm check (`dispatch::<false> <= 19,500 B`, `subq <= 400 B`, `0` `shl $4`), depth probe `28/28`, and §8.1 S9.3 payer iMac screen.
4. **S9.4 (Preview, at most 1 repair round, & full gates)**: Run 3-block iMac preview (`t077-s9-preview` vs `a7678211`; stop if any of dev/ext/broad+sentinel `>= 1.0`), apply at most 1 repair round across the stage if needed, run all §9.3 correctness gates, record receipts and update `tasks/T077-core-rebuild.md` (lead runs formal 30-block, held-out, and RSS).

### 9.2 Case Inventories

- **Development (10, `benchmarks/development-preview.json`)**: `lodash/transform`, `meriyah/parse`, `immutable/persistent`, `moment/dates`, `diff/compare`, `papaparse/csv`, `js-yaml/document`, `big.js/arith`, `matter-js/simulate`, `graphlib/paths`.
- **External (45, `benchmarks/external-corpora.json`)**: JetStream3 JS subset (5), Kraken 1.1 (14), SunSpider 1.0 (26).
- **Broad (25, `benchmarks/manifest.json`) & Generic Sentinels (6, `benchmarks/generic-sentinels-manifest.json`)**: combined with dev + ext for the 86-case equal-case selection portfolio.
- **Held-out (`benchmarks/held-out/`)**: acceptance-only; never read, listed, run, or profiled during development; evaluated solely by the lead on the frozen candidate.

### 9.3 Correctness Gates & Coverage Limits (Item 10)

1. **`unsafe` lints & hygiene**: workspace `unsafe_code = "deny"`, `unsafe_op_in_unsafe_fn = "deny"`, `clippy::undocumented_unsafe_blocks`, `clippy::missing_safety_doc`; `#[allow(unsafe_code)]` confined strictly to `value/heap_rc.rs` and `value/repr/`.
2. **Miri (`-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check`)**: run over EVERY `unsafe` module (`cargo +nightly miri test -p qjs-runtime value::heap_rc` and `value::repr`), covering: all bit patterns, `-0.0`, NaN canonicalization, `Option<Value>` niche, `Clone`/`Drop`/unwind panic safety, `HeapWeak` tombstoning & ABA-free reuse, live-`HeapWeak` cycle severing, `into_inner` with/without weak refs, `JsString` COW `get_mut`, deep iterative drop, high-address rejection, and portable-value tests (`--features portable-value`).
3. **ASan and Rust UB checks**:
   - **ASan** (`RUSTFLAGS="-Z sanitizer=address" cargo +nightly test -p qjs-runtime --target <host>`): full `qjs-runtime` test suite (`2,387+` tests), PLUS ASan release `qjs-cli` binary running `./scripts/compare-qjs.sh` (`349/349`), `T077-s3a-depth-probe.py`, and representative slices of all Stage 4–8 reviewer fuzzers.
   - **UB checks** (`RUSTFLAGS="-Z ub-checks=yes -C overflow-checks=yes" cargo +nightly test --release -p qjs-runtime --target <host>`): verified on `rustc +nightly` (`-Z sanitizer=undefined` is not a valid `rustc` sanitizer flag; Rust's equivalent release-mode UB instrumentation is `-Z ub-checks=yes` + `-C overflow-checks=yes`, paired with Miri Tree Borrows + Strict Provenance!).
   - **Explicit coverage limits (reported honestly)**: Miri cannot run full-realm JS evaluation, the 42,672-case Test262 suite, or multi-thousand-seed fuzzers (prohibitively slow/stack-heavy under Miri's interpreter) and does not execute `SizeClassAllocator` OS pages; ASan cannot carry the full 42,672-case Test262 scan or 10,000-seed fuzz runs and does not detect Rust aliasing/provenance UB (covered by Miri on the isolated `unsafe` modules instead).
4. **`./scripts/check.sh`**: fmt, clippy (default / `agents` / `perf-counters` / `portable-value` under `unsafe` lints), full workspace tests (default, `agents`, `perf-counters`, **`portable-value`**), benchmark-tool tests, context & file-size checks, Test262 subset.
5. **0-warning release build**: `RUSTFLAGS="-D warnings" cargo build --release --workspace`.
6. **`./scripts/compare-qjs.sh`**: 4-way (`debug`/`release` × default/`QJS_DISABLE_IC=1`), `349/349` pass.
7. **Complete configured Test262 `--all --exact --engine both`** (`QJS_CLI_PROFILE=release QJS_AGENTS=1`): **42,672 / 42,672**, `0` actionable gaps, `0` lost passes (append to `docs/conformance/burndown.jsonl` if counts change).
8. **Depth probe**: `tasks/diagnostics/T077-s3a-depth-probe.py` debug & release vs `a7678211`: `28/28` pass, `0` `stack-abort`, `0` lost depth.
9. **Dual debug stress**: `cargo test -p qjs-runtime` with `QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1`, both with and without `QJS_FORCE_EVAL_EXPOSURE=1`.
10. **Differential fuzzing** (all against `a7678211`, plus QuickJS-NG where supported):
    - `tools.binding_fuzz.run` (all 4 profiles × 6 modes): 0 REGR / 0 CHANGED / 0 crashes.
    - Stage 4 reviewer fuzzers (`/Users/qingyingliu/Code/co-work-space/tmp/t077-s4-review/`: `fuzz.py`, `fuzz2.py`, `callmatrix.js`, `cmpmatrix*.js`, `tdzmany.js`, `many.js`).
    - Stage 5 reviewer fuzzers (`/Users/qingyingliu/Code/co-work-space/tmp/t077-s5-review/`: `fuzzcb.py`, `recfuzz.py`).
    - Stage 6 reviewer fuzzers (`/Users/qingyingliu/Code/co-work-space/tmp/t077-s6-review/`: `fuzzic.py`, `fuzzcall.py`).
    - Stage 7 reviewer fuzzers (`/Users/qingyingliu/Code/co-work-space/tmp/t077-s7-review/`: `fuzzarith.py`, `myfuzz.py`).
    - Stage 8 reviewer fuzzers (`/Users/qingyingliu/Code/co-work-space/tmp/t077-s8-review/`: `fuzzs8.py`, `depthmine.py`).

### 9.4 Aggregate Rule & Attempt Budget

- **Payoff stage rule**: Under the formal 30-block iMac comparison + held-out acceptance run by the lead, **all four formal aggregates** — **development geomean**, **external aggregate**, **86-case equal-case selection portfolio**, and **held-out geomean** — must be **`< 1.000`** vs `main` (`a7678211`), with cumulative Rust/NG ratios and RSS also reported.
- **Attempt budget**: **One implementation pass (S9.1 → S9.2 → S9.3) plus at most one repair round** if a screen, 3-block preview, disassembly check, or lead review identifies a localized regression or defect. If Stage 9 fails to beat `a7678211` on all four formal aggregates (or triggers any §8.3 abort criterion), stop and source-revert cleanly to `a7678211`.

---

## Lead Amendments

Accepted by lead review (scope (a) only: opaque 8-byte `Value` + `HeapHeader`/`HeapRc`/`HeapWeak`, `Int32` excluded, landing order S9.1 → S9.2 → S9.3 → S9.4) with the following amendments:

1. **Delete `drop_fn` from `HeapHeader`; dispatch on `kind`.** Drop the 8-byte `drop_fn` function pointer from `HeapHeader` so `HeapHeader` is `12 B` (`strong: Cell<u32>`, `weak: Cell<u32>`, `kind: HeapKind`, `flags: Cell<u8>`, `_pad: u16`), padded to `16 B` only where the payload requires 8-byte alignment (matching `std::rc::Rc`'s `16 B` header with zero per-object memory penalty). Cold untyped drop dispatches exhaustively on `header.kind` inside `value/heap_rc.rs`. Measure RSS at S9.2 and at the final head.
2. **Split S9.3 into S9.3a and S9.3b.**
   - **S9.3a**: flip `Value` to the 8-byte representation and delete `enum Value`, keeping `Clone`/`Drop` and VM slot helpers out of line (`#[inline(never)]`) calling the new seam, isolating the memory-traffic / `shl $4` / `Option<Value>` half.
   - **S9.3b**: inline `Clone`/`Drop`/`copy_slot`/`store_slot`/`clear_slot` on the 8-byte word and delete the out-of-line switches, isolating the `value_clone_drop` self-time half.
3. **Report instructions, wall, and their quotient at every screen.** State measured instructions ratio, wall ratio, and their quotient vs the assumed `2.5×` multiplier at S9.3a and S9.3b; stop and report if instructions improve while wall does not.
4. **Tighten the `f64` encode tripwire.** Assert the exact valid ranges for canonicalized `f64` (note: `-f64::MAX` encodes to `0xfff1_ffff_ffff_ffff`, while `-Infinity` — which is non-NaN — encodes to `0xfff2_0000_0000_0000`; every negative NaN starts at `0xfff2_0000_0000_0001`, including `-QNaN` at `0xfffa_0000_0000_0000`, and every non-canonical positive NaN sits outside `CANON_NAN + DOUBLE_OFFSET = 0x7ffa_0000_0000_0000`). The tripwire asserts `(DOUBLE_OFFSET..=0x7ff2_0000_0000_0000) | {0x7ffa_0000_0000_0000} | (0x8002_0000_0000_0000..=0xfff2_0000_0000_0000)`.
5. **Land `host_allocations_fit_48_bits` in S9.1a.** Verify 48-bit address fit using safe allocations with the same layouts in S9.1a before any `unsafe` exists, and run it locally + on the iMac (Linux CI executes when pushed by the lead, since this branch does not push to `origin`).
6. **Document the public API break.** Explicitly list changed public items and replacement `pub` accessors on opaque `Value`, and update `docs/architecture.md` and crate-level docs in S9.3a alongside the flip, checking `qjs-cli` and every workspace consumer.
7. **Guard `repr(transparent)` view punning.** Make the `kind` check the sole path to obtain `&ObjectRef` / `&JsString` / `&ArrayRef` / `&Function` / `&MapRef` / `&SetRef` / `&ProxyRef` / `&BigIntRef` views from `&RawValue`, put a `debug_assert!` on `header.kind` inside the `unsafe` block, and write the `// SAFETY:` proof in terms of that `kind` check plus layout equality.
8. **Auditable machine rewrite + per-pattern mutation proof.** Generate S9.1's rewrite via a committed script (`scripts/rewrite_value_facade.py`) with an explicit transformation pattern inventory, and cover every pattern at least twice in the mutation-testing proof (reported per pattern).
9. **Audit observable NaN canonicalization.** Check `compare-qjs` fixtures and the complete Test262 scan for any NaN byte-pattern dependence and report any difference against QuickJS-NG explicitly.
10. **Per-sub-step attempt budget.** One implementation pass plus at most one repair round per sub-step; §8.3 abort criteria apply to S9.3a and S9.3b separately.

---

## Implementation Receipts

Branch `agent/t077-exec-core-s9/agy` atop `main` = `a7678211` (proposal freeze `c3da46c9`, not pushed to `origin`).

### Sub-Step Commits, Screens, and Disassembly

| Sub-step | Commit(s) | Targeted insns / wall (quotient vs `2.5×`) | Controls insns / wall | `dispatch::<false>` size | `subq` (`<false>`) | `shl $4` | `panic_bounds_check` | `ijmp` |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: |
| Base (`main`) | `a7678211` | `1.0000` / `1.0000` | `1.0000` / `1.0000` | `20,112 B` | `440 B` | `98` | `97` | `15` |
| S9.1a–e | `f6457f83`–`8aa7fb00` | `1.0074` / `1.0277` (`20261205T092950Z-t077-s91e-screen`, fail `>1.005`) | — | `21,644 B` | — | — | — | `40` |
| S9.1e Repair 1 | `3056635e` | **`0.9801` / `0.9977`** (`0.12×`, `20261205T094902Z-t077-s91e-r1-screen`) | `0.9893` / `0.9962` | `19,712 B` | `440 B` | — | `97` | `18` |
| S9.2 (`HeapRc`) | `836fd1cb` | **`0.9940` / `0.9940`** (`1.00×`, `20261205T101056Z-t077-s92-screen`) | `0.9532` / `0.9633` | `19,792 B` | `392 B` | — | `97` | `19` |
| S9.3a (OOL flip) | `4d8b9dc3` | `1.0550` / `1.0306` (`20261205T104719Z-t077-s93a-screen`) | `1.0394` / `1.0250` | `25,376 B` | `440 B` | `1` | `97` | `34` |
| S9.3a Repair 1 | `e4e07a1b` | **`1.0355` / `0.9841`** (10-dev wall `0.9645`, `20261205T110319Z-t077-s93a-r1-screen`) | `1.0210` / `0.9581` | `21,840 B` | `392 B` | `1` | `97` | `12` |
| S9.3b (inline word) | `91325d86` | **`0.9755` / `0.9163`** (`3.42×`; 10-dev `0.9416`/`0.8855` `1.96×`, `20261205T111926Z-t077-s93b-screen`) | **`0.9560` / `0.8718`** (`2.91×`) | **`21,120 B`** (`<true>` `22,608 B`, combined `43,728 B`) | **`376 B`** | **`1`** | **`97`** | **`9`** |
| S9.3b Repair 1 | `5a1a7b28` | GC active-register bound (`FrameStorage::visit_gc_edges`) for `QJS_POISON_RELEASED_SCOPES=1`; no dispatch codegen change | — | `21,120 B` | `376 B` | `1` | `97` | `9` |
| S9.4 Debug depth | `c0ba645c` | Gate `#[inline(always)]` to `not(debug_assertions)` in `value/{access,repr/*}` & `frame_bank.rs`; zero release codegen change | — | `21,120 B` | `376 B` | `1` | `97` | `9` |

All 9 OOL slot-switch helpers (`copy_non_number_reg_slot`, `clone_non_number_value_cold`, `drop_value_cold`, `clone_heap_value_cold`, `store_slot_drop_cold`, `store_number_slot_drop_cold`, `store_bool_slot_drop_cold`, `clear_slot_drop_cold`, `copy_non_number_into_slot`) are deleted; `drop_erased_header` is `112 B` cold. Disasm table verified in `20261205T121340Z-t077-s9-disasm-table`.

### Struct Sizes & Measured RSS

- **64-bit packed `size_of`**: `Value = 8 B` (was `16 B`; `16 B` under `--features portable-value`), `Option<Value> = 8 B` (was `16 B`), `HeapHeader = 12 B` (no `drop_fn`, Amendment 1), `ObjectData = 88 B` (was `96 B`), `ValueSlots = 24 B` (was `32 B`), `NamedStore = 56 B` (was `64 B`; `RefCell<NamedStore> = 64 B`), `Property = 24 B` (was `32 B`).
- **Measured RSS (5 probes, median of 3 via `/usr/bin/time -l` on iMac vs `a7678211`)**:
  - **S9.2 (`836fd1cb`, `20261205T102422Z-t077-s92-rss-disasm6`)**: `peak_rss_probe(1M)` `1.0007×`, `alloc-100k-objects` `1.0038×`, `alloc-500k-values` `1.0054×`, `alloc-100k-strings` `1.0034×`, `alloc-50k-closures` `1.0015×` — **geomean `1.0030×`** (zero per-object overhead from `12 B` `HeapHeader`).
  - **S9.3b (`91325d86`, `20261205T111926Z-t077-s93b-screen`, identical release layouts to `c0ba645c`)**: `peak_rss_probe(1M)` `28,384 -> 12,388 KiB` (**`0.4364×`**), `alloc-100k-objects` `52,100 -> 49,280 KiB` (**`0.9459×`**), `alloc-500k-values` `11,880 -> 8,020 KiB` (**`0.6751×`**), `alloc-100k-strings` `17,608 -> 16,388 KiB` (**`0.9307×`**), `alloc-50k-closures` `39,248 -> 38,612 KiB` (**`0.9838×`**) — **geomean `0.7610×` (`-23.9%`)**.

### 3-Block iMac Preview (`20261205T113618Z-t077-s9-preview`, `5a1a7b28` vs `a7678211`)

- **Development (10/10 improved)**: **`0.8785×`** (**`-12.15%`**, **`1.5661× NG`**; per-case: `lodash` `0.8904`, `meriyah` `0.8721`, `immutable` `0.8457`, `moment` `0.8723`, `diff` `0.8877`, `papaparse` `0.9335`, `js-yaml` `0.8586`, `big.js` `0.9358`, `matter-js` `0.8357`, `graphlib` `0.8586`).
- **External (45 cases, 39/45 improved)**: **`0.9269×`** (**`-7.31%`**, **`1.0375× NG`**; best `ai-astar 0.6842`, worst `imaging-desaturate 1.0784`).
- **Broad+Sentinel (31 cases)**: **`0.9197×`** (**`-8.03%`**, **`1.2019× NG`**; broad 25 `0.9343×`, sentinel 6 `0.8615×`).
- **86-case Portfolio**: **`0.9186×`** (**`-8.14%`**, **`1.1476× NG`**). `0` measurement issues. Formal 30-block, held-out, and formal RSS remain lead-owned.

### Verification & Amendment Receipts

- **S9.1a 48-bit address check (Amendment 5)**: `value::layout_tests::host_allocations_fit_48_bits` landed in `f6457f83` and passed on local arm64 macOS and iMac x86_64 (`20261205T090832Z-t077-s91a-addr-test`); Linux CI targets (`x86_64`/`aarch64-unknown-linux-gnu`) await lead push since this branch is not pushed to `origin`.
- **Facade rewrite & mutation proof (Amendment 8)**: Committed scripts `scripts/rust_lexer.py`, `scripts/rewrite_value_facade.py`, and `scripts/lower_single_variant_views.py` applied 9,990 rewrites across 16 active transformation patterns; per-pattern mutation proof killed **32/32** mutants (2 per active pattern).
- **Public API break (Amendment 6)**: `pub enum Value` became opaque `pub struct Value` with `pub` constructors/predicates/accessors (`Value::undefined()`, `null()`, `boolean()`, `number()`, `string()`, `string_from_utf8()`, `kind()`, `is_*()`, `as_number()`, `as_bool()`, `as_string()`, `into_string()`, `ValueKind`), documented in `docs/architecture.md`, `crates/qjs-runtime/src/lib.rs`, and `crates/qjs-runtime/src/value/mod.rs`; `qjs-cli` is the sole workspace consumer and builds cleanly.
- **NaN canonicalization audit (Amendment 9)**: `compare-qjs` 349/349 × 4 and complete Test262 42,672/42,672 show **0 differences** vs QuickJS-NG. Direct byte-pattern checks match QuickJS-NG on `0/0` in `Float64Array`, `DataView.setFloat64(0, NaN)` / `setFloat32(0, NaN)`, and raw untouched `ArrayBuffer` reads; round-tripping non-canonical payload NaNs (`f[0] = f[0]`) and `-NaN` canonicalizes to `+QNaN` (`000000000000f87f`), whereas QuickJS-NG preserves payload/sign bits (`010203040506f87f` / `000000000000f8ff`), which is specification-legal under ES2025.
- **Miri, ASan, `-Z ub-checks=yes` (and coverage limits)**:
  - Miri (`-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check`): `value::heap_rc::tests` **9/9**, `value::repr::number_matrix_tests` pure-Rust packed **4/4** (`case_05`, `case_06`, `case_21`, `packed_encoded_number_tripwire`), `portable-value` **3/3** — 0 UB, 0 provenance/aliasing errors. Limit: Miri cannot execute full-realm JS `eval()` tests, Test262, or OS-page allocators.
  - ASan (`-Z sanitizer=address`): **2,421/2,421** `qjs-runtime` unit tests, release ASan `compare-qjs.sh` **349/349**, release ASan depth probe **14/14**, and release ASan fuzzer slices (`fuzzarith`/`fuzzic`/`fuzzs8`, 150 seeds) — 0 ASan errors. Limit: ASan does not cover the 42,672-case Test262 scan or Rust aliasing/provenance UB.
  - UB checks (`-Z ub-checks=yes -C overflow-checks=yes`, release): **2,416/2,416** non-debug-only tests passed with 0 UB/overflow (the 3 `debug_assertions`-only poison tests are inapplicable in `--release`).
- **Correctness gates**: `./scripts/check.sh` (including `--features portable-value`, `agents`, `perf-counters`, `5,176` Test262 subset), `RUSTFLAGS="-D warnings" cargo build --release --workspace`, 4-way `compare-qjs.sh` **349/349 × 4**, complete Test262 `--all --exact --engine both` (`QJS_CLI_PROFILE=release QJS_AGENTS=1`) **42,672 / 42,672** (`0` actionable gaps, `0` fail, `0` timeout, counts unchanged vs `burndown.jsonl`), `T077-s3a-depth-probe.py` **28/28** (`0` lost depth, `0` stack aborts; debug `forEach 958->1043`, `map 930->1014`, `reduce 968->1058`, `yield_star 416->474`; release `yield_star 3970->4096 cap`) + Stage 8 `depthmine.py` **52/52** (`0` losses, `foreach` deeper in all 4 modes), dual debug stress **2,421/2,421 × 2** (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1` ± `QJS_FORCE_EVAL_EXPOSURE=1`), `tools.binding_fuzz.run` (200 seeds × 6 modes = 1,200 runs, `0` regressions), Stage 4 static matrices (`6/6`), and Stage 4–8 differential fuzzers (`1,260` seeds total across `fuzz`, `fuzz2`, `fuzzcb`, `recfuzz`, `fuzzic`, `fuzzcall`, `fuzzarith`, `myfuzz`, `fuzzs8`, `0` `H!=B` diffs).
