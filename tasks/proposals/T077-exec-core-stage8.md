# T077 Execution-Core Stage 8: Verifier-Proven Unchecked VM Indexing, Dictionary-Mode Global Binding Fast Path, and OOL Call/Return & Heap-Slot Streamlining

Frozen implementation brief per [T077 "Stage acceptance"](../T077-core-rebuild.md#stage-acceptance-overrides-ordinary-unit-gates-for-t077-only), the updated `AGENTS.md` `unsafe` policy (`8b229264`), and [Stage 8 fresh attribution](../diagnostics/T077-stage8-attribution/README.md). Landing order: **S8.1 → S8.2 → S8.3** (one small, Miri-verified `unsafe` module behind a safe lifetime-branded API plus two 100% safe-Rust structural mechanisms — attacking the `97× panic_bounds_check` / `104× regs.len` spills inside `dispatch::<false>`, the dead dictionary-mode `GlobalBindingCache` fast path + `try_binary_miss` regression, and the OOL direct-leaf call/return + `#[cold]` heap-slot overwrite regressions while keeping `dispatch::<false> <= 21,504 B`, `subq <= 440`, and making **zero** edits to `dispatch::<false>`'s `'dispatch` header in S8.3). The full 8-byte opaque `Value` + custom `HeapHeader` + `Int32` representation change (`11,855` `Value::<Variant>` sites across `380` files) cannot be split into individually-measurable `< 1.0` sub-steps without a forbidden dual representation, so it is scoped as its own dedicated **Stage 9 (`T077 S5`)** with a complete written migration plan in §10. No runtime code is written in this freeze commit.

---

## 1. Frozen Source Base, Baselines, and Stage Choice

- **Frozen source base (`main` HEAD)**: `c4a043178cca938c6fec8aee9bfad8b9eed58f3d` (`c4a04317`, merge of accepted Stage 7 runtime `8167d24a`, binary SHA `683a2ca10cdee0f442be06a458409311c886fabb2db300e49911734689e63b06`). Branch `agent/t077-exec-core-s8/agy` starts directly at `c4a04317`.
- **Comparison baselines**:
  - **Stage 8 comparison endpoint**: `main` at **`c4a04317`** (Stage 7 standing vs QuickJS-NG, formal 30-block `20261204T132552Z-t077-s7-formal-b30`: development **1.8008× NG**, external **1.1258× NG**, broad+sentinel **1.3303× NG**; held-out `20261204T132554Z-t077-s7-heldout` **0.9701×** vs `cfd230f9`).
  - **Fixed rebuild baseline**: `6663738f` (`20261030T045926Z-core-rebuild-baseline`: dev 2.632× NG, ext 0.911× NG, selection 0.971× NG, sentinel 1.046× NG).
- **Attribution evidence**: Quiet iMac job `20261205T023654Z-t077-s8-main-profile` (`c4a04317`, `cfd230f9` 7-pair regression diffs, `quickjs-ng` profiles on 10 dev + 6 external cases, N→2N `op-micro-insns.json` on 12 `broad-micro` cases, x86_64 disassemblies; **0 intruders**, `19,580` Rust dev samples, `10,312` NG dev samples) + deterministic `perf-counters` (`1,094.67M` dev ops), summarized in [T077-stage8-attribution](../diagnostics/T077-stage8-attribution/README.md).
- **Why S8.1 + S8.2 + S8.3 (and why `Value` repr is Stage 9 and `UnsafeCell` storage is rejected)**:
  1. **S8.1 (`unsafe` behind safe lifetime-branded API) — Verifier-Proven Unchecked `regs`/`code`/`constants`/`sites` Indexing (`bytecode/verified_code.rs`)**:
     - `dispatch::<false>` (`20,048 B`, `subq $440`) now contains **`97× panic_bounds_check`** (up from 88 in Stage 6 after S7.2's 7 specialized ops) and **`104×` reloads of `-48(%rbp)` (`regs.len`)**, including `movq -48(%rbp), %r13` on **every single dispatch iteration**, plus per-op `cmpq -288(%rbp), %r12; jae` (`code.len`) and `95×` spills of `regs.ptr` (`-64(%rbp)`).
     - Promoting an exhaustive release-mode memory-bounds verifier (`verify_memory_bounds`) inside `VerifiedCode::verify()` (with a trailing terminal sentinel so `pc < code.len()` holds by induction across `'dispatch`) and sealing all `unsafe { get_unchecked / get_unchecked_mut }` behind a ~220-line lifetime-branded `VerifiedFrame<'brand>` API eliminates all `97` dispatch bounds checks, deletes `-48(%rbp)` (`regs.len`) entirely (freeing callee-saved `%r13` for `regs.ptr`/`code.ptr`), deletes per-op `code.len` checks, shrinks `dispatch::<false>` by `~1.8–2.5 KiB` (to `<= 18,200 B`), and captures **`~6.0–8.5B` dev insns (`~3.0–4.2%` dev)**.
  2. **S8.2 (100% safe Rust) — Dictionary-Mode `GlobalBindingCache` Fast Path, `try_fast_global_op` Slimming, & `try_binary_miss` Hop Removal**:
     - `globalThis` holds >128 builtins (`DICTIONARY_WIDTH = 128`) and is **permanently dictionary-mode**, so `GlobalBindingCache::fast_layout_id` is **0 forever**: every top-level global access wastes the dead `Cell` check, takes `self.state.borrow()`, and invokes `#[cold] load_prop_cache_cold` → `NamedPropertyCache::get` (`38.0%` of #1 external `bitops-bitwise-and` at `2.91× NG` and `30.0%` of #6 `math-partial-sums` at `2.02× NG` inside `12,752 B` `try_fast_global_op`).
     - Adding `fast_layout_epoch: Cell<u64>` (and `FAST_GLOBAL_WRITABLE_BIT`) reuses `NamedStore`'s existing ABA-proof `(layout_id, epoch)` dictionary version guard (`bump_epoch()` increments `epoch` on every structural edit and mints a fresh `LayoutId` on overflow), enabling direct `Cell`-guarded slot reads, number loads, writes, and updates on dictionary-mode `globalThis` with zero `self.state.borrow()` and zero `load_prop_cache_cold`, shrinking `try_fast_global_op` (`12,752 B -> <= 6,400 B`).
     - Removing `try_binary_miss` / `try_binary_const_miss`'s redundant second `fast_read_opt_two_hot` check and extra `#[inline(never)]` hop directly fixes the Stage 7 **`broad/global_read`** regression (`0 -> +119s = 13.0%` of `broad/global_read`!).
  3. **S8.3 (100% safe Rust) — OOL Direct-Leaf Call/Return Streamlining (Zero `dispatch` Header Edits!) & Hot Heap-Slot Drop/Copy Fix**:
     - `call_return_frame_setup` is now the **#2 gap pillar vs NG** (`+2,103 ms`, `+22.0%` of net gap, `9.70%` mean / `10.79%` pooled, `28.8M` direct-leaf calls/run; `plain_function_call` `1,062` vs NG `497` insns = `2.14×`), driving `#2 controlflow-recursive` (`2.58×`), `#3 crypto-md5` (`2.27×`), `#4 crypto-sha1` (`2.05×`), `#5 hash-map` (`2.02×`), and dev `immutable`/`moment`/`meriyah`/`js-yaml`/`lodash`.
     - S7.1a's `#[cold] store_slot_drop_cold` (`#11` dev at `0.97%` mean / `1.52%` incl; `10.8%` of `broad/array_index_of`) and nested `copy_non_number_reg_slot` (`#14` at `0.83%` mean; `7.6%` of `broad/array_index_of`) caused **`broad/array_index_of`'s `+4.2%` formal (`+4.7%` 7-pair) wall regression at `0.934×` insns** and pushed `matter-js/simulate`'s `value_clone_drop` to `14.4%`.
     - S8.3 operates **strictly out of line** (zero edits to `dispatch::<false>`'s `'dispatch` header, avoiding reverted S7.3's `pc`-copy regression): removes `#[cold]` from `store_slot_drop_cold`/`clear_slot_drop_cold` (keeping `#[inline(never)]`), flattens `copy_non_number_reg_slot` to drop overwritten heap slots directly without bouncing through `store_slot_drop_cold`, inlines `classify_borrowed_received_upvalue` (`#15`, `0.75%`, `784 B`) into `try_fast_call_local`/`push_borrowed_leaf_frame`, routes direct-leaf `Call`/`CallResolved` in `handle_call_or_return_miss` straight to `try_fast_direct_leaf_call` (skipping `call_with_discard`/`call_resolved_with_discard` trampoline), specializes `pop_header` `prefix[0]` `Value::Function` drop, and slims `try_captured_cell_load` (`#7`, `1.44%`, `8.5%` `controlflow-recursive`, `5.5–5.8%` `crypto-md5`/`sha1`).
  4. **Explicitly excluded from Stage 8**:
     - **Opaque 8-byte NaN-boxed `Value` + `HeapHeader` + `Int32` (`T077 S5`)**: `11,855` `Value::<Variant>` sites across `380` files + 8 `Rc`/`Weak` wrappers in `gc.rs`/`teardown.rs` cannot be staged into `< 1.0`-measurable sub-steps without a dual representation. Scoped as dedicated **Stage 9** with full written migration plan in **§10**.
     - **Borrow-flag-free `UnsafeCell` object/array storage**: `~1.0%` dev payoff vs high aliasing/re-entrancy risk (`orphan_sweep -> gc.rs` during `Value::drop`), and conflicts with [core-rebuild-memory.md](../../docs/design/core-rebuild-memory.md) line 42 (*"Keep RefCell or equivalent checked interior borrows"*).
     - **Computed-goto (`become`)**: unstable nightly feature, unavailable on stable `rustc 1.95`.
     - **RegExp `FirstMatcher` (`5.48%` incl dev)**: orthogonal safe-Rust unit; keep separate from VM execution core.

---

## 2. Exact `unsafe` Specification for S8.1 (`bytecode/verified_code.rs`)

### 2.1 Invariant Established by the Unconditional Verifier

The memory-safety verifier **`verify_memory_bounds`** runs **unconditionally in release AND debug builds** inside `VerifiedCode::verify(...)` — the **only** constructor of a non-empty `VerifiedCode` (invoked at the end of `verify_and_lower` strictly *after* `select_specialized_ops`). It is an **exhaustive `match inst.op`** over every `RegOp` variant (no `_ => {}` wildcard, so adding any future `RegOp` fails to compile until its bounds checks are added) and verifies:

1. **Trailing terminal invariant & strict jump bounds**:
   - If `insts` is non-empty and its final instruction is not terminal (`RegOp::Return | RegOp::Throw | RegOp::Unreachable`), `VerifiedCode::verify` appends a sentinel `RegOp::Unreachable` at index `old_len` (so any jump targeting `old_len` lands cleanly on `Unreachable`, which exits `'dispatch` and preserves the exact `bytecode instruction pointer out of bounds` / end-of-code behavior!).
   - Every jump/branch/try-handler target (`Jump`, `JumpIfFalse`, `JumpIfTrue`, `JumpIfNotNullish`, `CompareJumpFalse`, `CmpLtJumpFalse`, `CompareConstJumpFalse`, `CmpConstStrictEqJumpFalse`, `CompareGlobalConstJumpFalse`, `AbruptJump`, `BeginFinally`, and every `try_handlers` `catch`/`finally`/`end`) is checked strictly `< insts.len()` (or `<= old_len < insts.len()` after sentinel append).
   - **Inductive proof for `pc < insts.len()` inside `'dispatch`**: `with_verified_frame` asserts `pc < code.insts.len()` ONCE at `'frame` entry. Every non-terminal op advances `pc` to `pc + 1`, which cannot equal `insts.len()` because `insts[insts.len() - 1]` is guaranteed terminal and exits `'dispatch` without advancing! Every branch/jump sets `pc = target` where `target < insts.len()` was statically verified!
2. **Register operand bounds (`< num_registers` and `< num_locals`)**:
   - Every single register field read or written by any `RegOp` in `dispatch` or its inline helpers is verified `< num_registers` (and `< num_locals` / `< 128` where required by `fast_read_locals` / `fast_assign_locals`):
     - `Binary` / `Add` / `Sub` / `Mul` / `CompareJumpFalse` / `CmpLtJumpFalse`: `a, b, c < num_registers`;
     - `BinaryConst` / `AddConst` / `StrictEqConst` / `CompareConstJumpFalse` / `CmpConstStrictEqJumpFalse`: `a, b < num_registers`, `c < num_constants`;
     - `LoadConst`: `a < num_registers`, `imm < num_constants`;
     - `LoadLocal` / `LoadLocalOrUndefined` / `Dup` / `ToNumeric` / `Update` / `Unary` / `ToPropertyKeyForAccess` / `StoreLocal` / `AssignLocal`: `a, b < num_registers`;
     - `ClearReg` / `ClearLocal` / `LoadThis` / `LoadNewTarget` / `Return` / `JumpIfFalse` / `JumpIfTrue` / `JumpIfNotNullish` / `RequireObjectCoercible`: `a < num_registers`;
     - `StoreConstLocal`: `a < num_locals`, `imm < num_constants`;
     - `UpdateLocal`: `a < num_locals`, and if `(flags & FLAG_UPDATE_PRODUCE_VALUE) != 0` then `b < num_registers`;
     - `GetPropNamed` / `GetPropIndex`: `a < num_registers`, `(b != NO_REG => b < num_registers)` and `(b == NO_REG => c < num_locals)`; `GetPropNamed` also `imm < named_get_sites.len()`;
     - `GetThisPropNamed`: `a < num_registers`, `imm < named_get_sites.len()`;
     - `GetMethodNamed`: `a + 1 < num_registers` (writes receiver at `a` and method at `a + 1`), `(b != NO_REG => b < num_registers)` and `(b == NO_REG => c < num_locals)`, `imm < named_get_sites.len()`;
     - `GetThisMethodNamed`: `a + 1 < num_registers`, `imm < named_get_sites.len()`;
     - `GetProp`: `a, b, c < num_registers`;
     - `SetProp`: `(obj_local => (imm & 0xffff) < num_locals else a < num_registers)`, `(key_local => (imm >> 16) < num_locals else b < num_registers)`, `c < num_registers`, `(!discard => a < num_registers)`;
     - `SetPropNamed` / `SetPropIndex`: `(!this => b < num_registers)`, `c < num_registers`, `(!discard => a < num_registers)`; `SetPropNamed` also `imm < named_set_sites.len()`;
     - `LoadGlobal` / `StoreGlobalStrict` / `StoreGlobalSloppy` / `StoreLocalOrGlobalSloppy` / `UpdateGlobal`: `a < num_registers`, `imm < global_caches.len()`; `BinaryGlobal`: `a < num_registers`, `b < global_caches.len()`, `c` checked per `rhs_kind` (`global_caches` / `regs` / `constants`);
     - `Call`: `(!discard => a < num_registers)`, `usize::from(b) + 1 + (imm as usize) <= usize::from(num_registers)`;
     - `CallResolved`: `(!discard => a < num_registers)`, `usize::from(b) + 2 + (imm as usize) <= usize::from(num_registers)`;
     - `CallResolvedGuardedMathUnary`: `a < num_registers`, `usize::from(b) + 2 < usize::from(num_registers)`;
     - Every remaining cold `RegOp` (`CallLocal`, `CallGlobal`, `New*`, `Super*`, `NewArray`, `NewObject*`, `Yield`, `Await`, `EnterTry`, etc.): all register and side-table indices checked `< num_registers` / `< table.len()`.
3. **Why no malformed `RegCode` can EVER reach the unchecked path**:
   - `RegCode`'s verified instruction buffer and dimension fields are sealed inside `VerifiedCode` (private fields inside `crates/qjs-runtime/src/bytecode/verified_code.rs`). No code outside `verified_code.rs` can construct or mutate `insts`, `num_registers`, or `num_constants`.
   - Every executable JS body in the entire engine — top-level scripts, ES modules, function declarations/expressions/arrows, class methods/static blocks, **direct `eval`**, **indirect `eval`**, **`new Function`**, **generators**, **async functions**, and any body resumed via **`SavedActiveStorage`** or re-entered after `handle_segment_miss` / exception unwind / `try`/`finally` — compiles through `Bytecode::new` → `verify_and_lower` → `VerifiedCode::verify`. `Bytecode::empty()` uses `VerifiedCode::empty()` (`insts = []`, `num_registers = 0`), which `with_verified_frame` rejects before entering `'dispatch` (`pc < code.len()` is `0 < 0` = false).
   - There is no deserialization of external bytecode and no `RegCode` mutation after `VerifiedCode::verify`.

### 2.2 Safe API Boundary (`crates/qjs-runtime/src/bytecode/verified_code.rs`)

- Workspace lint stays `unsafe_code = "deny"`, `unsafe_op_in_unsafe_fn = "deny"`, `clippy::undocumented_unsafe_blocks = "warn"`, `clippy::missing_safety_doc = "warn"`.
- **Only** `crates/qjs-runtime/src/bytecode/verified_code.rs` (~220 lines) carries `#![allow(unsafe_code)]` (or module-level `#[allow(unsafe_code)]`). **Zero** `unsafe` appears in `vm.rs`, `inline_data.rs`, `inline_props.rs`, `inline_specialized.rs`, or anywhere else!
- **Lifetime-branded zero-cost safe API**:
  - `pub(super) struct VerifiedCode` (private `insts: Box<[RegInst]>`, `num_locals: u16`, `num_registers: u16`, `num_constants: usize`, `num_named_get_sites: usize`, `num_named_set_sites: usize`, `num_global_caches: usize`).
  - `pub(super) struct Brand<'brand>(PhantomData<fn(&'brand ()) -> &'brand ()>);` (invariant lifetime `'brand`).
  - `pub(super) struct RegIdx<'brand>(u16, Brand<'brand>);` (plus `ConstIdx<'brand>`, `NamedGetIdx<'brand>`, `NamedSetIdx<'brand>`, `GlobalCacheIdx<'brand>`, `PcIdx<'brand>` — all `Copy`, private constructors!).
  - `pub(super) fn with_verified_frame<'r, 'c, R>(regs: &'r mut [Value], constants: &'c [Value], code: &'c VerifiedCode, initial_pc: usize, body: impl for<'brand> FnOnce(VerifiedFrame<'brand, 'r, 'c>) -> R) -> Option<R>`:
    - Performs ONE entry check: `assert!(regs.len() >= usize::from(code.num_registers))`, `assert!(constants.len() >= code.num_constants)`, and returns `None` if `initial_pc >= code.insts.len()`.
    - Inside `body`, `frame: VerifiedFrame<'brand, 'r, 'c>` owns `pc` (initialized to `initial_pc < code.insts.len()`):
      - `frame.fetch() -> VerifiedInst<'brand>`: reads `*code.insts.get_unchecked(self.pc)` (with `debug_assert!(self.pc < self.code.insts.len())`), advances `self.pc += 1` (safe because only non-terminal ops continue the loop; terminal ops exit `'dispatch` before the next `fetch()`!).
      - `frame.jump(target: PcIdx<'brand>)`: sets `self.pc = target.0` (`debug_assert!(target.0 < self.code.insts.len())`).
      - `frame.reg(idx: RegIdx<'brand>) -> &Value` / `frame.reg_mut(idx: RegIdx<'brand>) -> &mut Value`: `debug_assert!(idx.0 < self.regs.len())` + `unsafe { self.regs.get_unchecked(usize::from(idx.0)) }`.
      - `frame.reg_pair_mut(a: RegIdx<'brand>, b: RegIdx<'brand>) -> Option<(&mut Value, &mut Value)>`: returns `None` if `a.0 == b.0`, else disjoint `&mut` via `split_at_mut_unchecked` / raw-pointer offset with `debug_assert!(a.0 != b.0 && a.0 < len && b.0 < len)` — impossible for safe code to create aliased `&mut Value`!
      - `frame.constant(idx: ConstIdx<'brand>) -> &Value`: `debug_assert!(idx.0 < self.constants.len())` + `unsafe { self.constants.get_unchecked(idx.0) }`.
      - `frame.named_get_site<'s>(&self, sites: &'s [NamedPropertyCache], idx: NamedGetIdx<'brand>) -> &'s NamedPropertyCache`: asserted once at frame entry (`sites.len() == code.num_named_get_sites`).
      - Opcode-scoped safe extractors on `VerifiedInst<'brand>` yield branded `RegIdx<'brand>` / `ConstIdx<'brand>` / `PcIdx<'brand>` ONLY for fields proven in-bounds for that `RegOp`! (For ops with conditional fields like `GetPropNamed` `b == NO_REG`, the extractor returns `enum ReceiverReg<'brand> { Temp(RegIdx<'brand>), Local(RegIdx<'brand>) }` so `NO_REG` can never become a `RegIdx`!)
- Every `unsafe` block carries a `// SAFETY:` comment proving the exact precondition, AND a `debug_assert!` checking the exact index bound/disjointness at runtime in debug builds!

### 2.3 Miri & Sanitizer Plan for S8.1

- **Miri plan** (requires `rustup toolchain install nightly --component miri` if not already installed):
  - Run `MIRIFLAGS="-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check" cargo +nightly miri test -p qjs-runtime verified_code` (and `reg_lower`).
  - Dedicated `verified_code::miri_tests` unit suite exercising:
    1. Valid verified bytecode covering every `RegOp` family (arithmetic, specialized ops, comparisons, jumps/backedges, `GetPropNamed`/`SetPropNamed`, `GetMethodNamed`, `GetProp`/`SetProp`, `Call`/`CallResolved`, `Global` ops, trailing sentinel jump-to-`old_len`);
    2. Adversarial malformed `RegInst` inputs (out-of-bounds `a`/`b`/`c`, `NO_REG` misuse, out-of-bounds `const_idx`/`site_idx`/`global_cache`/`jump_target`, `Call`/`CallResolved` `b + argc` overflow, missing terminal op) proving `VerifiedCode::verify` rejects/panics cleanly and **never** reaches `unsafe`;
    3. `reg_pair_mut` with `a < b`, `a > b`, and `a == b` (proving disjoint borrows under Tree Borrows and `None` on aliasing);
    4. Simulated generator suspend/resume (`pc` saved/restored across `with_verified_frame` re-entry, including `pc == insts.len()` rejected cleanly);
    5. Small end-to-end `qjs_runtime::eval(...)` scripts (loops, closures, `eval`, generators, `try`/`catch`/`finally`) under Miri.
  - **What Miri cannot cover**: full 42,672-case Test262, long-running multi-thousand-seed fuzzers (prohibitively slow under Miri's interpreter), and macOS OS-specific stack-probe / `qjs-cli` 16 MiB engine-thread paths.
- **Sanitizer plan (ASan / UBSan)** for what Miri misses:
  - Run `RUSTFLAGS="-Z sanitizer=address" cargo +nightly test -p qjs-runtime --target $(rustc -vV | awk '/host:/ {print $2}')` across the full `qjs-runtime` test suite (`2,386+` tests), plus an ASan release binary (`RUSTFLAGS="-Z sanitizer=address" cargo +nightly build --release -p qjs-cli --target ...`) running `./scripts/compare-qjs.sh` (all 349 fixtures), `T077-s3a-depth-probe.py`, and representative runs of all Stage 4–7 reviewer fuzzers (`fuzz.py`, `fuzzcb.py`, `recfuzz.py`, `fuzzic.py`, `fuzzcall.py`, `fuzzarith.py`), complementing debug-assertion dual stress (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1`).

---

## 3. Exact Files in Scope, Deletions, and Changed Types/IR/Ops

### 3.1 Files in Scope (By Independent Sub-Step, in Landing Order S8.1 → S8.2 → S8.3)

| Sub-Step | Path | Stage 8 Responsibility |
|---|---|---|
| **S8.1** | `crates/qjs-runtime/src/bytecode/verified_code.rs` (**new**, ~220 lines, sole `#[allow(unsafe_code)]`), `bytecode/mod.rs`, `bytecode/reg_code.rs`, `bytecode/reg_lower.rs`, `bytecode/reg_lower/verify.rs`, `bytecode/vm.rs`, `bytecode/vm/inline_data.rs`, `bytecode/vm/inline_props.rs`, `bytecode/vm/inline_specialized.rs` | (1) Introduce `VerifiedCode` + exhaustive release-mode `verify_memory_bounds` (with trailing terminal sentinel) and lifetime-branded `with_verified_frame` / `VerifiedFrame<'brand>` / `VerifiedInst<'brand>` / `RegIdx<'brand>` / `ConstIdx<'brand>` / `SiteIdx<'brand>` / `PcIdx<'brand>`. (2) Migrate `Vm::dispatch` (`<false>` and `<true>`) and its inline hot helpers (`inline_specialized`, `inline_data`, `inline_props` hot arms) to index `regs`, `code`, `constants`, and `named_get_sites` through `VerifiedFrame<'brand>`, eliminating all `97` `panic_bounds_check` calls, `-48(%rbp)` (`regs.len`) spills, and per-op `code.len` checks. (3) Retain all debug-only semantic checks (`written_ranges`, `ASSIGN_DST` window-ordering) in `verify.rs`. |
| **S8.2** | `crates/qjs-runtime/src/bytecode/global_binding_cache.rs`, `value/layout/version.rs`, `value/object/slot_reads.rs`, `bytecode/vm/inline_data.rs`, `bytecode/vm/inline_specialized.rs`, `bytecode/vm.rs` | (1) Add `fast_layout_epoch: Cell<u64>` and `FAST_GLOBAL_WRITABLE_BIT` to `GlobalBindingCache`; add `LayoutVersion::ordinary_layout_id_and_epoch_in` (accepting BOTH shared `epoch == 0` AND dictionary `epoch >= 1` ordinary layouts in `domain`) and `ObjectRef::load_slot_by_id_epoch_into` / `load_number_by_id_epoch` / `write_slot_by_id_epoch` / `update_number_by_id_epoch`. (2) Populate `fast_*` on `GlobalBindingCache::populate_load` and `populate_store` for dictionary-mode `globalThis` own data properties; route `try_load_into`, `try_load_number`, `with_loaded_value`, `try_store`, and `try_update_number` through this direct `Cell` fast path (zero `self.state.borrow()`, zero `load_prop_cache_cold`). (3) Factor the shared `GlobalBindingCache` fast probe to shrink `try_fast_global_op` (`12,752 B -> <= 6,400 B`). (4) Remove the redundant `try_binary_miss` / `try_binary_const_miss` double-check wrapper hop in `inline_specialized.rs` so `try_add`/`try_sub`/`try_mul`/`try_add_const`/`try_strict_eq_const` call `try_binary_slow` directly on `!fast_ok` and `try_non_number_binary_fast` on non-number (fixing `broad/global_read`!). |
| **S8.3** | `crates/qjs-runtime/src/bytecode/frame_bank.rs`, `bytecode/vm_call.rs`, `bytecode/vm_call_fast.rs`, `bytecode/vm/inline_data.rs`, `bytecode/vm/frame_access.rs` (**ZERO edits to `dispatch::<false>` `'dispatch` header in `vm.rs`!**) | (1) Fix `broad/array_index_of` & heap-overwrite IPC: remove `#[cold]` from `store_slot_drop_cold`/`store_number_slot_drop_cold`/`store_bool_slot_drop_cold`/`store_null_slot_drop_cold`/`clear_slot_drop_cold` (keep `#[inline(never)]`) and flatten `copy_non_number_reg_slot` / `copy_non_number_into_slot` to replace+drop directly without bouncing through `store_slot_drop_cold`. (2) Inline `classify_borrowed_received_upvalue` (`784 B`) back into `try_fast_call_local` / `push_borrowed_leaf_frame`. (3) In `handle_call_or_return_miss` (already OOL outside `'dispatch`), route direct-leaf `Call`/`CallResolved` directly to `try_fast_direct_leaf_call` without the `call_with_discard`/`call_resolved_with_discard` trampoline frame. (4) Specialize `FrameStorage::pop_header` to drop `prefix[0]` `Value::Function` directly without 8-way `drop_value_cold`. (5) Slim `try_captured_cell_load` (`2,848 B`, `#7` dev, `8.5%` `controlflow-recursive`, `5.5–5.8%` `crypto-md5`/`sha1`) to put the `READONLY_UPVALUES`/`DIRECT_MUTABLE_UPVALUES` `BindingCell` fast path first without redundant `slot >= 64` / `HAS_GLOBAL_ROOT` checks on non-global frames. |

### 3.2 Exact Deletions (Zero Dual Paths)

1. **S8.1 deletions**:
   - Raw unchecked-able slice indexing (`regs[...]`, `code.get(pc)`, `constants.get(...)`, `named_get_sites[...]`) inside `Vm::dispatch` and its hot inline helpers (replaced uniformly by `VerifiedFrame<'brand>` — zero fallback non-verified interpreter!).
   - `#[cfg(any(debug_assertions, test))]` gate on the memory-bounds half of `verify_reg_code` (now unconditional in `VerifiedCode::verify`).
2. **S8.2 deletions**:
   - Shared-only restriction on `GlobalBindingCache`'s `Cell` fast fields (which was dead code on dictionary-mode `globalThis`);
   - 6× duplicated inline `GlobalBindingCache` fast-probe expansions inside `try_fast_global_op`;
   - Redundant `try_binary_miss` and `try_binary_const_miss` double-hop wrappers in `inline_data.rs`.
3. **S8.3 deletions**:
   - `#[cold]` attributes on `store_slot_drop_cold` family (keeping `#[inline(never)]`) and the nested `copy_non_number_reg_slot -> store_slot_drop_cold` call hop;
   - Separate `#[inline(never)] classify_borrowed_received_upvalue` hop;
   - Intermediate `call_with_discard` / `call_resolved_with_discard` trampoline hop on direct-leaf `Call`/`CallResolved` inside `handle_call_or_return_miss`;
   - 8-way `drop_value_cold` dispatch for `prefix[0]` `Value::Function` in `pop_header`.

### 3.3 Changed Types / IR / Ops

- **`Value` / `RegInst` / `RegOp` / `FrameHeader` / `CacheData`**: Sizes **unchanged** (`16 / 12 / 1 / 64 / <= 112 B`, compile-time `const _: ()` asserts retained).
- **`RegCode`**: `insts` / `num_locals` / `num_registers` / table lengths sealed inside `VerifiedCode` (same runtime footprint; `0` per-op memory overhead).
- **`GlobalBindingCache`**: Adds one `fast_layout_epoch: Cell<u64>` (`+8 B` per cached global site, cold compile-time allocation).

---

## 4. Complete Invariant Matrix

| Surface | Invariant & Mechanical Proof |
|---|---|
| **Environment & binding model (`docs/design/env-model-rewrite.md`)** | Strictly slot-indexed locals + shared `BindingCell`s; zero name-keyed snapshots. S8.1 preserves all `fast_read_*` / `fast_assign_*` masks and debug `verify_reg_code` destination-ordering checks verbatim. S8.2 preserves `realm_addr` + `realm_generation` guards so lexical global declarations (`let`/`const`/`class`) invalidate cached `globalThis` property slots immediately. |
| **Captured cells** | S8.2's `try_binary_miss` removal routes every captured-local miss directly to `try_binary_slow` (exact same `read_captured_number_inline` + `try_assign_captured_value`). S8.3's slimmed `try_captured_cell_load` and inlined `classify_borrowed_received_upvalue` preserve the exact `warm_captured_cell` predicate and release `BindingCell` borrows before pushing frames or overwriting slots. |
| **`with` / direct-`eval` / `arguments`** | Direct `eval` compiles through `Bytecode::new` → `verify_and_lower` → `VerifiedCode::verify`, so S8.1 covers every `eval` body identically. S8.2's `GlobalBindingCache` fast path still runs strictly behind `meta.can_fast_read_global` / `meta.fast_global_guards` (requiring `!active.has_binding_scope() && !direct_eval_with_stack() && scope_cursor_is_none() && !has_module_imports()`). |
| **Generators & async suspension (`SavedActiveStorage` & shared-stack callbacks)** | When a generator/async function suspends and later resumes via `SavedActiveStorage`, `dispatch` re-enters `with_verified_frame` which re-asserts `regs.len() >= code.num_registers`, `constants.len() >= code.num_constants`, and `pc < code.insts.len()` before any unchecked indexing. S8.3's direct-leaf `Call`/`CallResolved` shortcut in `handle_call_or_return_miss` remains strictly gated on `!func.is_generator && !func.is_async`. |
| **Exceptions & `finally`** | `verify_memory_bounds` proves every `try_handlers` `catch`/`finally`/`end` PC is `< insts.len()`. When any op exits `'dispatch` via miss or throw (`handle_segment_miss` / `unwind_to`), `self.runtime.active_storage.frames[top_idx].pc` is written back from `frame.pc()` identically to `c4a04317`, preserving `try`/`catch`/`finally` and `Error().stack`. |
| **Re-entrancy & stack depth (depth probe)** | S8.1 shrinks `dispatch::<false>` (`<= 18,200 B`, `subq <= 440`); S8.3 removes one OOL call frame on direct-leaf `Call`/`CallResolved` (`call_with_discard` bypassed) and preserves `stack_policy.try_push_js_frame`/`pop_js_frame`. Must pass `T077-s3a-depth-probe.py` `28/28` with `0` lost depth in debug and release vs `c4a04317`. |
| **Runtime-drop teardown (`host.rs`, `gc.rs`)** | `VerifiedCode` holds no GC edges (`Box<[RegInst]>` is plain `Copy` data). `GlobalBindingCache::clear()` clears `fast_layout_epoch` alongside `fast_layout_id`, and `visit_gc_edges` is unchanged. S8.3's `pop_header` `Value::Function` drop uses the same `Rc` / `teardown` path (only skipping the 8-way variant switch when `prefix[0]` is `Value::Function`). |
| **`QJS_FORCE_EVAL_EXPOSURE`** | Under `QJS_FORCE_EVAL_EXPOSURE=1`, `finalize_direct_leaf_push_from_top` forces `ColdFrame` and clears `CLEAN_SIMPLE`; S8.1's bounds verifier is orthogonal to binding exposure; S8.2/S8.3 preserve all `ColdFrame`/`BindingCell` checks. Verified by dual debug stress (`QJS_FORCE_EVAL_EXPOSURE=1` and `0`). |
| **IC invalidation (`docs/design/core-rebuild-objects.md`)** | S8.2's dictionary-mode `GlobalBindingCache` fast guard checks `store.domain().ptr_eq(realm.atoms()) && store.layout_id().get() == expected_id && store.epoch() == expected_epoch` plus `realm_addr` & `realm_generation` (and `FAST_GLOBAL_WRITABLE_BIT` on writes/updates). Every structural mutation to dictionary-mode `globalThis` (add, `delete`, `Object.defineProperty` reconfigure to accessor/read-only, `Object.freeze`/`seal`, `Object.setPrototypeOf`) calls `edit_layout() -> bump_epoch()` (minting a fresh `LayoutId` on `u64::MAX` wrap). `QJS_DISABLE_IC=1` disables `GlobalBindingCache` fast population (`realm.atoms().ic_policy().enabled`), and `QJS_VERIFY_IC=1` remains fully active. |

---

## 5. Expected Payoff Estimates (Grounded in `main` `c4a04317`)

> **Note:** All percentages below are planning estimates derived from the `c4a04317` quiet iMac attribution (`20261205T023654Z-t077-s8-main-profile`) and `01-_b0__.asm` disassembly. **Acceptance is by measurement only** (per-sub-step iMac insns+cycles screens, §6 disassembly checks, 3-block preview, and lead-run formal 30-block + held-out comparisons).

| Sub-Step | Measured Surface (`c4a04317`) | Capture Est. | Expected Dev (10) | Expected Ext (45) | Expected Broad+Sent (31) | Key Cases & Regressions Recovered |
|---|---|---:|---:|---:|---:|---|
| **S8.1 — `VerifiedCode` Unchecked `regs`/`code`/`constants`/`sites` Indexing (`unsafe` + Miri)** | `97× panic_bounds_check`, `104×` `-48(%rbp)` `regs.len` spills (incl. 1/op in dispatch header), per-op `code.len` check, `95×` `regs.ptr` spills across `1,095M` dev ops | ~5.5–7.8 insns/op saved (`~6.0–8.5B` insns) + `~1.8–2.5 KiB` `dispatch` text | **−3.0% to −4.2%** | **−3.5% to −5.5%** | **−4.0% to −6.5%** | Broad universal speedup across all 10 dev, all Kraken/SunSpider/JS3 loops, `empty_loop`, `local_read`, `property_read`, `array_read`, `big.js`, `matter-js`; frees `>= 1.8 KiB` + `%r13` in `dispatch::<false>`. |
| **S8.2 — Dictionary-Mode `GlobalBindingCache` (`fast_layout_epoch`) + `try_fast_global_op` Slimming + `try_binary_miss` Removal** | `try_fast_global_op` (`12.8 KiB`, `38.0%` `bitops-bitwise-and`, `30.0%` `math-partial-sums`, `0.80%` pooled dev) + `try_binary_miss` (`13.0%` of `broad/global_read`) | ~40–60% cut on dictionary global hits + 1 OOL hop removed on captured binary ops (`~1.0–1.5B` dev insns) | **−0.5% to −1.0%** | **−2.0% to −3.5%** | **−1.5% to −2.5%** | **Eliminates `broad/global_read` regression (`1.036× -> <= 0.88×`)**; slashes #1 external `bitops-bitwise-and` (`2.91× -> ~1.9–2.1× NG`) and #6 `math-partial-sums` (`2.02× -> ~1.5–1.6× NG`)! |
| **S8.3 — OOL Direct-Leaf Call/Return Streamlining (Zero `dispatch` Header Edits) + Hot Heap-Slot Drop/Copy Fix** | `call_return_frame_setup` (`10.79%` pooled, `#2` gap pillar `+2,103 ms`) + `try_captured_cell_load` (`1.69%` pooled) + `#[cold] store_slot_drop_cold` (`0.97%` mean, `10.8%` `array_index_of`) + `copy_non_number_reg_slot` (`0.83%`, `7.6%` `array_index_of`) | ~140–220 insns/call saved + removes `#[cold]` heap-slot IPC tax (`~4.5–7.5B` dev insns) | **−2.5% to −4.0%** | **−2.5% to −4.5%** | **−3.0% to −5.0%** | **Eliminates `broad/array_index_of` regression (`1.042× -> <= 0.94×`)**; slashes `controlflow-recursive`, `crypto-md5`/`sha1`, `hash-map`, `plain_function_call`, `method_call`, `captured_read`, `immutable`, `moment`, `meriyah`, `js-yaml`, `lodash`, `matter-js`. |
| **Total Stage 8 Projection (Multiplicative)** | **~75% VM dispatch + global + call + heap-slot surface** | — | **−5.9% to −9.0%** (`0.910–0.941×`) | **−7.8% to −12.9%** (`0.871–0.922×`) | **−8.3% to −13.4%** (`0.866–0.917×`) | **Dev: `1.80× -> ~1.64–1.69× NG`**; **Ext: `1.13× -> ~0.98–1.04× NG` (NG parity!)**; **Broad+Sent: `1.33× -> ~1.15–1.22× NG`**; **Held-out: `< 1.0`**; reverses both public Stage 7 regressions. |

---

## 6. Mandatory x86_64 Release Disassembly Checks

Verified on the iMac against the canonical release binary (`nm` + `objdump -d`) after **each** sub-step (S8.1, S8.2, S8.3) and before formal timing:

| Check | `main` (`c4a04317`) Baseline | Stage 8 Target | How Verified |
|---|---:|---:|---|
| `Vm::dispatch::<false>` text size | 20,048 B | **S8.1: `<= 18,200 B`**; **Final: `<= 19,500 B`** (hard ceiling `21,504 B`) | `objdump -d` span |
| Combined `Vm::dispatch::<false>` + `<true>` | 41,040 B | **`<= 40,000 B`** (hard ceiling `44,032 B`) | `objdump -d` sum |
| `Vm::dispatch::<false>` stack frame (`subq $N, %rsp`) | 440 B | **S8.1–Final: `<= 440 B`** (target `<= 400 B`) | Prologue `subq` |
| `panic_bounds_check` calls in `dispatch::<false>` | 97 | **`<= 8`** (0 for `regs`/`code`/`constants`/`named_get_sites`; only cold/rare non-verified helpers if any) | `objdump -d` grep |
| `regs.len` (`-48(%rbp)`) reload in dispatch loop header | 1/op (`104` total) | **`0`** in dispatch loop header | `objdump -d` check |
| `code.len` compare (`cmpq -288(%rbp), %r12`) in dispatch header | 1/op | **`0`** in dispatch loop header (trailing terminal sentinel) | `objdump -d` check |
| `try_fast_global_op` text size | 12,752 B | **`<= 6,400 B`** (after S8.2 dictionary-mode fast path + factoring) | `objdump -d` span |
| `try_binary_miss` calls in `dispatch::<false>` | 1 (hot miss hop) | **`0`** (deleted in S8.2) | `objdump -d` grep |
| `classify_borrowed_received_upvalue` OOL symbol | 784 B (`#[inline(never)]`) | **Inlined (`0` OOL calls)** (after S8.3) | `nm`/`objdump` |
| `broad/empty_loop` retired insns/iter | 120.1 insns/it | **`<= 105` insns/it** (after S8.1) | iMac screen |
| `broad/local_read` retired insns/iter | 264.2 insns/it | **`<= 235` insns/it** (after S8.1) | iMac screen |
| `size_of::<Value>()`, `RegInst`, `FrameHeader`, `CacheData` | 16 / 12 / 64 / `<= 112` B | **Unchanged** (compile-time `const _: ()` asserts) | Build assert |

---

## 7. Per-Sub-Step iMac Screen Protocol (Instructions AND Cycles Required)

Every Stage 8 sub-step (S8.1, S8.2, S8.3) is screened on the quiet iMac (`scripts/imac-bench.sh run --timing`) with **7 alternating pairs** measuring **BOTH hardware instructions AND cycles** (plus wall context) against the immediately preceding step AND `c4a04317` (`audio-beat-detection` excluded as wall/cycles evidence per Stage 7 Amendment 5):

- **S8.1 Screen Cases**:
  - *Targeted*: `dev/big.js/arith`, `dev/matter-js/simulate`, `dev/lodash/transform`, `dev/meriyah/parse`, `dev/immutable/persistent`, `dev/diff/compare`, `broad/empty_loop`, `broad/local_read`, `broad/branch_arithmetic`, `broad/property_read`, `broad/array_read`, `external/kraken-1.1/imaging-desaturate`, `external/kraken-1.1/audio-fft`, `external/sunspider-1.0/crypto-md5`, `external/jetstream3-js-subset/hash-map`.
  - *Unaffected controls (must stay `<= 1.005×` insns and within noise on cycles)*: `broad/string_slice`, `broad/object_allocation`, `broad/array_allocation`, `dev/papaparse/csv`.
- **S8.2 Screen Cases**:
  - *Targeted*: `broad/global_read` (must reverse `<= 0.90×` insns and wall vs `c4a04317`), `external/sunspider-1.0/bitops-bitwise-and` (target `<= 0.80×`), `external/sunspider-1.0/math-partial-sums` (target `<= 0.85×`), `dev/moment/dates`, `dev/meriyah/parse`, `dev/js-yaml/document`, `dev/lodash/transform`, `broad/captured_read`.
  - *Unaffected controls*: `broad/empty_loop`, `broad/local_read`, `broad/property_read`, `broad/array_write`, `dev/big.js/arith`.
- **S8.3 Screen Cases**:
  - *Targeted*: `broad/array_index_of` (must reverse `<= 0.95×` wall/cycles vs `c4a04317`), `broad/plain_function_call`, `broad/method_call`, `broad/many_locals_call`, `broad/captured_read`, `sentinel/recursive_call_tree`, `external/sunspider-1.0/controlflow-recursive`, `external/sunspider-1.0/crypto-md5`, `external/sunspider-1.0/crypto-sha1`, `external/jetstream3-js-subset/hash-map`, `dev/immutable/persistent`, `dev/lodash/transform`, `dev/moment/dates`, `dev/meriyah/parse`, `dev/js-yaml/document`, `dev/matter-js/simulate`.
  - *Unaffected controls (verifying zero `dispatch` header perturbation!)*: `broad/empty_loop`, `broad/local_read`, `broad/property_read`, `broad/array_write`, `dev/big.js/arith`.

**Gate**: A sub-step passes only if its targeted-case geomean is **`< 1.000` on BOTH instructions AND cycles**, unaffected controls show no real regression, and §6 disassembly checks pass. Otherwise repair once within the sub-step or revert that sub-step before proceeding.

---

## 8. Risks & Mitigations & Sub-Step Landing Sequence

### 8.1 Risks & Mitigations

| Risk | Mitigation |
|---|---|
| **S8.1: An opcode operand misses `verify_memory_bounds` or an aliased `reg_pair_mut` creates UB** | `verify_memory_bounds` is an exhaustive `match inst.op` (zero wildcard). Every `unsafe` block has a `debug_assert!` checking the exact bound/disjointness. `reg_pair_mut` checks `a.0 != b.0`. Verified by Miri (`verified_code::miri_tests` including adversarial malformed `RegInst`s), ASan across full tests + fuzzers, and dual debug stress. |
| **S8.1: Release-mode `verify_memory_bounds` adds measurable compile-time overhead on parser/eval-heavy workloads** | `verify_memory_bounds` is a single linear pass over `insts` (~3–5 ns/inst, < 0.05% of compile time, zero heap allocations). Screen `dev/meriyah/parse` and `broad/eval_script` (if present) / `parser_compile` share to confirm neutral compile cost. |
| **S8.1: LLVM fails to keep `regs.ptr` or `code.ptr` in `%r13` after deleting `regs.len`** | Verify `01-_b0__.asm` directly in §6 disassembly check (confirming `panic_bounds_check <= 8`, `0` `regs.len`/`code.len` in dispatch header, and `dispatch::<false> <= 18,200 B`). |
| **S8.2: Dictionary-mode `GlobalBindingCache` fast path misses a `globalThis` structural invalidation (delete, defineProperty accessor/readonly, freeze, prototype change, lexical shadowing)** | Guard checks ALL 5 conditions: `expected_id != 0`, `realm_addr`, `realm_generation` (lexical shadowing), `store.domain().ptr_eq(realm.atoms())`, `store.layout_id().get() == expected_id && store.epoch() == expected_epoch` (plus `FAST_GLOBAL_WRITABLE_BIT` on writes/updates). Every structural edit calls `edit_layout() -> bump_epoch()`. Add targeted tests for every mutation + cross-realm + `QJS_VERIFY_IC=1` + `fuzzic.py`. |
| **S8.3: Removing `#[cold]` from `store_slot_drop_cold` or touching `handle_call_or_return_miss` perturbs `dispatch::<false>` layout** | S8.3 makes **zero edits to `dispatch::<false>`'s `'dispatch` header**; `store_slot_drop_cold` keeps `#[inline(never)]` so `dispatch::<false>` text stays unchanged (`<= 19,500 B`). Gate on unaffected loop controls (`empty_loop`, `local_read`, `property_read`, `array_write`, `big.js`) on both instructions and cycles! |

### 8.2 Sub-Step Landing Sequence (Each Compiling, `check-touched`-Green, Separately Screened)

1. **S8.1 — `VerifiedCode` & Lifetime-Branded Unchecked VM Indexing**:
   - Create `crates/qjs-runtime/src/bytecode/verified_code.rs` (`#[allow(unsafe_code)]`, ~220 lines), wire `verify_and_lower` → `VerifiedCode::verify`, migrate `dispatch` + inline hot helpers to `VerifiedFrame<'brand>`.
   - Add `verified_code::miri_tests` (valid, malformed-rejection, `reg_pair_mut`, suspend/resume, trailing sentinel) and run **Miri** + **ASan** + `./scripts/check-touched.sh`.
   - *Gate*: §6 disasm (`dispatch::<false> <= 18,200 B`, `panic_bounds_check <= 8`, `0` `regs.len`/`code.len` in dispatch header), §7 S8.1 iMac insns+cycles screen.
2. **S8.2 — Dictionary-Mode `GlobalBindingCache` Fast Path & `try_binary_miss` Hop Removal**:
   - Add `fast_layout_epoch` + `FAST_GLOBAL_WRITABLE_BIT` + dictionary-mode slot reads/writes/updates on `ObjectRef`, slim `try_fast_global_op` (`<= 6,400 B`), delete `try_binary_miss`/`try_binary_const_miss` wrapper hops.
   - Add focused tests: global `var` read/write/update + `delete` + `Object.defineProperty` (readonly, getter/setter, non-configurable) + `Object.freeze(globalThis)` + `let`/`const` lexical shadowing + cross-realm `globalThis` + captured global `var` in `Add`/`Sub`/`Mul`.
   - *Gate*: §6 disasm (`try_fast_global_op <= 6,400 B`, `0` `try_binary_miss`), §7 S8.2 iMac insns+cycles screen (confirm `broad/global_read <= 0.90×`, `bitops-bitwise-and <= 0.80×`, `math-partial-sums <= 0.85×`).
3. **S8.3 — OOL Direct-Leaf Call/Return Streamlining & Hot Heap-Slot Drop/Copy Fix**:
   - Remove `#[cold]` from `store_slot_drop_cold` family, flatten `copy_non_number_reg_slot`, inline `classify_borrowed_received_upvalue`, bypass `call_with_discard`/`call_resolved_with_discard` inside `handle_call_or_return_miss`, specialize `pop_header` `Value::Function` drop, slim `try_captured_cell_load`.
   - Add focused tests: recursive `Call`/`CallResolved`/`CallLocal` with `QJS_POISON_RELEASED_SCOPES=1` & `QJS_FORCE_EVAL_EXPOSURE=1`, heap-slot overwrites (`Array`/`Object`/`Function`/`String`) refcount drop accounting, generator/async interleaved calls.
   - *Gate*: `T077-s3a-depth-probe.py` debug & release (`28/28`, `0` lost depth vs `c4a04317`), §6 disasm (`dispatch::<false> <= 19,500 B`, `subq <= 440`), §7 S8.3 iMac insns+cycles screen (confirm `broad/array_index_of <= 0.95×` wall/cycles and zero control regressions).
4. **S8.4 — 3-block iMac preview (`t077-s8-preview` vs `c4a04317`), at most 1 repair round if needed, full §9.2 correctness + Miri + ASan gates, & T077 resume update** (lead runs formal 30-block and held-out).

---

## 9. Case Inventories, Correctness Gates, Attempt Budget, and Aggregate Rule

### 9.1 Case Inventories

- **Development lane (10 cases, `benchmarks/development-preview.json`)**: `lodash/transform`, `meriyah/parse`, `immutable/persistent`, `moment/dates`, `diff/compare`, `papaparse/csv`, `js-yaml/document`, `big.js/arith`, `matter-js/simulate`, `graphlib/paths`.
- **External lane (45 cases, `benchmarks/external-corpora.json`)**: JetStream3 JS subset (5), Kraken 1.1 (14), SunSpider 1.0 (26).
- **Broad microbenchmark lane (25 cases, `benchmarks/manifest.json`)** & **Generic sentinel lane (6 cases, `benchmarks/generic-sentinels-manifest.json`)**: combined with development and external for the equal-case selection portfolio (86 public cases total).
- **Held-out lane (`benchmarks/held-out/`)**: acceptance-only; never read, listed, run, or profiled during development; evaluated solely by the lead on the frozen candidate.

### 9.2 Correctness Gates (All Required Before Formal Timing)

1. **Verifiers & `unsafe` hygiene**: `VerifiedCode::verify` (`verify_memory_bounds` unconditional in release + debug), `reg_lower/verify.rs` (debug/test), `QJS_VERIFY_BINDINGS=1`, `QJS_VERIFY_IC=1`, `QJS_POISON_RELEASED_SCOPES=1`, and clippy with `unsafe_code = "deny"`, `unsafe_op_in_unsafe_fn = "deny"`, `clippy::undocumented_unsafe_blocks`, `clippy::missing_safety_doc`.
2. **Miri & ASan**: Miri on `verified_code` + `reg_lower` tests (`MIRIFLAGS="-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check"`); ASan on full `qjs-runtime` test suite + `compare-qjs.sh` + depth probe + fuzzers (§2.3).
3. **`./scripts/check.sh`**: fmt, clippy (default / `agents` / `perf-counters`), `agents` & `perf-counters` tests, full workspace tests, benchmark-tool tests, context & file-size checks, Test262 subset.
4. **`./scripts/compare-qjs.sh`** (default and `QJS_DISABLE_IC=1`, debug and release): `349/349` pass.
5. **Complete configured Test262 `--all --exact`** (`QJS_CLI_PROFILE=release QJS_AGENTS=1`): **42,672 / 42,672 pass**, 0 fail, 0 timeout, 0 not-run, 0 actionable gaps vs QuickJS-NG; append to `docs/conformance/burndown.jsonl` if counts change.
6. **Depth probe**: `tasks/diagnostics/T077-s3a-depth-probe.py` debug & release against `c4a04317`: **28/28 pass**, **0 `stack-abort`**, **0 lost depth**.
7. **Differential fuzzing** (all against `c4a04317`, plus QuickJS-NG where supported):
   - `tools.binding_fuzz.run` (8,000 seeds = 2,000 × 4 profiles, 6 modes): **0 REGR / 0 INCONS / 0 CHANGED / 0 crashes/timeouts**.
   - Stage 4 reviewer corpus (`/Users/qingyingliu/Code/co-work-space/tmp/t077-s4-review/`: `callmatrix.js`, `cmpmatrix*.js`, `tdzmany.js`, `many.js`, `fuzz.py` 7,500 seeds, `fuzz2.py` 3,000 seeds): **0 diffs/crashes**.
   - Stage 5 reviewer fuzzers (`/Users/qingyingliu/Code/co-work-space/tmp/t077-s5-review/`: `fuzzcb.py` 5,000 rel + 2,000 dbg seeds, `recfuzz.py` 3,000 seeds): **0 diffs/crashes**.
   - Stage 6 reviewer fuzzers (`/Users/qingyingliu/Code/co-work-space/tmp/t077-s6-review/`: `fuzzic.py` 6,000 rel + 2,000 dbg seeds, `fuzzcall.py` 6,000 rel + 2,000 dbg seeds): **0 head-vs-base diffs/crashes**.
   - Stage 7 reviewer fuzzers (`/Users/qingyingliu/Code/co-work-space/tmp/t077-s7-review/`: `fuzzarith.py` 6,000 rel + 2,000 dbg seeds, `myfuzz.py` 3,000 seeds): **0 head-vs-base diffs/crashes**.
8. **Dual debug stress**: `cargo test -p qjs-runtime` with `QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1`, both **with** `QJS_FORCE_EVAL_EXPOSURE=1` and **without** it.
9. **0-warning release build** (`RUSTFLAGS="-D warnings" cargo build --release --workspace`) and §6 x86_64 release disassembly audit.

### 9.3 Aggregate Rule & Attempt Budget

- **Payoff stage rule**: Stage 8 is a **payoff stage**. Under the formal 30-block iMac protocol + held-out acceptance run by the lead, **all four formal aggregates** — **development geomean**, **external aggregate**, **equal-case selection portfolio**, and **held-out geomean** — must be **`< 1.0`** vs `main` (`c4a04317`), with cumulative Rust/NG ratios also reported. Local per-case and RSS limits (`1.10×` case / `1.05×` geomean) are diagnostic reports, not vetoes when all four overall aggregates improve.
- **Attempt budget**: **One implementation pass (S8.1 → S8.2 → S8.3) plus at most one repair round** if a sub-step screen, 3-block preview, disassembly gate, or lead review finds a localized regression or defect. If Stage 8 still fails to beat `c4a04317` on all four formal aggregates, stop and source-revert to `c4a04317` rather than retaining dual paths.

---

## 10. Written Migration Plan for Stage 9 (`T077 S5`): Opaque 8-Byte NaN-Boxed `Value` + Custom `HeapHeader` + `Int32`

Because our workspace audit counted **`11,855` `Value::<Variant>` sites across `380` files** (`5,319` in 213 production files + `6,536` in 190 test files; `2,623` `Value::Number`, `3,047` `Value::String`, `1,641` `Value::Boolean`, `1,502` `Value::Undefined`, `837` `Value::Object`, `717` `Value::Function`, `390` `Value::Array`, `388` `Value::Null`, `221` `Value::Proxy`, `184` `Value::Set`, `182` `Value::Map`, `123` `Value::BigInt`) plus 8 distinct `Rc<*Data>` / `Weak<*Data>` types wired into `gc.rs` and `teardown.rs`, this change is scoped as its own dedicated **Stage 9 (`T077 S5`)** (estimated payoff: **`~16–22B` dev insns, `~10–14%` dev wall**):

1. **Exact Layout, `size_of`, and Tagging Scheme**:
   - **Qualified 64-bit little-endian targets (`x86_64`, `aarch64` with `<= 48`-bit user VA)**: `Value` is a private, non-`Copy`, **8-byte** owning word (`size_of::<Value>() == 8`, `size_of::<Option<Value>>() == 8` via reserved empty/niche tag `0xfff8_0000_0000_0000`? Note: `NonZeroU64` / custom non-zero tag encoding guarantees `Option<Value>` stays 8 bytes!).
     - IEEE-754 `f64` (non-NaN or canonical quiet NaN `0x7ff8_0000_0000_0000`): stored directly when `(bits & 0xfff8_0000_0000_0000) != 0xfff8_0000_0000_0000` (all non-canonical NaNs canonicalized to `0x7ff8_0000_0000_0000` on boxing; `-0.0` preserved verbatim as `0x8000_0000_0000_0000`!).
     - Negative quiet-NaN tag space (`top 13 bits = 1`, `0xfff8_... .. 0xffff_...`, 3-bit major tag in bits `48..50`):
       - `tag = 0` (`0xfff8_0000_xxxx_xxxx`): **`Int32(i32)`** (low 32 bits = two's-complement `i32`; `-0.0` is **never** encoded as `Int32(0)` — it stays `f64(-0.0)`!).
       - `tag = 1` (`0xfff9_0000_0000_000x`): **Immediates** (`0 = Undefined`, `1 = Null`, `2 = Boolean(false)`, `3 = Boolean(true)`).
       - `tag = 2` (`0xfffa_pppp_pppp_pppp`): **Heap pointer** (`NonNull<HeapHeader>`, low 48 bits, `align >= 8`; exact heap kind `String | Object | Array | Function | Map | Set | Proxy | BigInt` stored in `HeapHeader::kind: u8`, or split `tag 2 = Object/Array/Function/String` fast-discriminated via 3 bits `2..=7` with cold `Map`/`Set`/`Proxy`/`BigInt` sharing `tag = 7` + header `kind` — keeping `is_primitive` a single unsigned compare `bits < HEAP_TAG_BASE`!).
   - **Target qualification & unsupported-target fallback**: Compile-time `#[cfg(all(target_pointer_width = "64", target_endian = "little", any(target_arch = "x86_64", target_arch = "aarch64")))]` selects the 8-byte NaN-boxed representation; all other targets (32-bit, big-endian, >48-bit VA) select a **compile-time portable 16-byte tagged `struct Value`** (`tag: u8` + `union { f64, i32, bool, NonNull<HeapHeader> }`) behind the exact same `value/repr/` API — **never** a runtime dual representation! On packed 64-bit builds, every heap allocation verifies `(addr >> 48) == 0` before encoding, returning a structured engine-limit `RuntimeError` (never truncating or masking high bits).
2. **`Int32` Semantics (NaN / `-0.0` / Overflow)**:
   - `Value::number(f64)` encodes exact `i32` values **except `-0.0`** as `Int32(i)` (specifically: `f.to_bits() != (-0.0_f64).to_bits() && (f as i32) as f64 == f`), preserving `-0.0`, `NaN` (canonicalized), `±Infinity`, and non-integer/out-of-range doubles as `f64`!
   - Integer `+`, `-`, `*` use `checked_add`/`checked_sub`/`checked_mul` (or `i64` fast path) and promote to `f64` on overflow (and `0 * -1` → `-0.0` `f64`!); bitwise ops (`&`, `|`, `^`, `<<`, `>>`, `~`) execute directly on `Int32` in 1 instruction with zero `cvttsd2si` / `to_int32_number_slow`!
   - `array_index_from_value` checks `Int32(i) if i >= 0` in 2 instructions instead of 25!
   - `SameValue` (`Object.is`) distinguishes `Int32(0)` from `f64(-0.0)` and `NaN` from `NaN`; `StrictEq` (`===`) equates `Int32(0)` with `f64(-0.0)` and `Int32(i)` with `f64(i as f64)`.
3. **Custom `HeapHeader`, Refcount/Ownership, `Clone`/`Drop`, Panic-Safety, & Pointer Provenance**:
   - `#[repr(C)] struct HeapHeader { strong: Cell<u32>, weak: Cell<u32>, kind: u8, flags: u8, gc_state: u16, drop_fn: unsafe fn(NonNull<HeapHeader>) }` (**16 bytes**, aligned to `>= 8`, offset `0` in every `#[repr(C)] struct HeapBox<T> { header: HeapHeader, payload: T }`).
   - **Provenance-preserving APIs (zero int-to-ptr casts of guessed `Rc` layouts!)**: Never cast a `usize` integer back to `*mut HeapHeader` on Miri/CHERI-style strict provenance! On packed 64-bit targets, store `NonNull<HeapHeader>` using `strict_provenance` (`ptr.map_addr(...)` / `with_exposed_provenance` ONLY if needed, or even better: store the raw `NonNull<HeapHeader>` in a `#[repr(C)] union RawWord { bits: u64, ptr: *mut HeapHeader }`? Note: masking the tag into the top 16 bits of a pointer using `ptr.map_addr(|a| tag_bits | a)` and unmasking via `ptr.map_addr(|a| a & LOW_48_MASK)` **preserves exact Rust pointer provenance under `-Zmiri-strict-provenance`!** — verified directly under Miri!).
   - **`Clone` / `Drop` & unwind panic-safety**: `Value::clone` checks `is_heap()` (1 compare); if heap, increments `header.strong` (`checked_add(1)` aborting on `u32::MAX`, **2 inline insns**!). `Value::drop` checks `is_heap()`; if heap, decrements `header.strong` (**3 inline insns**), and only when `strong == 0` invokes cold `drop_heap_slow(ptr)` which runs `header.drop_fn` (calling iterative `teardown` and tombstoning payload while `weak > 0`, freeing the allocation when `weak == 0`). Because `Value` is non-`Copy` and owns its count via RAII `Drop`, any panic unwind automatically decrements every live `Value` with zero leaks and zero double-frees!
   - **GC tracing & weak references**: `HeapRc<T>` and `HeapWeak<T>` replace `Rc<*Data>` / `Weak<*Data>` for all 8 JS payload types, exposing `strong_count()`, `upgrade()`, `ptr_eq()`, and `address()` identically to `gc.rs` and `WeakTarget` (so `gc.rs`'s Bacon-Rajan trial-deletion and ephemeron algorithm requires zero algorithmic changes, only swapping `Rc`/`Weak` for `HeapRc`/`HeapWeak`!).
4. **Zero-Dual-Representation Staged Migration Plan (Stage 9 Sub-Steps)**:
   - **S9.1 (Mechanical facade migration, enum unchanged, neutral gate)**: Extend `value/access.rs` with zero-cost borrowed `ValueView<'a>` (`match value.view()`) + constructors (`Value::number`, `Value::int32`, `Value::object`, ...); mechanically migrate all `11,855` `Value::<Variant>` sites across `380` files off direct enum matching onto `value/access.rs` (one crate-wide clean commit series; enum stays `16 B` so every gate passes identically at `1.00×`).
   - **S9.2 (Custom `HeapRc<T>` / `HeapWeak<T>` + `HeapHeader`, Miri-verified)**: Introduce `crates/qjs-runtime/src/value/heap_rc.rs` (`#[allow(unsafe_code)]`), swap the 8 payload wrappers (`ObjectRef`, `ArrayRef`, `Function`, `JsString`, `MapRef`, `SetRef`, `ProxyRef`, `BigIntRef`) from `std::rc::Rc`/`Weak` to `HeapRc`/`HeapWeak`, verify with Miri + ASan + full `gc.rs`/`teardown` cycle/ephemeron/weak suites (already delivers uniform `Clone`/`Drop`!).
   - **S9.3 (Switch `value/repr/` to 8-byte NaN-boxed `Value` + `Int32`)**: Flip `Value` inside `value/repr/` to the 8-byte NaN-boxed representation (with compile-time 16-byte portable fallback) + `Int32` fast paths in `dispatch::<false>`, `array_index_from_value`, and bitwise ops. **Delete** the old `enum Value` in the same commit (zero dual representation!).
   - **`dispatch::<false>` budget in Stage 9**: Halving `Value` (`16 B -> 8 B`) and removing `Value::clone`/`drop_in_place::<Value>` switches shrinks stack frame and `shll $4 -> shll $3`; adding `Int32` fast branches in `Add`/`Sub`/`Mul`/`CmpLtJumpFalse` stays inside the `21,504 B` / `subq <= 440` budget by using the `~2 KiB` freed by S8.1 and outlining `f64` fallback arithmetic from `Int32`-hot arms when needed.
   - **Miri + ASan for Stage 9**: `MIRIFLAGS="-Zmiri-strict-provenance -Zmiri-tree-borrows"` on `value/heap_rc.rs` and `value/repr/` (bit patterns, `-0.0`, NaN canonicalization, `Int32` boundaries, `Clone`/`Drop`/unwind, `HeapWeak` tombstone & reuse, `JsString` COW uniqueness, deep iterative drop, high-address rejection), plus ASan/UBSan across Test262, `compare-qjs.sh`, and all fuzzers.

---

## Lead Amendments

Accepted by the lead with the following amendments (applies to implementation without rewriting §§1–10):

1. **Register-stack movement hazard (`FrameStorage::registers` reallocation) & structural `'brand` scope**:
   - **Why nothing inside `'dispatch` can move `FrameStorage::registers` or re-enter JS**: At segment entry, `self.runtime.active_storage.registers.split_at_mut(base)` exclusively borrows `registers` as `prefix: &[Value]` and `regs: &mut [Value]`, while `header` borrows `self.runtime.active_storage.frames[top_idx]`. Neither `self`, `&mut self.runtime`, nor `&mut self.runtime.active_storage` is accessible inside `with_verified_frame` or any helper it calls (`inline_data::*`, `inline_props::*`, `inline_specialized::*`, `vm_fast_native::try_fast_native_slice_call_in_regs`, `vm_call::try_guarded_math_unary_in_regs`, `vm_literals::try_new_*_in_regs`, `vm_ops::for_in_ordinary_property_is_enumerable`, `frame_bank::*`). Dropping an overwritten `Value` runs Rust `Rc` teardown only (never JS callbacks or `RuntimeServices` access).
   - **Complete inventory of operations that can push a frame, grow `FrameStorage`, call into JS, run a getter/setter/Proxy trap, resume a generator, or unwind — and branded-frame liveness**:
     - **Calls & constructors (`Call`, `CallResolved`, `CallLocal`, `CallGlobal`, `New`, `CallDirectEval`, `CallSpread`, `CallDirectEvalSpread`, `CallResolvedSpread`, `NewSpread`, `SuperCall`, `SuperCallSpread`)**: Only pure callback-free native builtins run inline via `try_fast_native_slice_call_in_regs` / `try_guarded_math_unary_in_regs` (zero `RuntimeServices` access, zero frame pushes). Every JS callee, constructor, proxy/bound/callback native, spread, or throwing coercion executes `break 'dispatch false`, exiting `with_verified_frame`. **Branded frame is structurally dead** before `try_fast_call_local`, `call_with_discard`, `call_resolved_with_discard`, `handle_call_or_return_miss`, or `handle_segment_miss` runs.
     - **Returns (`Return`)**: Always executes `break 'dispatch false`. **Branded frame is structurally dead** before `try_fast_return_to_caller` / `inline_return` pops or clears frames.
     - **Property reads/writes, getters, setters, Proxy traps, coercions (`GetProp*`, `GetThis*`, `GetMethod*`, `SetProp*`, `GetPrivate`, `SetPrivate`, `PrivateIn`, `DeleteProp`, `Super*`, `ToPropertyKey*`, `ToString`, `ToNumeric`, `DefineObjectProperty`, `CopyObjectSpread`, `EnumerateKeys`, `ForInKeyIsEnumerable`)**: Only callback-free own-data / dense-array / prototype-constant / typed-array / primitive fast paths execute inside `'dispatch`. Every accessor, Proxy trap, `ToPrimitive`, prototype mutation, or throw misses and executes `break 'dispatch false`. **Branded frame is structurally dead** before `handle_segment_miss` enters `op_*`.
     - **Globals, lexicals, `with`, `eval`, `BindingBoundary` (`LoadGlobal`, `StoreGlobal*`, `StoreLocalOrGlobalSloppy`, `UpdateGlobal`, `BinaryGlobal`, `CompareGlobalConstJumpFalse`, `LoadLocal*`, `StoreLocal`, `AssignLocal`, `StoreConstLocal`, `ClearLocal`, `LoadThis`, `TypeofGlobal`, `DeleteIdent`, `*With`, `BindingBoundary`, `FreshIterationScope`, `FunctionPrologueEnd`)**: Any global getter/setter/Proxy, TDZ error, `with` lookup, scope-cursor change, or `ColdFrame` allocation misses and executes `break 'dispatch false`. **Branded frame is structurally dead** before `handle_segment_miss` runs `run_binding_boundary` or slow binding handlers.
     - **Arithmetic / Unary / Update / Comparison coercions (`Binary`, `Add`, `Sub`, `Mul`, `BinaryConst`, `AddConst`, `StrictEqConst`, `Unary`, `Update`, `UpdateLocal`, `Compare*`, `Cmp*`, `RequireObjectCoercible`, `RequireCallable`)**: Any `valueOf`/`toString`/`Symbol.toPrimitive`/`Symbol.hasInstance` or `TypeError` misses and executes `break 'dispatch false`. **Branded frame is structurally dead** before `handle_segment_miss`.
     - **Generators, async, iterators, `using` disposal, `import()` (`Yield`, `Await`, `YieldDelegate`, `Get*Iterator`, `*Iterator*`, `NewArray` spread, `ExtendArray`, `*Disposable*`, `Dispose*`, `ImportCall`)**: None execute inside `'dispatch` (only pure dense `NewArray` without spreads/elisions runs inline); all execute `break 'dispatch false`. **Branded frame is structurally dead** before generator suspend/resume (`SavedActiveStorage`) or protocol calls.
     - **Exceptions, `try`/`catch`/`finally`, unwind, & interrupts (`Throw`, `ThrowReferenceError`, `EnterTry`, `ExitTry`, `BeginFinally`, `EndFinally`, `AbruptJump`, `Unreachable`, backedge interrupt)**: All execute `break 'dispatch false` (or `break 'dispatch true` on interrupt). **Branded frame is structurally dead** before `poll_interrupt_slow()?`, exception handling, or `unwind_to`.
   - **Structural enforcement**: `with_verified_frame` uses a rank-2 invariant lifetime `impl for<'brand> FnOnce(VerifiedFrame<'brand, 'r, 'c>) -> R` borrowing `regs: &'r mut [Value]`. Rust rejects at compile time both (a) escaping any branded frame/index/instruction out of the segment closure and (b) accessing `self.runtime.active_storage` inside the closure.
   - **Debug pointer/length invariant**: `with_verified_frame` records `(regs.as_ptr(), regs.len())` at entry and checks via `debug_assert!` that both are unchanged across the branded scope (and on debug unchecked accesses).
   - **Miri storage-growth test**: Miri's Tree Borrows suite includes a test that exits `with_verified_frame`, forces `Vec<Value>` reallocation to a new address, and re-enters `with_verified_frame`.
2. **Verifier soundness & negative testing**:
   - Adversarial malformed-`RegInst` tests (out-of-range `a`/`b`/`c`, bad const/site/cache/jump indices, `b + argc` overflow, `NO_REG` misuse, missing terminal op) run in **both debug and release** (`cargo test --release`) and assert `VerifiedCode::verify` rejects before any unchecked access.
   - Add a deterministic randomized verifier fuzzer that mutates fields of valid `RegInst`s, runs `VerifiedCode::verify`, and asserts it either rejects cleanly or executes without tripping any `debug_assert!`; run in debug and under ASan and report seed count.
   - Leave any `RegOp` without a complete bounds proof on the checked path and report which ops, if any, stayed checked.
3. **Compile-time cost of the unconditional verifier**: Measure instructions and wall on `dev/meriyah/parse` and a many-small-functions compile workload before and after S8.1; keep `verify_memory_bounds` single-pass, zero-allocation, and never optional.
4. **S8.1 must earn the `unsafe`**: If S8.1 saves less than ~1.5% on the development lane (or fails to beat 1.000 on both instructions and cycles on its targets), revert S8.1 and keep S8.2 + S8.3.
5. **S8.3 `#[cold]` removal controls**: Screen `broad/empty_loop`, `broad/property_read`, and `broad/array_write` on both instructions and cycles; keep zero edits to the `'dispatch` header.
6. **S8.2 invalidation tests**: Use the exact `RefCell`-state invalidation plus epoch; add tests for builtin deleted from `globalThis`, global redefined as accessor or made non-writable after warmup, `let`/`const` shadowing a cached global, `Object.freeze(globalThis)`, and a dictionary slot recycled after `delete` + re-add.
7. **Gates & scope**: Miri with `-Zmiri-strict-provenance -Zmiri-tree-borrows`, ASan across `qjs-runtime` tests + release `compare-qjs.sh` + depth probe + representative reviewer fuzzers, full `check.sh` with `unsafe` lints; report what Miri and ASan could not cover. Run one 3-block iMac preview (`t077-s8-preview` vs `c4a04317`) and stop if dev, ext, or broad+sentinel is >= 1.0 (lead runs formal and held-out). Never push to `origin`.

---

## Stage 8 Implementation Receipts

Branch `agent/t077-exec-core-s8/agy` atop `main` `c4a04317` (freeze `e35c1c6c`, amendments `a3774111`). Per Amendments 4 and 8, S8.1 and S8.2 each received 1 implementation + 1 repair round and were cleanly reverted when they failed to beat `1.000` on their screen targets; S8.3 landed after 1 repair round plus a debug-depth fix, leaving **zero `unsafe` code** in `qjs-runtime`.

### 1. Sub-step Commits & iMac Screens (7-pair medians vs `c4a04317`)

Note: on iMac screens after `t077-s81-screen`, `tools.benchmark.cycle_trust` marked the cycle counter as not tracking wall clock (`cycles = n/a`), so instructions and wall time governed decisions.

| Sub-step | Commits | iMac Screen Job | Targets (insns / cycles / wall) | Controls (insns / cycles / wall) | Outcome |
| --- | --- | --- | --- | --- | --- |
| **S8.1 initial** | `1f80add6` | `20261205T032714Z-t077-s81-screen` | Dev (10): `1.0931×` / `1.0733×` / `1.0903×`; Extra (9): `1.1132×` / `1.0901×` / `1.1749×` (`empty_loop` `1.2001×` insns) | 3 alloc/string controls: `1.0471×` / `0.9377×` / `1.0366×` | Repaired (`VerifiedOp` double switch + uninlined closure + 24 B cursor) |
| **S8.1 repair** | `e8f0ba50` | `20261205T035535Z-t077-s81-r1-screen` | Dev (10): `1.0495×` / `n/a` / `1.0312×` (`meriyah/parse` `1.0528×` / `n/a` / `1.0344×`; all 10 cases `+3.27%`..`+7.22%` insns) | — (halted on extra-case typo after dev failed Amendment 4) | **Reverted (`592936a9`)** per Amendments 4 & 8: transparent 12 B `VerifiedInst` + 16 B `VerifiedCursor` + inlined `VerifiedSegmentRunner` still added `FetchStep` sentinel check + `pc * 12` recomputation + segment-entry guards |
| **S8.2 initial** | `48094ee7` | `20261205T041205Z-t077-s82-screen` | 7 targets: `1.0097×` / `n/a` / `1.0092×` (`global_read` `0.8970×` / `0.8725×`, `captured_read` `0.9790×` / `0.9753×`, `bitops-bitwise-and` `1.1366×`, `math-partial-sums` `1.0754×`) | 4 controls: `1.0075×` / `n/a` / `0.9999×` (`local_read` `1.0303×` insns from `dispatchKb0 +167 B`) | Repaired (stale `fast_layout_epoch` on `RealmCell` globals + `dispatchKb0` growth) |
| **S8.2 repair** | `349a6bca` | `20261205T042345Z-t077-s82-r1-screen` | 7 targets: `1.0150×` / `n/a` / `1.0138×` (`global_read` `0.9787×` / `0.9439×`, `captured_read` `0.9942×`, `bitops-bitwise-and` `1.1059×` / `1.1116×`, `math-partial-sums` `1.0454×` / `1.0456×`) | 4 controls: `1.0000×` / `n/a` / `0.9935×` (`dispatchKb0` exact `20,040 B`) | **Reverted (`9780b942`)** per Amendments 4 & 8: `fast_layout_epoch` on `BindingKind::ObjectStorage` caused permanent stale-epoch misses whenever later `var` declarations bumped `globalThis`'s dictionary epoch |
| **S8.3 initial** | `8b711e26` | `20261205T043549Z-t077-s83-screen` | 16 targets: `0.9790×` / `n/a` / `0.9718×` | 5 Amendment 5 controls: `1.0006×` / `n/a` / `1.0228×` (`broad/array_write` **`1.1034×` wall** at `1.0029×` insns) | Repaired (removing `#[cold]` flipped LLVM `is_primitive()` branch probability) |
| **S8.3 repair + debug-depth fix** | `1fa1056e`, `7613b6b8` | `20261205T044536Z-t077-s83-r1-screen` (on `1fa1056e`) | 16 targets: **`0.9855×`** / `n/a` / **`0.9759×`** (`recursive_call_tree` `0.9602×`/`0.8841×`, `controlflow-recursive` `0.9583×`/`0.9573×`, `method_call` `0.9691×`/`0.9660×`, `crypto-sha1` `0.9736×`/`0.9699×`, `captured_read` `0.9848×`/`0.9777×`, `many_locals_call` `0.9960×`/`0.9400×`, `array_index_of` `1.0072×`/`0.9982×`) | 5 Amendment 5 controls: **`1.0000×`** / `n/a` / **`0.9974×`** (`empty_loop` `1.0000×`/`1.0388×`, `local_read` `1.0000×`/`1.0057×`, `property_read` `1.0000×`/`0.9719×`, **`array_write` `1.0000×`/`0.9716×`**, `big.js/arith` `1.0001×`/`1.0003×`) | **Kept** (zero edits to `vm.rs` / `'dispatch` header; `7613b6b8` restored debug recursion depth on `call_resolved_with_discard_fallback`, turning `-6` into `+55..+60` debug frames) |

### 2. Disassembly Table (`x86_64` release unless noted)

| Revision | `dispatch::<false>` size | `subq` | `panic_bounds_check` | Indirect jumps | Notable helper changes |
| --- | ---: | ---: | ---: | ---: | --- |
| Base `c4a04317` | `20,040 B` | `440` | `97` | `19` | `try_fast_global_op` `12,750 B`, `try_binary_miss` `191 B` (`tbm=2` in `dispatchKb0`), `try_captured_cell_load` `2,846 B`, `copy_non_number_reg_slot` `382 B`, `classify_borrowed_received_upvalue` `782 B`, `try_fast_call_local` `815 B`, `call_with_discard` `1,787 B` |
| S8.1-R1 `e8f0ba50` (ARM64 local, reverted) | `13,632 B` | — | `14` | `2` (`br`) | Single inlined `dispatch::<false>` (`inv=0`); regressed `+4.95%` dev insns on x86_64 iMac and reverted |
| S8.2 `48094ee7` (reverted) | `20,207 B` | `440` | `97` | `17` | `try_fast_global_op` `4,670 B`, `tbm=0` |
| S8.2-R1 `349a6bca` (reverted) | `20,040 B` | `440` | `97` | `19` | `try_fast_global_op` `5,807 B`, `try_binary_specialized_miss` `4,430 B`, `tbm=0` |
| S8.3 `8b711e26` | `19,758 B` | `440` | `97` | `24` | `try_captured_cell_load` `687 B`, `classify_borrowed_received_upvalue` inlined (`0` OOL), `try_fast_call_local` `4,206 B`, `call_with_discard` `2,927 B` |
| **S8.3-R1 `1fa1056e` (shipped basis)** | **`20,110 B`** | **`440`** | **`97`** | **`15`** | `try_captured_cell_load` `664 B`, `copy_non_number_reg_slot` `231 B`, `classify_borrowed_received_upvalue` inlined (`0`), `try_fast_call_local` `4,206 B`, `call_with_discard` `2,927 B`, `call_resolved_with_discard` `3,294 B` |

### 3. S8.1 Verifier, Fuzzer, Compile-Cost, Miri & ASan Receipts (Before Revert)

- **Checked vs unchecked `RegOp`s in S8.1 (`e8f0ba50`)**: `VerifiedCode::verify` proved bounds for all `RegOp`s exhaustively, while `dispatch` kept the OOL slice helpers (`ClearLocal` slow, `LoadGlobal`/`StoreGlobal*`/`UpdateGlobal`/`BinaryGlobal`, `GetThisMethodNamed`, `GetMethodNamed`, `SetPropNamed`, `GetPropIndex`, `GetProp`, `SetProp`, `SetPropIndex`, `Call`/`CallResolved`/`CallResolvedGuardedMathUnary` native fast paths, `Binary`/`BinaryConst` OOL helpers, and `Typeof`/`NewArray`/`NewConstArray`/`NewObjectLiteral`/`NewObjectDataLiteral`/`ForInKeyIsEnumerable`) passing `&mut [Value]` via `regs.as_slice_mut()` (checked slice indexing inside those helpers). After reverting S8.1 in `592936a9`, **100% of `RegOp`s are on the safe checked path**.
- **Verifier fuzzer & compile cost**: Randomized mutation fuzzer ran **20,000 seeds** in debug, release (`cargo test --release -p qjs-runtime verified_code`: `7/7` pass), and ASan (`7/7` pass, 0 errors), and **250 seeds** under Miri (`6/6` non-full-realm `verified_code` tests pass in 12.45 s under `MIRIFLAGS="-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check"`, including storage-reallocation re-entry, disjoint-borrows, and mismatched-extractor `#[should_panic]` tests). On `dev/meriyah/parse` (S8.1-R1 `e8f0ba50`), combined parse+compile+run was `1.0528×` insns / `1.0344×` wall (the separate 1,500-small-functions compile-cost probe did not run to completion on the iMac screen because the script exited early on an extra-target path typo after the dev lane had already failed Amendment 4, and S8.1 was immediately reverted).
- **ASan on final S8.3 code**:
  - `1fa1056e`: full `qjs-runtime` test suite (`2,387/2,387` pass, 0 ASan errors).
  - `7613b6b8` ASan release binary: `compare-qjs.sh` (`349/349` pass), `T077-s3a-depth-probe.py` (`14/14` release cases clean), reviewer fuzzers vs `c4a04317` (`fuzz.py` 50 seeds, `fuzzcall.py` 50 seeds, `fuzzarith.py` 50 seeds, `fuzzic.py` 50 seeds w/ `ASAN_OPTIONS=symbolize=0`, `fuzzcb.py` 40 seeds, `recfuzz.py` 30 seeds — all 0 diffs, 0 ASan errors).
- **Coverage limits**: Miri could not run full-realm JS evaluation tests (too slow / stack-heavy under Miri's interpreter) and was only exercised on the isolated `verified_code` unit/fuzzer/reallocation tests before S8.1 was reverted (final `qjs-runtime` has zero `unsafe`). ASan could not run the full 42,672-case Test262 suite or 10,000-seed fuzz campaigns due to instrumentation slowdown and was run on the full `qjs-runtime` unit suite, `compare-qjs.sh`, depth probe, and representative fuzzer slices; ASan also does not check Rust aliasing/provenance UB (which is vacuous in final `qjs-runtime` since `unsafe_code = "deny"` applies everywhere).

### 4. 3-Block iMac Preview (`20261205T045406Z-t077-s8-preview`, `1fa1056e` vs `c4a04317`)

- `state: success`, `measurement_issues: []`, `workers-4`, 3 blocks (informational preview; lead runs formal 30-block & held-out).
- **Development (10)**: **0.9990×** vs `c4a04317` (**1.7870×** vs QuickJS-NG).
- **External (45)**: **0.9950×** vs `c4a04317` (**1.1178×** vs QuickJS-NG; JetStream3 `0.990×`/`1.309×`, Kraken `0.996×`/`0.866×`, SunSpider `0.995×`/`1.244×`).
- **Broad+Sentinel (31)**: **0.9840×** vs `c4a04317` (**1.3072×** vs QuickJS-NG; Broad `0.9885×`/`1.1974×`, Sentinel `0.9654×`/`1.8842×`, `recursive_call_tree` `0.9116×`).
- **Equal-case selection portfolio (86)**: **0.9915×** vs `c4a04317` (**1.2490×** vs QuickJS-NG).
- **Tracked Stage 7 local regressions**: `broad/array_index_of` **0.9967×** `[0.9938, 0.9985]` (`1.1306×` NG); `broad/global_read` **1.0116×** `[1.0113, 1.0156]` (`1.6491×` NG — S8.2 reverted).
- Note: `7613b6b8` followed the preview with a 14-line debug-depth fix in `vm_call.rs` (changing debug inlining of `*_fallback` and outlining the cold `[Value; 8]` general tail in `call_resolved_with_discard_fallback`, leaving direct-leaf/native release hot paths and `dispatch::<false>` untouched).

### 5. Final Correctness Gates (Verified on `7613b6b8`, plus full `check.sh` on final head)

- `./scripts/check.sh` (fmt, clippy default/`agents`/`perf-counters` with `unsafe` lints, `agents` 21/21, `perf-counters` 12/12, 2,387 `qjs-runtime` tests, 5,176/5,176 Test262 subset, context & file-size checks): **PASS**.
- `RUSTFLAGS="-D warnings" cargo build --release --workspace`: **PASS** (0 warnings).
- `./scripts/compare-qjs.sh`: 4-way (`debug`/`release` × default/`QJS_DISABLE_IC=1`) **349/349** PASS on `1fa1056e`, plus release **349/349** PASS on `7613b6b8` and ASan release **349/349** PASS on `7613b6b8`.
- Complete configured Test262 `--all --engine both` (8 parallel shards on `7613b6b8` release `--features agents`): **42,672 / 42,672** configured, **0 actionable gaps**, **0 failures** (`42,599` both-pass, `70` rust-pass/NG-fail, `2` both-timeout; 1 load-induced timeout on `ArrayBuffer/prototype/sliceToImmutable/argument-coercion.js` re-run single-threaded and verified PASS; counts unchanged from `main`, so no burndown entry added).
- Depth probe (`T077-s3a-depth-probe.py`, `7613b6b8` vs `c4a04317`): **28/28 PASS, 0 `stack-abort`, 0 lost depth** (debug `forEach` `900 -> 958`, `map` `875 -> 930`, `reduce` `908 -> 968`).
- Dual debug stress (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1`, with & without `QJS_FORCE_EVAL_EXPOSURE=1`): **2,387/2,387 PASS** each on `1fa1056e`.
- Differential fuzzers (`7613b6b8` vs `c4a04317`): `tools.binding_fuzz.run` (4 × 100 seeds × 6 modes: `260 MATCH, 140 PRE, 0 CHANGED, 0 failures`), release `fuzz.py` (100), `fuzzcall.py` (150), `fuzzic.py` (150), `fuzzarith.py` (150), `fuzzcb.py` (100), `recfuzz.py` (60) — all **0 head-vs-base diffs, 0 crashes**.
