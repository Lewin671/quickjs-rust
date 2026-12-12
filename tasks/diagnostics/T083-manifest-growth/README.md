# T083: the development manifest cannot grow with today's tooling

Found 2026-12-12 while preparing the eleventh suite. This is a tooling gap on
the campaign's critical path, not a problem with the chosen case.

## Correction to an earlier lead note

[T083](../../T083-es2015-portfolio-coverage.md) previously recorded, on the
lead's check, that adding the eleventh suite leaves `check.sh` unaffected
because "nothing in `tools/benchmark/tests/` or `scripts/` pins the committed
v7 bytes". **That check was wrong and the conclusion with it.** It grepped only
for `fat1-layout-v7` and read only `test_development_policy.py`'s v2
assertion. The facts:

- `development_manifest_sha256` is bound by **v3, v4, v5, v6 and v7** -- every
  policy since T057 introduced the lane. Only `fat16-layout-v2` predates it.
- Tests load the committed bytes of v3, v4, v5 and v6:
  `test_held_out_policy_v4.py` (v3, v4), `test_formal_precision.py` (v5, v6),
  `test_quick_triage.py`, and `test_development.py`.
- `load_policy` validates the development digest and inventory against the
  **live** `benchmarks/development-preview.json` on disk, and that check is not
  gated on `live`, so it fires for archived policies too.

So `check.sh` **does** break on a branch carrying the eleventh suite. The peer
reported the failures; the lead reproduced the binding facts independently.

## The blocking defect: the publisher cannot load its own parent

Phase 1, `layout_development_a2`, makes **no** `load_policy` call: it reads the
live manifest and records `digest(MANIFEST_PATH)` from the new eleven-suite
file. Phase 1 therefore runs fine on the v8 branch.

Phase 5, `layout_development_qualification`, calls
`load_policy(args.parent_policy, args.parent_sha256)` with the default
`live=True`. On the v8 branch the live manifest has eleven suites while the
parent v7 records the ten-suite digest, so the load raises
`layout policy development manifest mismatch`. **The tool whose job is to
publish v8 from v7 plus one case cannot load v7 while that case exists.**

T057's additive path worked only because its parent, v2, had no development
binding at all. This is the first attempt to *add* to the lane, and the
additive path is not expressible as written.

## Why the obvious fixes are wrong

- **Gating the check on `live`** would also relax it for
  `layout_formal.evaluate`, which loads policies with `live=False` to
  adjudicate sealed evidence on a non-measuring host. That is exactly where the
  policy-to-evidence tie must hold.
- **Comparing the policy digest against the evidence packet's recorded
  manifest digest** is the right shape, and stronger than today's check because
  it ties a policy to the evidence it judges rather than to whatever is on
  disk. It is not available yet: a packet's `host.manifests` records
  `benchmarks/manifest.json`, `generic-sentinels-manifest.json`,
  `external-preview.json`, `held-out-preview.json` and `rust-toolchain.toml`,
  but **not** `development-preview.json`. Adding it is a measurement-protocol
  change and would invalidate the comparability of existing packets.
- **Re-pinning the archived policies** would edit frozen evidence.

## Lead decision: make growth expressible, keep the live guard intact

1. `load_policy` gains a mode for loading a policy whose development inventory
   is *expected* to differ from the live manifest -- an archived policy, or a
   parent being extended. It skips only the digest-versus-disk comparison and
   changes nothing else: schema, qualification, band validity, lane inventory,
   held-out rule and, under `live=True`, offsets and host identity all stay.
2. `live=True` keeps today's behaviour exactly. A live measurement must still
   match the manifest on disk.
3. `layout_formal.evaluate` keeps today's behaviour exactly. Adjudication is
   not relaxed.
4. `layout_development_qualification` loads its parent in the new mode and, in
   exchange, asserts the successor relationship it actually needs: the parent's
   `development/*` case set is a **strict subset** of `opportunity_ids()`, and
   every retained case's bands are copied unchanged. That is a stronger
   statement than "identical to the file on disk" for this purpose, and it is
   the invariant T083's chain already requires of v8.
5. The archived-policy tests load in the new mode, since cross-checking a
   historical policy against today's manifest is incoherent.
6. Recording `development-preview.json` in `host.manifests` is the better
   long-term tie and is **not** done here: it changes the measurement protocol
   and would break comparability with the packets already collected under v7.
   It belongs with a future protocol revision, noted so it is not forgotten.

## Consequence for the chain's order

The tooling change lands **before** the eleventh suite, as its own reviewable
unit with its own tests, so `check.sh` is green at every commit. Then the
suite entry, then the five-phase chain, then the entry and v8 together.
