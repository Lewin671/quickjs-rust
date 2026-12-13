# T083: the development manifest cannot grow with today's tooling

Found 2026-12-12 while preparing the eleventh suite. This is a tooling gap on
the campaign's critical path, not a problem with the chosen case.

## Correction to an earlier lead note

[T083](../../archive/T083-es2015-portfolio-coverage.md) previously recorded, on the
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
4. `layout_development_qualification` loads its parent in the new mode. The
   successor relation it needs in exchange **already exists** in `qualify()`
   and did not have to be added: `set(seed['cases']) != set(parent['cases']) |
   ids` rejects anything that is not the parent's inventory unioned with the
   live one, and `seed['cases'][n] != v for n, v in parent['cases'].items()`
   rejects any retained band that was not copied unchanged. For this purpose
   that is a stronger statement than "identical to the file on disk", and it is
   exactly the invariant T083's chain requires of v8. Finding this is why the
   change is six small edits rather than a redesign.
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

## Implemented 2026-12-12

`load_policy(..., live_development=True)` added; pass False only where the
inventory is expected to differ. Relaxed at four sites, two of them production
code rather than tests: the publisher's parent load,
`layout_policy.with_held_out_successor` (which loads the archived v4 successor
and takes only its held-out bands, ceiling and rule, having already
cross-checked host, host node, held-out inventory and `case_schedule`),
`quick_triage` (pinned to the archived v5), and the tests that load the
committed bytes of v3 to v6. Verified by running the 775-test benchmark suite
against a temporary eleven-suite manifest: the archived-policy and publisher
failures disappear. `./scripts/check.sh` exit 0.

**Operational fact worth keeping.** `benchmarks/performance-policy.json` binds
an `aggregate_sha256` over **72** hosted implementation files -- almost all of
`tools/benchmark/*.py`, plus `benchmarks/external-corpora.json` and
`benchmarks/external-preview.json`. `layout_policy.py` and
`layout_development_qualification.py` are among them, so *any* commit touching
those files must re-pin the aggregate with
`_implementation_sha256(ROOT, PREVIEW_IMPLEMENTATION_FILES)`. There is no
one-line change to this tooling. This commit moves it from `cbe5d517...` to
`f94d96f8...`.

**Correction, recorded because the commit message got it wrong and is already
pushed.** `benchmarks/development-preview.json` is **not** among the 72, and
the suite-entry commit therefore owes no aggregate re-pin. The first run
against an eleven-suite manifest reported `655a6300... != cbe5d517...`, and
that value came from the *source* edits in this change, not from the manifest;
both were present at once and the two causes were conflated. Re-pinning with
the eleventh suite in place leaves the aggregate at `f94d96f8...`, unchanged,
which is the check that settles it.

So the suite-entry commit owes exactly one thing beyond the entry: the three
manifest content guards in `test_development.py` -- the suite count, the case
count, and `EXPECTED_IDS`.
