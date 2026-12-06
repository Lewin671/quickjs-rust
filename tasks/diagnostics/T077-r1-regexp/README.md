# T077 Side Unit R1 — RegExp Attribution (`main` `c2f42874`)

Fresh RegExp attribution of `main` (`c2f42874`, post-Stage-10 exit merge) against QuickJS-NG (`f7830186`), combining a quiet iMac `/usr/bin/sample` + retired-instructions/wall + x86_64 disassembly capture with an 86-case local deterministic counter probe. Compact machine-verified data lives in [summary.json](summary.json); raw `.sample` captures and `.asm` dumps stay in `outputs/imac-bench/20261206T044629Z-t077-r1-regexp-profile3/out/`. **Held-out was never read, listed, run, profiled, or used for scope selection.**

> **Cycle-counter note:** The iMac hardware cycle counter has been unreliable since `20261205T032714Z`. All hardware-counter figures use **retired instructions and wall time only**.

---

## 1. Provenance & Method

- **Measured `main` revision**: `c2f42874a8ac97f35e60e96f019e1ac510eb1391` (`c2f42874`); `crates/qjs-runtime/src/regexp/` is byte-identical to `6c3af86e`.
- **Canonical binaries**: Rust `c2f42874` `SHA-256 = 0817b7064d15b51a9bc252920edfabc2213b850b10c982cd1ad742ade2602614` (`6,125,700 B`); QuickJS-NG `f7830186` `SHA-256 = 919f7235f61412ba69faf6aa05b534869aa7d69d1583b3d7aab3cd5b67cd6f40` (`1,447,872 B`), `rustc 1.95.0 (59807616e 2026-04-14)`.
- **Quiet iMac job**: `20261206T044629Z-t077-r1-regexp-profile3` (`--timing`, Intel Core i7-10700 @ 2.90 GHz, macOS 12.6 `21.6.0`, exit 0 in 84 s, **`0` lines in `intruders.log`**).
  - Single-shot retired instructions + wall time AND 1 ms `/usr/bin/sample` captures on **both** Rust `c2f42874` and QuickJS-NG across all **10 development cases** and all **8 RegExp-active external cases** (short SunSpider cases repeated `8×–28×` during sampling so every capture yields `~700–1,400` samples).
  - Full symbol table (`166` RegExp symbols, `224,064 B` total; **`104,896 B`** in matcher code alone) and x86_64 `.asm` disassemblies of the top 35 RegExp functions.
- **86-case local deterministic counter probe**: Built locally at `c2f42874` (zero timing, `crates/` reverted immediately after capture) across all 86 selection cases (10 dev, 45 external, 25 broad, 6 sentinel). Confirmed **7/10** development, **8/45** external (`37/45` make zero RegExp calls), **0/25** broad, and **0/6** sentinel cases invoke `PreparedRegexp::match_input`.

---

## 2. Per-Case Distribution (`c2f42874` vs QuickJS-NG `f7830186`)

### 2.1 Development Lane (10 Cases; 7 Active)

| Case | Rust Wall (ms) | NG Wall (ms) | R/NG | Rust RE Subtree | Rust `match_input` | NG `lre_exec` | Excess `match_input` vs NG | `match_input` Calls | `atom_end` Calls | `class_match` Calls | `group_once` Calls |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `papaparse/csv` | 1,740.6 | 984.6 | 1.768× | 50.50% (879.0 ms) | **35.61% (619.8 ms)** | 24.58% (242.0 ms) | **+377.8 ms** | 448,670 | 6,181,758 | 264,526 | 635,260 |
| `moment/dates` | 4,980.5 | 2,713.4 | 1.836× | 10.26% (511.0 ms) | **8.47% (422.0 ms)** | 3.85% (104.4 ms) | **+317.6 ms** | 52,887 | 9,253,788 | 57,644 | 1,396,892 |
| `js-yaml/document` | 1,716.0 | 990.4 | 1.733× | 23.18% (397.8 ms) | **19.49% (334.5 ms)** | 11.61% (115.0 ms) | **+219.5 ms** | 241,376 | 2,630,525 | 1,423,881 | 336,059 |
| `diff/compare` | 2,447.4 | 1,745.1 | 1.402× | 12.91% (316.0 ms) | **2.33% (56.9 ms)** | 3.20% (55.8 ms) | +1.1 ms *(+152 ms wrapper)* | 409,814 | 218,089 | 92,665 | 13,600 |
| `big.js/arith` | 869.7 | 820.0 | 1.061× | 1.93% (16.8 ms) | 0.90% (7.8 ms) | 0.27% (2.2 ms) | +5.6 ms | 6,004 | 43,831 | 0 | 9,006 |
| `matter-js/simulate` | 1,550.8 | 1,266.6 | 1.224× | 0.14% (2.2 ms) | 0.07% (1.1 ms) | 0.00% (0.0 ms) | +1.1 ms | 636 | 13,785 | 8,195 | 1,104 |
| `lodash/transform` | 1,117.2 | 631.6 | 1.769× | 0.00% (0.0 ms) | 0.00% (0.0 ms) | 0.00% (0.0 ms) | +0.0 ms | 91 | 705 | 262 | 67 |
| 3 inactive cases (`meriyah`, `immutable`, `graphlib`) | 3,704.9 | 2,127.1 | — | 0.03% (1.0 ms) | 0.00% (0.0 ms) | 0.00% (0.0 ms) | +0.0 ms | 0 | 0 | 0 | 0 |
| **Dev Pooled (10)** | **18,127.1** | **11,278.8** | **1.607×** | **11.72% (2,123.8 ms)** | **7.96% (1,442.1 ms)** | **4.61% (519.4 ms)** | **+922.7 ms (+5.09% Dev)** | **1,159,478** | **18,342,481** | **1,847,173** | **2,391,988** |
| **Dev Excl-Top1 (`papaparse`, 9)** | **16,386.5** | **10,294.2** | **1.592×** | **7.60% (1,244.8 ms)** | **5.02% (822.3 ms)** | **2.70% (277.4 ms)** | **+544.9 ms (+3.33% Dev)** | **710,808** | **12,160,723** | **1,582,647** | **1,756,728** |

Top-1 (`papaparse/csv`) share on Development is **43.0%** of `match_input` (`41.4%` of total RegExp subtree); three additional real libraries (`moment/dates` `29.3%`, `js-yaml/document` `23.2%`, `diff/compare` `3.9%` matcher / `14.9%` total RE) carry the remaining **57.0%**.

### 2.2 External Lane (8 Active Cases of 45; 37 Inactive)

| Case | Rust Wall (ms) | NG Wall (ms) | R/NG | Rust RE Subtree | Rust `match_input` | NG `lre_exec` | Excess `match_input` vs NG | `match_input` Calls | `atom_end` Calls | `start_scan` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `sunspider/regexp-dna` | 116.4 | 122.3 | 0.952× | 99.49% (115.8 ms) | **97.85% (113.9 ms)** | 99.39% (121.6 ms) | −7.6 ms | 5,158 | 5,418,909 | 3,004,078 |
| `sunspider/string-unpack-code` | 72.8 | 140.5 | 0.518× | 73.27% (53.3 ms) | **23.12% (16.8 ms)** | 15.10% (21.2 ms) | −4.4 ms | 81,482 | 325,864 | 214,926 |
| `sunspider/string-tagcloud` | 51.3 | 68.2 | 0.753× | 37.70% (19.3 ms) | **32.55% (16.7 ms)** | 22.94% (15.6 ms) | +1.1 ms | 10,005 | 190,012 | 286,669 |
| `kraken/stanford-crypto-ccm` | 419.8 | 458.6 | 0.915× | 5.23% (22.0 ms) | 1.07% (4.5 ms) | 3.43% (15.7 ms) | −11.2 ms | 5,008 | 128,527 | 693,132 |
| `sunspider/string-validate-input` | 40.2 | 30.9 | 1.304× | 15.28% (6.1 ms) | **9.98% (4.0 ms)** | 8.31% (2.6 ms) | **+1.5 ms** | 4,000 | 54,000 | 6,000 |
| `sunspider/crypto-aes` | 33.1 | 44.2 | 0.749× | 3.66% (1.2 ms) | 0.37% (0.1 ms) | 0.28% (0.1 ms) | −0.0 ms | 298 | 514 | 2,872 |
| `sunspider/date-format-xparb` | 39.9 | 34.2 | 1.165× | 0.13% (0.1 ms) | 0.00% (0.0 ms) | 0.00% (0.0 ms) | +0.0 ms | 11 | 2 | 22 |
| `kraken/stanford-crypto-pbkdf2` | 1,121.0 | 1,214.6 | 0.923× | 0.00% (0.0 ms) | 0.00% (0.0 ms) | 0.00% (0.0 ms) | +0.0 ms | 64 | 82 | 192 |
| **External Active (8) Pooled** | **1,894.7** | **2,113.6** | **0.896×** | **11.50% (217.9 ms)** | **8.24% (156.1 ms)** | **8.37% (176.8 ms)** | **−20.7 ms** | **106,026** | **6,117,910** | **4,207,891** |
| **External Active Excl-Top1 (`regexp-dna`, 7)** | **1,778.3** | **1,991.3** | **0.893×** | **5.74% (102.1 ms)** | **2.37% (42.2 ms)** | **2.77% (55.2 ms)** | **−13.1 ms** | **100,868** | **699,001** | **1,203,813** |
| **All External (45) Context** | **29,081.4** | — | — | **0.75% (217.9 ms)** | **0.54% (156.1 ms)** | — | — | **106,026** | **6,117,910** | **4,207,891** |
| **All External Excl-Top1 (44)** | **28,965.0** | — | — | **0.35% (102.1 ms)** | **0.15% (42.2 ms)** | — | — | **100,868** | **699,001** | **1,203,813** |

**Critical design finding from External**: On `regexp-dna` (`113.9 ms` vs NG `121.6 ms`) and `stanford-crypto-ccm` (`4.5 ms` vs NG `15.7 ms`), Rust ALREADY beats QuickJS-NG's `lre_exec` because our `StartFilter` skips non-matching first characters (`1.47M / 3.00M` rejected on `regexp-dna`, `650K / 693K` rejected on `stanford-crypto-ccm`), whereas QuickJS-NG compiles unanchored patterns with a `.*?` bytecode prefix! **The new compiled engine MUST preserve and generalize first-character/prefix scanning (`SearchHint`), or `regexp-dna` and `stanford-crypto-ccm` will regress.**

---

## 3. Mechanism Attribution Inside `PreparedRegexp::match_input` (100% Conserved)

| Mechanism | Dev (10) Pooled | Dev Excl-Top1 (`papaparse`) | Ext Active (8) Pooled | Ext Active Excl-Top1 (`regexp-dna`) | Deterministic Counter & Disassembly Evidence |
|---|---:|---:|---:|---:|---|
| **Backtracking state & inlined re-parsing** (`FirstMatcher::match_pattern` `6,112 B` / `subq $616`, `match_group_once_to` `1,872 B` / `subq $136`) | **728.3 ms (50.5% MI, 4.02% Dev)** | **396.1 ms (48.2% MI, 2.42% Dev)** | **56.4 ms (36.1% MI)** | **10.9 ms (25.9% MI)** | `11.13M` recursive `match_pattern` calls on Dev (`3.07M` Ext); disassembly proves `closing_group` (`12.12M`) and `group_alternatives` (`13.15M`) are inlined inside `match_group_once_to` (`274.1 ms`) and `match_pattern` (`441.7 ms`). |
| **Direct pattern re-parsing** (`atom_end`, `simple_atom_matcher`, `quantifier`, `class_match_positive`, `class_atom`, `group_kind`, `unicode_escape`, `atom_capture_indices`) | **484.8 ms (33.6% MI, 2.67% Dev)** | **295.2 ms (35.9% MI, 1.80% Dev)** | **47.7 ms (30.6% MI)** | **15.5 ms (36.8% MI)** | `18.34M` `atom_end`, `17.35M` `quantifier`, `14.62M` `simple_atom_matcher`, `6.96M` `class_atom` (`4.43M` class loop iters), `4.17M` `class_end`, `7.46M` `group_kind` across only **49 distinct Dev patterns** (`6.12M` `atom_end` across **22 distinct Ext patterns**). |
| **First-char scan & step** (`match_input` outer loop, `StartFilter`, `SimpleAtom::step`, `simple_atom_max_count`) | **98.0 ms (6.8% MI, 0.54% Dev)** | **46.8 ms (5.7% MI, 0.29% Dev)** | **48.8 ms (31.3% MI)** | **12.7 ms (30.2% MI)** | `5.59M` Dev / `4.21M` Ext start positions scanned; `moment/dates` (`727K` pos) & `string-unpack-code` (`215K` pos) miss `StartFilter` because `StartFilter` bails on optional groups (`(\\)?`) and `\b`. |
| **Allocation & drop** (`SizeClassAllocator`, `Vec::<SimpleAtom>::from_iter`, `drop_in_place::<FirstMatcher>`, `RawVec`) | **93.2 ms (6.5% MI, 0.51% Dev)** | **60.6 ms (7.4% MI, 0.37% Dev)** | **2.5 ms (1.6% MI)** | **2.3 ms (5.5% MI)** | `1.11M` `StartFilter::atoms` `Vec` allocs + `746.7K` `state.captures` `Vec` allocs (including `565.7K` `test()` calls!) + `1.16M` `FirstMatcher` constructions/drops (`subq $840`, 9 `Vec` fields) on Dev. |
| **Capture bookkeeping** (`Sip13Rounds`/`RandomState::hash_one` for `group_indices`, `write_capture`, `rollback_captures`) | **35.6 ms (2.5% MI, 0.20% Dev)** | **23.6 ms (2.9% MI, 0.14% Dev)** | **0.2 ms (0.1% MI)** | **0.2 ms (0.5% MI)** | `3.67M` SipHash-1-3 `HashMap<usize, usize>` lookups in `group_indices.get(&pc)` on Dev; `1.41M` `write_capture`, `266.6K` `rollback_captures`. |
| **Unicode & case folding** (`chars_equal`, `unicode_canonicalize`, `PropertyCache`, `code_point_step_at`) | **2.2 ms (0.2% MI, 0.01% Dev)** | **0.0 ms (0.0% MI)** | **0.1 ms (0.0% MI)** | **0.1 ms (0.2% MI)** | `7.00M` Dev / `6.85M` Ext `chars_equal` calls (`6.07M` ignore-case on `regexp-dna`), all Latin-1 (`0` wide texts in selection). |
| **Total `match_input`** | **1,442.1 ms (100%)** | **822.3 ms (100%)** | **156.1 ms (100%)** | **42.2 ms (100%)** | **~84% of Dev `match_input` (and ~67% of Ext) is pattern re-parsing + recursive walker overhead.** |

Outside `match_input`, the **RegExp wrapper** accounts for **`681.7 ms`** (`3.76%` of Dev wall, `422.5 ms` excl. `papaparse`), vs QuickJS-NG's `414.8 ms` (`+266.9 ms` excess):
- `ProgramCache::program` (`1.12M` Dev hits vs `49` misses — 99.996% hit rate!) hashes the full pattern `JsString` with SipHash-1-3 + `memcmp` on every call (`~55–75 ms`).
- `matcher::regexp_group_names(&source)` re-scans pattern source text `156,164` times on Dev (`76.6K` `papaparse`, `62.6K` `diff`, `14.5K` `moment`, `2.4K` `js-yaml`).
- `symbol_split.rs` lacks `symbol_replace.rs`'s unmodified-prototype fast path, causing `diff/compare`'s `1,280` `split` calls to dispatch `352,534` JS `call_function(exec)` calls (`~259 ms` wrapper time in `diff/compare` vs NG's `108 ms`).
