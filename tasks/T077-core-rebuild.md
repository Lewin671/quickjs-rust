# T077: In-place core rebuild

- Status: active overall task; T078 clean core (`22e8f8a6`), post-T078 `RegCode` optimizations (`aee01f17`–`427b8714`), and execution-core **Stages 0–9** are on `main` ([Stage 0](diagnostics/T077-exec-core-stage0-acceptance.md)–[Stage 9](diagnostics/T077-exec-core-stage9-acceptance.md) acceptance). **Stage 10** (`agent/t077-exec-core-s10/agy` atop `6c3af86e`, fallback exit merged to `main` by the lead on 2026-12-06) completed its single stage-level repair round (`8a300d61`) and 3-block repair preview (`20261205T195140Z-t077-s10-repair-preview`: Gate 1 Broad `3/3` valid PASS, Gate 2 Sentinel `0.9872` / max `1.0125` PASS, Gate 3 86-case portfolio `1.0018 > 0.992` FAIL), and **executed the contracted fallback exit**: runtime reverted to `6c3af86e` keeping only Exit Item 1 (Stage 8 & 9 record corrections + Amendment 4 unit test/finding) and Exit Item 2 (S10.3a structural `FAST_CAPTURED_CELLS` encoding); Exit Item 3 (`try_binary_miss` deletion) rejected. **Side unit R1** (compiled RegExp bytecode matcher replacing the text-walking matcher, [proposal](proposals/T077-r1-regexp-matcher.md)) merged to `main` by the lead on 2026-12-06 from `agent/t077-regexp-matcher/agy` (`faecd69b`): formal 30-block vs `c2f42874` on `d1529c5e` (`20261206T132331Z-t077-r1-repair-formal-b30`) development `0.9221`, external `0.9714`, broad+sentinel `1.0046` (regexp-free cases, same figure in both formal runs; layout, accepted), 86-case portfolio `0.9773`; held-out (`20261206T132330Z-t077-r1-repair-heldout`, 30 pairs × 6 layouts, 1,620 valid) wall geomean `0.8813`, instructions `0.8394`. Two independent reviews (different model): first found 3 correctness defects + 3 resource regressions, fixed in `b05acbb3`; second found one coalescing regression, fixed by the lead in `faecd69b` (not in the measured head; affects only alternations with a match-anything alternative). **Stage 11** closed on 2026-12-06: the full stage (`d1b942ce`: S11.1 outlining, S11.2 `Int32`, S11.4 views, S11.5 branchy mixed path) failed formal development (`1.0012` vs `1b3ed6e3`, `20261206T182804Z-t077-s11-formal-b30`; library cases `+1–4%`) and was not merged ([Stage 11 record](proposals/T077-exec-core-stage11.md)); the two-level dispatch split (Design 2) was killed twice ([dispatch architecture](proposals/T077-dispatch-architecture.md), [experiment](diagnostics/T077-dispatch-exp/README.md)). Its verified-views part, **S11V** (`agent/t077-exec-core-s11v/agy`, `55409594`–`6ba22f9d`: verifier-proven length-free register/code/table access behind branded indices in `bytecode/vm/unchecked.rs`, per-call table checks removed, flat segment exit, debug-only outlined segment entry), merged to `main` by the lead on 2026-12-06: formal 30-block vs `1b3ed6e3` (`20261206T211730Z-t077-s11v-formal-b30`) development `0.9714` (9/10 cases win, `papaparse 1.004`), external `0.9672`, broad+sentinel `0.9611`, 86-case portfolio `0.9655`; held-out (`20261206T211729Z-t077-s11v-heldout`, 1,620 valid) wall `0.9801`, instructions `0.9822`; independent `unsafe` soundness review (different model) found no hole; debug depths `forEach/map/reduce/yield_star` `1195/1158/1167/490` (`main` was `1043/1014/1058/474`); `Vm::dispatch::<false>` `19,456 / 21,504 B`. **Stage 12** (`agent/t077-exec-core-s12/agy`, kept S12.1 `contiguous_param_base` + slim `CallLocal`, S12.4 out-of-line named-property IC streamlining, S12.3 captured-cell loads; S12.0 and S12.2 reverted in-branch because each evicted `regs_ptr` from `Vm::dispatch::<false>`) merged to `main` by the lead on 2026-12-07: formal 30-block vs `6db75ce4` (`20261207T101827Z-t077-s12-formal-b30`) development `0.9771` (9/10 win, `diff 1.013`), external `0.9842`, broad+sentinel `0.9771`, 86-case portfolio `0.9808`; held-out (`20261207T101828Z-t077-s12-heldout`) wall `0.9930`, instructions `0.9949`; `Vm::dispatch::<false>` byte-identical to `6db75ce4`; zero new `unsafe`; complete Test262 `42,610/42,610`; independent review (different model) found no semantic bug ([Stage 12 proposal and receipts](proposals/T077-exec-core-stage12.md), [attribution](diagnostics/T077-stage12-attribution/README.md)). **Stage 13** (`agent/t077-exec-core-s13/agy`: S13.0 S11V/Stage 12 review housekeeping, S13.1 out-of-line fixes incl. the `diff` `warm_captured_cell` regression, S13.2 callee/upvalue-metadata inlining and a `Function` own-data IC path, S13.3 pointer `Pc<'s>` freeing `code_ptr` (`(%rbp)` `524 → 498`); S13.4 out-of-line fast return reverted in-branch, `regs_ptr` still evicted to `%r11`) merged to `main` by the lead on 2026-12-07 with a lead hardening commit (`ensure_mut` always clears `FAST_CAPTURED_CELLS`): formal 30-block vs `3dd30fe9` (`20261207T155938Z-t077-s13-formal-b30`) development `0.9783` (`big.js 1.023`), external `0.9943`, broad+sentinel `0.9832`, 86-case portfolio `0.9884`; vs QuickJS-NG development `1.347×`, external `0.960×`; held-out (`20261207T155939Z-t077-s13-heldout`) wall `0.9920`, instructions `0.9922`; independent review (different model): the pointer-`Pc` `unsafe` change is sound (Miri strict provenance 11/11), no semantic bug ([Stage 13 proposal and receipts](proposals/T077-exec-core-stage13.md), [attribution](diagnostics/T077-stage13-attribution/README.md)). **Stage 14** (Design B: in-dispatch JS-to-JS call/return frame switching, `c2b6056f`–`0348007d`; empty call+return `1,142 → 723` instructions; `run_frame_dispatch::<false>` keeps `regs_ptr`/`pc` callee-saved with the x86_64 `pin_dispatch_regs` hint) merged to `main` by the lead on 2026-12-08 (`d99523e8`) with a lead fix (`0348007d`, `Pc::inst_ref` lifetime tied to the brand): formal 30-block vs `da537c75` (`20261208T061709Z-t077-s14r2-formal`) development `0.9691` (all 10 win), external `0.9712`, broad+sentinel `0.8161`, 86-case portfolio `0.9119`; vs QuickJS-NG development `1.306×`, external `0.932×`; held-out (`20261208T061710Z-t077-s14r2-heldout`) wall `0.9985`, instructions `0.9766` (the S14.4 head `098a7f58` had failed held-out wall at `1.0049`); two independent reviews (different model), one finding fixed ([Stage 14 proposal and receipts](proposals/T077-exec-core-stage14.md)). **Stage 15** (static local-authority elision: S15.1 proves at lowering time, per instruction and per slot, that a local's frame register is its sole runtime authority, stamps `FLAG_*_STATIC` and lets `run_frame_dispatch::<false>` skip the per-instruction `active_ref` reload and `fast_local_flags` test, plus `cold_if_fast` branch weights; S15.0, S15.1b, S15.2, S15.3 and S15.4 each reverted in-branch after a full 1+1 budget; zero new `unsafe`) merged to `main` by the lead on 2026-12-08 (`661691c2`) with a lead-ordered proof-gap closure (`595fc963`, Lead decision 2): formal 30-block vs `963d59b9` (`20261208T161413Z-t077-s15-formal`) development `0.9759` (`big.js 0.881` and `matter-js 0.908` win for the first time since Stage 12), external `0.9753`, broad+sentinel `0.9167`, 86-case portfolio `0.9538`; vs QuickJS-NG development `1.273×`, external `0.909×`; held-out (`20261208T161414Z-t077-s15-heldout`) wall `0.9982`, instructions `0.9922`; `sentinel/heterogeneous_property_read` `1.1336` carried knowingly under Lead decision 1 after S15.1b failed to make the polymorphic IC scan branch-history-independent (a Comet Lake branch-predictor effect, reproduced across three independent layouts with byte-identical callees slowing down); independent review (different model) found no semantic divergence but found that the soundness proof rested on `plan.cell_slots`, a frame-entry plan that misses class-body, private-member and dynamic-scope captures ([Stage 15 proposal and receipts](proposals/T077-exec-core-stage15.md), [attribution](diagnostics/T077-stage15-attribution/README.md)). **Stage 16** (generalized repeating op-pair branch-diversity preservation: `reg_lower/branch_diversity.rs` withholds a `FLAG_*_STATIC` bit from the cheaper half of a repeating op pair so Stage 15's static elision cannot collapse distinct dynamic paths into one branch-history trajectory; S16.1 deferred Cycle-GC registration and S16.2 flat-header `ObjectData` + `FastStoreCell` each exhausted their `1+1` budget and were reverted in-branch; zero new `unsafe`) merged to `main` by the lead on 2026-12-09 after one stage-level repair round (`8c93d42e`: `executed_path_signature` admission, `OpSpec`-delegated `breaks_uninterrupted_trajectory`, `withhold_cost(cold_if_fast) >= 1`) and three lead decisions: formal 30-block vs `7401c700` (`20261209T032929Z-t077-s16-repair-formal`) development `0.9979` (`1.2718` NG), external `0.9986` (`0.9075` NG), broad+sentinel `0.9767`, 86-case portfolio `0.9906`, with `broad/property_read 0.7259`, `broad/array_dynamic_read 0.7800`, `sentinel/heterogeneous_property_read 0.8115` (Stage 15 had carried that case at `1.1336`); **external adjudicated on the layout-averaged median `0.9964`** under Lead decision 3 (`20261209T041925Z-t077-s16-ext45-layouts-r2`, 45 cases × 6 layouts), which also measured the single-layout instrument's own error at a `2.1%` band (`0.9867..1.0078`) on one fixed pair of commits; held-out (`20261209T052402Z-t077-s16-heldout-r2`, 1,620 valid) wall `0.9966` at instructions `1.0004`, all six layouts below `1.000` — a flat-instruction IPC gain on the corpus the stage never looked at, which is the A1 mechanism's own prediction; independent review (different model, Claude subagent since the author was the peer) found no correctness defect and confirmed the pass is monotone-safe ([Stage 16 proposal and receipts](proposals/T077-exec-core-stage16.md), [attribution](diagnostics/T077-stage16-attribution/README.md), [lead decision 3](diagnostics/T077-stage16-attribution/lead-decision-3.md)). **Stage 17** (`agent/t077-exec-core-s17/agy` atop `b4aaa565`, runtime head `d6f7d5fb`) merged to `main` by the lead on 2026-12-09: it ships **S17.1** (single-borrow `TypedArray` element access and in-range integer coercion; `gaussian-blur 0.7531i / 0.6847w`), **S17.4-r1** (local clear/init slow paths and full-frame direct upvalues; `Dev10 0.9829i`, `diff/compare 0.9078i / 0.8688w`), **S17.5** (exhaustive `RegOp` coverage in `branch_diversity.rs`, zero runtime diff, semantic identity proven by set comparison) and the independent review's required fix (`checked_mul` in `typed_array_is_out_of_bounds`); **S17.0**, **S17.2** and **S17.4 attempt 1** were reverted in-branch and **S17.3** deferred to Stage 18. Stage measurement (`20261209T202527Z-t077-s17-stage-xlayout`, 86 cases × 6 layouts × 3 pairs vs `b4aaa565`): external `0.9927i / 0.9927w`, development `0.9829i / 0.9842w`, broad `0.9999i / 1.0025w`, sentinel `0.9997i / 1.0026w`, 86-case portfolio `0.9942i / 0.9952w`, `0/86` cases above the binding per-case instruction band `1.0069`; held-out (`20261209T212041Z-t077-s17-heldout`, 9 programs × 6 layouts × 30 pairs, rule `six-layout-persistence-v4`) lane `0.9945w` against its `1.0187` ceiling at `0.9911i`, `9/9` programs pass with no failures and no events. Zero new `unsafe`; `run_frame_dispatch::<false>`, `Vm::dispatch::<false>` and `try_binary_slow` byte-identical to `b4aaa565`; complete Test262 `42,672/42,672`. The lead's own process failures are recorded with the stage: a per-case instruction gate set `7×` tighter than the binding A/A band (which wrongly reverted S17.4-r1 before Lead Decision 5 reinstated it), a stage gate quoted from a 46-case screen subset as if it covered all 86, and a lane gate set on an uncalibrated instrument ([Stage 17 proposal and receipts](proposals/T077-exec-core-stage17.md), [attribution](diagnostics/T077-stage17-attribution/README.md)). **Stage 18** (`agent/t077-exec-core-s18/agy` atop `35c690bd`, shipping head `6314c1a6`) merged to `main` by the lead on 2026-12-10: it ships **S18.1** (in-dispatch `vm_fast_native` expansion — `Function.prototype.call` forwarding to whitelisted same-realm natives, `Object.prototype.toString`, `String.prototype.localeCompare`, `String.prototype.toUpperCase`, `Date.UTC`, zero-allocation `u32` keys in `hasOwnProperty`/`Object.hasOwn`), **S18.3** (callback-free `Binary::Instanceof` plus a single-`match` `eval_binary_without_env` and a new `#[cold]` `eval_instanceof_without_env`, `708i -> 586i` on the hot half), **S18.4** (`FAST_CALL_SLOPPY_DIRECT` admitted to `FAST_CALL_IN_DISPATCH` and `FunctionPrologueEnd` elided at `prologue_pc == 0`), and the independent review's required fix (**Invariant 3**: an `AdmittedNative` proof token makes same-realm admission a type precondition of `eval_fast_native_in_place` on all three direct routes and the `.call` forwarding route). **S18.2** was falsified in-branch by the implementer on its own written criterion before any host time (`-4.92M` allocations, `-14.79%`, but `Dev10 0.9995i` and `meriyah/parse 1.0124i`), and **S17.3** stayed deferred on the allocator's measured price. Certified stage measurement (`20261210T065429Z-t077-s18-recert`, 86 cases x 6 layouts x 3 pairs vs `35c690bd`, disturbance monitor clean): development `0.98165i / 0.98161w`, external `0.99134i / 0.99276w`, broad `0.99931i`, sentinel `0.99740i`, 86-case portfolio `0.99294i / 0.99259w`, `0/86` cases above their own per-case `instruction_band` and `0/86` above their own `wall_band`; largest wins `string-fasta 0.82500i`, `cdjs 0.86363i`, `js-yaml/document 0.95021i`, `moment/dates 0.95319i`, `meriyah/parse 0.95921i`. Held-out (same job, rule `six-layout-persistence-v4`) lane `0.97979w` against its `1.01869` ceiling at `0.97361i`, `9/9` programs pass with no failures and no events. Zero new `unsafe`; `run_frame_dispatch::<false>`, `Vm::dispatch::<false>/<true>`, `try_binary_slow` and `eval_fast_native_in_place` verified instruction-stream-identical across the sub-steps on the iMac's own disassembly. The independent review (Claude subagent, since the implementer was the peer) found one real regression — cross-realm `Object.prototype.toString` on a primitive receiver via a direct call read the caller's realm — which the lead reproduced and had fixed before the shipping measurement; it also showed Stage 18 fixes only the foreign-callee half of a pre-existing cross-realm `Array.isArray` defect, the rest filed in [T080](T080-object-tostring-hasown-conformance.md). The lead's own process failures are recorded with the stage: a `GcVisitor::visit_array` attribution refuted by the implementer because summing CGU copies read duplication as growth (the real cause was `BTreeMap<usize, SetValZST>::drop` losing an early return, `+10i` x `2.88M` iterations = `+0.855%` against a measured `+0.860%`), three arithmetic predictions that under-modelled their own mechanism by `2-3x`, and three iMac jobs queued without `--timing` so their wall figures were unwatched and the held-out run aborted with `no conclusion` ([Stage 18 proposal and receipts](proposals/T077-exec-core-stage18.md), [attribution](diagnostics/T077-stage18-attribution/README.md)).
- Implementation: Stage 9 (`c3da46c9`–`c0ba645c` atop `main` `a7678211`, `unsafe` strictly confined to `value/heap_rc.rs` and `value/repr/packed.rs`) is on `main` (`3d293f97`). Stage 10 exit tree (merged to `main`) (`git diff 6c3af86e..HEAD -- crates/`: 10 files, `+184/−28`, zero new `unsafe`) retains **only**: (1) Amendment 4's unit test `global_binding_cache_fast_layout_and_dictionary_cold_paths_are_both_live` in `crates/qjs-runtime/src/bytecode/global_binding_cache.rs` plus the Stage 9 (`T077-exec-core-stage9-acceptance.md`) and Stage 8 S8.2 (`T077-exec-core-stage8-acceptance.md`) acceptance corrections, and (2) S10.3a's structural `FAST_CAPTURED_CELLS` flag (`frame_bank.rs`, cleared on demotion/scope/direct-eval `with`) + 64-slot `fast_received_index` (`FAST_RECEIVED_INDEX_BITS = 64`) + debug invariants (`0ded8f10`). S10.1, S10.2a, S10.2b, S10.3b's `FAST_COLD_CAPTURED_CELLS`, and `try_binary_miss` deletion are all absent from the exit tree.
- Verified at: Stage 9 on `main` `3d293f97` (formal 30-block `20261205T122843Z-t077-s9-formal-b30`: dev `0.8766×`, ext `0.9280×`, portfolio `0.9186×`; held-out `0.8824×`). Stage 10 diagnostic bisection (`20261205T194019Z-t077-s10-repair-diag`), repair screen (`20261205T195139Z-t077-s10-repair-screen`), and 3-block repair preview (`20261205T195140Z-t077-s10-repair-preview`, `8a300d61` vs `6c3af86e`, 0 intruders: Broad `1.0047` 3/3 valid, Sentinel `0.9872` max `1.0125`, External `1.0048`, Dev `0.9895`, 86-case `1.0018`); Stage 10 exit tree verified with full `./scripts/check.sh`, 0-warning release build, 4-way `./scripts/compare-qjs.sh` (`349/349 × 4`), dual debug binding/poisoning stress (`2,423/2,423 × 2`), and zero new `unsafe`.
- Evidence: [Stage 18 frozen proposal](proposals/T077-exec-core-stage18.md), [Stage 18 fresh attribution](diagnostics/T077-stage18-attribution/README.md), [Stage 18 data](diagnostics/T077-stage18-attribution/summary.json), [Stage 17 frozen proposal](proposals/T077-exec-core-stage17.md), [Stage 17 fresh attribution](diagnostics/T077-stage17-attribution/README.md), [Stage 17 data](diagnostics/T077-stage17-attribution/summary.json), [Stage 16 frozen proposal](proposals/T077-exec-core-stage16.md), [Stage 16 attribution & A1 diagnosis](diagnostics/T077-stage16-attribution/README.md), [Stage 16 data](diagnostics/T077-stage16-attribution/summary.json), [Stage 15 frozen proposal](proposals/T077-exec-core-stage15.md), [Stage 15 attribution & design](diagnostics/T077-stage15-attribution/README.md), [Stage 15 data](diagnostics/T077-stage15-attribution/summary.json), [Stage 14 frozen proposal](proposals/T077-exec-core-stage14.md), [Stage 14 attribution & design](diagnostics/T077-stage14-attribution/README.md), [Stage 14 data](diagnostics/T077-stage14-attribution/summary.json), [Stage 13 frozen proposal](proposals/T077-exec-core-stage13.md), [Stage 13 fresh attribution](diagnostics/T077-stage13-attribution/README.md), [Stage 13 attribution data](diagnostics/T077-stage13-attribution/summary.json), [Stage 12 frozen proposal](proposals/T077-exec-core-stage12.md), [Stage 12 fresh attribution](diagnostics/T077-stage12-attribution/README.md), [Stage 12 attribution data](diagnostics/T077-stage12-attribution/summary.json), [Stage 10 proposal, repair receipts & strategic finding](proposals/T077-exec-core-stage10.md), [Stage 10 fresh attribution](diagnostics/T077-stage10-attribution/README.md), [Stage 10 attribution data](diagnostics/T077-stage10-attribution/summary.json), [Stage 9 acceptance](diagnostics/T077-exec-core-stage9-acceptance.md), [Stage 9 proposal & receipts](proposals/T077-exec-core-stage9.md), [Stage 9 pricing data](diagnostics/T077-stage9-pricing/summary.json), [Stage 8 acceptance](diagnostics/T077-exec-core-stage8-acceptance.md), [Stage 8 proposal & receipts](proposals/T077-exec-core-stage8.md), [Stage 8 fresh attribution](diagnostics/T077-stage8-attribution/README.md), [Stage 7 acceptance](diagnostics/T077-exec-core-stage7-acceptance.md), [Stage 7 proposal & receipts](proposals/T077-exec-core-stage7.md), [Stage 7 fresh attribution](diagnostics/T077-stage7-attribution/README.md), [Stage 6 acceptance](diagnostics/T077-exec-core-stage6-acceptance.md), [Stage 6 proposal & receipts](proposals/T077-exec-core-stage6.md), [Stage 6 fresh attribution](diagnostics/T077-stage6-attribution/README.md), [Stage 5 acceptance](diagnostics/T077-exec-core-stage5-acceptance.md), [Stage 5 proposal & receipts](proposals/T077-exec-core-stage5.md), [Stage 5 fresh attribution](diagnostics/T077-stage5-attribution/README.md), [Stage 4 acceptance](diagnostics/T077-exec-core-stage4-acceptance.md), [Stage 4 proposal & receipts](proposals/T077-exec-core-stage4.md), [Stage 4 fresh attribution](diagnostics/T077-stage4-attribution/README.md), [Stage 3 acceptance](diagnostics/T077-exec-core-stage3-acceptance.md), [Stage 3 proposal & receipt](proposals/T077-exec-core-stage3.md), [Stage 3 fresh attribution](diagnostics/T077-stage3-attribution/README.md), [Stage 2 acceptance](diagnostics/T077-exec-core-stage2-acceptance.md), [Stage 2 proposal & receipt](proposals/T077-exec-core-stage2.md), [Stage 2 regression attribution](diagnostics/T077-stage2-attribution/README.md), [Stage 1 acceptance](diagnostics/T077-exec-core-stage1-acceptance.md), [Stage 0 acceptance](diagnostics/T077-exec-core-stage0-acceptance.md), [Phase 1 execution-core attribution](diagnostics/T077-exec-core-attribution/README.md), [Stage 1 proposal](proposals/T077-exec-core-stage1.md), [T078 archive](archive/T078-clean-core-architecture.md), [clean-core design](../docs/design/clean-core.md), [pre-existing review round 2](diagnostics/T077-preexisting-round2.md), [round-2 instructions](diagnostics/T077-preexisting-round2-instructions.md), [pre-existing review round 1](diagnostics/T077-preexisting-round1.md), [pre-existing semantic repairs](diagnostics/T077-preexisting-fixes.md), [S3c acceptance](diagnostics/T077-s3c-acceptance.md), [S3c final receipt](diagnostics/T077-s3c5-final/README.md), [depth repair](diagnostics/T077-s3c-r4/README.md), [C2 attribution](diagnostics/T077-s3c-c2/attribution/README.md), [S3b acceptance](diagnostics/T077-s3b-acceptance.md), [target](../docs/design/core-rebuild.md), [baseline](diagnostics/T077-baseline.md), [S3 plan](proposals/T077-s3-plan.md).
- Unresolved: Stage 18 closed on `main`; the queue carried forward is: (1) **`S18.0` `codegen-units=1` migration**, still unpriced against a new policy version — its first step is to read `layout_policy.py` / `layout_qualification.py` / `layout_held_out_policy.py` and answer whether a new version can be qualified from a fresh A/A with the fixtures already in the repo; it cuts `771 -> 61` changed symbols and `-23/-58` spills in `run_frame_dispatch`/`Vm::dispatch` but costs `+19 s` per build, a full fresh iMac A/A calibration and immediate loss of comparability with every Stage <= 18 figure. (2) **`S17.3` `HeapRc<T>` slab deferred on arithmetic, not taste**: the size-class allocator costs `~106` retired instructions per alloc+free pair, so all `33.65M` Dev10 allocations are `~3.8%` of its instructions and the `29.72%` of them that `HeapRc<T>` could reach cap the whole idea at `~1.1%` gross before any `unsafe`, Miri, ASan or Cycle-GC work. (3) **The layout panel cannot separate a 16-byte shift from a real change**: its six offsets are three at `0 mod 32` and three at `16 mod 32`, so it reports exactly half of any `mod 32` parity flip; a future policy version should add offsets at other residues, which breaks comparability and therefore belongs with `S18.0`. (4) **`tools/benchmark/symbols.py` `size_diff` must stop summing CGU copies** and report per-copy sizes with a copy count, keyed on the name with the trailing `.NNNN` collapsed. (5) **`ArrayRef::with_storage` constructs and drops an always-empty `holes: BTreeSet` on every array literal** (`2.88M` times in `broad/array_allocation`), which is both free to remove and the site that made that case drift-sensitive. (6) Stage 19 performance candidates from the Stage 18 attribution: in-dispatch `RegOp::New` (`1.21M` materializations, touches `dispatch.rs`), `moment/dates` `Entries::Mono` `stale_ver` thrash (`1.30M` misses / `720k` overwrites on ephemeral objects), the `k0x03` / `k0x01` call fallbacks, and `realm_has_instance_symbol`'s string-keyed linear search over `WELL_KNOWN_SYMBOL_NAMES` on every ordinary `instanceof` (`~0.1%` on `moment/dates`, inside the band, free to fix). (7) Older carried items remain documented in the Stage 15/16/17 records: `S16.0` period-1 `op_a == op_b` and bytecode-level layout sensitivity of elision coverage, dense `ArrayData`, the `plan.cell_slots` proof debt, and `pin_dispatch_regs` on non-x86_64. (8) Conformance divergences found by the Stage 18 review, none caused by it: [T080](T080-object-tostring-hasown-conformance.md) (`Array.isArray` realm-dependence, `Object.create(argumentsObj)` tagged `[object Arguments]`, no Proxy `get` trap under a primitive receiver, `Object.hasOwn(revokedProxy, k)` returning `false` instead of throwing) and [T079](T079-regexp-test-exec-override.md).
- Next action: open **Stage 19** on the `main` commit that carries Stage 18, with a fresh 86-case attribution rather than the queue above taken on trust — the repository's own rule is that performance priority comes from current measured evidence, and Stage 18 moved `development` to `0.98165` and `portfolio` to `0.99294`, so the ranking behind those numbers is stale. Decide `S18.0` (`codegen-units=1`) first, because every later figure's comparability depends on it and the drift it removes has now twice been the thing that had to be explained away (`hash-map 1.0013i` in Stage 17, `broad/array_allocation 1.00860i` in Stage 18). Two items need the user, not the lead: whether to pay for the `cgu=1` migration, and the iMac's `tmp/bench-queue` holding `83 G` across `1,374` historical job directories with `12 GiB` free (about `2 GiB` per cross-layout job, so roughly six more before it blocks).

## Authority and scope

The lead supersedes the 2026-10-23 no-rewrite decision on 2026-10-29 after the
user authorizes large refactoring: correct, fast, advanced/reasonable/clear.
Route: in-place staged replacement inside qjs-runtime on main; no second engine,
tracing GC, FFI, Rust async, benchmark-specific recognizers or old-path fallback.
Keep slot/shared-cell identity. Delete replaced code within its replacement stage.

The [target design](../docs/design/core-rebuild.md) owns architecture. The lead owns integration/formal timing; this owner may merge main into its branch only when directed. Global/shared API changes have one owner.

## Stage acceptance (overrides ordinary unit gates for T077 only)

Every S1–S7 landing requires focused semantic tests, full `check.sh`, all NG fixtures and a complete configured `--exact --all` Test262 comparison with zero
gaps/no lost passes, no new exclusions; append the complete scan's burndown.
Curated slices alone cannot authorize a landing. Use debug stress modes below,
default/agents/perf-counters configurations and both production targets where
representation changes. No correctness waiver or silent fallback.

Freeze each stage's exact source base, deletions, APIs, case inventories and aggregate comparison rule **before code** in its implementation brief.
This is not a schema-3 leaf plan: T022's 5% payoff, finite attempt budgets and
instruction pre-gates do not govern rebuild stages. Existing collectors are
reused; their strict local rejection label is retained alongside lead decisions.
They do not yet encode this complete contract; never label it automated retained.

Measure development geomean, external aggregate, equal-case selection portfolio and held-out geomean against the preceding accepted milestone and fixed rebuild
baseline. A payoff stage improves **all four** (<1 with the existing formal
precision/health protocol); report cumulative NG ratios too. Local lane/case/
microbenchmark and RSS limits (per-case 1.10, geomean 1.05) are reports, not vetoes
when all overall aggregates improve. Missing/unhealthy evidence is not a waiver.
Held-out remains acceptance-only: no reading/profiling or scope selection; freeze
the candidate before collection, and report a failure to the lead without tuning
against individual held-out inputs.

An enabling stage may be neutral (no unresolved overall aggregate loss) only with its named payer. Development must improve at least every second
stage: S2 vs baseline, S4 vs S2, S6 vs S4, S7 vs S5. For these pairs compare the
unchanged accepted pair endpoints, not multiplied ratios from unrelated runs.
If a payer misses, stop the dependent sequence, diagnose on development and
repair/re-scope the stage for lead review; do not close on promised later gains.
Do not change the predeclared contract to fit results. A stage fallback is a
source revert to the last verified main milestone, never retained dual execution.

Rebuild baseline ([receipt](diagnostics/T077-baseline.md)): job `20261030T045926Z-core-rebuild-baseline`, source `6663738f`, 30 blocks: Rust/NG development **2.632**, external 0.911, selection 0.971, sentinel 1.046; A/A 1.000.
Bind its exact source/binary/corpus/recipe hashes when the lead records it.
T018's 2×-faster-than-NG per-case target stays open; architectural completion
plus aggregate improvement is progress, not proof of that campaign target.

## S1 — Atom/shape authority for ordinary objects

- Scope: `property/{atom,key}.rs`, `value/object*`, new `value/layout/`, linked code and ordinary-object constructor sites.
- Delete: all four PropertyStorage forms, Dynamic/literal text indexes and ordinary cold symbol table; preserve literal input-slot metadata.
- Preconditions: owning Value unchanged; explicit domain API agreed before family
  ports. [Implementation brief](proposals/T077-s1-property-authority.md) is ready.
- Correctness: descriptor/order/prototype/exotic NG comparisons, debug layout/slot consistency and key/transition churn.
- Payoff: one keyless authority; T056 M1.2 failed on overlays/construction costs. S1 may be neutral; **S2 pays**.
- Exit: all ordinary creation paths share domain/edges; one ID probe; append-hit
  field-copy/intern counts zero; old stores absent; common stage gates pass.
- Size: **5–8 engineer-weeks**, high construction/API breadth.
- Parallel: owner A `property/{atom,key}.rs` + `value/layout/`; owner B
  `value/object/` storage/tests after API freeze; lead owns `value/object.rs`,
  linked code and family constructor ports. No two owners edit shared headers.
- Risk/fallback: layout growth, atom retention, compiler layout drift; bound caches,
  measure full portfolio; revert this stage if authority/neutrality cannot hold.

Foundation inventory, sizes and verification: [milestone evidence](archive/T077-s1-foundation.md).

### S1 design corrections

The [lead decision](proposals/T077-s1-fallibility.md) replaces monotonic keys
with lease-safe recycling and allocation-error abort. [Object invariants](../docs/design/core-rebuild-objects.md)
record prototype-sensitive identities, dictionary versions and incremental data-write checks. [Cutover evidence](archive/T077-s1-cutover.md) records reasons;
no error ABI, fallback store or correctness waiver was introduced.
Array.prototype needs array length/index [[DefineOwnProperty]] before NamedStore: the previous raw length/index setter and cache writes could
bypass validation/shrink semantics. The correction routes interpreter, compact,
Reflect and descriptor writes through one hook; creation/slot-write caches decline
this receiver. No second index store or array snapshot.

## S2 — All named stores and shape ICs

- Scope: `function/value*`, `value/array*`, `property/`, property builtin call
  sites; `bytecode/{named_property_cache,enumerate_keys_cache,vm_props,vm_set}`
  and compact/typed property consumers. Use [object contract](../docs/design/core-rebuild-objects.md).
- Delete: function/array text/symbol named tables, payload indexes and old
  exact-value/receiver cache forms; wrappers/exotics use the same NamedStore.
- Preconditions: S1 accepted; layout/key API fixed. Exotics keep index/length hooks.
- Correctness: IC-off complete run; debug cached-vs-generic data probes; inherited invalidation, setters/Proxy/super, lazy properties, namespaces, detach/resize.
- Payoff: shape-ID/live-slot hits remove repeated storage/descriptor routing over
  all receiver families. T065 non-Object frequency and T068 14.19% envelope
  motivate reach, not a forecast; text-elision oracle alone was nearly flat.
- Exit: no named-store bypass, stale-value cache or strong receiver pin; bounded mono/four-way ICs/prototype dependencies; all four aggregates improve.
- Size: **4–7 weeks**. Parallel: array owner `value/array*` + `property/array.rs`;
  function owner `function/value*` + `property/function.rs`; lead cache/property
  integration and shared APIs. Each consumes S1 NamedStore, returns semantic hooks.
- Risk/fallback: lazy/exotic order and invalidation omissions; source-revert S2,
  then repair with uncached shape lookup in the same core, never old storage.
### S2 design corrections

The [round-1 correction](proposals/T077-s2-prototype-layout.md) replaces shared-layout subscriptions and implicit prototypes: layouts include prototype identity, shared shapes have no epochs, and private prototype states own uncapped weak user graphs with cascading validity generations. Arrays/functions retain explicit realm intrinsics and lazy storage; missing/accessor outcomes cache pure proofs. [Object contract](../docs/design/core-rebuild-objects.md#inline-caches) owns implemented invariants.

## S3 — Universal bytecode, frames, calls and native ABI

- Contract: [execution](../docs/design/core-rebuild-execution.md); [approved five-stage plan](proposals/T077-s3-plan.md); [frozen S3b implementation brief](proposals/T077-s3b-brief.md) with typed Context, complete ports, binding structures, B1–B6 commits and verification matrix. S3a is integrated; S3b owner standing is in the resume block.
- Landings: S3a direct native entries/slices; S3b typed Context and T074
  binding authority; S3c owning activations/suspension; S3d explicit JS stack and
  callee argument writes; S3e universal register Code and executor deletion.
- Every landing takes the common full/NG/complete exact zero-gap gates above;
  no partial-language backend or old-path fallback. Payers/endpoints as in the
  plan (approved); the S4-versus-S2 payer obligation remains.
- Lead decision 2026-10-29: split approved. S3a may land ahead of S1/S2 on its
  disjoint paths (whichever lands second rebases). S3b–e need accepted S2, T074
  approval before S3b and frozen per-stage APIs/deletions/test maps. The S3e brief
  must price growing the existing wide register tier (62.5% of routed entries,
  most executed ops) into universal Code against a fresh lowering.
- Exit remains: universal Code; no CallEnv/nested JS Vm/ordinary argument Vec,
  stack/leaf/compact/numeric-plan/wide/caller-env/virtual executable streams or
  cached admissions. Typed/mutation loops consume common frames/Code exit maps
  until S4 removes them. [Retirement](../docs/design/core-rebuild-retirement.md).
- Evidence: [Stage 7 acceptance](diagnostics/T077-exec-core-stage7-acceptance.md), [Stage 6 acceptance](diagnostics/T077-exec-core-stage6-acceptance.md), [Stage 5 acceptance](diagnostics/T077-exec-core-stage5-acceptance.md), [ten-program deterministic path counts](diagnostics/T077-s3-counts.md)
  price reach, not savings: 78,693,537 native-family declines, 24,987,337 CallEnv
  constructions/clones and 2,137,517 frame/VM constructions. No timing claim.
- Proposed size: 13–21 engineer-weeks plus 1–2 weeks for review and unpriced repairs;
  original 12–20-week estimate needs lead reconciliation. Largest landing is
  S3e (4–6 weeks); all detailed boundaries, tests and risks live in the plan.
- Risk/fallback: cell/context/re-entry/suspension correctness and wide/scalar
  throughput; revert a failed stage/payer pair to the last verified milestone,
  never retain a compatibility interpreter. S4 still pays for neutral S3e.

S3d owns the pre-existing deep Rust-stack crash (including native callbacks): one runtime-wide stack anchor with a host-configured budget,
a CLI engine thread with an explicit stack size, and frame-counted JS depth after JS stops recursing in Rust.
S3a preserves base depth behavior and adds no limit. Its rejected per-realm guard missed JS frames before the anchor and did not establish overflow protection.

## S4 — One scalar/escape optimizer; finish executor deletion

- Scope: Code optimizer, existing `typed_loop/`, `vm_numeric_mutation_loop/`,
  `virtual_object/`, frame scalar/materialization maps; [retirement matrix](../docs/design/core-rebuild-retirement.md).
- Delete: region executors, backedge admission/decline masks, private override
  plans and every remaining tier driver; consolidate virtual-object analysis.
- Preconditions: S3 universal semantics and frame/state-map contract verified.
- Correctness: optimizer-off full run; guard failures after effects, scalar/boxed
  alias/CFG joins, holes/prototypes/detachment, callback mutation, capture and
  exact materialization before throw/suspend. Compare optimized/unoptimized/NG.
- Payoff: scalar instruction chains reduce transport and preserve useful suite
  work with one loop; T075 transport envelope 7.9273%, not predicted savings.
  **Pays for S3**, all four aggregates improve and development beats S2.
- Exit: one PC/dispatcher/activation ABI, source/counter inventory finds no old
  executor or ordinary-call admission ladder; full common gates pass.
- Size: **6–10 weeks**. Parallel: analysis owner `bytecode/optimizer/scalar/`,
  escape owner `bytecode/optimizer/escape/`; lead Code op definitions, dispatcher,
  materialization and deletion. New directories are proposed path boundaries.
- Risk/fallback: lost kernel throughput/recovery errors; use boxed operations
  where proof is absent, repair general optimization or revert S4/S3 pair.

## S5 — Opaque owning value and custom counted header

- Scope: `value/access.rs`, `value/repr/` and all Value/typed-handle consumers;
  [memory contract](../docs/design/core-rebuild-memory.md). No new collector yet.
- Delete: public enum-pattern dependency, std Rc JS payload wrappers and their
  variant drop glue; keep non-Copy ownership, weak identity and iterative release.
- Preconditions: S4; complete facade/owner inventory, public API migration and packed-target/provenance qualification.
- Correctness: enum during mechanical port, then one representation per build;
  Miri/sanitizers/count/weak/COW/NaN/bit-pattern/deep-drop tests, both targets and
  host escapes; no raw word is a safe persistent handle.
- Payoff: smaller values/count-tag paths; leaking 0.913 oracle is not its price; NG uses 16-byte values. All aggregates must improve.
- Exit: size/ownership proofs, no new unsafe outside audited repr, same common
  gates, measured allocation/transport reduction and real wall gain.
- Size: **8–12 weeks**. Lead owns representation/handle APIs; parallel family ports use existing builtin directories after facade freeze; no shared-type edits.
- Risk/fallback: pointer portability, provenance, weak teardown and broad API
  churn; revert representation source, not runtime fallback to a legacy engine.

## S6 — Backup cycle collection and real weak semantics

- Scope: heap edge visitors/registry, weak collections/refs/finalization, cells/contexts/code/jobs/suspensions; delete strong weak-target stand-ins.
- Preconditions: S5 common header and complete edge inventory; no engine-owned strong cycle mistaken for host ownership.
- Correctness: trial-count oracle, boundary stress, cycle/ephemeron/kept-alive/finalizer/host-escape suites and poisoned weak reuse.
- Payoff: cycles stop leaking; throughput improvement unpriced. May be neutral;
  **S7 pays**. Report live/retained bytes and pause p50/p99/max, not only RSS.
- Exit: all cycle families return to live-node baseline; no precise roots or JS
  during collection; common gates and neutrality, development S6 beats S4 via S5.
- Size: **4–7 weeks**. Lead owns collector/header contract; separate owner
  `weak_map*`/`weak_set*`; another `weak_ref*`/`finalization_registry*`, using typed
  strong/weak/ephemeron visitor operations. Edges in shared payloads serialized.
- Risk/fallback: missed edges, premature weak death, retention/pauses; leave last
  verified RC stage in main while repairing, never ship a disabled partial collector.

## S7 — Primary Latin-1/UTF-16 strings

- Scope: JsString, String/RegExp, atom backing and host text boundaries;
  [string contract](../docs/design/core-rebuild-strings.md). Delete runtime sentinel
  UTF-8 authority, mode-specific matcher views and byte-prefix coordinate scans.
- Preconditions: S6 accepted; S5 ownership/COW API fixed; T057 semantics preserved. No repeat of the abandoned lazy-view experiment.
- Correctness: both encodings, every surrogate/sentinel form, interior-pair RegExp,
  key/hash/order/COW/host round trips; work-count and full common gates.
- Payoff: direct code-unit operations, shared prepared subjects and less duplicate
  storage; T068 RegExp visible 4.24% but inlined/string/startup reach is not bounded.
  **Pays for S6**: all aggregates improve, development beats S5; report NG gap.
- Exit: single string authority, explicit host conversions, no stale Deref/Borrow
  dependency; final cumulative portfolio, correctness and memory evidence complete.
- Size: **5–8 weeks**. Lead owns JsString/atom/hash API; parallel String and RegExp
  owners in `string/` and `regexp/`, using borrowed Units and identical coordinates.
- Risk/fallback: coordinates/host source break; source-revert S7, retain correctness repairs, re-scope without runtime dual storage.

## Throughput and verification

Stage estimates remain planning ranges, not measured throughput; re-estimate after S2/S3. No T022 attempt budget governs these rebuild stages.

Lead serializes iMac timing (~9 min triage/~25 min 30-block comparison); retain
K=6, complete formal precision/health evidence, held-out 30 pairs and RSS >=15
alternating pairs using qualified host manifests. While an exact candidate is
measuring, implementers run correctness and design the next stage on isolated
branches; no source/result drift, host timing overlap or cancellation of others.
Every stage receipt records hashes, both relative baselines, deletions, counters,
all local regressions, aggregate results and the lead decision in the repository.
