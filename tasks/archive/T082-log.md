# T082 log: Stage A1 + Stage Lex

History, not current guidance. What is next lives in
[T082](../T082-structural-ng-gap.md); the measurements and the lead's own
verification live in [the A1+Lex evidence](../diagnostics/T082-a1-lex/README.md)
and [the Stage Iter attribution](../diagnostics/T082-iter/README.md).

Delivered and merged to `main` on 2026-12-12 as `87245c1e`, accepted on the
iMac as `20261212T054240Z-t082-a1lex-accept4`: six layout variants at 86 cases
with zero rejects and zero control events, every lane 0/6 over its ceiling,
the thirty-pair held-out panel passing, and the formal 30-block three-engine
comparison successful with all 25 broad and 6 sentinel cases at or below 1.0
against base. Four repair rounds closed two instruction-attributable rejects
and one intra-function placement reject.

## As recorded while in repair (2026-12-11)

Five commits on `agent/t082-a1-lex/agy` atop `8a536148` (A1 `a6fc0ac0`; Lex
parts 1-4 `a0b5c5f0`, `54b0296e`, `0fb61ca6`, `370ac9b9`). Merged into
`lead/t082-a1-lex-integrate` only, never into `main`.
The ASM pre-gate and every directional target are met -- the lead re-measured
both independently -- and the merge onto `main` is conflict-free and passes
`./scripts/check.sh` and `./scripts/compare-qjs.sh`. Two blockers found after
that, and both are in repair:

1. **Correctness, from Lex part 2.** A fused local receiver (`q.x`, `q[0]`)
   did not count as a read of the slot, so a TDZ violation could go
   **silent** and return the previous iteration's value. A regression
   against `8a536148`.
2. **Performance, from Lex part 4.** Top-level `var` cost `+19.6%` for no
   benefit. `broad/top_level_function_call` and `broad/global_read` are
   top-level `var` cases, so this would have breached their `1.01`
   instruction gate.

**Both repaired** (peer `ed092759`, `986ff146`, `00e52c60`; lead `5e795254`,
finishing the no-drift guarantee the classifier claimed but did not yet
have). Lead-verified: 17 read shapes agree with base and NG, `t-top` is back
to `1,465.9` against a `1,496.4` baseline, and the merged chain passes
`check.sh`, `compare-qjs.sh` and an unchanged `x86_64` ASM pre-gate.

Standing lesson from blocker 1: a `~14.5k`-file `language/` Test262
differential against the base showed **zero** differences, and the stage's own
`2,486` unit tests missed it too. **A passing Test262 run is not evidence for a
static-admission change**; prove the read set exhaustive at the type level.

Numbers, bisects, counters and repros: [A1+Lex evidence](diagnostics/T082-a1-lex/README.md).

