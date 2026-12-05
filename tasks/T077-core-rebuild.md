# T077: In-place core rebuild

- Status: active overall task; T078 clean core (`22e8f8a6`), post-T078 `RegCode` optimizations (`aee01f17`–`427b8714`), and execution-core **Stages 0–9** are on `main` ([Stage 0](diagnostics/T077-exec-core-stage0-acceptance.md)–[Stage 9](diagnostics/T077-exec-core-stage9-acceptance.md) acceptance). **Stage 10** (`agent/t077-exec-core-s10/agy`, runtime head `a5f5d0af` atop `6c3af86e`, 100% safe Rust, zero new `unsafe`) kept **S10.1 + S10.3a + S10.3b**, cleanly reverted **S10.2a** (`260b759e`) and **S10.2b** (`0b3ce25`) after 1 pass + 1 repair each, and **stopped at the 3-block preview** (`20261205T191149Z-t077-s10-preview`: Dev `0.9914`, Ext `0.9951`, Broad `0.9865` / Sent `1.0173` / Broad+Sent `0.9924`, 86-case `0.9937`), which missed the §4 preview gates without S10.2a/S10.2b; awaiting lead direction (accept smaller S10.1+S10.3 stack, re-scope, or revert).
- Implementation: Stage 9 (`c3da46c9`–`c0ba645c` atop `main` `a7678211`, `unsafe` strictly confined to `value/heap_rc.rs` and `value/repr/packed.rs`) is on `main` (`3d293f97`). Stage 10 on `agent/t077-exec-core-s10/agy` (`a5f5d0af`, 0 new `unsafe`): **S10.1** (`4ac0d2ef` + repair `1436889c`) replaced `param_slots_are_identity: bool` with `contiguous_param_base: u16` (`NO_REG`), added `ALL_LOCALS_FAST_READ` + combined `u64` arg checks in `try_fast_call_local`/`handle_call_global`, unified `BindingCell::with_value`, and corrected Stage 9 acceptance's `empty_loop`/`many_locals_call` attribution; **S10.2a** (`68744ea6` + `486f24ba`, reverted `260b759e`) showed deduplicating call helpers `14.3 -> 8.0 KiB` regressed wall (`1.0095` Dev) due to `sret`; **S10.2b** (`cb5948dd` + `455f96f9`, reverted `0b3ce25`) showed `LowLocalMasks` split blew `dispatch::<false>` budget (`22,096 B` / `21,808 B` > `21,504 B`); **S10.3a** (`0ded8f10`) added structural `FAST_CAPTURED_CELLS` (cleared on demotion/scope activation) and widened `fast_received_index` `32 -> 64`; **S10.3b** (`a5f5d0af`) added `FAST_COLD_CAPTURED_CELLS` + `safe_cell_read_slots` non-`CLEAN_SIMPLE` admission, deleted `try_binary_miss`, proved Amendment 4 (`fast_layout_id` & `load_prop_cache_cold` both live for `Object.defineProperty(globalThis, ...)` / dictionary / inherited properties), and corrected Stage 8 acceptance's S8.2 diagnosis (`dispatch::<false>` `21,072 B`, `−48 B`, `subq $376`).
- Verified at: Stage 9 on `main` `3d293f97` (formal 30-block `20261205T122843Z-t077-s9-formal-b30`: dev `0.8766×`, ext `0.9280×`, portfolio `0.9186×`; held-out `0.8824×`). Stage 10 branch head `a5f5d0af`: `check.sh` (incl. `agents`, `perf-counters`, `portable-value`, 5,176 Test262 subset), 0-warning release build, 4-way `compare-qjs.sh` `349/349 × 4`, dual debug stress `2,425/2,425 × 2`, `T077-s3a-depth-probe.py` `28/28` exact (`depthmine.py` `50/52`, `foreach release` `5278 -> 5243`), `binding_fuzz` `1,200/1,200` (0 regressions), Stage 7–8 differential fuzzers `1,500` seeds (0 `H != B` diffs), ASan release sanity (0 reports across `compare-qjs` 349 + `fuzzcall` 100 + `fuzzs8` 100), targeted exact Test262 `2,230/2,230` (0 gaps across 12 affected families). Preview `20261205T191149Z-t077-s10-preview` (`a5f5d0af` vs `6c3af86e`, 3 blocks, 0 heavy): Dev `0.9914` (`0` cases `> 1.020`, `diff 0.9451`, `papaparse 0.9630`), Ext `0.9951`, Broad `0.9865` (`global_read 0.8470`, `many_locals_call 0.9156`, `captured_read 0.9315`; `dynamic_method_call` `timer_limited` in all 3 blocks), Sentinel `1.0173` (`heterogeneous_property_read 1.1935`), Broad+Sent `0.9924`, 86-case `0.9937` — **FAILED §4 preview gate**.
- Evidence: [Stage 10 proposal & receipts](proposals/T077-exec-core-stage10.md), [Stage 10 fresh attribution](diagnostics/T077-stage10-attribution/README.md), [Stage 10 attribution data](diagnostics/T077-stage10-attribution/summary.json), [Stage 9 acceptance](diagnostics/T077-exec-core-stage9-acceptance.md), [Stage 9 proposal & receipts](proposals/T077-exec-core-stage9.md), [Stage 9 pricing data](diagnostics/T077-stage9-pricing/summary.json), [Stage 8 acceptance](diagnostics/T077-exec-core-stage8-acceptance.md), [Stage 8 proposal & receipts](proposals/T077-exec-core-stage8.md), [Stage 8 fresh attribution](diagnostics/T077-stage8-attribution/README.md), [Stage 7 acceptance](diagnostics/T077-exec-core-stage7-acceptance.md), [Stage 7 proposal & receipts](proposals/T077-exec-core-stage7.md), [Stage 7 fresh attribution](diagnostics/T077-stage7-attribution/README.md), [Stage 6 acceptance](diagnostics/T077-exec-core-stage6-acceptance.md), [Stage 6 proposal & receipts](proposals/T077-exec-core-stage6.md), [Stage 6 fresh attribution](diagnostics/T077-stage6-attribution/README.md), [Stage 5 acceptance](diagnostics/T077-exec-core-stage5-acceptance.md), [Stage 5 proposal & receipts](proposals/T077-exec-core-stage5.md), [Stage 5 fresh attribution](diagnostics/T077-stage5-attribution/README.md), [Stage 4 acceptance](diagnostics/T077-exec-core-stage4-acceptance.md), [Stage 4 proposal & receipts](proposals/T077-exec-core-stage4.md), [Stage 4 fresh attribution](diagnostics/T077-stage4-attribution/README.md), [Stage 3 acceptance](diagnostics/T077-exec-core-stage3-acceptance.md), [Stage 3 proposal & receipt](proposals/T077-exec-core-stage3.md), [Stage 3 fresh attribution](diagnostics/T077-stage3-attribution/README.md), [Stage 2 acceptance](diagnostics/T077-exec-core-stage2-acceptance.md), [Stage 2 proposal & receipt](proposals/T077-exec-core-stage2.md), [Stage 2 regression attribution](diagnostics/T077-stage2-attribution/README.md), [Stage 1 acceptance](diagnostics/T077-exec-core-stage1-acceptance.md), [Stage 0 acceptance](diagnostics/T077-exec-core-stage0-acceptance.md), [Phase 1 execution-core attribution](diagnostics/T077-exec-core-attribution/README.md), [Stage 1 proposal](proposals/T077-exec-core-stage1.md), [T078 archive](archive/T078-clean-core-architecture.md), [clean-core design](../docs/design/clean-core.md), [pre-existing review round 2](diagnostics/T077-preexisting-round2.md), [round-2 instructions](diagnostics/T077-preexisting-round2-instructions.md), [pre-existing review round 1](diagnostics/T077-preexisting-round1.md), [pre-existing semantic repairs](diagnostics/T077-preexisting-fixes.md), [S3c acceptance](diagnostics/T077-s3c-acceptance.md), [S3c final receipt](diagnostics/T077-s3c5-final/README.md), [depth repair](diagnostics/T077-s3c-r4/README.md), [C2 attribution](diagnostics/T077-s3c-c2/attribution/README.md), [S3b acceptance](diagnostics/T077-s3b-acceptance.md), [target](../docs/design/core-rebuild.md), [baseline](diagnostics/T077-baseline.md), [S3 plan](proposals/T077-s3-plan.md).
- Unresolved: Stage 10 3-block preview `20261205T191149Z-t077-s10-preview` missed §4 thresholds (Dev `0.9914` vs `<=0.985`, Ext `0.9951` vs `<=0.990`, Broad+Sent `0.9924` vs `<=0.980`, Portfolio `0.9937` vs `<=0.985`) after reverting S10.2a and S10.2b; `broad/dynamic_method_call` hit `timer_limited` in all 3 preview blocks; `sentinel/heterogeneous_property_read` regressed to `1.1935`; `depthmine.py` `foreach release` moved `5278 -> 5243` (`-35` frames); complete 42,672-case `--all --exact` Test262 scan deferred pending lead decision. Carried from Stage 9: `aarch64-unknown-linux-gnu` runtime CI for `host_allocations_fit_48_bits`; `Int32` blocked on `dispatch::<false>` headroom (`432 B` at `a5f5d0af`; first lead `1,340 B` of `movabsq DOUBLE_OFFSET`/`TAG_IMM_BASE`); iMac cycle counter unreliable since `20261205T032714Z`; `Rc` cycles unfinalized in ~13–15% of `fuzzs8` seeds identically in base and candidate; pre-existing conformance items.
- Next action: Lead decision on `agent/t077-exec-core-s10/agy` (`a5f5d0af` + receipts commit): (a) accept the clean, zero-`unsafe` S10.1+S10.3a+S10.3b stack (`dispatch::<false>` `21,072 B`, Dev `0.9914`, `diff 0.9451`, `global_read 0.8470`, structural `FAST_CAPTURED_CELLS` hardening, Stage 8 & 9 doc corrections) and run complete 42,672-case Test262 + formal 30-block/held-out, (b) re-scope Stage 10 (e.g., landing `FastReturn` without `LowLocalMasks` split, or freeing `dispatch::<false>` headroom via `movabsq` hoisting to reopen `Int32`), or (c) revert to `6c3af86e` while preserving the Stage 8/9 diagnostic corrections and `FAST_CAPTURED_CELLS` hardening.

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
