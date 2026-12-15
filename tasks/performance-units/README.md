# Performance-unit plans

Which frozen plan belongs to which task, and what happened to it.

Each `<unit>.json` here freezes one performance unit before implementation:
its base revision, queue binding, profile receipts, target and control
cases, thresholds and attempt budget. How to write, validate, screen and
decide a plan is in
[docs/performance-workflow.md](../../docs/performance-workflow.md). The
field meanings and decision states are in
[docs/benchmarking.md](../../docs/benchmarking.md#unit-plans-and-decisions).

## Rules

- A plan is frozen once committed. Its outcome is recorded in the index
  below and in the owning task, never by editing the JSON. The one
  permitted edit is advancing `migration.current_stage` in a migration
  plan, which the stage decision reads.
- `tools/benchmark/performance_decision.py` accepts schema 1 (leaf plans
  without `unit_kind`) and schema 2 (`unit_kind` of `leaf` or `migration`),
  so older plans stay byte-identical and keep their SHA-256 bindings.
- Evidence a plan or task cites under `target/` or `/tmp` is a local
  artifact and is not retained; the hashes identify it.
- Add a row when a plan is committed and update its outcome when the task
  records one.

## Index

Tasks are named by id; a task file is `tasks/T0NN-*.md` or, once closed,
under `tasks/archive/`. T018 and T021 entries are in those tasks' archived
logs, under a dated heading that names the unit. The plan JSON has no date
field: Base is `base_sha` and that commit's date. Outcomes are quoted from
task files only. "not recorded" means no task file names the plan; it says
nothing about whether the code exists.

| Plan (`<name>.json`) | Task | Base | Recorded outcome |
| --- | --- | --- | --- |
| `t082-wave8` | T082 | `b06c1afc` 2026-12-15 | frozen plan for Wave 8 R2 (Phase-1 non-number/captured binary+compare + safe primitive string concat, hoisted `Array.prototype.sort` `ComparatorPlan` & zero-duplicate natural-run merge skip, zero-clone `realm_array_has_no_index_hazard`, by-reference `push_borrowed_static_callee_frame`); formal Policy v8 gates pending |
| `t082-wave7` | T082 | `85eb88c2` 2026-12-14 | **retained (unconditional Policy v8 promotion, `reasons: []`) and integrated onto `main`** at candidate `b06c1afc` (Wave 7 R2: in-segment borrowed static callee pushes for direct-leaf `CallGlobal`/`CallLocal` with lazy clone in `commit_switched_frames_cold`, dense 8-B `extra_values` & `EntryColdEnv.promoted` + unified `try_fast_global_op_promoted` `8,192 -> 7,680 B` checking `extra_slot(cidx)` before 104-B `global_caches` with `DoubleOffset::pinned()` + inlined pinned `try_guarded_math_in_regs`, and `hot_mono_accessor` + single-pass `cached_get_named_miss_outcome` + direct-leaf `invoke_cached_accessor`; `run_frame_dispatch::<false>` unchanged at `12,112 B`, `189` spills, `87` `movabsq`, `0` `canon_nan`; independent reviews `707a331f` `APPROVE`, Miri 34/34, Test262 `42,672/42,672` 0 gap CI run `49502943082` burndown `7b3ae88c...`); decision receipt `20261215T103319Z-t082-wave7-v8-decide-k6` (`wave7-decision.json` `766dca5a...`, `decide_rc=0`, `reasons: []`): K=6 panel `20261215T085957Z-t082-wave7-v8-panel` (`complete.json` `cf74b9e2...`) 87/87 `pass` (`failures: []`, Broad `0.9967–1.0134x`, Sent `0.9679–1.0298x`, Dev `0.9903–1.0175x`, Ext `0.9825–1.0028x`, Portfolio `0.9865–1.0069x`, target K=6 `math-partial-sums 0.9334x` / `0.9027x` insns), 30-block formal `20261215T085958Z-t082-wave7-v8-formal` (`summary.json` `ad42a0df...`, zero disturbance, `imprecise_cases: []`: Broad25 `1.0030x`/`0.5627x` NG **25/25 `< 1.00x` NG**, Sent6 `1.0156x`/`0.7851x` NG **6/6 `< 1.00x` NG**, Dev11 `1.0137x`/`0.9876x` NG 6/11 `< 1.00x` NG `meriyah/parse 0.9926x`, Ext45 `1.0007x`/`0.7293x` NG 31/45 `< 1.00x` NG `bitops-bitwise-and 0.9167x`/`1.0086x` NG, `math-partial-sums 0.9269x`/`1.2811x` NG, `hash-map 0.9552x`/`1.0458x` NG, All87 `1.0040x`/`0.7070x` NG **68/87 `< 1.00x` NG**), K=6 30-pair held-out `20261215T103259Z-t082-wave7-v8-heldout-k6` (`complete.json` `07137684...`, zero disturbance: `1.0063–1.0169x` gm `1.0127x <= 1.0128x`, `0.9994x` insns, 9/9 `pass`, `nonpersistent`); frozen plan unchanged |
| `t082-wave6` | T082 | `582fa5c3` 2026-12-14 | **retained (unconditional Policy v8 promotion, `reasons: []`) and integrated onto `main`** at Attempt-2 candidate `85eb88c2` (Wave 6 R3 + R4: single-pass Discover+in_degree cycle GC & compacted pre-sized snapshot tables, megamorphic `SetPropNamed` (`MEGA_WRITABLE_BIT` + lock-free `MegaTable::{write_shared_into,write_owned_into}`) & unified slice-free `try_fast_set_named` shrinking `try_fast_set_named::<false>` `1,936 -> 1,360 B`, promoted-global loop-span reset & single-hop bitwise/shift ops, and R4 inlined `IdIndex::find_position` + zero-spill 3-register `try_fast_set_string_prop` / `ObjectRef::try_overwrite_ordinary_string_prop_fast`; `run_frame_dispatch::<false>` unchanged at `12,112 B`, `189` spills, `87` `movabsq`, `0` `canon_nan`; Attempt-1 `a1b91c94` rejected at K=6 panel `20261215T031644Z-t082-wave6-v8-panel` solely on `sentinel/string_key_map_churn`, fixed in R4 `85eb88c2` dropping it to `0.9590x` base / `0.5311x` NG; independent reviews `707a331f` `APPROVE`, Miri 33/33, Test262 `42,672/42,672` 0 gap CI run `49467274893` burndown `fc8af35d...`); decision receipt `20261215T062750Z-t082-wave6-v8-decide-a2` (`wave6-decision.json` `8ecd01f7...`, `decide_rc=0`, `reasons: []`): K=6 panel `20261215T045845Z-t082-wave6-v8-panel-a2` (`complete.json` `7551bd47...`) 30/30 lane×layout pass & 87/87 cases `pass` (Broad `0.9759–1.0213x`, Sent `0.9679–1.0236x`, Dev `0.9854–1.0154x`, Ext `0.9802–1.0027x`, Portfolio `0.9800–1.0111x`, target K=6 `date-format-tofte 0.8971x`), 30-block formal `20261215T045846Z-t082-wave6-v8-formal-a2` (`summary.json` `1c1dc1a7...`, zero disturbance: Broad25 `0.9831x` / `0.5618x` NG **25/25 `< 1.00x` NG**, Sent6 `0.9887x` / `0.7744x` NG **6/6 `< 1.00x` NG**, Dev11 `0.9888x` / `0.9741x` NG 6/11 `< 1.00x` NG, Ext45 `0.9850x` / `0.7275x` NG 31/45 `< 1.00x` NG `date-format-tofte 0.8994x` / `cdjs 0.9028x` / `bitops-bitwise-and 0.9308x`, All87 `0.9852x` / `0.7039x` NG **68/87 `< 1.00x` NG**), 30-pair held-out `20261215T045847Z-t082-wave6-v8-heldout-a2` (`panel.json` `4fccdc4d...`, zero disturbance: `1.0017x` wall / `0.9978x` insns, 9/9 pass, 0 events); frozen plan unchanged |
| `t082-wave45` | T082 | `658939ea` 2026-12-14 | **retained (unconditional Policy v8 promotion, `reasons: []`) and integrated onto `main`** at Attempt-2 candidate `582fa5c3` (Wave 4.4c + Wave 5A + Wave 5B + R2/R3/R3b/R4: compact inline TypedArray read/write + Miri-verified `to_int32_fast` / `round_ties_even` `clamp_uint8_u8`, lock-free `MegaTable`, literal `String.prototype.replace`, stack-`AsciiBuf` Date formatters, temp-arg `CallLocal`/`CallGlobal` + `upvalue_call_fuse` + `BORROWED_ANCESTOR_FLAG` self-recursion, merged guarded Math keeping `RegOp::Return < 128`, non-cold `fast_number_rem_f64`, and R4 `DoubleOffset::pinned` + opaque `encoded_canon_nan_cold` eliminating `run_frame_dispatch::<false>` Skylake `movabsq` DSB stalls; `run_frame_dispatch::<false>` `13,296 -> 12,112 B`, `movabsq` `137 -> 87`; Attempt-1 `ae88db94` rejected at K=6 panel `20261214T204345Z-t082-wave45-v8-panel` on `broad/local_read` & `broad/global_read`, fixed in R4; independent reviews `707a331f` `APPROVE`, Miri 32/32, Test262 `42,672/42,672` 0 gap CI run `49407739668` burndown `ef5b8139...`); decision receipt `20261214T235146Z-t082-wave45-v8-decide-a2` (`wave45-decision.json` `e906e8ef...`, `decide_rc=0`, `reasons: []`): K=6 panel `20261214T222205Z-t082-wave45-v8-panel-a2` (`complete.json` `e48a98c8...`) 30/30 lane×layout `< 1.00x` & 87/87 cases `pass` (Broad `0.9472–0.9739x`, Dev `0.9613–0.9828x`, Ext `0.9320–0.9562x`, Portfolio `0.9396–0.9629x`, Sent `0.9266–0.9912x`, target K=6 `d3-delaunay 0.9483x`), 30-block formal `20261214T222221Z-t082-wave45-v8-formal-a2` (`summary.json` `bdb35402...`, zero disturbance: Dev11 `0.9786x` / `0.9855x` NG, Broad25 `0.9790x` / `0.5703x` NG, Sent6 `0.9552x` / `0.7808x` NG 6/6 `< 1.0x` NG, Ext45 `0.9513x` / `0.7385x` NG, All87 `0.9629x` / `0.7138x` NG 67/87 `< 1.00x` NG), 30-pair held-out `20261214T222221Z-t082-wave45-v8-heldout-a2` (`panel.json` `33afcebd...`, zero disturbance: `0.9753x` wall / `0.9758x` insns, 9/9 pass, 0 events); frozen plan unchanged |
| `t082-wave3` | T082 | `c534c636` 2026-12-14 | **retained (unconditional Policy v8 promotion, `reasons: []`) and integrated onto `main`** at candidate `48138837` (100% safe Rust, 0 `unsafe`: pure-Array `dense_hot` + 3-GPR `RegWindow` `SetPropNamed`/`GetProp`/`SetProp`/`SetPropIndex` with TypedArray computed fast paths, in-place `write_shared_slot_by_id_ref`, `flags::GLOBAL_OBJECT`, single-check `to_int32`/`to_uint32` & algebraic `pow`, zero-exit `Date` fast natives, `DirectEvalCache` LRU & `ScopeLease`/`closure_immune_to_parent_direct_eval` pruning, outlined `try_binary_global_promoted` & lazy `promoted_cache`; `run_frame_dispatch::<false>` `13,392 -> 13,296 B / 184 -> 163` spills; independent reviews `0977688a`/`b01d9076`/`f33e031b` `APPROVE`, `binding_fuzz` 1,200 seeds 0 new regressions, Test262 `42,672/42,672` 0 gap CI run `49246499322` burndown `2761b9ab...`); decision receipt `20261214T101724Z-t082-wave3-v8-decide` (`wave3-decision.json` `264ecc90...`, `decide_rc=0`, `reasons: []`): K=6 panel `20261214T084228Z-t082-wave3-v8-panel` (`complete.json` `7692d95e...`) 30/30 lane×layout pass & 87/87 cases pass (`failures: []`, `missing: []`, Dev `0.9654–0.9800x`, Ext `0.9651–0.9870x`, Sent `0.9544–0.9824x`, Portfolio `0.9679–0.9884x`, Broad `0.9745–1.0072x`, target K=6 `d3-delaunay 0.8938x`), 30-block formal `20261214T084231Z-t082-wave3-v8-formal` (`summary.json` `a0ee1757...`, zero disturbance: Dev11 `0.9749x` / `1.0078x` NG `d3-delaunay 0.8841x`, Broad25 `0.9863x` / `0.5829x` NG, Sent6 `0.9643x` / `0.8151x` NG, Ext45 `0.9816x` / `0.7770x` NG `date-format-tofte 0.8638x`, All87 `0.9809x` / `0.7418x` NG 66/87 `< 1.00x` NG), 30-pair held-out `20261214T084232Z-t082-wave3-v8-heldout` (`panel.json` `76c8b96d...`, zero disturbance: `0.9864x` wall / `0.9924x` insns, 9/9 pass, 0 events); frozen plan unchanged |
| `t082-b2` | T082 | `01cc9acc` 2026-12-14 | **promoted and integrated under Lead Promotion Decision (T022 overall-first)** at candidate `0da7f45d` (Stage B2: unified `FrameTemplate`/`FrameCallPlan`, in-dispatch `RegOp::New`, `HAS_INLINE_CELLS` capturing closures, `LAZY_ARGUMENTS` sentinel, T4 shared-stack unification; independent 2-round adversarial review `APPROVE`, Miri 28/28, `binding_fuzz` 1,200 seeds 0 new regressions, Test262 `42,672/42,672` 0 gap CI run `49209779546` burndown `86808089...`); decision receipt `20261214T055050Z-t082-b2-v8-decide` (`b2-decision.json` `8b7c12e9...`, `failures: []`): K=6 panel `20261214T040030Z-t082-b2-v8-panel` (`complete.json` `7dfc197a...`) 30/30 lane×layout pass (Dev `0.9271–0.9445x`, Portfolio `0.9654–0.9884x`, Ext `0.9702–0.9915x`, Broad `0.9767–1.0043x`, Sent `0.9504–1.0049x`, targets K=6 `immutable/persistent 0.8349x` & `graphlib/paths 0.7687x`), 30-block formal `20261214T040030Z-t082-b2-v8-formal` (`summary.json` `dc29c864...`, zero disturbance, continuation `20261214T053217Z-t082-b2-v8-cont` empty: Dev11 `0.9291x` / `1.0345x` NG 11/11 `< 1.0x` base & 6/11 `< 1.0x` NG, Broad25 `0.9708x` / `0.5907x` NG 24/25 `< 1.0x` NG, Sent6 `0.9700x` / `0.8440x` NG 5/6 `< 1.0x` NG, Ext45 `0.9710x` / `0.7916x` NG Kraken 14/14 `< 1.0x` NG, All87 `0.9655x` / `0.7561x` NG 66/87 `< 1.00x` NG), 30-pair held-out `20261214T040031Z-t082-b2-v8-heldout` (`panel.json` `2f03d232...`, zero disturbance: `0.9336x`, 9/9 pass, 0 events); sole disclosed mechanical item in `b2-decision.json`: `audio-beat-detection` `Date.getTime()` `1.0131x` `incomplete` alert (wall `0.9817x` faster); frozen plan unchanged |
| `t082-b1e` | T082 | `79e35502` 2026-12-13 | **promoted and integrated under Lead Promotion Decision (T022 overall-first)** at candidate `455779a9` (combining U1′ + Stage B1 + Stage E, supersedes `t082-b1-execframe`; independent reviews `APPROVE`, Miri 20/20, Test262 `42,672/42,672` 0 gap CI run `49188339167` burndown `251e9c94...`); decision receipt `20261214T024039Z-t082-b1e-v8-decide` (`b1e-decision.json` `6ea720ec...`): K=6 panel `20261214T005642Z-t082-b1e-v8-panel` (`complete.json` `7949bd69...`) 30/30 lane×layout cells `< 1.000x` (Dev `0.9258–0.9393x`, Broad `0.9194–0.9606x`, Sentinel `0.9052–0.9408x`, Portfolio `0.9413–0.9657x`, targets K=6 `d3-delaunay 0.8082x`, `lodash 0.9261x`, `recursive_call_tree 0.8453x`), 30-block formal `20261214T005643Z-t082-b1e-v8-formal` (`summary.json` `275dfd57...`, zero disturbance: Dev11 `0.9355x` / `1.1135x` NG 11/11 `< 1.0x` base, Broad25 `0.9552x` / `0.6079x` NG, Sent6 `0.9313x` / `0.8733x` NG, JS3 `0.9235x` / `0.8687x` NG, Kraken `0.9980x` / `0.6750x` NG, SunSpider `0.9870x` / `0.8910x` NG), 30-pair held-out `20261214T005644Z-t082-b1e-v8-heldout` (`panel.json` `2cd2c014...`, zero disturbance: `0.9570x`, 9/9 pass, 9/9 insns `< 1.0x` `0.8399–0.9970x`, 0 events); disclosed 4 mechanical tool items in `b1e-decision.json` (no real regressions): (1) `recursive_call_tree` 1 single K0 pair `1.0007x` during logged `72.3% otool-classic` while 29/30 pairs were `0.7671–0.9114x` (insns `0.8468x` on 30/30, formal `0.8372x`), (2) `audio-beat-detection` K0 `1.0117x` `Date.getTime()` `incomplete` alert while 6/6 layouts beat base in wall (`0.9832–0.9989x`), (3) `base` `array_allocation` 1-shot linearity probe `1.2128 > 1.15` (30/30 blocks valid), (4) `sentinel/heterogeneous_property_read` formal 95% CI half-width `2.78%` (`1.0228x`, K=6 panel `pass`); frozen plan unchanged |
| `t082-b1-execframe` | T082 | `79e35502` 2026-12-13 | **superseded by `t082-b1e`**; attempt 1 **rejected at K=6 panel** (`20261213T230351Z-t082-b1u1-v8-panel`, cand `de5c293d`, zero disturbance, review `APPROVE`, Miri 20/20, Test262 `42,672/42,672` 0 gap): sole failure was `external/kraken-1.1/audio-beat-detection` instruction hard cap (`min 1.0189x`, `median 1.0278x`, `wall 0.9992x`; time-dependent `(new Date()).getTime()` workload with ~1% same-binary run-to-run spread in `20261213T165839Z-t082-ta-abd-diag`); 86/87 cases passed, 3/3 targets passed (`d3-delaunay 0.8249x`, `lodash 0.9467x`, `recursive_call_tree 0.8238x`), and 30/30 lane×layout cells were `< 1.0x`; queued formal (`20261213T230352Z-t082-b1u1-v8-formal`) and held-out (`20261213T230353Z-t082-b1u1-v8-heldout`) cancelled to avoid wasted iMac time |
| `t082-ta-elem` | T082 | `79e35502` 2026-12-13 | **superseded by `t082-b1-execframe`**; attempt 1 **rejected** (`20261213T173842Z-t082-ta-v8-decide`, `da54e259...`, cand `33c8ecb7`, review `APPROVE`, Test262 `42,672/42,672` 0 gap): target `d3-delaunay` `0.8082x` (`1.3349x` NG), formal Dev11 `0.9893x` / Ext45 `1.0001x` / Broad25 `1.0166x` / Sent6 `1.0147x` / All87 `1.0044x`, held-out `1.0106x` (insns `0.999–1.000x`, `d3-array` `0.9702x`); panel `audio-beat-detection` hard-cap fail diagnosed as Case A layout artifact (`20261213T165839Z-t082-ta-abd-diag`, base spread `1.0285x` vs cand `1.0159x`, wall faster 5/6); cleaned U1′ (`f8f28f4b`) combined into `t082-b1-execframe` |
| `t082-d1-gc` | T082 | `00b4a03b` 2026-12-12 | frozen plan for Stage D1 safe Rust cycle GC threshold and exit double-GC fix; pending lead iMac screening |
| `executor-bundle` | T076 | `19125d48` 2026-10-23 | All three instruction-filter misses retained; U1 target 1.008294/14 control breaches, U2 target 0.997339, U3 target 0.987715/audio control 1.010866; runtime restored, no survivor, 0/2 screens spent; lead decision reserved |
| `live-named-property-proof` | T072 | `6e899d24` 2026-10-23 | Closed without promotion: candidate 6c122407, triage 0.949774 / 0.913469, zero exact gaps; both screens incomplete on collection failures, 2/2 spent |
| `positional-call-activation` | T069 | `b93e4daa` 2026-10-23 | promoted by the [lead decision](../archive/T069-call-activation.md#lead-promotion-decision-2026-10-23) under overall-first: formal development 0.957, external 0.998, portfolio 0.992, held-out 0.930; strict moment/diff/graphlib payoff misses recorded; receiver repair `e38e85fc`; integrated |
| `ownership-aware-register-transfer` | T070 | `b93e4daa` 2026-10-23 | Closed without promotion; lead declined screen 1; `b74a84a9` broader triage 0.975245 misses <=0.97; last screen unused; correctness pass, source retained on branch |
| `cli-size-class-allocator` | T066 | `9eba7a1d` 2026-10-21 | decision `20261022T225522Z` rejected on the sentinel lane (user override) and the unsatisfiable x86 resource gate; promoted by the [lead decision](../archive/T066-size-class-allocator.md#lead-promotion-decision-2026-10-22) and integrated |
| `regexp-lazy-quantifier-current-base-v6` (runner plan `979741ca`) | T058 | `a68a9f46` 2026-10-19 | rejected on sole valid K=6 screen: recursive instruction hard cap; first disturbed run invalid, no reset/re-decision; [record](../archive/T058-v6-rejection.md) |
| `regexp-lazy-quantifier-bounded-helper-v6` (runner plan `6747434f`) | T058 | `a68a9f46` 2026-10-19 | retained (`ready_for_unit_gates`) on its sole attempt: K=6 selection pass, papaparse/csv formal 0.0806, held-out pass, Test262 zero gap; candidate `736200aa`; [record](../archive/T058-regexp-lazy-quantifiers.md) |
| `regexp-lazy-quantifier-steps-v5-remeasure` | T058 | `351004f3` 2026-10-19 | closed inconclusive: sole bitops formal width 3.7343% at 240; all jobs clean, decision exit 1; old unit exhausted, no v6 re-decision |
| `regexp-lazy-quantifier-steps` | T058 | `351004f3` 2026-10-17 | attempt 1 closed incomplete: formal cap half-width 3.5433%, no promotion; r2 held-out/decision cancelled; original plan unchanged, one remaining attempt bound below |
| `string-unit-views-primitives` (referenced at `7d3b26c1`, JSON not imported) | T057 | `a68a9f46` 2026-10-19 | abandoned after diagnostic triage; 0 acceptance attempts; no promotion; [T057](../T057-string-code-units.md) |
| `string-handles-ascii-search-boundaries` | T057 | `351004f3` 2026-10-17 | attempt 1: PROMOTE under v4 after clean replacement K=6 held-out panel and precise formal continuation; candidate `026476d5`, integrated into main; [T057](../T057-string-code-units.md) |
| `interpreter-core-v2-atoms-layouts` | T056 | `351004f3` 2026-10-17 | stage 1 governing v4 screen pass, integrated at `ab9c29b6`; stage 2 `873c9bc5` full/exact gates pass but its sole cumulative-budget screen rejected (complete K=6; portfolio lane 1.1082-1.1136 over 1.00725); attempt spent, stage 2 implementation shape closed, not merged |
| `interpreter-core-v2-kernel-layout-authority` | T064 / T056 | `9eba7a1d` 2026-10-21 | closed-rejected by lead 2026-10-22: K aborted before timing, outlining abandoned after K1/Repair 1 both block 46/86 instruction cases; zero timed attempts, K allowance untouched but moot; `0a9af81b` spent and one shared A+B reserve unchanged; [closure](../archive/T064-kernel-layout-authority-closure.md) |
| `interpreter-core-v2-layout-edges` | T056 | `f58c696e` 2026-10-20 | closed-superseded by kernel-layout-authority; `0a9af81b` valid K=6 failure remains spent, exactly one shared A+B reserve carried; final standing unresolved; [closure](../archive/T064-layout-edges-closure.md) |
| `compact-named-read-single-hot-probe` | T049 | `21e55fe2` 2026-10-16 | one screen failed: target 0.9822 and four controls exceeded 1.03; budget exhausted, runtime reverted, no formal run |
| `own-data-cache-hot-answers-x86` | T041 | `06f0ecd3` 2026-10-12 | rejected on its single wall-time screen; runtime reverted |
| `typed-loop-boxed-demand-provenance` | T045 | `27ca5140` 2026-10-13 | candidate `dae07218` correctness/review/CI and zero-gap coverage pass; first screen pending, no retention |
| `selected-stream-readonly-virtual-bank-typed-loops` | T044 | `27ca5140` 2026-10-13 | both screens failed their control ceiling; budget exhausted, runtime and layout reverted |
| `prepared-cached-readonly-eval-owned-execution` | T042 | `06f0ecd3` 2026-10-12 | two screens failed; runtime reverted, no formal qualification |
| `ascii-string-literal-span-copy` | T021 | `0c31864b` 2026-07-28 | rejected |
| `base-class-constructor-direct-slots` | not recorded | `d3f9c179` 2026-07-28 | not recorded |
| `borrowed-fast-native-predispatch` | T021 | `620bb67b` 2026-07-30 | rejected |
| `box-shaped-pair-storage` | T019 | `32a00b0e` 2026-07-29 | rejected |
| `boxed-string-virtual-index-properties` | T021 | `620bb67b` 2026-07-30 | rejected |
| `cached-direct-leaf-numeric-call-graph` | T021 | `0745c018` 2026-07-30 | rejected |
| `capture-free-regexp-program` | T021 | `af4a65a1` 2026-07-29 | rejected at promotion, after a retained fast screen |
| `chunked-compound-string-accumulator` | T021 | `620bb67b` 2026-07-30 | rejected |
| `compact-generic-bytecode-core` | T021 | `50a20d60` 2026-07-29 | rejected |
| `compact-hot-dispatch` | T021 | `6cac3f50` 2026-07-28 | rejected |
| `compact-hot-op-error-abi` | T026 | `2093eeab` 2026-08-03 | rejected |
| `compact-named-property-access` | not recorded | `adb77520` 2026-08-14 | not recorded |
| `compilation-graph-static-property-names` | T029 | `13e5d229` 2026-08-03 | rejected at promotion |
| `contiguous-direct-call-frame-stack` | T021 | `620bb67b` 2026-07-30 | rejected |
| `default-data-property-storage` | T018 | `e66d0303` 2026-07-29 | rejected |
| `dense-index-numeric-leaf` | T021 | `6cac3f50` 2026-07-28 | rejected |
| `dense-primitive-predicate-scan` | T021 | `60e28ecf` 2026-07-31 | rejected |
| `direct-construction-realm-context` | T021 | `32a00b0e` 2026-07-29 | rejected at source audit; never screened |
| `direct-eval-selected-bindings` | T021 | `4d14ee5a` 2026-07-28 | retained (fast); promotion inconclusive |
| `direct-leaf-class-construction` | not recorded | `adb77520` 2026-08-14 | not recorded |
| `direct-leaf-frame-cold-state` | T021 | `6cac3f50` 2026-07-28 | rejected |
| `direct-leaf-lazy-loop-plan-state` | T021 | `8a49ac9b` 2026-07-28 | rejected |
| `direct-leaf-tail-frame-reset` | T021 | `af4a65a1` 2026-07-29 | rejected |
| `direct-readonly-upvalue-frame-sharing` | not recorded | `e66d0303` 2026-07-29 | not recorded |
| `direct-slot-capture-closures` | T021 | `7d0f6bdb` 2026-07-29 | rejected |
| `discarded-binary-branch-superinstruction` | T028 | `e11b5d19` 2026-08-03 | rejected |
| `discarded-dynamic-string-reuse` | T018 | `7fffa88d` 2026-07-27 | fast targets and controls met; promotion inconclusive |
| `discarded-member-assignment-value-transfer` | T018 | `46ceb4f6` 2026-07-29 | rejected on a diagnostic screen; no formal decision |
| `exact-simple-regexp-atom` | T021 | `32856150` 2026-07-29 | retained (fast); promotion inconclusive |
| `for-in-ordinary-key-cache` | T021 | `da94a017` 2026-07-27 | retained on a local fast gate only; promotion not run |
| `frame-independent-native-construction` | T021 | `14d9f2f6` 2026-07-30 | retained (fast); promotion inconclusive |
| `frame-verified-direct-local-opcodes` | T027 | `bea6aacf` 2026-08-03 | rejected |
| `frameless-string-equality` | not recorded | `9c58edba` 2026-09-22 | not recorded |
| `general-call-activation-cost` | not recorded | `adb77520` 2026-08-14 | not recorded |
| `guarded-math-unary-call-opcode` | T021 | `10ba7595` 2026-07-30 | retained (fast and promotion) |
| `idempotent-dynamic-cell-overlay` | T021 | `620bb67b` 2026-07-30 | retained (fast and promotion) |
| `immediate-object-slot-read-cache` | T021 | `6cac3f50` 2026-07-28 | rejected |
| `incremental-frame-deopt-cell-overlay` | T021 | `60e28ecf` 2026-07-31 | rejected |
| `inline-regexp-match-state-list` | T021 | `10ba7595` 2026-07-30 | rejected |
| `isolated-class-field-data-install` | not recorded | `f0b3ea87` 2026-07-28 | not recorded |
| `lazy-weak-object-refcount` | T019 | `32a00b0e` 2026-07-29 | rejected |
| `native-callback-direct-leaf-bridge` | T021 | `32a00b0e` 2026-07-29 | rejected |
| `number-only-local-assignment-program` | T021 | `60e28ecf` 2026-07-31 | rejected |
| `number-only-numeric-leaf-program` | T021 | `0c31864b` 2026-07-28 | accepted; promotion inconclusive |
| `numeric-recursive-call-cluster` | T021 | `6cac3f50` 2026-07-28 | rejected |
| `ordinary-bytecode-value-only-exit` | T021 | `32a00b0e` 2026-07-29 | rejected |
| `owned-number-binary-operands` | T021 | `50a20d60` 2026-07-29 | rejected |
| `packed-typed-loop-scalars` | T030 | `e68abfc9` 2026-08-03 | rejected |
| `primitive-string-prototype-read-cache` | T021 | `6cac3f50` 2026-07-28 | rejected |
| `realm-object-arena` | T023 | `32a00b0e` 2026-07-29 | rejected |
| `realm-regexp-program-cache` | T033 | `93f98a4a` 2026-09-22 | in the batch rejected at promotion; no separate decision recorded |
| `realm-single-code-unit-strings` | T031 | `a8e9d253` 2026-09-05 | retained (promotion) |
| `realm-string-prototype-direct-read` | T021 | `0745c018` 2026-07-30 | retained (promotion) |
| `regexp-choice-stack-capture-undo` | T025 | `c62314aa` 2026-08-02 | migration; stage 2 advance, stage 3 abort |
| `regexp-cow-capture-snapshots` | T021 | `14d9f2f6` 2026-07-30 | rejected |
| `regexp-first-continuation-repetition` | T021 | `7d0f6bdb` 2026-07-29 | rejected |
| `regexp-literal-shared-blueprint` | T021 | `14d9f2f6` 2026-07-30 | rejected |
| `shaped-prototype-slot-reads` | T032 | `5702c789` 2026-09-06 | retained (promotion, 60 blocks) |
| `shared-functional-replace-input` | T021 | `60e28ecf` 2026-07-31 | retained (promotion) |
| `shared-instance-field-key-install` | T021 | `6cac3f50` 2026-07-28 | rejected |
| `shared-slot-promotion-compaction` | T021 | `6cac3f50` 2026-07-28 | rejected |
| `small-property-storage-threshold-12` | not recorded | `fe8d287e` 2026-07-29 | not recorded |
| `string-wrapper-shared-data-buffer` | T018 | `e66d0303` 2026-07-29 | rejected |
| `transition-shape-object-storage` | T021 | `50a20d60` 2026-07-29 | rejected |
| `typed-loop-branchy-dense-element-transform` | T021 | `60e28ecf` 2026-07-31 | rejected |
| `typed-loop-branchy-nested-dense-read` | T021 | `4023b3dd` 2026-07-31 | retained (promotion) |
| `typed-loop-computed-index-write` | T018 | `1e534b1f` 2026-07-27 | retained (fast); promotion inconclusive |
| `typed-loop-dense-object-number-read` | T021 | `620bb67b` 2026-07-30 | rejected |
| `typed-loop-dense-tail-append` | T021 | `60e28ecf` 2026-07-31 | withdrawn at preflight; never screened |
| `typed-loop-entry-expanded-numeric-helper-bodies` | T021 | `620bb67b` 2026-07-30 | rejected |
| `typed-loop-entry-prepared-numeric-helper-graph` | T021 | `14d9f2f6` 2026-07-30 | rejected |
| `typed-loop-fixed-index-nested-dense-read` | T021 | `60e28ecf` 2026-07-31 | rejected |
| `typed-loop-isolated-prepared-numeric-helper-graph` | T021 | `14d9f2f6` 2026-07-30 | rejected |
| `typed-loop-numeric-object-fields` | T021 | `930eaeb8` 2026-07-29 | rejected |
| `typed-loop-register-file-compaction` | T021 | `7d0f6bdb` 2026-07-29 | retained (fast); promotion not claimed |
| `typed-loop-same-region-plan-decline` | not recorded | `adb77520` 2026-08-14 | not recorded |
| `typed-loop-scratch-reuse` | T021 | `6cac3f50` 2026-07-28 | accepted; no decision artifact recorded |
| `typed-loop-sloppy-global-numeric-sinks` | T018 | `c8c24648` 2026-07-27 | retained (fast); promotion inconclusive |
| `typed-loop-unbound-numeric-native-call` | not recorded | `32a00b0e` 2026-07-29 | not recorded |
| `wide-compact-tier` | not recorded | `adb77520` 2026-08-14 | not recorded |
| `wide-tier-interpreter-exits` | T033 | `93f98a4a` 2026-09-22 | screen pass; rejected at batched promotion |
| `wide-tier-math-calls-and-field-thunks` | T033 | `93f98a4a` 2026-09-22 | screen attempt 1 failed; nothing later recorded |

| `class-field-batch-install` | T037 | `e54e33eb` 2026-10-09 | retained (promotion re-decision): candidate `af4d0d3c`, lead rule `dbf98c55`, hashed audio-dft base A/A; implementation on `integration/batch-1`; [integration record](../T037-integration-batch-1.md) |
| `global-numeric-binding-sinks` | T018 | `e54e33eb` 2026-10-09 | original plan rejected; [leaf history](../archive/T018-batch-1-leaf-screens.md); reopened under the separate repin plan below |
| `global-numeric-binding-sinks-repin` | T037 | `e54e33eb` 2026-10-09 | live plan; retained (promotion re-decision): candidate `af4d0d3c`, lead rule `dbf98c55`, hashed audio-dft base A/A; implementation on `integration/batch-1`; [integration record](../T037-integration-batch-1.md) |

- `ordinary-own-slot-hot-read-fat-lto.json`: T053, frozen on 9a0eeeca with fresh fat-LTO profiles; sole complete screen failed six controls despite hash-map gain; budget exhausted, runtime restored, not promoted.
- `t082-d1-gc.json`: T082 Stage D1 (safe Rust GC live-proportional threshold + single-pass exit teardown), base `00b4a03b` (Q1 queue `cfa0719e...`, Policy v8 `639016da...`), **retained (promotion)** at candidate `57bd56f4` (includes T084 `1b4bf41b`): decision `20261213T100932Z-t082-d1-v8-decide` (`6fffc41a...`), K=6 panel `20261213T082551Z-t082-d1-v8-panel` pass, 30-block formal `20261213T091931Z-t082-d1-v8-formal` (`meriyah/parse` `0.8633x`, Dev11 `0.9650x`, All87 `0.9911x`), 30-pair held-out `20261213T091935Z-t082-d1-v8-heldout` `0.9738x` (9/9 faster, 0 events), Test262 `42,672/42,672` zero-gap.
- `t082-tax-fix.json`: T082 combined formal Policy v8 promotion of Stage Iter + Stage T0a + tax-fix R1–R3 (includes T084 `1b4bf41b`), base `65018e9b` (Q0 queue `8a7aa1ad...`, Policy v8 `639016da...`), **retained (promotion)** at candidate `9b51fcae`: decision `20261213T134205Z-t082-taxfix-v8-decide` (`90518dac...`, `reasons: []`), K=6 panel `20261213T120212Z-t082-taxfix-v8-panel` pass (K=6 Dev11 `0.9995x`, 4/6 layouts `< 1.000x`, targets `0.2848x`/`0.4418x`/`0.6999x`), 30-block formal `20261213T125355Z-t082-taxfix-v8-formal` + continuation `20261213T133610Z-t082-taxfix-v8-cont` (Ext45 `0.9648x`/`0.8293x` NG, Broad25 `0.8869x`/`0.6291x` NG with all 3 targets `< 1.0x` NG: `0.8398x`/`0.6386x`/`0.9188x`, Sent6 `0.9691x`, All87 `0.9465x`/`0.8098x` NG, natural-layout Dev11 `1.0015x` / Dev11 insns `0.9950x`; residual `big.js` `1.0474x` layout-sensitive on `1.0065x` insns, `0.8443x` NG), 30-pair held-out `20261213T125356Z-t082-taxfix-v8-heldout` `0.9062x` (9/9 pass, 0 events), Test262 `42,672/42,672` zero-gap.
