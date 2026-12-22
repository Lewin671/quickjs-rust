# T082 log: Stage A1 + Lex, Iter + T0a, and Waves 3–12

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


## Stage Iter + Stage T0a: delivered (2026-12-12)

Fast-forward merged to `main` as `4b376ddf` (`7bfb7ce4..4b376ddf`, base
`65018e9b`). Authoritative iMac x86_64 evaluation:
`20261213T001936Z-t082-iter-t0a-r9-eval` (R8:
`20261212T225051Z-t082-iter-t0a-r8-eval`).

- **Stage Iter (`7bfb7ce4..6273f5fd`)**: in-dispatch `IteratorStep` (merged into
  `try_inline_general_op`), built-in iterator fast paths (Array, String, Set,
  Map, warm in-dispatch generator resume), and direct iterable spread fast
  paths (`[...a]`, `f(...a)`). Closed all **16/16** `iter-attribution` cases
  below NG (`7.243x -> 0.535x NG`, `0.0739x` base = 13.5x speedup;
  `array_forof_512` `0.583x`, `set_forof` `0.719x`, `map_forof_keys` `0.711x`,
  `array_spread_literal` `0.084x`, `generator_forof` `0.825x` / R8 `0.783x` NG).
- **Stage T0a (`3ffa9c77..4b376ddf`)**: lock-free `CachedNumber` `BindingCell`,
  fast-mode `REFERENCE_HOOKS` with lock-free `BindingBoundary` elision,
  `CLEAN_GLOBAL_SCRIPT` / `PROMOTE_EXTRA_GLOBALS` segment-scoped global +
  sloppy-extra-slot promotion (`max_miss_pc` backoff + `Interrupt` reset),
  adaptive loop `PROMOTED_RO_UPVALUES`, zero-push `try_fast_global_op` (`32 B`),
  and 3-pointer `try_binary_miss` / `try_binary_const_miss`.
- **Measured standing (`4b376ddf` vs `65018e9b` & NG)**: `broad-vs-ng` **24/25 < NG**
  (`0.640x NG`; `top_level_function_call` `3.026x -> 0.859x`, `global_read`
  `1.465x -> 0.640x`, `captured_write` `1.271x -> 0.930x`, `plain_function_call`
  `0.633x`, `function_call_two_args` `0.756x`); `external-vs-ng` `0.843x NG`
  (`3d-morph` `1.187x -> 0.754x`, `bitops-bitwise-and` `3.013x -> 1.201x`,
  `math-partial-sums` `1.831x -> 1.480x`); `cheap87` `ALL(87)` `w=0.9624x / i=0.9479x`
  (`internal(31)` `w=0.9067x / i=0.9099x`, `whole(56)` `w=0.9946x / i=0.9697x`);
  x86_64 `run_frame_dispatch::<false>` `13,808 B` (`subq=9`, `drop_erased_header=2`).


## U1 / B1 / Stage E / Stage B2 / Wave 3–12 (archived verbatim from T082)

- `t082-b1e` (`455779a9`, Test262 0 gap): Lead Promotion (`20261214T024039Z`, `6ea720ec...`); all lanes & held-out (`0.9570x`, 9/9) improved; 4 mechanical items.
- `t082-b2` (`0da7f45d`, review `APPROVE`, Miri 28/28, Test262 0 gap): Lead Promotion (`20261214T055050Z`, `8b7c12e9...`, `failures: []`, sole mechanical item `audio-beat-detection` `1.0131x`); Dev11 `0.9291x`/`1.0345x` NG, All87 `0.9655x`/`0.7561x` NG, held-out `0.9336x` (9/9).
- `t082-wave3` (`48138837`, 100% safe Rust, reviews `APPROVE`, Test262 0 gap `49246499322`): unconditional Policy v8 `retained` (`20261214T101724Z`, `264ecc90...`, `reasons: []`); K=6 30/30 & 87/87 pass (`d3-delaunay 0.8938x`), Dev11 `0.9749x`/`1.0078x` NG, All87 `0.9809x`/`0.7418x` NG, held-out `0.9864x` (9/9, 0 events).
- `t082-wave45` (`582fa5c3`, reviews `707a331f` `APPROVE`, Miri 32/32, Test262 0 gap `49407739668`): unconditional Policy v8 `retained` (`20261214T235146Z`, `e906e8ef...`, `reasons: []`); K=6 30/30 `<1.00x` & 87/87 pass (`d3-delaunay 0.9483x`), Dev11 `0.9786x`/`0.9855x` NG, Sent6 `6/6 <1.0x` NG, All87 `0.9629x`/`0.7138x` NG (`67/87 <1.0x` NG), held-out `0.9753x` (9/9).
- `t082-wave6` (`85eb88c2`, reviews `707a331f` `APPROVE`, Miri 33/33, Test262 0 gap `49467274893`): unconditional Policy v8 `retained` (`20261215T062750Z`, `8ecd01f7...`, `reasons: []`); K=6 30/30 & 87/87 pass (`date-format-tofte 0.8971x`), Broad25 `25/25 <1.0x` NG, Sent6 `6/6 <1.0x` NG, Dev11 `0.9888x`/`0.9741x` NG, All87 `0.9852x`/`0.7039x` NG (`68/87 <1.0x` NG), held-out `1.0017x`/`0.9978x` insns (9/9, 0 events).
- `t082-wave7` (`b06c1afc`, reviews `707a331f` `APPROVE`, Miri 34/34, Test262 0 gap `49502943082`): unconditional Policy v8 `retained` (`20261215T103319Z`, `766dca5a...`, `reasons: []`); K=6 87/87 pass (`math-partial-sums 0.9334x`/`0.9027x` insns), formal `bitops-bitwise-and 0.9167x`, `math-partial-sums 0.9269x`, `hash-map 0.9552x`, All87 `0.7070x` NG (`68/87 <1.0x`), K=6 held-out `1.0127x`/`0.9994x` insns (9/9 `pass`).
- `t082-wave8` (`b51fd43d`, reviews `707a331f` `APPROVE`, Miri 35/35, Test262 0 gap `49544758820`): unconditional Policy v8 `retained` (`20261215T142017Z`, `adf9ee84...`, `reasons: []`); K=6 87/87 pass (`lodash/transform 0.8000x`/`0.7993x` insns, Portfolio gm `0.9845x`), formal Dev11 `0.9718x`/`0.9572x` NG, Ext45 `33/45 <1.0x` NG (`date-format-xparb 0.9553x` NG, `string-validate-input 0.9712x` NG, `string-base64 0.8120x`), All87 `0.7041x` NG, held-out **`0.9619x`** (9/9 `pass`, 0 events).
- `t082-wave9` (`ee471934`, reviews `707a331f` `APPROVE`, Miri 37/37, Test262 0 gap `49619877102`): unconditional Policy v8 `retained` (`20261215T204350Z`, `78c1699b...`, `reasons: []`); K=6 87/87 pass (`math-partial-sums 0.8795x`/`0.8898x` insns, Portfolio `0.9685–0.9907x` gm `0.9764x`), formal Broad25 `0.9731x`/`0.5540x` NG, Sent6 `6/6 <1.0x` NG, Dev11 `0.9636x`/`0.9225x` NG, Ext45 `0.9659x`/`0.6970x` NG `34/45 <1.0x` (`hash-map 0.9594x` NG), All87 **`0.9692x`/`0.6821x` NG (`70/87 <1.0x`)**, held-out **`0.9678x`** (9/9 `<1.0x` `pass`, 0 events).
- `t082-wave10` (`31445c53`, review `707a331f` `APPROVE`, Miri 38/38, Test262 0 gap `49696733049`): unconditional Policy v8 `retained` (`20261216T032233Z`, `07c8dd10...`, `reasons: []`); K=6 87/87 pass (`bitops-3bit-bits-in-byte 0.9248x`/`0.9857x` insns, Portfolio `0.9918–0.9946x` gm `0.9931x`), formal Broad25 **25/25 `<1.0x` NG** (`0.5494x`), Sent6 `5/6 <1.0x` NG, Dev11 `0.9917x`/`0.9152x` NG, Ext45 **35/45 `<1.0x` NG** (`0.6915x`), All87 **`0.9921x`/`0.6770x` NG (`71/87 <1.0x`)**, held-out **`0.9901x`** (9/9 `pass`, 0 events).
- `t082-wave11` (`47e75965`, review `707a331f` `APPROVE`, Miri 39/39, Test262 0 gap `49746863025`): unconditional Policy v8 `retained` (`20261216T090228Z`, `a8b2a1a6...`, `reasons: []`); K=6 87/87 pass (`d3-delaunay/tessellate 0.8650x`/`0.8814x` insns, Portfolio `0.9848–1.0181x` gm `0.9952x`), formal Broad25 **25/25 `<1.0x` NG** (`0.5467x`), Sent6 **6/6 `<1.0x` NG** (`0.7889x`, `recursive_call_tree 0.9892x` NG), Dev11 **7/11 `<1.0x` NG** (`0.9122x`, `d3-delaunay 0.8661x`/`0.9377x` NG), Ext45 **35/45 `<1.0x` NG** (`0.6865x`, `crypto-sha1 0.9208x`), All87 **`0.9945x`/`0.6730x` NG (`73/87 <1.0x`)**, held-out `1.0103x <= 1.0128x` (9/9 `pass`, 0 events).
- `t082-wave12` (`56193581`, review `707a331f` `APPROVE`, Miri 9/9 + 39/39, Test262 0 gap `49796623109`): unconditional Policy v8 `retained` (`20261216T171520Z`, `c643350c...`, `reasons: []`); K=6 87/87 pass (`date-format-tofte 0.7151x`/`0.8094x` insns, Portfolio `0.9825–1.0132x` gm `0.9905x`), formal Broad25 **25/25 `<1.0x` NG** (`0.5430x`), Sent6 `5/6 <1.0x` NG (`0.7848x`), Dev11 `7/11 <1.0x` NG (**`0.8952x` NG**, `immutable 0.9451x`, `lodash 0.9842x`), Ext45 `35/45 <1.0x` NG (`0.6774x`, `date-format-tofte 0.7111x`/`0.7985x` NG flipped `<1.0x` NG, `cdjs 0.9486x`), All87 **`0.9885x`/`0.6652x` NG (`72/87 <1.0x`)**, held-out **`0.9844x`** (8/9 `<1.0x`, 9/9 `pass`, 0 events).

### Wave 12 verified-at snapshot (archived verbatim from resume block)

- Verified at: `56193581` (receipt `20261216T171520Z-t082-wave12-v8-decide` `c643350c...`, `decision: retained`, `reasons: []`, base `47e75965`: K=6 panel `20261216T154843Z-t082-wave12-v8-panel` 87/87 `pass`, Portfolio `0.9825–1.0132x` gm `0.9905x`, target K=6 `date-format-tofte 0.7151x`/`0.8094x` insns; 30-block formal `20261216T154844Z-t082-wave12-v8-formal` Broad25 **25/25 `<1.0x` NG** (`0.5430x`), Sent6 5/6 `<1.0x` NG (`0.7848x`; `recursive_call_tree 1.0052x` NG), Dev11 7/11 `<1.0x` NG (**`0.8952x` NG**; `immutable 0.9451x`/`1.171x`, `lodash 0.9842x`/`1.036x`, `meriyah 0.9890x`/`1.134x`, `moment 0.9931x`/`1.063x`), Ext45 35/45 `<1.0x` NG (`0.6774x`; `date-format-tofte 0.7111x`/`0.7985x` NG flipped `<1.0x` NG, `cdjs 0.9486x`), All87 **`0.9885x`/`0.6652x` NG** (`72/87 <1.0x` NG); held-out **`0.9844x`** 9/9 `pass`, 0 events; Test262 `42,672/42,672` 0 gap; see [unit index](performance-units/README.md)).
