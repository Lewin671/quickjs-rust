# T077 Side Unit R1 Proposal: Compiled Safe-Rust RegExp Bytecode Matcher

**Status**: Frozen proposal (analysis & plan only; zero runtime code written).
**Branch**: `agent/t077-regexp-matcher/agy` atop frozen `main` base `c2f42874a8ac97f35e60e96f019e1ac510eb1391` (`c2f42874`).
**Evidence**: [R1 fresh attribution](../diagnostics/T077-r1-regexp/README.md), [summary.json](../diagnostics/T077-r1-regexp/summary.json), quiet iMac job `20261206T044629Z-t077-r1-regexp-profile3` (`0` intruders), and 86-case local deterministic counter probe.
**Orthogonality boundary**: Zero edits to `bytecode/vm*`, `value/`, or the VM dispatch loop (`dispatch::<false>` size delta = `0 B`), so this unit merges and measures cleanly alongside execution-core Stage 11. **100% safe Rust (`unsafe_code = "deny"`), no external regex crate, no global mutable state, no FFI, no Rust `async`.**

> **Measurement-metric & held-out note**: The iMac hardware cycle counter has been unreliable since `20261205T032714Z`; all figures use **retired instructions and wall time only**. **Held-out was never read, listed, run, profiled, or used for scope selection.**

---

## 1. Attribution Summary (`main` `c2f42874` vs QuickJS-NG `f7830186`)

Fresh quiet iMac profiling (`20261206T044629Z-t077-r1-regexp-profile3`, `c2f42874` `SHA-256 = 0817b706...`, `0` intruders) plus an 86-case local deterministic counter probe confirms that the matcher walks raw pattern source text (`Vec<u32>`) on every match attempt, re-parsing atoms, quantifiers, character classes, and groups millions of times across only dozens of distinct patterns (`49` distinct patterns on Development, `22` on External), while carrying `104,896 B` of dual-matcher text (`FirstMatcher` + legacy allocating `repetition.rs`/`lookaround.rs`/`matcher.rs`).

### 1.1 Lane & Per-Case Distribution (Including Single-Largest-Contributor-Excluded)

| Lane / Case | Rust Wall (ms) | NG Wall (ms) | Rust RE Subtree | Rust `match_input` | NG `lre_exec` | Excess `match_input` vs NG | `match_input` Calls | `atom_end` Calls |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `dev/papaparse/csv` *(Dev top1)* | 1,740.6 | 984.6 | 50.50% (879.0 ms) | **35.61% (619.8 ms)** | 24.58% (242.0 ms) | **+377.8 ms** | 448,670 | 6,181,758 |
| `dev/moment/dates` | 4,980.5 | 2,713.4 | 10.26% (511.0 ms) | **8.47% (422.0 ms)** | 3.85% (104.4 ms) | **+317.6 ms** | 52,887 | 9,253,788 |
| `dev/js-yaml/document` | 1,716.0 | 990.4 | 23.18% (397.8 ms) | **19.49% (334.5 ms)** | 11.61% (115.0 ms) | **+219.5 ms** | 241,376 | 2,630,525 |
| `dev/diff/compare` | 2,447.4 | 1,745.1 | 12.91% (316.0 ms) | **2.33% (56.9 ms)** | 3.20% (55.8 ms) | +1.1 ms *(+152 ms wrap)* | 409,814 | 218,089 |
| `dev/big.js/arith` + `matter-js` + `lodash` | 3,537.7 | 2,718.2 | 0.54% (19.0 ms) | 0.25% (8.9 ms) | 0.08% (2.2 ms) | +6.7 ms | 6,731 | 58,321 |
| 3 inactive Dev (`meriyah`, `immutable`, `graphlib`) | 3,704.9 | 2,127.1 | 0.03% (1.0 ms) | 0.00% (0.0 ms) | 0.00% (0.0 ms) | +0.0 ms | 0 | 0 |
| **Development Pooled (10)** | **18,127.1** | **11,278.8** | **11.72% (2,123.8 ms)** | **7.96% (1,442.1 ms)** | **4.61% (519.4 ms)** | **+922.7 ms (+5.09% Dev)** | **1,159,478** | **18,342,481** |
| **Development Excl-Top1 (`papaparse`, 9)** | **16,386.5** | **10,294.2** | **7.60% (1,244.8 ms)** | **5.02% (822.3 ms)** | **2.70% (277.4 ms)** | **+544.9 ms (+3.33% Dev)** | **710,808** | **12,160,723** |
| `ext/sunspider/regexp-dna` *(Ext top1)* | 116.4 | 122.3 | 99.49% (115.8 ms) | **97.85% (113.9 ms)** | 99.39% (121.6 ms) | −7.6 ms | 5,158 | 5,418,909 |
| `ext/sunspider/string-unpack-code` | 72.8 | 140.5 | 73.27% (53.3 ms) | **23.12% (16.8 ms)** | 15.10% (21.2 ms) | −4.4 ms | 81,482 | 325,864 |
| `ext/sunspider/string-tagcloud` | 51.3 | 68.2 | 37.70% (19.3 ms) | **32.55% (16.7 ms)** | 22.94% (15.6 ms) | +1.1 ms | 10,005 | 190,012 |
| `ext/kraken/stanford-crypto-ccm` | 419.8 | 458.6 | 5.23% (22.0 ms) | 1.07% (4.5 ms) | 3.43% (15.7 ms) | −11.2 ms | 5,008 | 128,527 |
| `ext/sunspider/string-validate-input` | 40.2 | 30.9 | 15.28% (6.1 ms) | **9.98% (4.0 ms)** | 8.31% (2.6 ms) | +1.5 ms | 4,000 | 54,000 |
| 3 tiny Ext (`crypto-aes`, `xparb`, `pbkdf2`) | 1,194.0 | 1,293.0 | 0.11% (1.3 ms) | 0.01% (0.1 ms) | 0.01% (0.1 ms) | −0.0 ms | 373 | 598 |
| **External Active (8 of 45; 37 = 0 calls)** | **1,894.7** | **2,113.6** | **11.50% (217.9 ms)** | **8.24% (156.1 ms)** | **8.37% (176.8 ms)** | **−20.7 ms** | **106,026** | **6,117,910** |
| **External Active Excl-Top1 (`regexp-dna`, 7)** | **1,778.3** | **1,991.3** | **5.74% (102.1 ms)** | **2.37% (42.2 ms)** | **2.77% (55.2 ms)** | **−13.1 ms** | **100,868** | **699,001** |
| **All External (45) / Excl-Top1 (44)** | **29,081.4 / 28,965.0** | — | **0.75% / 0.35%** | **0.54% / 0.15%** | — | — | 106,026 / 100,868 | 6.12M / 0.70M |
| **Broad (25) + Sentinel (6)** | — | — | **0.00%** | **0.00%** | — | — | **0** | **0** |

### 1.2 Where Matching Time Goes Today, by Mechanism (100% Conserved Inside `match_input`)

| Mechanism | Dev (10) Pooled | Dev Excl-Top1 | Ext Active (8) | Ext Excl-Top1 | Structural Root Cause |
|---|---:|---:|---:|---:|---|
| **Backtracking state & inlined re-parsing** | **728.3 ms (50.5% MI, 4.02% Dev)** | **396.1 ms (48.2% MI)** | **56.4 ms (36.1% MI)** | **10.9 ms (25.9% MI)** | `FirstMatcher::match_pattern` (`6,112 B`, `subq $616`, `11.13M` recursive calls on Dev) and `match_group_once_to` (`1,872 B`, `subq $136`, `2.39M` calls) inline `closing_group` (`12.12M`) and `group_alternatives` (`13.15M`). |
| **Direct pattern re-parsing** | **484.8 ms (33.6% MI, 2.67% Dev)** | **295.2 ms (35.9% MI)** | **47.7 ms (30.6% MI)** | **15.5 ms (36.8% MI)** | `atom_end` (`18.34M` Dev / `6.12M` Ext), `quantifier` (`17.35M`), `simple_atom_matcher` (`14.62M`), `class_atom` (`6.96M` / `4.43M` class iters), `class_end` (`4.17M`), `group_kind` (`7.46M`), `unicode_escape`, `atom_capture_indices` — re-parsing the same 49 Dev / 22 Ext patterns millions of times. |
| **First-char scanning & atom stepping** | **98.0 ms (6.8% MI, 0.54% Dev)** | **46.8 ms (5.7% MI)** | **48.8 ms (31.3% MI)** | **12.7 ms (30.2% MI)** | `5.59M` Dev / `4.21M` Ext start positions scanned. `StartFilter` already puts Rust ahead of NG on `regexp-dna` and `stanford-crypto-ccm`, **but bails on optional groups (`moment/dates`: `727K` pos, `0` rejected!) and `\b` (`string-unpack-code`: `215K` pos, `0` rejected!)**. |
| **Allocation & drop** | **93.2 ms (6.5% MI, 0.51% Dev)** | **60.6 ms (7.4% MI)** | **2.5 ms (1.6% MI)** | **2.3 ms (5.5% MI)** | `1.11M` `StartFilter::atoms` `Vec` allocs (unused on ASCII!), `746.7K` `state.captures` `Vec` allocs (even for `565.7K` `test()` calls!), and `1.16M` `FirstMatcher` (`subq $840`, 9 `Vec` fields) constructions/drops per Dev run. |
| **Capture bookkeeping** | **35.6 ms (2.5% MI, 0.20% Dev)** | **23.6 ms (2.9% MI)** | **0.2 ms (0.1% MI)** | **0.2 ms (0.5% MI)** | `3.67M` SipHash-1-3 `HashMap<usize, usize>` lookups in `group_indices.get(&pc)`; `1.41M` `write_capture`, `266.6K` `rollback_captures`. |
| **Unicode & case folding** | **2.2 ms (0.2% MI, 0.01% Dev)** | **0.0 ms** | **0.1 ms (0.0% MI)** | **0.1 ms (0.2% MI)** | `7.00M` Dev / `6.85M` Ext `chars_equal` calls (`6.07M` `/i` on `regexp-dna`); all selection texts are Latin-1 (`0` wide). |

Outside `match_input`, the **RegExp wrapper** costs `681.7 ms` (`3.76%` of Dev wall vs NG's `414.8 ms`): `ProgramCache::program` hashes the full pattern string with SipHash-1-3 + `memcmp` on `1.12M` cache hits (`99.996%` hit rate), `regexp_group_names(&source)` re-scans pattern text `156,164` times, and `symbol_split.rs` lacks `symbol_replace.rs`'s unmodified-prototype fast loop (`352,534` JS `call_function(exec)` calls in `diff/compare`).

---

## 2. Architecture & Design

### 2.1 Compiled Program Format (`CompiledRegexp`)

Every `(source, compile_flags)` pair is compiled once into an immutable `Rc<CompiledRegexp>` stored in the realm's `ProgramCache`. Compile-time flags are `RegExpFlags` (`IGNORE_CASE | MULTILINE | DOT_ALL | UNICODE | UNICODE_SETS` — 24 valid combinations since `u` and `v` are mutually exclusive; `v` is no longer conflated with `u`). Runtime flags (`g`, `y`, `d`) do not trigger recompilation.

```rust
pub(crate) struct CompiledRegexp {
    code: Box<[u8]>,                     // Compact byte-encoded instruction stream
    classes: Box<[CompiledClass]>,       // Pre-compiled character classes
    ascii_literals: Box<[u8]>,           // Byte pool for LiteralAscii / LiteralAsciiICase
    capture_count: u16,                  // Capturing groups (excluding group 0)
    max_reg_stack: u16,                  // Statically verified max loop/pos stack depth
    flags: RegExpFlags,                  // i | m | s | u | v
    group_names: Box<[Option<JsString>]>,// Empty when no named groups; O(1) at exec/replace
    search_hint: SearchHint,             // Pre-compiled unanchored (!sticky) scanner
}
```

#### Pre-Compiled Character Classes (`CompiledClass`)
Every `[...]`, `\d`/`\D`, `\s`/`\S`, `\w`/`\W`, and `\p{...}`/`\P{...}` compiles once into:
```rust
pub(crate) struct CompiledClass {
    ascii_mask: u128,        // Exact membership for code units 0..128 (case-folded at compile time!)
    non_ascii: NonAsciiSet,  // Empty | All | Ranges(Box<[(u32, u32)]>) | Property { set, negated }
}
```
- When `ignore_case` is active, class ranges are closed under ECMAScript `Canonicalize(ch, unicode)` **at compile time** before complement (`[^...]`) in both non-`v` and `v` modes (preserving ES2025 `CompileToCharSet` / `CharacterComplement` order).
- At match time: if `cp < 128`, membership is **two instructions** (`(ascii_mask >> cp) & 1 != 0`, zero branches on `ignore_case`/`unicode`, beating QuickJS-NG's binary-search `REOP_range`). For `cp >= 128`, `Empty`/`All` answer in 1 branch, `Ranges` binary-searches sorted disjoint pairs, and `Property` delegates directly to `qjs_unicode::PropertySet::contains`.

#### Pre-Compiled Unanchored Scanner (`SearchHint`)
Computed by a general compile-time FIRST-set dataflow pass over the compiled AST (never pattern-shape special-casing):
- **`SearchHint::AnchoredStart`**: every top-level alternative starts with non-multiline `^`. Unanchored match tests `pos == 0` only (`if start_index > 0 { return None; }`, zero scan loop).
- **`SearchHint::AsciiLiteralPrefix { first_byte }`**: every match begins with a fixed case-sensitive ASCII byte; unanchored search scans directly with byte search (`slice.iter().position(|&b| b == first_byte)`).
- **`SearchHint::FirstChar(CompiledClass)`**: standard FIRST-set dataflow propagating across sequences, alternations, **optional groups (`min == 0`, unioning `FIRST(body) ∪ FIRST(rest)`)**, and **zero-width assertions (`\b`, `\B`, `^`, `$`, lookaround)**. Tight inner loop over `Latin1` bytes tests `(ascii_mask >> b) & 1 != 0` with zero heap allocation (eliminating `1.11M` `StartFilter::atoms` `Vec` allocations and restoring fast start rejection on optional-group and `\b`-prefixed patterns!).
- **`SearchHint::None`**: pattern may match empty string or arbitrary first character; tries every valid start position.
- In `u`/`v` mode, the unanchored scanner skips trailing surrogate indices (`text.is_trailing_surrogate_at(pos)`), matching ES2025 22.2.5.2.2.

### 2.2 Compact Bytecode Instruction Set (`ReOp`)

| Category | Opcodes | Size | Semantics |
|---|---|---:|---|
| **Control** | `Match` | 1 B | Complete match (or complete active lookaround body). |
| | `Jump(rel: i32)` | 5 B | `pc += rel`; decrements interrupt poll counter on backward jump. |
| | `SplitNextFirst(rel: i32)` | 5 B | Push `Split { pc: pc + rel, pos, undo_len, reg_len }`, fall through. |
| | `SplitJumpFirst(rel: i32)` | 5 B | Push `Split { pc: next_pc, pos, undo_len, reg_len }`, jump to `pc + rel`. |
| **Chars** | `Char8(u8)` / `Char8ICase(u8)` | 2 B | Exact or case-insensitive ASCII match (`u` handles `0x017F`/`0x212A` for `'s'`/`'k'`). |
| | `Char32(u32)` | 5 B | Non-ASCII code unit / code point match (canonicalized if `i`). |
| | `LiteralAscii(off: u16, len: u16)` | 5 B | Exact multi-byte ASCII slice compare (coalesces consecutive literals). |
| | `LiteralAsciiICase(off: u16, len: u16)` | 5 B | Case-insensitive ASCII run (when `!u` or run contains no `'k'`/`'s'`). |
| | `Dot` / `Any` | 1 B | `.` without `s` (rejects `\n`, `\r`, `\u2028`, `\u2029`) vs `.` with `s` / `[^]`. |
| | `Class(idx: u16)` | 3 B | Match `classes[idx]`. |
| | `Prev` | 1 B | Step cursor backward 1 code unit (or 1 code point in `u`/`v` mode); fail at `0`. |
| **Assertions** | `LineStart` / `LineStartM` | 1 B | `^` non-multiline vs multiline (no runtime flag branch). |
| | `LineEnd` / `LineEndM` | 1 B | `$` non-multiline vs multiline. |
| | `WordBoundary` / `NotWordBoundary` | 1 B | `\b` / `\B` (`i+u` includes `0x017F`, `0x212A` as word chars per ES2025). |
| **Captures** | `SaveStart(slot: u16)` / `SaveEnd(slot: u16)` | 3 B | Write `captures[2*slot + {0,1}] = pos`, logging undo entry iff value changed. |
| | `ResetCaptures(first: u16, last: u16)` | 5 B | Reset `captures[first..=last]` to `UNSET` (`u32::MAX`), logging undo entries. |
| **Backrefs** | `Backref(slot: u16)` / `BackrefBack(slot: u16)` | 3 B | Forward / backward backreference (`\N` and `\k<name>` resolved at compile time). |
| **Loops & Empty** | `PushCounter(n: u32)` / `DecLoop(rel: i32)` / `PopReg` | 5/5/1 B | Counted loop on bounded register stack (`/(a){1000000}/` compiles to ~20 B, O(1)). |
| | `PushPos` / `CheckAdvance` | 1/1 B | Empty-match termination guard for nullable quantified bodies after `min` iterations. |
| **Fast Quant** | `RepeatAtomGreedy(atom, min: u32, max: u32)` | 11 B | Tight inner loop for greedy single-atom (`Char8`/`Char8ICase`/`Dot`/`Any`/`Class`), pushing **one** `GreedyAtom` backtrack frame instead of `N` `Split` frames. |
| | `RepeatAtomLazy(atom, min: u32, max: u32)` | 11 B | Advances `min` mandatory times, pushes **one** `LazyAtom` backtrack frame (preserves T058 lazy-quantifier linearity with O(1) stack). |
| **Lookaround** | `LookaheadPos(after_rel: i32)` / `LookaheadNeg(after_rel: i32)` | 5 B | Iterative positive/negative lookaround frames on the same explicit backtrack stack. |

### 2.3 Exact Mapping of ECMAScript Semantics

1. **Captures & Undo Trail**: `captures` is a flat `Vec<u32>` (`2 * capture_count`, `u32::MAX` = `UNSET`), reused across calls via realm-owned `RegexpScratch`. Each backtrack frame stores only `undo_len: u32` (4 B) rather than copying the full capture array like QuickJS-NG (`libregexp.c:2054`). On backtrack, `undo` unwinds in reverse back to `frame.undo_len`. `RegExp.prototype.test()` uses `match_end(...) -> Result<Option<usize>, RuntimeError>` and allocates zero capture vectors.
2. **Lookahead & Lookbehind**:
   - Positive/negative lookahead push a `Lookaround { positive, after_pc, saved_pos, undo_len, reg_len }` frame on the explicit backtrack stack. On `Match`, inner frames above the lookaround are popped: positive keeps the lookahead's captures (automatically undone if an outer choice later fails past `undo_len`), restores `pos`/`reg_stack`, and jumps to `after_pc`; negative rolls back captures to `undo_len` and triggers outer failure. On lookaround failure, captures roll back; positive fails outer, negative jumps to `after_pc`.
   - **Lookbehind (`(?<=...)`, `(?<!...)`)**: Compiled with `backward = true` (identical to `libregexp.c`): alternative terms are emitted in reverse order; each consuming atom is bracketed by `Prev ... Prev` (or backward step inside `RepeatAtom*`); capturing groups emit `SaveEnd` before the reversed body and `SaveStart` after so `start <= end`; backreferences emit `BackrefBack(slot)`; nested lookahead flips back to `backward = false`. **Eliminates the entire separate reverse matcher (`match_pattern_reverse`, `match_atom_reverse`, `repeat_atom_reverse`, `match_lookaround`).**
3. **Backreferences**: Both `\N` and `\k<name>` resolve in pass 1 to `slot: u16`. Unmatched captures (`UNSET`) match empty string per ES2025 22.2.2.9. Non-Unicode Annex B `\N` with `N > total_capture_count` compiles to legacy octal escapes in pass 2.
4. **Quantifiers, Capture Reset & Empty-Match Checks**:
   - Capturing groups inside a quantified body emit `ResetCaptures(first, last)` at the start of every iteration (ES2025 22.2.2.5.1).
   - Static `may_match_empty(node)` omits `PushPos`/`CheckAdvance` when the body strictly consumes input.
   - `{min, max}` compiles as `min` mandatory iterations (without `CheckAdvance`, since empty matches are permitted during `0..min`) followed by `max - min` (or unbounded) optional iterations wrapped in `PushPos ... CheckAdvance` when `may_match_empty`.
5. **All 8 Flags (`i`/`u`/`v`/`s`/`m`/`y`/`g`/`d`)**:
   - `i`: Full ES2025 `Canonicalize(ch, unicode)` helper in `qjs-unicode` (replacing the 4-char stub in `escapes.rs`), pre-folded into `CompiledClass` and applied in `Char*`/`Backref`/`WordBoundary`.
   - `u`: Code-point decoding, surrogate-pair stepping on `Wide` text, `\p`/`\P`, strict validation.
   - `v` (`unicodeSets`): Distinct compile-time flag bit in `ProgramCache`; preserves all current `v`-flag syntax/class/RGI_Emoji semantics with full QuickJS-NG Test262 parity.
   - `s`: `.` compiles to `Any` (zero runtime branch).
   - `m`: `^`/`$` compile to `LineStartM`/`LineEndM` (zero runtime branch).
   - `y` / `g` / `d`: Handled at the `exec`/`test`/`Symbol.*` boundary using `match_at` vs `match_range`, `lastIndex`, and `(start, end)` capture offsets (`indices`).
6. **Named Groups**: Collected once in compiler pass 1 into `CompiledRegexp::group_names: Box<[Option<JsString>]>` (empty slice when unused). `exec` and `symbol_replace` borrow it in O(1), deleting `156,164` `regexp_group_names` re-scans on Dev.
7. **Bounded Explicit Backtrack Stack, `StackPolicy` & Interrupt Hooks, Zero Native Recursion**:
   - Execution is a single flat `loop { match opcode { ... } }` with **zero native recursion** — constant ~250 B Rust stack regardless of pattern nesting or input length (eliminating `subq $840` + `subq $616 × depth`).
   - Compiler recursion remains bounded by `MAX_REGEXP_DEPTH = 512` (`SyntaxError`), compiled bytecode capped at `1 MiB`, `max_reg_stack <= 1024`.
   - Explicit `bt_stack` is sized by a memory budget (`MAX_BACKTRACK_STACK_BYTES = 256 MiB`, plus fallible `try_reserve`; see Lead Amendment 1 below) rather than a small frame-count cap, throwing `InternalError: out of memory in regexp execution` (matching QuickJS-NG's `LRE_RET_MEMORY_ERROR` class) only if the memory budget or allocator fails — never rejecting long valid inputs (`10^5`–`4×10^6` chars) that `main` or QuickJS-NG match.
   - **Interrupt polling**: `RegexpVm` carries `stack_policy: &StackPolicy` and decrements a local `poll_countdown: u16` (reset `1024`) on backward `Jump`, `DecLoop`, `RepeatAtom*` loops, and backtrack pops; at `0`, calls `stack_policy.poll_interrupt()?` (single-byte load when idle; terminates catastrophic backtracking like `/(a+)+b/` promptly with uncatchable `InternalError: interrupted` when a host interrupt handler is installed!).
   - Realm-owned `RegexpScratch` (`bt_stack`, `reg_stack`, `undo_stack`, `captures`) is reused across match calls (shrunk back to a modest cap e.g. `4 KiB` if a pathological call grew it, keeping steady-state RSS flat and steady-state per-match heap allocation at **zero**).

### 2.4 Complete Deletion List (Zero Second Matcher, Zero Fallback)

Deleted completely in R1.1 (no feature-flag fallback, no retained text walker):
- `crates/qjs-runtime/src/regexp/matcher/first.rs` (975 lines)
- `crates/qjs-runtime/src/regexp/matcher/first/capture_repeat.rs` (109 lines)
- `crates/qjs-runtime/src/regexp/matcher/repetition.rs` (529 lines)
- `crates/qjs-runtime/src/regexp/matcher/repeat_visited.rs` (85 lines)
- `crates/qjs-runtime/src/regexp/matcher/lookaround.rs` (200 lines)
- `crates/qjs-runtime/src/regexp/matcher/fast_scan.rs` (279 lines)
- `crates/qjs-runtime/src/regexp/matcher/start_filter.rs` (141 lines)
- `crates/qjs-runtime/src/regexp/matcher/classes.rs` (199 lines)
- `crates/qjs-runtime/src/regexp/matcher/groups.rs` (281 lines)
- `crates/qjs-runtime/src/regexp/matcher/backreferences.rs` (66 lines)
- `crates/qjs-runtime/src/regexp/matcher/escapes.rs` (269 lines)
- Old text-walking matcher in `crates/qjs-runtime/src/regexp/matcher.rs` (1,243 lines)

**Total deleted**: **~4,376 lines** / **`104,896 B`** of `.text`, replaced by `regexp/{bytecode.rs, compiler.rs, vm.rs}` (~1,500–1,800 lines, ~`15–22 KiB` `.text`). `validation.rs` remains intact for syntax validation (`validate_regexp_literal` / `validate_regexp_init_cached`), eliminating any parser-error drift while adding zero match-time cost.

### 2.5 Staging: Two Independently Measurable, Independently Revertible Sub-Steps

1. **Sub-Step R1.1 — Compiled Bytecode Matcher & Full Old-Walker Deletion**:
   - Implements `bytecode.rs`, `compiler.rs`, `vm.rs`, `qjs-unicode` canonicalization helper, realm-owned `RegexpScratch`, cached `group_names`, zero-alloc `test()`, `StackPolicy` interrupt polling & backtrack bound, and deletes all 11 old matcher modules + old `matcher.rs` walker in one atomic replacement.
   - Independently measured on quiet iMac against `c2f42874` (10 Dev + 8 Ext RegExp cases, instructions + wall + RSS + RegExp `.text` size).
   - **Sub-step gate (vs `c2f42874`)**: Dev geomean wall `<= 0.965×`, Dev excl-`papaparse` geomean `<= 0.985×`, External 8-active geomean `<= 0.93×`, zero RegExp-active case regressed `> 1.02×`, `dispatch::<false>` unchanged (`0 B` delta).
2. **Sub-Step R1.2 — `ProgramCache` Pointer-MRU Fast Path & Unmodified-Prototype `Symbol.split` Fast Loop**:
   - Adds a 4-entry `JsString::ptr_eq` MRU cache in `ProgramCache::program` (eliminating `1.12M` Dev SipHash+memcmp hits) and mirrors `symbol_replace.rs:116`'s unmodified-prototype `original_native_regexp` loop inside `symbol_split.rs` (eliminating `352,534` JS `call_function(exec)` calls in `diff/compare`, strictly inside `crates/qjs-runtime/src/regexp/`).
   - Independently measured atop R1.1; if R1.2 fails to improve Dev wall (`<= 0.995×` vs R1.1) or regresses any case, cleanly revert R1.2 alone and ship R1.1.

---

## 3. Priced Effect & Expected Instruction-to-Wall Quotient

### 3.1 Expected Instruction-to-Wall Quotient (`0.95×`, Band `0.85×–1.10×`)

Grounded in direct RegExp evidence on this exact hardware:
1. **T058 realized pure-RegExp quotient** (`tasks/archive/T058-regexp-lazy-quantifiers.md`, `papaparse/csv` formal): instructions `0.0490×` (`−95.1%`) vs wall `0.0806×` (`−91.9%`) → **`0.967×`** wall/insn quotient.
2. **Fresh `c2f42874` IPC measurement** (`20261206T044629Z-t077-r1-regexp-profile3`): `regexp-dna` (98% `FirstMatcher`) retires **`14.82` insns/ns** (tight in-cache text-walking loops) vs `papaparse/csv` (`11.74` i/ns), `js-yaml/document` (`10.30` i/ns), and `moment/dates` (`8.05` i/ns).
   - Replacing `FirstMatcher` on `regexp-dna` introduces bytecode-dispatch indirect branches (lowering IPC slightly toward QuickJS-NG's `14.16` i/ns → quotient `~0.85×–0.95×`).
   - On interleaved Dev libraries (`papaparse`, `js-yaml`, `moment`, `diff`), shrinking matcher `.text` by `~80 KiB` (`104.9 KiB → ~20 KiB` L1i relief), eliminating `subq $840` + `subq $616` recursion frames, eliminating `1.85M` heap allocs/drops, and eliminating `3.67M` SipHash lookups offsets dispatch branches → quotient `~0.95×–1.10×`.
- **Frozen R1 quotient**: **`0.95×` (expected band `0.85×–1.10×`)**. We explicitly do not assume Stage 9's `2.0×` memory-footprint multiplier.

### 3.2 Priced Effect by Lane (vs `main` `c2f42874`)

Pricing conservative (`−60%` `match_input`, R1.1 only) to target (`−70%` `match_input` + `−20%` wrapper from R1.2):

| Lane | R1.1 Only (Matcher Replacement) | Cumulative R1.1 + R1.2 (Target Band) | Top-Contributor-Excluded Figure | Notes |
|---|---|---|---|---|
| **Development (10)** | Geomean **`0.950×–0.957×`** (`−4.3%` to `−5.0%`); pooled `0.945×–0.952×` | Geomean **`0.936×–0.948×`** (`−5.2%` to `−6.4%`); pooled `0.931×–0.943×` | Excl `papaparse/csv`: geomean **`0.968×–0.978×`** (`−2.2%` to `−3.2%`), pooled **`0.956×–0.970×`** (`−3.0%` to `−4.4%`) | `papaparse` `0.70–0.79×`, `js-yaml` `0.85–0.88×`, `moment` `0.93–0.95×`, `diff` `0.95–0.99×`, `big.js` `~0.99×`, 5 inactive `1.000×`. |
| **External (45)** | Equal-case geomean **`0.975×–0.982×`** (`−1.8%` to `−2.5%`); pooled wall `−0.30%` to `−0.40%` | Equal-case geomean **`0.972×–0.981×`** (`−1.9%` to `−2.8%`); pooled wall `−0.32%` to `−0.45%` | Excl `regexp-dna` (44 cases): geomean **`0.991×–0.993×`** (`−0.7%` to `−0.9%`), pooled **`−0.07%` to `−0.10%`** | `regexp-dna` `0.45–0.60×` (beats NG cleanly!), `string-tagcloud` `0.78–0.85×`, `string-unpack-code` `0.85–0.90×`, `string-validate-input` `0.92–0.94×` (closes NG gap), 37 inactive `1.000×`. |
| **Broad + Sentinel (31)** | **`1.000×`** (`0.00%`) | **`1.000×`** (`0.00%`) | `1.000×` | `0/31` cases use RegExp; zero VM edits. |
| **86-Case Portfolio** | **`~0.984×`** (`−1.6%`) | **`~0.980×–0.983×`** (`−1.7%` to `−2.0%`) | — | Driven by Dev + active External; zero Broad+Sentinel drag. |
| **Held-Out (9)** | Unseen (acceptance-only) | Expected `<= 1.000×` | Unseen | Zero VM/value edits; non-RegExp cases neutral, RegExp cases improve. |

---

## 4. Acceptance Contract (Lead Rule for Orthogonal Unit R1)

Formal acceptance is executed by the lead on the quiet iMac against `main` (`c2f42874`) under the existing formal precision and health protocol (30-block selection + 6-layout × 30-pair held-out + RSS `>= 15` alternating pairs, zero imprecise cases, zero heavy intruders):
1. **Development geomean improves** (`< 1.000×`, statistically precise).
2. **External, Broad+Sentinel, and the 86-case portfolio are not worse** (no unresolved aggregate regression; expected neutral-to-improved).
3. **Held-out is not worse** (`<= 1.000×` / within policy band, acceptance-only — never read, listed, run, profiled, or tuned against).
4. **No RegExp-using case regresses beyond its wall band** (specifically covering all 7 active Dev cases and all 8 active External cases, including `regexp-dna` and `stanford-crypto-ccm`).
5. **RSS stays within the per-case `1.10×` / geomean `1.05×` rule.**

---

## 5. Abort Criteria & Attempt Budget

- **Attempt budget**: **1 implementation pass + at most 1 repair round** (across the unit, or at most 1 repair round on R1.1; R1.2 has 1 pass and is simply dropped if it misses its gate), followed by a **clean source revert to `c2f42874`**. No retained dual matcher or runtime fallback.
- **Per-sub-step abort**:
  - R1.1 misses `Dev geomean wall <= 0.965×`, OR misses `Dev excl-papaparse <= 0.985×`, OR regresses `regexp-dna` / any RegExp-active case `> 1.02×` wall, OR increases `dispatch::<false>` size by `> 0 B` after its 1 repair round → **source-revert to `c2f42874`**.
  - R1.2 misses `Dev wall <= 0.995×` vs R1.1 or regresses any case `> 1.01×` → **source-revert R1.2 alone** and proceed with R1.1.
- **Mandatory 3-block preview threshold (before requesting lead's formal 30-block + held-out run)**:
  - Run quiet iMac `imac-bench.sh compare --base c2f42874 --candidate HEAD --blocks 3` across all 86 selection cases (`0` heavy intruders):
    - Development (10) geomean wall **`<= 0.970×`** (clearing noise by `>= 3%`)
    - Development excl-`papaparse/csv` (9) geomean wall **`<= 0.985×`**
    - External (45) geomean wall **`<= 0.995×`**
    - Broad+Sentinel (31) geomean wall **`<= 1.010×`** (pure layout tolerance; retired instructions `1.0000 ± 0.0002`)
    - 86-case portfolio geomean wall **`<= 0.990×`**
    - Zero RegExp-using case regressed `> 1.020×` wall (and `regexp-dna <= 0.75×`)
    - Peak RSS `<= 1.05×` geomean and `<= 1.10×` per case
  - If the 3-block preview misses ANY of these thresholds after the single allowed repair round, **stop and revert to `c2f42874`**.

---

## 6. Correctness Plan

Every landing must satisfy ALL five verification gates with zero waivers:
1. **Full workspace gate**: `./scripts/check.sh` (format, clippy across default / `--features agents` / `--features perf-counters` / `--features portable-value` with `unsafe_code = "deny"`, all unit/integration tests, file-size and context checks, curated Test262 subset) plus zero-warning `RUSTFLAGS="-D warnings" cargo build --release -p qjs-cli`.
2. **Complete Test262 `--all --exact --engine both` comparison** against QuickJS-NG with **zero gaps and zero lost passes** (no new exclusions), with explicit verification reports on:
   - `test/built-ins/RegExp/**` (including `dotall`, `lookbehind`, `match-indices`, `named-groups`, `property-escapes`, `unicodeSets`, `escape`)
   - `test/built-ins/String/prototype/{match,matchAll,replace,replaceAll,search,split}/**`
   - `test/annexB/built-ins/RegExp/**` (legacy octal escapes, identity escapes, unescaped `]`/`}`/`{`, quantified lookahead, `RegExp.prototype.compile`)
3. **QuickJS-NG fixture comparison**: `./scripts/compare-qjs.sh` (`100%` pass, 4-way: debug/release × default/`QJS_DISABLE_IC=1`).
4. **New differential fuzzer committed under `tools/regexp_fuzz/`**:
   - Deterministic seeded generator producing thousands of patterns (literals, `.`, `^`, `$`, `\b`/`\B`, classes/ranges/negated classes, `\d`/`\s`/`\w`/`\D`/`\S`/`\W`, `\p{...}`/`\P{...}`, capturing/non-capturing/named groups, alternations, greedy/lazy `{m}`, `{m,}`, `{m,n}`, `*`, `+`, `?`, nested nullable quantifiers, positive/negative lookahead & lookbehind, forward/backward numeric & named backreferences, Annex B escapes) × inputs (empty, ASCII, Latin-1, BMP, astral surrogate pairs, lone surrogates, line terminators `\n`/`\r`/`\u2028`/`\u2029`) × flag combinations (`""`, `"i"`, `"m"`, `"s"`, `"u"`, `"v"`, `"g"`, `"y"`, `"d"`, and multi-flag combos).
   - Executes both `qjs` (ours) and `third_party/quickjs-ng/build/qjs` on `exec`, `test`, `Symbol.match`, `Symbol.replace`, `Symbol.split`, `Symbol.search`, comparing match result, every capture group, `groups`, `indices` + `indices.groups`, final `lastIndex`, and thrown `SyntaxError` parity. Zero divergences allowed across `>= 10,000` seeded cases.
5. **Pathological & resource-bound test suite** (in `crates/qjs-runtime/src/regexp/` and `stack_policy.rs`):
   - Catastrophic backtracking (`/(a+)+b/`, `/((a+)*)+b/`, `/(a|aa)+b/` on `"a".repeat(35) + "!"`) is exponential in **steps**, not stack depth: with `Runtime::set_interrupt_handler` installed it must terminate cleanly within bounded polls with uncatchable `InternalError: interrupted`; without a handler it runs as long as QuickJS-NG does (no false depth-cap claim; see Lead Amendment 1).
   - Long-input stack-depth parity tests (`/(?:a|bc)*$/`, `/(a|b)*c/`, `/(\w+\s?)*$/` over `10^5`, `10^6`, and `4×10^6` characters) comparing result and error against `main` and QuickJS-NG: every case `main` or NG matches must match.
   - Deep nesting (`"(".repeat(400) + "a" + ")".repeat(400)`, `"(".repeat(5000)` -> `SyntaxError`), long sequences (`"a".repeat(5000)`), long lookbehinds (`(?<=a{300})`), huge counted quantifiers (`/(a){1000000}/`, `/(a?){1000}/`) must neither stack-overflow nor diverge from QuickJS-NG.

---

## 7. Public API Impact & Unsettled Questions

### 7.1 Public API Impact
- **`crates/qjs-runtime`**: **Zero public API changes.** All `regexp/` modules and `ProgramCache` are `pub(crate)` or private.
- **`crates/qjs-unicode`**: Additive internal-workspace helpers (`regexp_canonicalize(cp: u32, unicode: bool) -> u32` and case-fold range closure for `CompiledClass`), no breaking changes.
- **`crates/qjs-ast`, `qjs-lexer`, `qjs-parser`, `qjs-cli`**: Untouched (except `tools/regexp_fuzz/` new dev tool).

### 7.2 What the Evidence Could Not Settle Before Coding
1. **Exact IPC shift on `regexp-dna`**: `regexp-dna` currently retires `14.82` insns/ns in tight `FirstMatcher` loops; a bytecode dispatch loop will cut retired instructions sharply (priced `−50%` to `−65%`), but the exact net wall ratio (`0.45×` vs `0.60×`) depends on x86_64 branch prediction of the interpreter switch + `RepeatAtomGreedy` inner loop and can only be settled by measuring R1.1 on the iMac.
2. **Linker code-layout effect on non-RegExp cases**: Deleting `~80 KiB` of matcher `.text` shifts binary layout downstream; while `dispatch::<false>` is untouched, broad/sentinel wall sensitivity to unrelated `.text` layout shifts is a known iMac phenomenon (T050/T073) and must be verified on the 3-block preview and formal K=6 / 30-block runs.
3. **Held-out lane magnitude**: Held-out is strictly acceptance-only and was not inspected, so whether held-out sees a net speedup (if held-out workloads exercise RegExp) or pure neutrality (`~1.000×`) will be observed only at formal acceptance.
4. **Worth-doing verdict**: **Clearly YES.** Unlike VM dispatch edits, R1 is orthogonal (`0 B` `dispatch::<false>` impact, 100% safe Rust), addresses the largest non-VM excess against QuickJS-NG (`+922.7 ms` in `match_input`, `+1,189.6 ms` total RegExp subtree on Dev; `+544.9 ms` / `+3.33%` Dev excluding `papaparse`), improves 4+ real Dev libraries and 4+ External RegExp cases, fixes an existing interruptibility gap on catastrophic backtracking, and deletes ~4,376 lines (`~105 KiB`) of legacy dual-matcher complexity.

---

## 8. Lead Amendments (Accepted With Amendments; Go-Ahead Recorded)

The lead reviewed and accepted `4d95132f` with the following four binding amendments:

### Amendment 1 — Backtrack Limit Must Not Reject What Works Today
- Replace the fixed `MAX_BACKTRACK_FRAMES = 2_000_000` / `RangeError` cap with a **memory-sized** cap (`MAX_BACKTRACK_STACK_BYTES = 256 * 1024 * 1024`, 256 MiB, combined with fallible `Vec::try_reserve` so allocator exhaustion never panics; at `16–24 B` per `BacktrackFrame` this holds `>= 10.6M` entries while `RegexpScratch` shrinks back to `4 KiB` after oversized calls so RSS stays flat).
- **Observable error class parity**:
  - Current `main` (`c2f42874`): `validation.rs` throws `SyntaxError: regular expression group nesting depth exceeded` at `MAX_REGEXP_DEPTH = 512` (preserved unchanged); at match time `FirstMatcher` has no `RangeError` for backtrack exhaustion (it silently returns `false` at `MAX_MATCHER_RECURSION = 512` / `768 KiB` native stack, and its iterative `match_repeated_group` has no cap other than heap OOM).
  - QuickJS-NG (`f7830186`, `quickjs.c:48576-48581`): throws **`InternalError: out of memory in regexp execution`** on `LRE_RET_MEMORY_ERROR` and uncatchable **`InternalError: interrupted`** on `LRE_RET_TIMEOUT`.
  - R1 matches both: compile-time depth throws `SyntaxError`, interrupt throws uncatchable `InternalError: interrupted`, and backtrack memory-budget / `try_reserve` exhaustion throws **`InternalError: out of memory in regexp execution`** (never a new user-visible `RangeError` on inputs `main` or NG accept).
- **Long-input parity tests**: Add tests on capture-group star shapes (`/(?:a|bc)*$/`, `/(a|b)*c/`, `/(\w+\s?)*$/`) over `10^5`, `10^6`, and `4×10^6` characters comparing result and error against `main` and QuickJS-NG (verified on QuickJS-NG: all 9 combinations return `true`). Any case `main` or NG matches must match.
- **§6 correction**: `/(a+)+b/` on `"a".repeat(35) + "!"` is exponential in **steps**, not depth, so it will not hit a memory/depth cap. Keep the `set_interrupt_handler` termination test; drop the no-handler cap claim and test for that pattern.

### Amendment 2 — `Symbol.split` Fast Loop Shares the Replace Predicate
- Move the unmodified-prototype predicate (`original_native_regexp` in `symbol_replace.rs`) to a single shared helper in `regexp.rs` (or `regexp/fast_protocol.rs`) used by **both** `symbol_replace.rs` and `symbol_split.rs`.
- For `Symbol.split`, the shared predicate must verify **every** spec-observable lookup that ES2025 22.2.6.13 performs before bypassing JS dispatch: `constructor` and `Symbol.species` (no own override on receiver, prototype `constructor` is intrinsic `RegExp`, `RegExp[Symbol.species]` is unmodified default getter returning `RegExp`), `flags` and its component getters (`unicode`, `unicodeSets`, `sticky`, `ignoreCase`, `dotAll`, `multiline`, `global`, `hasIndices` — i.e., `RegExp.prototype.flags` and all flag getters unmodified, no own overrides on receiver), `exec` (no own override, `RegExp.prototype.exec` is unmodified intrinsic), and `lastIndex` (writable own data property on receiver).
- Add focused unit tests mutating each of these (`constructor`, `Symbol.species`, `flags`, individual flag getters, `exec`, `lastIndex` accessor/non-writable) to prove the slow spec path runs with exact spec-compliant results.

### Amendment 3 — External Per-Case Guards
- `external/sunspider-1.0/regexp-dna` and `external/kraken-1.1/stanford-crypto-ccm` are already faster than QuickJS-NG thanks to `StartFilter`; **neither may regress beyond its wall band** in any screen or the 3-block preview. Both must be reported explicitly in every screen and preview report.

### Amendment 4 — Preview and Stopping Rule
- The 3-block preview against `c2f42874` must show:
  - Development geomean **`< 1.000`**;
  - External, Broad+Sentinel, and 86-case portfolio **`<= 1.000`** within the formal precision band;
  - Valid blocks and zero heavy intruders.
- The tighter §5 thresholds (`Dev <= 0.970`, `Dev excl-papaparse <= 0.985`, `Ext <= 0.995`, `Portfolio <= 0.990`, `regexp-dna <= 0.75`) are **reported against**, not automatic revert triggers: if they are missed while the rule above holds, stop and report the data; if the rule above fails after the single allowed repair round, stop and report. **Do not revert the branch automatically; the lead decides.** The formal 30-block run and held-out belong to the lead; never run held-out.

---

## 9. Implementation & 3-Block Preview Results

Implemented on branch `agent/t077-regexp-matcher/agy` atop `main` `c2f42874` with zero changes to `bytecode/vm*`, `value/`, or the dispatch loop (verified `0 B` delta on x86_64 iMac across `Vm::dispatch::<false>` `21,120 B`, `Vm::dispatch::<true>` `22,608 B`, `dispatch_call_slice` `10,816 B`, and `dispatch_construct_slice` `7,680 B`).

### 9.1 Commits
- `4d95132f`: Attribution diagnostic and frozen proposal (`tasks/diagnostics/T077-r1-regexp/`, `tasks/proposals/T077-r1-regexp-matcher.md`).
- `d5f77a00`: Recorded Lead Amendments 1–4 in `tasks/proposals/T077-r1-regexp-matcher.md`.
- `a95f1b6c`: **R1.1** — compiled RegExp bytecode engine (`qjs-unicode/src/case_fold.rs`, `regexp/{bytecode.rs, compiler.rs, vm.rs, vm/latin1.rs, vm/wide.rs}`), reusable `RegexpScratch` with `256 MiB` memory-bounded explicit stacks + `StackPolicy::poll_interrupt()`, full deletion of all 12 legacy text-walking matcher files (`-4,530` lines), `InternalError` OOM reification, Amendment 1 tests, and `tools/regexp_fuzz/`.
- `fbd6de83`: **R1.2** — 4-entry `JsString::ptr_eq` MRU front cache in `ProgramCache`, shared `unmodified_native_regexp` predicate in `regexp.rs` used by both `symbol_replace.rs` and `symbol_split.rs` (Amendment 2), native fast split loop (`vm::exec_test` when `capture_count == 0`), and Amendment 2 tests covering every spec-observable lookup.

### 9.2 Quiet iMac Screen & 3-Block Preview vs `c2f42874`
Jobs (all valid blocks, zero heavy intruders; x86_64 iMac):
- R1.1 3-block wall screen: `20261206T052732Z-t077-r1-1-screen` (`a95f1b6c` vs `c2f42874`, 0 heavy intruders, 1 light sample below threshold).
- R1.2 3-block wall preview: `20261206T094546Z-t077-r1-preview` (`fbd6de83` vs `c2f42874`, 0 intruders).
- Retired instructions, peak RSS, x86_64 symbol sizes & Amendment 1 parity: `20261206T094816Z-t077-r1-insns-rss` + 5-sample median RSS & dispatch check `20261206T102116Z-t077-r1-sym-rss-verify2`.

| Lane / Case | R1.1 Wall | R1.1 Insns | **R1.2 Wall (3-blk)** | **R1.2 Insns** | R1.2 / NG Wall | §5 Target / Guard |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| **Development (10)** | `0.9351×` | `0.9074×` | **`0.9170×`** (`-8.30%`) | **`0.8907×`** (`-10.93%`) | `1.4338×` | `<= 0.970×` / `< 1.000` **PASS** |
| **Dev excl-`papaparse` (9)** | `0.9692×` | `0.9492×` | **`0.9559×`** (`-4.41%`) | **`0.9378×`** (`-6.22%`) | — | `<= 0.985×` **PASS** |
| `papaparse/csv` | `0.6769×` | `0.6050×` | **`0.6309×`** (`-36.91%`) | **`0.5604×`** (`-43.96%`) | `1.106×` | — |
| `js-yaml/document` | `0.8127×` | `0.7620×` | **`0.8078×`** (`-19.22%`) | **`0.7552×`** (`-24.48%`) | `1.426×` | — |
| `diff/compare` | `1.0105×` | `0.9782×` | **`0.9079×`** (`-9.21%`) | **`0.8916×`** (`-10.84%`) | `1.289×` | — |
| `moment/dates` | `0.9029×` | `0.8410×` | **`0.9100×`** (`-9.00%`) | **`0.8370×`** (`-16.30%`) | `1.668×` | — |
| **External (45)** | `0.9697×` | `0.9634×` | **`0.9652×`** (`-3.48%`) | **`0.9591×`** (`-4.09%`) | `1.0072×` | `<= 0.995×` / `<= 1.000` **PASS** |
| `sunspider-1.0/regexp-dna` | `0.4494×` | `0.3635×` | **`0.4476×`** (`-55.24%`) | **`0.3592×`** (`-64.08%`) | `0.431×` | `<= 0.75×` / Amend 3 **PASS** |
| `kraken-1.1/stanford-crypto-ccm` | `0.9947×` | `0.9923×` | **`0.9793×`** (`-2.07%`) | **`0.9841×`** (`-1.59%`) | `0.901×` | Amend 3 **PASS** |
| `sunspider-1.0/string-tagcloud` | `0.7586×` | `0.6946×` | **`0.7391×`** (`-26.09%`) | **`0.6745×`** (`-32.55%`) | `0.552×` | — |
| `sunspider-1.0/string-unpack-code` | `0.8272×` | `0.8095×` | **`0.7396×`** (`-26.04%`) | **`0.6932×`** (`-30.68%`) | `0.371×` | — |
| `sunspider-1.0/string-validate-input` | `0.9381×` | `0.9176×` | **`0.8984×`** (`-10.16%`) | **`0.9130×`** (`-8.70%`) | `1.174×` | — |
| **Broad+Sentinel (31)** | `1.0049×` | `0.9994×` | **`1.0051×`** | **`1.0008×`** | — | `<= 1.010×` / band **PASS** |
| **86-case Portfolio** | `0.9781×` | `0.9695×` | **`0.9736×`** (`-2.64%`) | **`0.9656×`** (`-3.44%`) | — | `<= 0.990×` / `<= 1.000` **PASS** |

- **Peak RSS**: 86-case geomean `1.0026×` (peak footprint `1.0059×`, well under `<= 1.05×`); every RegExp-using case `<= 1.022×` (`stanford-crypto-ccm` `0.8673×`, `string-tagcloud` `0.8674×`, `papaparse/csv` `0.9815×`, `js-yaml/document` `0.9730×`). Two single-sample non-RegExp Kraken outliers verified at 5-sample median (`audio-fft` `0.9923×`, `imaging-desaturate` `0.9891×`; `moment/dates` `1.0294×`, `meriyah/parse` `0.9924×`), satisfying per-case `<= 1.10×`.
- **Correctness at `fbd6de83`**:
  - `./scripts/check.sh`: PASS (format, clippy across default/`agents`/`perf-counters`/`portable-value`, all workspace tests including 2,425 `qjs-runtime` tests, file-size, context, 5,176 curated Test262 subset cases).
  - `RUSTFLAGS="-D warnings" cargo build --release -p qjs-cli`: PASS (0 warnings).
  - Complete Test262 (`QJS_CLI_PROFILE=release QJS_AGENTS=1 ./scripts/find-qjsng-gaps.sh --exact --all --no-recommend`): **`42,672 / 42,672` pass** (`0` fail, `0` timeout, `0` gaps, `70` rust-only passes over NG; `built-ins/RegExp` `1,579/1,579`, `String.prototype.{match,matchAll,replace,replaceAll,search,split}` `337/337`, `annexB/built-ins/RegExp` `35/35`).
  - 4-way `./scripts/compare-qjs.sh` (debug/release × default/`QJS_DISABLE_IC=1`): `349/349 × 4` PASS.
  - `tools/regexp_fuzz/fuzz.py`: `8,000 / 8,000` seeds `0` diffs vs QuickJS-NG; in a `10,000`-seed run `9,999 / 10,000` matched NG and the single diff (seed 8400) was confirmed against Node/V8 as QuickJS-NG's `libregexp.c:1585` `RepeatMatcher` capture-reset bug where our VM matches ES2025/V8.
  - Amendment 1 long-input parity (`10^5`, `10^6`, `4×10^6` chars for `/(?:a|bc)*$/`, `/(a|b)*c/`, `/(\w+\s?)*$/`): `9/9` identical `ok:true` across `main` (`c2f42874`), R1.2 (`fbd6de83`), and QuickJS-NG (`f7830186`).

---

## 10. Independent Review Repair Round (`b05acbb3`)

Following the formal 30-block run of `10b27775` (`20261206T105417Z-t077-r1-formal-b30`: Development `0.9165×`, External `0.9648×`, Broad+Sentinel `1.0046×`, 86-case Portfolio `0.9731×`), independent differential review identified three correctness defects and three resource-behavior regressions. All six were fixed in commit `b05acbb3` (`agent/t077-regexp-matcher/agy`) in the shared RegExp compiler/VM layer with zero pattern-text special cases and zero changes outside `crates/qjs-runtime/src/regexp/`, `crates/qjs-runtime/src/stack_policy.rs`, and `tools/regexp_fuzz/`:

1. **Items 1 & 2 — Shared Unicode property case-folding order (`bytecode.rs`, `compiler.rs`)**: Unified standalone `CompiledClass::from_property` and in-class `parse_property_escape_ranges` onto one shared `property_escape_ranges(set, negated, flags)` helper applying ES2025 mode order (`u`: complement then simple-case-fold; `v`: simple-case-fold then complement). Verified on all `0..=0x10FFFF` code points (`120` combinations of `{u,iu,v,iv} × {Lu,Ll,Lt,Lowercase,ASCII} × {\p,\P,[\p],[\P],[^\p],[^\P]}`): `114/120` have `0` diffs vs Node, and the `6` `iv × ASCII` diffs on `ſ` (`U+017F`) / `K` (`U+212A`) are V8's confirmed `/\p{ASCII}/iv` inconsistency (Node returns `true` for `/[\x00-\x7f]/iv.test('ſ')` and `false` for `/\p{ASCII}/iv.test('ſ')`).
2. **Item 3 — Wide capture undo representation (`vm.rs`, `vm/latin1.rs`, `vm/wide.rs`)**: Widened `UndoEntry.tag` from `u16` to `u32` (preserving `size_of::<UndoEntry>() == 8`), moved reserved register undo sentinels to `0xFFFF_FFFD..=0xFFFF_FFFF`, and replaced raw `slot as u16` pushes with typed `push_undo_capture(slot: usize, old_val: u32)` so `>32,767` capture slots up to `2*65535-1` cannot truncate or collide.
3. **Item 4 — Linear counted-quantifier bytecode & construction-time limits (`validation.rs`, `bytecode.rs`, `compiler.rs`, `compiler/emit.rs`, `vm/{latin1,wide}.rs`)**: Added single-copy counted-loop opcodes (`RepeatHeadGreedy`/`RepeatHeadLazy`/`RepeatInc`/`CheckAdvanceMin`) so nested counted quantifiers (`'('.repeat(20)+'a'+'){2,3}'.repeat(20)`) emit each body once (linear bytecode size), moved `capture_count > 65_535` rejection to `validation.rs` (construction-time `SyntaxError`, never exec-time), added `Class32` for `>65,535` classes, raised `MAX_BYTECODE_BYTES` to `256 MiB` (OOM error, never exec-time `SyntaxError`), and split code emission into `compiler/emit.rs`.
4. **Items 5 & 6 — Backtrack/undo stack density & nested optional loops (`vm.rs`, `compiler.rs`, `compiler/emit.rs`, `vm/{latin1,wide}.rs`)**:
   - Packed `FrameKind` into `BacktrackFrame.pc_and_kind: u32` and moved rare atom `aux` to `scratch.atom_aux` (`size_of::<BacktrackFrame>()`: `20 B -> 12 B`).
   - Added `effective_reset_span` to skip redundant `ResetCaptures` on outer capturing groups without self-backreferences (`-16 B/iter`), `try_coalesce_char_alt` to merge pure single-char alternations (`a|b|c`) into one `CompiledClass`, and `RepeatCaptureAtomGreedy`/`RepeatCaptureAtomLazy` for `(<simple_atom>){min,max}` (`0 B/iter`, `32 B` constant total).
   - Added dead-register undo cancellation in `push_undo_reg_set`/`push_undo_reg_pop` (eliminating `24 B/iter` undo accumulation on nested `{2}` optional loops) and raised `MAX_BACKTRACK_STACK_BYTES` to `512 MiB` (still trims back to `4 KiB` after oversized calls).
   - **Bytes/iteration before vs after**: single-atom / coalescable capture loops (`(.)*`, `(a|b|c)*`, `(a|b)*`): `52–72 B/iter -> 0 B/iter (32 B constant)`; general capture loops (`(\w+\s?)*`, `(a|bc)*`): `52–72 B/iter -> 28–40 B/iter`; nested optional loops (`'(?:'.repeat(24)+'a?'+'){2}'.repeat(24)`): `24 B/iter (384 MiB OOM) -> 0 B net growth (<= 384 B total)`.

### 10.1 Verification & 3-Block Preview (`b05acbb3` vs `c2f42874`)

- **Quiet iMac 3-block preview**: `20261206T122418Z-t077-r1-repair-preview` (`b05acbb3` vs `c2f42874`, 0 intruders, 0 measurement issues):
  - **Development (10)**: **`0.9302×`** (`-6.98%`; vs NG `1.4571×`); **Dev excl-`papaparse` (9)**: **`0.9731×`** (`<= 0.985×` PASS).
  - **External (45)**: **`0.9736×`** (`-2.64%`; vs NG `1.0151×`; `<= 0.995×` PASS).
  - **Broad+Sentinel (31)**: **`1.0044×`** (vs NG `1.2031×`; matches `10b27775` formal `1.0046×`).
  - **86-case Portfolio**: **`0.9794×`** (`-2.06%`; `<= 0.990×` PASS).
  - **Named cases**: `papaparse/csv` `0.6200×` (vs NG `1.1058×`), `js-yaml/document` `0.8061×` (`1.4422×`), `diff/compare` `0.9021×` (`1.2783×`), `moment/dates` `0.9194×` (`1.7064×`), `sunspider-1.0/regexp-dna` `0.4496×` (`0.4339×`, Amend 3 PASS), `kraken-1.1/stanford-crypto-ccm` `0.9855×` (`0.9065×`, Amend 3 PASS), `sunspider-1.0/string-tagcloud` `0.7470×` (`0.5608×`), `sunspider-1.0/string-unpack-code` `0.7532×` (`0.3793×`), `sunspider-1.0/string-validate-input` `0.8887×` (`1.1718×`).
- **Correctness at `b05acbb3`**:
  - `./scripts/check.sh`: PASS (all 4 feature sets, 2,429 `qjs-runtime` tests, file-size, context, curated Test262 subset).
  - 4-way `./scripts/compare-qjs.sh` (`debug`/`release` × default/`QJS_DISABLE_IC=1`): PASS (`4/4`).
  - Complete Test262 (`QJS_CLI_PROFILE=release QJS_AGENTS=1 ./scripts/find-qjsng-gaps.sh --exact --all --no-recommend --out-dir target/test262-r1-repair`): **`42,672 / 42,672` pass** (`0` fail, `0` timeout, `0` gaps, `0` lost passes, `70` rust-only passes over NG; `built-ins/RegExp` `1,579/1,579`, `String.prototype.{match,matchAll,replace,replaceAll,search,split}` `337/337`, `annexB/built-ins/RegExp` `35/35`).
  - Extended `tools/regexp_fuzz/fuzz.py` (`--seeds 8000 --inputs-per-seed 3`, `24,000` cases vs Node): `0` engine bugs; `24/24` diffs triaged to two V8/Node bugs (`7` V8 `/\p{ASCII}/iv` on `ſ`/`K`; `17` V8 Irregexp zero-width surrogate-pair splitting under `/u`/`/v`, where NG and JSC agree with `quickjs-rust`).
  - Reviewer probes (`p1`–`p8`, `q`, `q2`, `r1ff`, and 12-case `10^7`/`2×10^7` parity matrix vs `old`/`NG`): `p1`, `p2`, `p8` `0` diffs vs Node; every diff in `p3`–`p7` belongs strictly to the recorded out-of-scope pre-existing items below or the two V8 bugs; all 12 scale/backtracking/capture cases match `old`/`NG` in `0–302 ms`.

### 10.2 Open Pre-existing Items (Not In This Unit)

The following four pre-existing behaviors (identical in `main` `c2f42874` and `b05acbb3`) are explicitly out of scope for T077 R1 and tracked as follow-up conformance items:
1. Validator accepts quantified assertions `/^*/`, `/$?/`, `/\b+/`, `/$+/`, `/^?/u` instead of throwing `SyntaxError`.
2. `lastIndex` set inside a UTF-16 surrogate pair under `/u` (or `/v`) advances past the pair instead of matching from the pair start per ES2025 `RegExpBuiltinExec`.
3. `/v`-flag nested character classes, set operations (`&&`, `--`), and string literals (`\q{...}`) are rejected by `validation.rs`.
4. `\p{RGI_Emoji}` under `/v` matches single code points via an approximation rather than multi-code-point emoji strings.



