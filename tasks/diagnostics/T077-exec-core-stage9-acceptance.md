# T077 execution core — Stage 9 acceptance

## Lead decision

**Accepted.** Stage 9 replaces the 16-byte `enum Value` with an opaque 8-byte JSC-style
NaN-boxed word and replaces `std::rc::Rc`/`Weak` for all eight JS heap payload families with a
hand-written 12-byte `HeapHeader` plus `HeapRc`/`HeapWeak`. Runtime head `c0ba645c`
(receipts `6274aec5`) on `agent/t077-exec-core-s9/agy`, merged into `main` with `--no-ff`.
`Int32` was deliberately excluded; see "Why `Int32` was dropped".

All four contract aggregates improve against the preceding accepted milestone `a7678211`
(Stage 8), by the largest margin of any stage so far:

| Aggregate | Stage 8 (`a7678211`) | Stage 9 | vs QuickJS-NG |
| --- | --- | --- | --- |
| Development geomean (10 cases) | `0.9946` | **`0.8766`** | `1.7897×` → **`1.5682×`** |
| External aggregate (45 cases) | `0.9957` | **`0.9280`** | `1.1207×` → **`1.0408×`** |
| Equal-case selection portfolio (86 cases) | `0.9915` | **`0.9186`** | — |
| Held-out geomean (9 cases × 6 layouts) | `0.9976` | **`0.8824`** | — |

Broad+sentinel (31 cases, a report lane, not one of the four) is `0.9189` (`1.2031× NG`).

## Why `Int32` was dropped

The Stage 9 freeze brief required the two candidate scopes to be priced **separately** before
any code was written, because the lead's own hypothesis was that an `Int32` immediate — pure
safe Rust, zero migration — would carry most of the gain. Measurement refuted that hypothesis
([pricing data](T077-stage9-pricing/summary.json)):

- `to_int32_number` is called 11.34M times but takes the slow path only **132 times**; the
  bitwise bin is 5.65M operations, worth `−0.05%` pooled.
- `array_index_from_number` is called 110.63M times and is worth `−0.73%` pooled, but
  **63.6% of that sits in `big.js/arith` alone**.
- Integer arithmetic is only 51.9% `i32`-representable on both operands across development,
  `matter-js` is 77% `f64`, and the broad triangular-checksum microbenchmarks overflow
  `i32::MAX` at `i = 65,536`, after which >99.5% of their arithmetic is mixed `(f64, i32)` —
  a dual-tag dispatch would slow the genuinely hot float path.

Subtotal: **≤ `−0.79%` pooled** on development (`0.37%` excluding `big.js`), against float and
mixed regression risk, `dispatch::<false>` budget pressure, and 747 production `Value::Number`
construction sites to migrate. Scope (a) alone priced at a **`−4.52%` instruction floor** from
`Value::clone` (211.32M calls, 92.4% heap, `6.77%` mean self-time), 457 `shl $4` instructions
foldable into addressing, and halved value traffic. The lead chose (a) only and reserved the
`0xffff_0000_xxxx_xxxx` tag range for a future `Int32`, which is now far cheaper to add: the
representation is opaque, so it is a change to one module rather than 747 call sites.

## Encoding

`#[repr(transparent)] struct RawValue(NonNull<HeapHeader>)`:

- Heap pointers are stored **verbatim** in `0x0000_…`, with no tagging and no masking, so the
  original allocation provenance survives strict provenance and tree borrows and dereferencing
  needs no arithmetic. `is_heap()` is `(bits >> 48) == 0`.
- Immediates occupy `0x0001_0000_0000_000{0..4}` via `NonNull::without_provenance`
  (false, true, Null, Undefined, debug-only poison), so `Option<Value>` keeps its niche and
  `size_of::<Option<Value>>() == 8`.
- Doubles are `bits.wrapping_add(DOUBLE_OFFSET)` with `DOUBLE_OFFSET = 0x0002_0000_0000_0000`.
  There is exactly **one** encode point, `RawValue::number` → `encode_f64_bits`, which
  canonicalises every NaN to `0x7ff8_0000_0000_0000`.

The single encode point is load-bearing, not hygiene. A negative NaN that skipped
canonicalisation would wrap on `+DOUBLE_OFFSET`: `0xfffe_0000_0000_0000` maps exactly onto
`0x0000_0000_0000_0000`, the `NonNull` niche, and the range just above it maps onto the heap
pointer range — i.e. an attacker-chosen NaN payload would become a dereferenceable fake
pointer. The lead and the independent reviewer each verified, separately, that
`non_heap_from_bits` is private and that `Value::number(f64)` is the only path to a number
word; the 22 `from_bits`/`to_bits` sites outside `value/repr` are all f64 arithmetic.
`is_valid_encoded_number` is tighter than the brief required: three exact ranges
(`[+0.0..+∞] ∪ {canonical NaN} ∪ [-0.0..-∞]`), which reject x86_64's `-QNaN` as well.

`strict_eq`, `same_value` and `same_value_zero` now cost one or two instructions plus a cold
branch, and the `-0.0`/NaN matrix falls out of the encoding: `(bits >> 49) != 0` is exactly
"is a number", so `===` takes the f64 compare path only when both sides are numbers
(`NaN !== NaN`, `-0.0 === +0.0`), while `Object.is` is bit equality (`-0.0` and `+0.0` differ,
all NaN share one word). Strings and BigInt fall to a cold content compare.

## Amendments the lead imposed on the frozen plan, and their outcomes

1. **`drop_fn` deleted from `HeapHeader`.** As frozen, the header was 24 bytes against
   `std::rc::Rc`'s 16 — `+8 bytes on every string, object, array, function, map, set, proxy and
   bigint`, the only thing in the plan that cost memory, against an RSS limit of 1.10 per case.
   `kind` was already in the header and already immutable for the allocation's lifetime, so the
   cold path now dispatches through an exhaustive `match kind` in `drop_erased_header`. Header
   is **12 bytes**, below `Rc`'s 16, and the measured RSS came out **below** base rather than
   above (see "Resource lane"). The strong/weak protocol follows `Rc` exactly: strong references
   collectively hold one implicit weak reference, a strong count reaching zero drops the payload
   but leaves the header as a tombstone until the weak count reaches zero, and
   `ImplicitWeakGuard` releases that implicit reference even if the payload's `drop` unwinds.
   `into_inner` sets `strong = 0` before moving the payload out so no weak can upgrade.
2. **S9.3 split into S9.3a and S9.3b with separate screens.** The plan's largest unknown was the
   jump from a measured `−4.52%` instruction floor to a claimed `−7.5%`..`−11.5%` wall: a ~2.5×
   multiplier on IPC, L1d and spill effects that no probe had demonstrated. The split earned its
   keep immediately: **S9.3a measured `1.0355` instructions against `0.9841` wall** — the
   representation flip costs instructions and wins wall time on memory traffic alone. Unsplit,
   that `+3.5%` instruction count would have looked like a failed step.
3. **Instructions reported alongside wall at every screen, with the quotient stated.** The
   assumed 2.5× held and then some: S9.3b cumulative is `0.9755` instructions against `0.9163`
   wall (**3.42×**), controls `0.9560` against `0.8718` (**2.91×**). The held-out panel agrees
   independently at `0.9416` instructions against `0.8824` wall (**2.0×**). Stage 5's lesson —
   instruction counts alone do not predict wall time — holds in the favourable direction here.
4. **Encode tripwire tightened** (delivered tighter than asked; see "Encoding").
5. **Linux address-range test moved into S9.1a.** `host_allocations_fit_48_bits` landed in the
   **first** commit, `f6457f83`, before any `unsafe` existed, rather than in S9.3 as frozen. It
   passes natively on `aarch64-apple-darwin` and on the `x86_64` iMac
   (`20261205T090832Z-t077-s91a-addr-test`). `check_heap_address` aborts on any address with bits
   above 47 or not 8-aligned. **Linux CI is the one gate that runs only after this merge**, since
   the branch was never pushed; it is recorded as the single open item below.
6. **Public API break stated and documented.** `qjs_runtime::Value` goes from `pub enum Value` to
   an opaque `pub struct Value(RawValue)`; the replacement surface (`Value::{undefined, null,
   boolean, number, string, string_from_utf8}`, `kind() -> ValueKind`, the `is_*` and `as_*`
   families, `into_string`) is documented in `docs/architecture.md`, `lib.rs` and
   `value/mod.rs` in the same change. `qjs-cli` is the only out-of-crate consumer.
7. **View punning is kind-guarded.** Entry is confined to `as_heap_rc` (checks `is_heap()` then
   `header.kind == T::KIND`, with a `debug_assert!` inside the `unsafe` block),
   `borrow_matched_heap_wrapper` (reachable only from the exhaustive `match kind`), and
   `as_js_string_mut`. Layout equality is necessary, not sufficient; the guard is what makes it
   sound.
8. **The ~10,000-site facade rewrite was generated by committed scripts** —
   `scripts/rust_lexer.py`, `scripts/rewrite_value_facade.py`,
   `scripts/lower_single_variant_views.py` — 9,990 applications across 16 patterns, with
   **32/32 mutants killed, two per pattern**. This is what made independent verification
   possible at all; see "Independent review".
9. **NaN canonicalisation was audited as observable behaviour.** It is: round-tripping a
   non-canonical payload NaN or `-NaN` through a `Value` yields canonical `+QNaN` where
   QuickJS-NG preserves the payload and sign bits. ES2025 permits this
   (`SetValueInBuffer` may canonicalise). Everything else is byte-identical to QuickJS-NG,
   including `0/0` in a `Float64Array`, `DataView.setFloat64(0, NaN)`,
   `DataView.setFloat32(0, NaN)` and untouched raw `ArrayBuffer` reads of custom NaN payloads.
   `compare-qjs` 349/349 × 4 and the complete Test262 scan show no difference.
10. **One implementation pass plus at most one repair round per sub-step.** Used on S9.1e, S9.3a
    and S9.3b; no sub-step needed a source revert.

## Measurements

Formal comparison `20261205T122843Z-t077-s9-formal-b30` (`6274aec5` vs `a7678211`, 30 blocks per
role per engine, 2001 s): `state: success`, `decision_readiness: ready_for_unit_gates`,
**0 imprecise cases, 0 measurement issues**. Aggregates are in the decision table above.

Regressions, reported in full (classified by Stage 10 paired attribution job
`20261205T151214Z-t077-s10-main-profile`, 5 alternating pairs `6c3af86e` vs `a7678211`).
External/dev: `kraken/imaging-desaturate` `1.090` (`1.0354×` insns, real boxing cost; 61% of its
arithmetic is `f64`, so `Int32` is mixed), `kraken/imaging-darkroom` `1.016` (`1.0076×` insns, mild
boxing cost; 79% non-`i32`, so `Int32` with outlined `f64` would regress it), and
`sunspider/bitops-bitwise-and` `1.023` (`1.0058×` insns, `1.0236×` wall — mostly placement on top
of a tiny boxing delta). Broad micros above 1.02 split into **two** causes rather than one:

- **Real `DOUBLE_OFFSET` boxing instruction cost (6 of 7):** `local_read` **`1.126`** (`1.1439×`
  insns, `+38.02 insns/it`), `empty_loop` `1.111` (`1.1500×` insns, `+18.01 insns/it`, `120.07 →
  138.07` from five 10-byte `movabsq` constants plus `ucomisd`/`jp` in `UpdateLocal`),
  `property_read` `1.099` (`1.1014×` insns, `+69.03 insns/it`), `branch_arithmetic` `1.067`
  (`1.0683×` insns, `+25.04 insns/it`), `global_read` `1.063` (`1.1091×` insns, `+36.01 insns/it`,
  compounded by pre-existing `try_binary_miss -> try_binary_slow` on `received_upvalue`), and
  `property_write` `1.047` (`1.0318×` insns, `+44.06 insns/it`). Of these, `empty_loop`,
  `local_read`, `property_read` and `branch_arithmetic` would yield to `Int32`; `global_read` and
  `property_write` (checksum overflows `i32` at `i = 65,536`) would yield only partially.
- **Pure code-placement / IPC regression (1 of 7):** `many_locals_call` `1.053` retired **fewer**
  instructions than Stage 8 (`0.9790×`, `−59.17 insns/it`, 5-pair wall `1.0302×`) and would not be
  helped by `Int32`.

Under the contract these are reports, not vetoes, because all four aggregates improve. They show
where an `Int32` immediate would pay once `dispatch::<false>` has headroom to keep the `f64` path
inline.

Held-out acceptance `20261205T122849Z-t077-s9-heldout` (6 layouts × 30 pairs, 3506 s collection,
**1,620 attempts / 1,620 valid / 0 invalid / 0 heavy samples**): geomean **`0.8824`** wall and
`0.9416` instructions. Every layout lands in `0.8785`..`0.8849`, and **all nine cases improve**:
`mustache/render` `0.8199`, `esprima/parse` `0.8345`, `acorn/parse` `0.8566`,
`handlebars/render` `0.8576`, `ramda/pipeline` `0.8802`, `decimal.js/arith` `0.8927`,
`crypto-js/hash` `0.9133`, `d3-array/aggregate` `0.9326`, `marked/render` `0.9642`. The worst
single case-by-layout cell is `0.9690`. `mustache` and `handlebars`, which regressed in Stage 8
at `1.0135` and `1.0129`, now improve by 18% and 14%. The candidate was frozen before collection
and the set was not read, listed, profiled or tuned against.

### Resource lane

The manifest's `peak_rss/bytes` lane, 30 blocks per role, 60/60 valid samples, gives
candidate/base **`0.9805`** (6.59 MB vs 6.72 MB median) — the candidate uses less memory, which
is the return on amendment 1: halving `Value` saves register, slot and element space, and the
12-byte header does not give it back. Same limitation as the Stage 8 record:
`benchmarks/resources.json` pins the profile to `macos-arm64-release-v1`, the lane refuses to run
on the `x86_64` iMac, so this is the single `peak_rss_probe` case on the lead's own arm64
machine, not the per-case development-lane sweep that the Stage 6 and Stage 7 records report.
The implementer's five `/usr/bin/time -l` probes on the iMac agree in direction and are larger
(geomean `0.7610`, `peak_rss_probe(1M)` 28.4 MB → 12.4 MB), but those are its own probe script,
not the formal lane. Compile-time `size_of`: `Value` `8 B` (was 16), `Option<Value>` `8 B`
(was 16), `HeapHeader` `12 B`, `ObjectData` `88 B` (was 96), `ValueSlots` `24 B` (was 32),
`NamedStore` `56 B` (was 64), `Property` `24 B` (was 32).

Codegen: `dispatch::<false>` `20,112 B` → `21,120 B` (budget 21,504 B), frame `subq` `440 B` →
`376 B` (budget 456 B), `shl $4` **98 → 1**, indirect jumps 15 → 9.

## Correctness

On the runtime head: `./scripts/check.sh` including `--features portable-value`, `agents` and
`perf-counters`; a zero-warning `RUSTFLAGS="-D warnings"` release build; 4-way `compare-qjs.sh`
(debug/release × default/`QJS_DISABLE_IC=1`) **349/349 × 4**; complete Test262
`--all --exact --engine both` **42,672/42,672** with 0 actionable gaps and counts identical to
`burndown.jsonl` (so no entry appended); depth probe **28/28** with 0 lost depth and every
non-capped case deeper (debug `forEach 958→1043`, `map 930→1014`, `reduce 968→1058`,
`yield_star 416→474`), plus Stage 8 `depthmine.py` 52/52; dual debug stress
(`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1` ± `QJS_FORCE_EVAL_EXPOSURE=1`)
2,421/2,421 × 2; `tools.binding_fuzz.run` 1,200 runs with 0 regressions; Stage 4 static matrices
6/6; Stage 4–8 differential fuzzers 1,260 seeds with 0 `H != B` differences.

S9.4 (`c0ba645c`) gates `#[inline(always)]` in `value/{access,repr/*}` and `frame_bank.rs` to
`not(debug_assertions)`, recovering debug recursion depth with **zero release codegen change** —
verified by identical disassembly metrics, so the measured head and the merged head are the same
program in release.

## Independent review

An independent reviewer (a different model from the implementer) found **no defect and no merge
block**. Its full report is at `tmp/t077-s9-review/report.md` outside the repository; the parts
that change what this record claims are reproduced here.

What it reproduced independently: `unsafe` confinement to `value/heap_rc.rs` and
`value/repr/packed.rs` across every crate, with no `unsafe impl Send`/`Sync`; the single NaN
encode point; all 23 `value::repr` Miri tests under
`-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check` with **0 UB
reports**; `compare-qjs` 349/349; a 307,800-case differential matrix over every unary and binary
operator, `Object.is`, `Map`/`Set` keys, typed arrays, `DataView`, `Atomics`, `JSON`, `Math.*`
and radix `toString`, in which head differs from base on **5 lines, all `-NaN` byte patterns** —
exactly the disclosed, ES-legal canonicalisation difference and no sixth surface. It also built
the `portable-value` CLI and found its 307,837-line matrix output **byte-identical** to the
packed build.

Two of its own tests go at the most load-bearing hand-written contract in the change, the one
`std::rc::Rc` earns by decades of scrutiny: `weak_after_recycle_never_resurrects` (64 rounds,
each killing a target with a weak outstanding and then allocating 32 same-size objects, asserting
every stale weak stays dead and no live allocation shares the address of a header held alive by a
weak) and `into_inner_with_outstanding_weaks` (sole owner with two weaks, shared owner,
`unwrap_or_clone`, `get_mut`/`make_mut`, and all six weak clone/drop orderings). Both pass under
Miri and natively. A JS-level `weak_recycle_across_jobs` (40 rounds × 300 objects across separate
evals, >5,000 confirmed deaths) passes under ASan with `MallocScribble=1`.

**The finding worth carrying forward is a limit on the evidence, not a defect.** The reviewer
validated its detectors against deliberately broken builds before trusting any clean result, and
one of those breaks was not caught by the tool the implementer leaned on. Skipping the strong-count
increment for `HeapKind::BigInt` produced a clean ASan `heap-use-after-free` at `heap_rc.rs:82`
in every configuration, and a SIGSEGV under the CLI's `SizeClassAllocator`. The same break on
`HeapKind::Array` produced **no ASan report in any configuration tried**, including
`MallocScribble`, `MallocPreScribble`, `quarantine_size_mb=0` and an enlarged redzone; its first
symptom was a logic panic in `value/array.rs:224`. The unverified hypothesis is that teardown
takes the array's `seed` before the box is freed, so the first bad read lands on a payload that
is torn down but still allocated, tripping an invariant before any freed-memory access. The class
of bug that follows is **a reference under-count whose first consequence is reading torn-down but
not-yet-freed payload state**, and Miri plus ASan alone do not establish that it is covered. What
does cover it here is the plain native unit-test run (which dies outright under that break) and
the JS-level workloads (which panic) — both of which the implementer ran. The distinction matters
for how much weight to give the Miri/ASan line in any future stage that touches this module.

Other coverage limits the reviewer stated and the lead accepts: three `value::repr` Miri failures
are Stage-9-independent and were each diagnosed rather than waved away — `case_07` because Miri
perturbs `powf` (a standalone non-engine program deviated in 180 of 200 calls under Miri and 0 of
200 natively, and `number_exponentiate` is not in the diff), `case_13` and `case_14` because
`stack_policy.rs` estimates depth by differencing the addresses of two stack locals, which is
meaningless under Miri where each local is its own allocation. This does **not** contradict the
implementer's report, which claimed only the four pure-Rust packed cases. Two
`-Zub-checks -C overflow-checks` release failures need debug assertions and **base fails the same
two**; with `-C debug-assertions=on` the suite is 2,426/2,426. Beyond that: the differential
matrix covers value semantics only and did not re-verify the 42,672-case Test262 scan;
`structuredClone` is not provided by the engine and so is not covered; ASan cannot see
allocations made through the CLI's own `SizeClassAllocator`; refcount overflow at 2^32 is
read-only evidence (it would need ~34 GB of clones); and everything ran on one platform and one
toolchain.

On the facade rewrite the reviewer first ran head's script version against `a7678211`, which
compares two different generators — the scripts evolved across S9.1a–e — and produced 3,600 lines
of noise. Redone per commit, taking each commit's own script version via `git show` and running it
against that commit's parent, **every commit reproduced up to hand edits**, leaving 623 hand-edit
hunks (`87280835` 232, `3056635e` 188, `d95a3a58` 133, `1398b6ba` 58, `8aa7fb00` 12). All were
read and classified, and none changed semantics: ownership repairs that rebuild the same handle
rather than cloning it, owned→borrowed switches where the caller keeps the value alive,
single-variant lowering where `unreachable!` became an equivalent `.expect`, and guarded pattern
rewrites — including `binding/cell.rs`, where `is_primitive()` now guards a
`mem::replace` + `mem::forget` and the reviewer confirmed the predicate covers the same set in
both representations and excludes heap values, so `forget` cannot leak a reference.

## Open items

**Closed.** Linux address-range verification now runs on both Linux targets on every commit.

`value::layout_tests::host_allocations_fit_48_bits` passed twice on
`x86_64-unknown-linux-gnu` in the first `main` run after the merge (`47530388083`, job `check`).
The gap that remained was `aarch64-unknown-linux-gnu`, which `release.yml` only **cross-builds**,
and a cross-build cannot run tests — correcting the implementer's report and this record's first
wording, CI had no `aarch64` job at all, because `ci.yml` ran entirely on `ubuntu-latest`.

`cdce8a52` adds a `value-repr-aarch64-linux` job on a native `ubuntu-24.04-arm` runner (free for
public repositories), running the 178 `value::` tests including the address test. QEMU user-mode
emulation was rejected for this: it maps the guest heap inside an `x86_64` host process, so a
green run would say nothing about an `aarch64` address layout. First green run `47539827429`:

```
Linux 7.0.0-1020-azure aarch64
page size: 4096
highest mapped user address: ffffd0bf7000
```

`0xffffd0bf7000` sits just below 2^48, so this runner is a **48-bit VA kernel**: the assumption
holds there, and the run does **not** exercise a 52-bit VA kernel
(`CONFIG_ARM64_VA_BITS=52`), which remains the one realistic way it could fail. Linux only hands
out addresses above 48 bits when an application asks with an explicit high `mmap` hint, which
neither the system allocator nor this engine does, and `check_heap_address` aborts rather than
misbehaving if it ever does. The job logs the VA layout deliberately, so a future runner on a
52-bit kernel shows up in that line instead of needing someone to remember to check.

The job installs its own toolchain rather than reusing `./.github/actions/setup-rust`. That file
is in the frozen hosted-implementation inventory of `benchmarks/performance-policy.json`; a first
attempt re-keyed its build cache on `runner.arch` (`runner.os` is `Linux` on both x86_64 and arm64
runners, so the new job would otherwise restore x86_64 artifacts) and the policy audit correctly
failed the run with `implementation drift`. Re-pinning that hash for a reason unrelated to
performance measurement would weaken the tripwire, so the job skips the shared cache instead.

## Noted for a later task, not Stage 9

- **`Int32` is now the leading candidate**, on the evidence of this stage's own regressions
  rather than on the original hypothesis. The reserved tag range is `0xffff_0000_xxxx_xxxx`, and
  because `Value` is opaque the migration is one module instead of 747 construction sites.
- `HeapHeader`'s 12 bytes only beat `Rc`'s 16 for payloads whose alignment is at most 4;
  elsewhere padding restores 16. Worth checking which of the eight payload types actually land
  at offset 12 before claiming the saving generally.
- The reviewer's three worktrees (`t077-s9-review-head`, `t077-s9-review-base`,
  `t077-s9-review-broken`) are removed after integration. **`t077-s9-review-broken` contained
  deliberately injected bugs and must never be merged from.**
- Still open from earlier stages: `broad/global_read`; the iMac cycle counter, unreliable since
  `20261205T032714Z` so Stage 8 and Stage 9 decisions rest on instructions and wall; a
  compile-time encoding for the `CLEAN_SIMPLE` captured-cell invariant; verifier-proven unchecked
  indexing (rejected in S8.1 on measurement, its safety evidence intact); the safe-Rust RegExp
  `FirstMatcher` unit (~5.48% inclusive on development); `Rc` cycles left unfinalized by a
  minority of fuzzer seeds, identically on base and candidate, awaiting the planned tracing GC;
  and the pre-existing conformance items.
