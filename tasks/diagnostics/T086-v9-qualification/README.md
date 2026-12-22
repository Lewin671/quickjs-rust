# T086 policy v9 qualification chain (planned, not executed)

Nothing here has run on the iMac. The scripts were only syntax- and import-checked
offline; the publisher they end in is covered by synthetic-fixture tests
(`tools/benchmark/tests/test_held_out_growth.py`).

v9 = v8 plus development `zod/validate`, `jsonata/transform` and held-out
`mobx/reactions`: 89 selection cases, 10 held-out, `fat1` recipe, `OFFSETS` and
`workers-4` schedule unchanged. Cases were chosen from syntax coverage alone and have
not been timed on any engine except single QuickJS-NG runs to size the drivers
(`zod` 0.94 s, `jsonata` 1.28 s, `mobx` 1.18 s on an arm64 Mac).

## Commits and refs

| commit | content | every phase runs from |
| --- | --- | --- |
| `d1de8b4c` | inert drivers (no manifest entry, nothing binds them) | |
| `ef80e17e` | publisher growth path, tests, `performance-policy.json` re-pin | |
| `dd03a314` | manifest entries, pins moved to 13 development / 10 held-out | |
| `58c8c8fd` | qualification chain plan and six phase scripts | |
| `f23ff636` | fix held-out growth parent load & `replay_original`, un-mock test, `performance-policy.json` re-pin | **`REF=f23ff636`** (`--with 94efda72` where listed) |
| publication | v9 `.json`/`.sha256`, docs counts, this README's record | not a run ref |

The fast gate passes at each commit: the tooling commit comes first and is tolerant,
as T083 did ([manifest growth](../T083-manifest-growth/README.md)). `REF` can be run
without landing it: `imac-bench --ref` takes any local commit. Landing `dd03a314` on
main before v9 exists is gate-safe but breaks every live `load_policy(v8)`:
`host_identity()` hashes `held-out-preview.json`, so v8 fails with the intended
`host/recipe mismatch`. Prefer merging the entries and the v9 policy together.

## Why the host differs and what that changes

The grown policy's `host` differs from v8's in exactly
`manifests["benchmarks/held-out-preview.json"]`; the publisher and every phase assert
the live host equals `grown_host(v8 host)`. Consequence: T081's variant matrix records
the old digest, so Phase 1 rebuilds the matrix of `94efda72` and requires the natural
image to equal `a8d4526f...` (v8's qualified image) before any timing. If it does not,
stop: the publisher binds the parent's qualified image.

## Order

```bash
IMAC=/Users/qingyingliu/Code/co-work-space/scripts/imac-bench.sh
S=tasks/diagnostics/T086-v9-qualification
REF=f23ff636        # full sha as printed by git rev-parse
# every phase: "$IMAC" wait "$P"; "$IMAC" fetch "$P"; read $P/out/result.json before the next
P1="$("$IMAC" run --ref "$REF" --with 94efda72 --timing --name t086-v9-phase1 -- "$(cat $S/phase1.sh)")"
P2="$("$IMAC" run --ref "$REF" --timing --name t086-v9-phase2 -- "export PHASE1_JOB=$P1"$'\n'"$(cat $S/phase2.sh)")"
P3="$("$IMAC" run --ref "$REF" --timing --name t086-v9-phase3 -- "export PHASE1_JOB=$P1 PHASE2_JOB=$P2"$'\n'"$(cat $S/phase3.sh)")"
P4="$("$IMAC" run --ref "$REF" --with 94efda72 --timing --name t086-v9-phase4 -- "export PHASE1_JOB=$P1"$'\n'"$(cat $S/phase4.sh)")"
P5="$("$IMAC" run --ref "$REF" --timing --name t086-v9-phase5 -- "export PHASE4_JOB=$P4"$'\n'"$(cat $S/phase5.sh)")"
P6="$("$IMAC" run --ref "$REF" --timing --name t086-v9-phase6 -- "export PHASE1_JOB=$P1 PHASE2_JOB=$P2 PHASE3_JOB=$P3 PHASE4_JOB=$P4 PHASE5_JOB=$P5"$'\n'"$(cat $S/phase6.sh)")"
```

Jobs are serialized through `imac-bench`; a `DISTURBED:` abort is replaced whole,
never pooled or retried in-process (`MAX_LOAD_REPLACEMENTS=0`).

| phase | does | consumes | produces (`out/`) | est. (from T083) |
| --- | --- | --- | --- | --- |
| 1 | rebuild matrix; 13-case development A2; 10-case held-out A2; freeze `seed.json` | v8, v7 `portfolio-a2` | `matrix/`, `a2/`, `held-a2/`, `seed.json`, `result.json` | ~35-50 min |
| 2 | fresh 30-pair held-out A/A (band source); freeze `held-out-seed.json` | P1 | `held-aa/`, `held-out-seed.json` | ~15-30 min |
| 3 | fresh 30-pair development A/A and a second, different 30-pair held-out A/A, each with power continuation | P1, P2 | `dev-aa/`, `held-qual-aa/` | ~25-45 min |
| 4 | sealed 89-case 30-block `workers-4` formal A/A at `94efda72` | P1 | `formal/attempt<k>/bundle/`, attestation, load log | ~35-65 min |
| 5 | formal case continuation | P4 | `power/` | ~1-20 min |
| 6 | replay all, publish | P1-P5 | `...-fat1-layout-v9.json`/`.sha256`, `result.json` | ~2-4 min |

Seeds are frozen when written (Phases 1 and 2), before any qualification run, and are
never edited or widened; a failed qualification is recorded, not repeated favorably.
Phase 1 downloads the three tarballs into the iMac's external cache on first use
(network needed once).

## Gates before advancing

- Phase 1: `result.json` has exactly the two new development ids under
  `new_case_bands`; all 87 retained case bands equal v8's (asserted in the script).
- Phase 2: `added == ["held-out/mobx/reactions"]`; the nine retained held-out bands
  equal v8's (asserted); `held_out_lane` is recomputed over 10 cases, not maxed with
  v8's `1.012834`.
- Phase 3: `band_aa_sha256` differs from `held_out_screen_sha256` (asserted); note both
  `continuations_count` values.
- Phase 4: `cases_count == 89`, `formal-load.log` empty (asserted by `verify_formal_load`).
- Phase 6: exit 0, `qualified: true`, `failures: []`, `live_load_verified: true`,
  `retained_cases_identical` and `retained_held_out_identical` true; lanes `broad`,
  `sentinel`, `external` equal v8's.

## Publication commit (after Phase 6 exit 0)

Add the v9 `.json` and `.sha256` from `P6/out/` (verify with `shasum -a 256 -c`),
update `docs/layout-policy-artifacts.md` (counts and a v9 paragraph) and the task
record, and add a test that the committed v9 loads with
`load_policy(live=False, live_development=True)` and holds 89 cases and 10 held-out.
`performance-policy.json` needs no re-pin for a policy file. Run
`./scripts/performance-policy-audit.sh`, `./scripts/check-context.py`, `./scripts/check.sh`.

## Unverified

- That the rebuilt `94efda72` natural image is byte-identical to `a8d4526f...` on the
  iMac, at a different build output path than T081's (reproducibility was not tested).
- Phase runtimes, the held-out A2 and A/A at `workers=4`, and whether any new
  development or held-out case is imprecise enough to need a power continuation.
- That the formal and A/A collectors accept `jsonata`'s deferred sentinel print and
  `mobx`'s output in a real run: the bundle and the lane's exact stdout contract were
  checked locally on QuickJS-NG and this engine only, untimed.
