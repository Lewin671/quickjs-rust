# T086 Stage C layer C2 performance acceptance record

## Verdict

- **Outcome**: **rejected at Policy v9 K=6 layout panel (`2/2` attempts spent);
  closed without merging runtime code.** Diagnostic branch
  `agent/t086-stage-c2/claude` is retained on `origin` (commits `ec2eba2b`
  Attempt 1 and `fd2fa767` Attempt 2); no Attempt 3.
- **Why C2 was tested and why it is rejected**:
  - [T086](../archive/T086-modern-call-paths.md) specified Stage C layer C2
    *only if C1's numbers still justified it*. After Stage C1 moved bound calls,
    `apply`, accessors, and `super` onto clean frames, the exact-binary `main`
    `53ca08c4` macOS `sample` profile of the predeclared target
    `development/zod/validate` (`2,376` samples, receipt `c2f338b0…`) showed
    only `49/2,376` (`2.06%`) non-overlapping samples on Stage-C2-reachable cold
    paths (`call_resolved_general_slow` `33`, `vm_call_indirect` `10`,
    `accessor_ops` `6`); the plan declared `"mode": "override"` before
    measuring either attempt while keeping `development/zod/validate <= 0.95`,
    `max_attempts: 2`, Policy v9, and all T022 overall-first gates unchanged.
  - **Attempt 1 (`ec2eba2b`)** failed the K=6 panel (`20261223T073508Z`,
    `verdict.json` `c4b5a0fe…`) on `external/sunspider-1.0/bitops-3bit-bits-in-byte`
    (`wall_median 1.0827x`, persistent six-layout wall cost), `development/zod/validate`
    (`wall_median 1.0087x`, `insns 0.9955x`), and `external/sunspider-1.0/string-tagcloud`
    (`missing` instruction alert), with `portfolio` `1.0079x` (`1.0241x` on
    layout 4). Disassembly identified three compiler-level root causes:
    1. Calling `resume_after_miss` + `continue 'frame` inside
       `run_frame_dispatch_body` (`dispatch.rs`) turned the cold miss exit into
       an outer loop back-edge, inflating `run_frame_dispatch_fast` by `+336 B`
       (`12,112 -> 12,448 B`), `+9` spills (`190 -> 199`), and `+10` `movabsq`
       (`87 -> 97`), while also calling `resume_after_miss` on every Stage I
       callback `Return`.
    2. Adding `#[inline]` to `Entry::matches` (`named_property_cache.rs`)
       inflated `CacheData::get_slow_into` (`+864 B`), `get_slow_state_cold`
       (`+448 B`), and `hot_mono_accessor_hit` (`+1,200 B`).
    3. `miss_resolver/members.rs::super_get` was the sole caller in the crate
       passing `(None, None)` to `CacheData::get_slow_into`, breaking LLVM LTO's
       `Option::Some` constant propagation (IPSCCP) and turning `get_slow_into`
       from a 6-register tail-callable ABI into a 7-argument stack-spilling ABI
       across all 9 hot callers (`run_frame_dispatch_fast`,
       `run_frame_dispatch_slow`, `try_fast_get_method_named`,
       `fast_get_named_non_object_into`, etc.).
  - **Attempt 2 (`fd2fa767`)** fixed all three codegen causes: moved the
    `resume_after_miss` loop out of `run_frame_dispatch_body` into
    `DispatchSegment::run` with a fast `op != RegOp::Return` check, removed
    `#[inline]` from `Entry::matches` and marked `cached_accessor_half`
    `#[inline(never)]`, and passed `Some(bytecode), Some(site.name)` with a
    `!object.blocks_inline_object_read()` guard in `super_get`. A pre-panel
    x86_64 codegen audit (`20261223T085740Z`) verified `run_frame_dispatch_fast`
    restored to **exact `12,112 B`, `2,955` instructions, `190` spills, `87`
    `movabsq`** and `+0 B` delta across `run_frame_dispatch_slow`,
    `get_slow_into`, and every `inline_props` / `inline_data` / `exec_frame`
    function.
  - On the Attempt 2 K=6 panel (`20261223T090008Z`, `verdict.json` `19ce2f2f…`),
    all control failures cleared (`88/89` cases `pass`, `missing: []`,
    `bitops-3bit-bits-in-byte` `1.0030x` wall / `1.0000x` insns `pass`,
    `sentinel/heterogeneous_property_read` `1.0000x` insns, `hash-map`
    `0.9593x` insns / `0.9875x` wall). However, probing `resume_after_miss` on
    every non-`Return` segment exit still adds `+0.5%–1.5%` instructions on
    miss-heavy non-C2 workloads (`jsonata/transform` `1.0152x`,
    `string-validate-input` `1.0131x`, `string-fasta` `1.0095x`,
    `string-tagcloud` `1.0078x`, `3d-cube` `1.0075x`, `graphlib/paths`
    `1.0056x`), while `development/zod/validate` gained only `-0.22%`
    instructions (`0.9978x`) and regressed `+1.59%` wall (`1.0159x`,
    `target_aggregate 1.0138x`). Every lane's six-layout geomean regressed
    relative to `main` `53ca08c4` (`development` `1.0064x`, `external` `1.0032x`
    with 3/6 layouts over ceiling `1.0097`, `portfolio` `1.0033x`, `broad`
    `1.0025x`, `sentinel` `1.0007x`), failing both the frozen plan and the T022
    overall-first criterion.
- **No mechanism-family ban (T022)**: directional arm64 micro counts confirm
  `miss_resolver` genuinely cuts C2 call-form instructions by 35–70% and cuts
  iMac `external/jetstream3-js-subset/hash-map` by `-4.07%` instructions. Per
  T022 rules, rejecting this implementation does not ban in-segment indirect or
  accessor execution if a future profile shows a dominant real-world bottleneck
  and dispatch-exit probing avoids taxing unrelated cold misses; reopening
  requires a fresh profile and a new frozen plan.

## Identity and frozen bindings

| Artifact | Value / SHA-256 |
| --- | --- |
| Diagnostic branch | `agent/t086-stage-c2/claude` (retained on `origin`; not merged to `main`) |
| Base revision (`main`) | `53ca08c4a25c599bc964881964d903826448817f` (binary `0979fe71e48a3ef7401475473862703c5e22210fd633e93ad1a4260e8561bbcb`) |
| Frozen unit plan | [tasks/performance-units/t086-stage-c2.json](../performance-units/t086-stage-c2.json) (`710d1baa112889283d35c7f021a0b3e750190e65774d94049c4fc63854ac4df6`, byte-identical across both attempts) |
| Layout policy | [imac-x86_64-rust1.95-fat1-layout-v9.json](../../benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v9.json) (`33c12b8511a3ab33bd3a173d7f29a5420a1a238a567d78d931781408d3e84e55`) |
| Base formal bundle (`53ca08c4`) | `20261223T065520Z-t086-main-53ca08c4-v9-formal` (`summary.json` `9d5de3e08639a38096286f727083628668232599964f8935c894bb514f10c5e4`) |
| Opportunity queue (`schema 4`) | `3d26d283bd6c35b7a400c0a5987258371c706ea493fce5fd3d49f373c1fc3ea4` |
| Profile receipt (`zod/validate`) | `c2f338b01fabb124958074e55e758f81f71e9f2f10ab5c765d422e4a9abc5458` (`profile.txt` `bca56cde…`, `workload.js` `76d22983…`) |
| Attempt 1 commit & v0 binary | `ec2eba2bdeb791a4ac99bf13df3845b388a2e5bb` (v0 `711ed02d83bc4d3b644956f1c70e6c9f1cdc92dca03d38db4bb5863303e288b7`) |
| Attempt 1 K=6 panel (`complete.json` / `verdict.json`) | `cfd78585f1958008709f82df84dc47147e1821326f2812b25e8b39fc31587c9e` / `c4b5a0feb6fadfadecd7e5edc5a7ff65c464291c414588d39de8f82668159234` |
| Attempt 1 CI & Test262 (`42,672/42,672`, 0 gaps) | CI `51277274330`, Coverage `51277321244`, `burndown.json` `a47453135c14576067db52cb665cd604d4a3cdd0de12d030db5b27cce6189bfe` |
| Attempt 2 commit & v0 binary | `fd2fa767c8169408f88931811f7b9f3ad68572b5` (v0 `8f9110a838f4efa980b177c72c58acee065ba5ff156d31322b06075d5f54204f`) |
| Attempt 2 K=6 panel (`complete.json` / `verdict.json`) | `228fb68590e8a1680e4141dd04b226203a1e7cd739e02d60755ce81411d1ee6c` / `19ce2f2fd118884272f087f888b16cd6d7d8f31307e91b62fa6cacb971a73604` |
| Attempt 2 CI & Test262 (`42,672/42,672`, 0 gaps) | CI `51293661883`, Coverage `51293663544`, `burndown.json` `37f2b3c33d196dc44c4bcb6b0e48cd386489758b24a86931dbe80c64191f79cc` |

## Job ledger (iMac, serialized one job at a time)

Every queued `command.sh` matched the local byte count before waiting.
Build/source directories were removed after each job while preserving binaries
and JSON evidence. No formal, held-out, or RSS jobs were run after the `2/2`
K=6 rejections.

| Step | Job ID | Bytes | Exit | Elapsed | Disturbance | Outcome |
| --- | --- | ---: | ---: | ---: | --- | --- |
| Base formal (`53ca08c4`) | `20261223T065520Z-t086-main-53ca08c4-v9-formal` | 481 | 0 | 1,846 s | 1 light, 0 heavy | Clean 30-block v9 baseline for `main` `53ca08c4` (`0979fe71…`) |
| Queue + profile | `20261223T072803Z-t086-stage-c2-queue-profile` | 8,333 | 0 | 47 s | no-timing | Queue `3d26d283…` (`zod` #2 dev `1.3095x` NG); profile `c2f338b0…` (`2,376` samples, `49/2,376 = 2.06%` C2-reachable) |
| Attempt 1 K=6 panel (`ec2eba2b`) | `20261223T073508Z-t086-stage-c2-v9-panel` | 1,439 | 3 | 3,133 s | 10 light, 0 heavy | `validate-unit` valid; **`reject`**: `bitops-3bit` `1.0827x`, `zod` `1.0087x`, `string-tagcloud` missing, portfolio `1.0079x` (`1.0241x` L4) |
| R2 codegen audit 1 (`82839f32`) | `20261223T084950Z-t086-stage-c2-r2-audit` | 2,486 | 0 | 121 s | no-timing | Caught `super_get` `(None, None)` breaking 6-reg IPSCCP ABI on `get_slow_into` (`run_frame_dispatch_fast` still `+224 B` / `+9 movabsq`) |
| R2 codegen audit 2 (`fd2fa767`) | `20261223T085740Z-t086-stage-c2-r2b-audit` | 2,645 | 0 | 120 s | no-timing | Verified `run_frame_dispatch_fast` exact `12,112 B / 2,955 insns / 190 spills / 87 movabsq` and `+0 B` on all `get_slow_into` / `inline_props` callers |
| Attempt 2 K=6 panel (`fd2fa767`) | `20261223T090008Z-t086-stage-c2-r2-v9-panel` | 1,439 | 3 | 3,145 s | 6 light, 0 heavy | `validate-unit` valid; **`reject`** (`2/2` spent): `88/89` pass (`missing: []`), `zod` `1.0159x` wall / `0.9978x` insns, all 5 lanes slower (`dev 1.0064x`, `ext 1.0032x`, `port 1.0033x`) |

## K=6 panel lane geomeans (Attempt 1 vs Attempt 2)

| Lane | Ceiling | Attempt 1 (`ec2eba2b`) gm [L0..L5] | Attempt 2 (`fd2fa767`) gm [L0..L5] |
| --- | ---: | --- | --- |
| **Development (13)** | `1.0145` | `1.0106x` `[1.0251, 1.0010, 1.0003, 1.0065, 1.0269, 1.0041]` | **`1.0064x`** `[1.0084, 0.9922, 1.0070, 1.0121, 1.0113, 1.0073]` |
| **External (45)** | `1.0097` | `1.0070x` `[1.0201, 0.9967, 0.9950, 1.0045, 1.0219, 1.0042]` | **`1.0032x`** `[1.0097, 0.9808, 1.0108, 1.0039, 1.0114, 1.0029]` |
| **Portfolio (89)** | `1.0153` | `1.0079x` `[1.0206, 0.9983, 0.9927, 1.0054, 1.0241, 1.0068]` | **`1.0033x`** `[1.0078, 0.9801, 1.0111, 1.0062, 1.0097, 1.0052]` |
| Broad (25) | `1.0276` | `1.0096x` `[1.0181, 1.0008, 0.9854, 1.0108, 1.0282, 1.0146]` | `1.0025x` `[1.0034, 0.9735, 1.0139, 1.0092, 1.0048, 1.0107]` |
| Sentinel (6) | `1.0167` | `1.0021x` `[1.0257, 0.9939, 0.9890, 0.9880, 1.0168, 1.0001]` | `1.0007x` `[1.0107, 0.9758, 1.0113, 0.9982, 1.0144, 0.9945]` |

## Attempt 2 (`fd2fa767`) notable K=6 cases

| Case | Status | K=6 wall | K=6 insns | Note |
| --- | --- | ---: | ---: | --- |
| `development/zod/validate` *(target)* | `reject` | `1.0159x` | `0.9978x` | `target_aggregate 1.0138x`; misses `<= 0.95` and slower in wall |
| `external/jetstream3-js-subset/hash-map` | `pass` | `0.9875x` | **`0.9593x`** | Genuine C2 in-segment accessor/call win |
| `development/meriyah/parse` | `pass` | `0.9944x` | `0.9884x` | Small win |
| `development/immutable/persistent` | `pass` | `0.9981x` | `0.9934x` | Small win |
| `development/jsonata/transform` | `pass` | `1.0250x` | `1.0152x` | Non-C2 miss overhead (async/Promise segment exits) |
| `external/sunspider-1.0/string-validate-input` | `pass` | `1.0087x` | `1.0131x` | Non-C2 miss overhead (RegExp/String native exits) |
| `external/sunspider-1.0/string-fasta` | `pass` | `1.0189x` | `1.0095x` | Non-C2 miss overhead |
| `external/sunspider-1.0/string-tagcloud` | `pass` | `1.0148x` | `1.0078x` | Non-C2 miss overhead |
| `external/sunspider-1.0/bitops-3bit-bits-in-byte` | `pass` | `1.0030x` | `1.0000x` | Attempt 1 `1.0827x` regression fully eliminated |
| `sentinel/heterogeneous_property_read` | `pass` | `1.0610x` | `1.0000x` | Attempt 1 `1.0230x` insns regression fully eliminated |

## Local arm64 directional micro instructions (Attempt 2 vs C1 and QuickJS-NG)

Retired instructions per operation on the local arm64 Mac (canonical recipe,
empty loop subtracted; directional only):

| Form | C1 (`cand`) | C2 R2 (`d041_r2`) | QuickJS-NG | C2 R2 / C1 |
| --- | ---: | ---: | ---: | ---: |
| `plain0` / `plain1` / `method` / `propread` | 229 / 217 / 518 / 67 | 229 / 217 / 518 / 67 | 248 / 264 / 413 / 52 | `1.000x` |
| `bound` / `boundnat` | 1,403 / 1,925 | 541 / 585 | 430 / 390 | `0.39x` / `0.30x` |
| `fcall` / `fapply` / `Reflect.apply` | 1,426 / 1,612 / 2,404 | 875 / 964 / 1,106 | 528 / 1,295 / 1,430 | `0.61x` / `0.60x` / `0.46x` |
| `getter` / `setter` / `setterexpr` | 1,466 / 1,757 / 2,232 | 608 / 719 / 789 | 448 / 509 / 534 | `0.41x` / `0.41x` / `0.35x` |
| `superm` / `privmeth` / `private` | 1,730 / 2,019 / 1,439 | 1,117 / 1,087 / 707 | 1,044 / 717 / 446 | `0.65x` / `0.54x` / `0.49x` |

## Correctness, independent review, and branch notes

- **Independent review (Gemini Neon XHigh)** caught and fixed one real spec
  defect in `miss_resolver/calls.rs::call_bound_native` (`fa7c6ba5`: bound fast
  native calls dropped `BoundTarget::this_value` and passed `Value::undefined()`,
  fixed via `try_fast_native_borrowed_args_with_this` + unit test) and verified
  all `miss_resolver` Invariant B7 / `fast_assign_locals` / promoted-register /
  exotic-private invariants.
- **Verification on Attempt 2 (`fd2fa767`)**: `scripts/check.sh` (`2,717`
  `qjs-runtime` tests + `18` `perf-counters` diagnostics + `5,223` Test262
  subset), `scripts/compare-qjs.sh`, Miri `under_miri` (`29/29` PASS),
  `binding_fuzz` (`3,100` seeds: `300 x 7` profiles + `1,000` extra `indirect`
  seeds, `0` regressions/panics/crashes), GitHub CI (`51293661883`), and full
  Test262 Coverage (`51293663544`, `42,672/42,672`, `0` gaps).
- **Minor hygiene note on diagnostic branch**: `1803d974` updated
  `PrivateStorage::set_field` (`crates/qjs-runtime/src/private.rs`) to drop its
  `RefCell` `slots` borrow before dropping the replaced `Value`. No failing test
  exists on `main`; left on the diagnostic branch without altering `main`
  runtime code.
