# T086 policy v9 qualification record (QUALIFIED, 0 failures)

## Executed qualification record (2026-12-22 — QUALIFIED, 0 Failures)

All six serialized `--timing` phases ran sequentially on iMac (`x86_64`, `fat1`
`codegen-units=1` recipe, `workers-4`, `REF=f23ff6364a27cd131d999fc9f2cf5f9e77bfe9c5`,
source revision `94efda729e128cefdeda204dd12e67490ee49fbf`) with **zero heavy
disturbance**, **zero retries**, and **zero power continuations**:

| Phase | Job ID | Exit | Elapsed | Disturbance (`intruders.log`) | Outcome / Key Artifact |
| :---: | --- | :---: | ---: | --- | --- |
| **1** | `20261222T065844Z-t086-v9-phase1` | 0 | 2,185 s | 3 light samples (<200% CPU), 0 heavy | Natural image `a8d4526f...` reproduced byte-identically; `a2_sha256` `dcdbe6bf...`, `held_out_a2_sha256` `46d6a306...`, `seed_sha256` `330cd5239f3e908dfd36da242cf11de9e8b3650c167d4923ba6f54e0cb4a3e77`; 89 cases (87 retained v8 identical) |
| **2** | `20261222T073739Z-t086-v9-phase2` | 0 | 906 s | 2 light samples (<200% CPU), 0 heavy | Band-source 30-pair held-out A/A `band_aa_sha256` `6cb75367...`; `held_out_seed_sha256` `4a94881f0636fd5a0c1d48e7df63133ccf3e25992737c24adb974ef5e341469e`; `added == ["held-out/mobx/reactions"]`, 9 retained v8 held-out bands identical |
| **3** | `20261222T075422Z-t086-v9-phase3` | 0 | 1,554 s | 0 samples | Fresh 30-pair Dev13 A/A `screen_sha256` `cc9ba07e...` (**0 continuations**) and distinct fresh 30-pair Held10 A/A `held_out_screen_sha256` `d97de539...` (**0 continuations**) |
| **4** | `20261222T082147Z-t086-v9-phase4` | 0 | 2,005 s | 1 light sample (`57.0 XprotectService`), 0 heavy (`verify_formal_load` ok) | Sealed 89-case 30-block `workers-4` formal A/A `summary_sha256` `f9866cea...`, `host_attestation_sha256` `7a8d87fb...`, `formal_load_log_sha256` `0ea9b25a...` |
| **5** | `20261222T085650Z-t086-v9-phase5` | 0 | 19 s | 0 samples | `power_sha256` `ad56ffde...`, **0 formal continuations** (all 89 cases <=3% relative half-width) |
| **6** | `20261222T085830Z-t086-v9-phase6` | 0 | 97 s | 0 samples | **`qualified: true`, `failures: []`, `live_load_verified: true`, `retained_cases_identical: true`, `retained_held_out_identical: true`** |

- **Published policy**: `benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v9.json`
- **Policy SHA-256**: `33c12b8511a3ab33bd3a173d7f29a5420a1a238a567d78d931781408d3e84e55`
- **Parent policy**: `imac-x86_64-rust1.95-fat1-layout-v8.json` (`639016daf92c61fb3b4c4c16030148127627fa819bf4441465313cf5701bebb5`)
- **Qualified image**: `94efda729e128cefdeda204dd12e67490ee49fbf` (`a8d4526fa7b1b8e564d457ed98d6e47681f3d885d56cdf59c856127d5a782e1e`)
- **Manifest digests**:
  - `benchmarks/development-preview.json`: `7a8ed5d23f1e1787be232c9e776174f015b357af354c80cbc85e0f7f09ffa1ee` (13 suites / 13 cases)
  - `benchmarks/held-out-preview.json`: `e867ecda35363e1f7a549ec38062b98c42056be2837e4c2709e5d31eb4c3613f` (10 suites / 10 cases)

### New case bands

| Case | Lane | `wall_band` | `instruction_band` |
| --- | --- | ---: | ---: |
| `development/jsonata/transform` | development | `1.04919757891399` | `1.0008` |
| `development/zod/validate` | development | `1.04919757891399` | `1.0047` |
| `held-out/mobx/reactions` | held-out | `1.04919757891399` | `1.0008` |

### Lane ceilings (`v8` vs `v9`)

| Lane | v8 Ceiling | v9 Ceiling | Delta |
| --- | ---: | ---: | --- |
| `broad` | `1.0275831924322554` | `1.0275831924322554` | unchanged |
| `sentinel` | `1.0167184935023235` | `1.0167184935023235` | unchanged |
| `external` | `1.0097301785516686` | `1.0097301785516686` | unchanged |
| `held-out` | `1.0128335588199728` (9 cases) | `1.0159827912869246` (10 cases) | recomputed over 10-case held-out A2 + A/A |
| `development` | `1.0120044954311984` (11 cases) | `1.014461895610959` (13 cases) | recomputed over 13-case development A2 |
| `portfolio` | `1.0146547364279748` (87 cases) | `1.0153446557968935` (89 cases) | recomputed over 89-case portfolio A2 |

---

## Summary and prerequisite review fixes

v9 = v8 plus development `zod/validate`, `jsonata/transform` and held-out
`mobx/reactions`: 89 selection cases, 10 held-out, `fat1` recipe, `OFFSETS`
`(0, 16, 32, 240, 512, 1008)` and `workers-4` schedule unchanged. Cases were chosen
from syntax coverage alone.

Before Phase 1, an independent review of the branch identified three defects in
`ef80e17e`, all reproduced and fixed in `f23ff636`:

1. **P1 (`layout_development_qualification.py`)**: `main()` called
   `load_policy(..., live_development=False)` with the default `live=True`, which
   unconditionally failed against the grown `benchmarks/held-out-preview.json` on
   disk. Fixed by loading with `live=not all(growth)` and explicitly checking
   `offsets == list(OFFSETS)`, `same_node(parent['host_node'], platform.node())`,
   and `grown_host(parent['host']) == host_identity()` on the growth path.
2. **P2 (`layout_development_qualification.py`)**: `replay_original()` checked exact
   equality `orig_packet['host'] != parent['host']`, which would reject `v9` as a
   parent for future additive successors because `v9` inherits `portfolio-a2` from
   T081 (9-case held-out digest) while its `host` carries the grown 10-case digest.
   Fixed by allowing only `manifests['benchmarks/held-out-preview.json']` to differ
   when `parent` carries `held_out_evidence`.
3. **P3 (`test_held_out_growth.py`)**: `PublisherDryRunTests.run_main()` mocked out
   `qualification.load_policy`, masking P1. Un-mocked `load_policy`, patched
   `host_identity` and `platform.node` instead, and added tests for live growth
   checks and post-v9 `replay_original()`.

## Commits and refs

| commit | content | every phase ran from |
| --- | --- | --- |
| `d1de8b4c` | inert drivers (no manifest entry, nothing binds them) | |
| `ef80e17e` | publisher growth path, tests, `performance-policy.json` re-pin | |
| `dd03a314` | manifest entries, pins moved to 13 development / 10 held-out | |
| `58c8c8fd` | qualification chain plan and six phase scripts | |
| `f23ff636` | fix held-out growth parent load & `replay_original`, un-mock test, `performance-policy.json` re-pin | **`REF=f23ff636`** (`--with 94efda72` where listed) |
| `293a88f1` | update `REF` in this README before Phase 1 | |
| publication | v9 `.json`/`.sha256`, docs counts and v9 paragraph, v9 load test, this record | not a run ref |

## Why the host differs and what that changes

The grown policy's `host` differs from v8's in exactly
`manifests["benchmarks/held-out-preview.json"]`; the publisher and every phase assert
the live host equals `grown_host(v8 host)`. Consequence: T081's variant matrix records
the old digest, so Phase 1 rebuilt the matrix of `94efda72` and confirmed the natural
image matched `a8d4526f...` (v8's qualified image) byte-for-byte before any timing.

## Executed command order

```bash
IMAC=/Users/qingyingliu/Code/co-work-space/scripts/imac-bench.sh
S=tasks/diagnostics/T086-v9-qualification
REF=f23ff6364a27cd131d999fc9f2cf5f9e77bfe9c5
P1=20261222T065844Z-t086-v9-phase1   # phase1.sh (7761 B), --with 94efda72
P2=20261222T073739Z-t086-v9-phase2   # phase2.sh (4193 B)
P3=20261222T075422Z-t086-v9-phase3   # phase3.sh (4367 B)
P4=20261222T082147Z-t086-v9-phase4   # phase4.sh (6421 B), --with 94efda72
P5=20261222T085650Z-t086-v9-phase5   # phase5.sh (2604 B)
P6=20261222T085830Z-t086-v9-phase6   # phase6.sh (6187 B)
```

Every queued remote `command.sh` matched the exact local byte count shown above.

## Verified

- Rebuilt `94efda72` natural image at Phase 1's output path on the iMac matched
  `a8d4526fa7b1b8e564d457ed98d6e47681f3d885d56cdf59c856127d5a782e1e` byte-for-byte.
- All three new npm cases (`zod/validate`, `jsonata/transform` with its deferred
  sentinel print, and `mobx/reactions`) fetched, bundled, and satisfied the exact
  checksum/sentinel stdout contracts across A2, A/A (`workers=4`), and the sealed
  30-block three-engine formal A/A (QuickJS-NG and `qjs` at `94efda72`).
- Zero cases required power continuation across Phase 3 (development and held-out)
  and Phase 5 (all 89 formal cases).
- Phase 6 replayed all five phases, emitted `imac-x86_64-rust1.95-fat1-layout-v9.json`
  with `qualified: true`, `failures: []`, `retained_cases_identical: true`,
  `retained_held_out_identical: true`, and verified live loading on iMac
  (`load_policy(live=True, live_development=True)`).
- Local publication checks: `shasum -a 256 -c` on the committed sidecar,
  `test_committed_v9_policy_loads_against_live_development_manifest`,
  `./scripts/performance-policy-audit.sh`, `./scripts/check-context.py`,
  `python3 -m unittest discover -s tools/benchmark/tests`, and `./scripts/check.sh`.
