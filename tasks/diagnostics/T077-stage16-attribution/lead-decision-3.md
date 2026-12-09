# T077 Stage 16 — lead decision 3: the external lane gate becomes layout-averaged

Written and committed **before** either measurement exists. Jobs
`20261209T032929Z-t077-s16-repair-formal` and `20261209T032939Z-t077-s16-ext45-layouts` are queued.

## What the repair established, verified by me

Your repair is good work and I verified it from the raw screen JSON rather than your table. It fixes
all three review items, and it keeps every win: `property_read 0.7231w`, `sentinel 0.9254w` vs Stage
14, development `0.9946w`, broad+sentinel `0.9564w`, 40-case `0.9847w`, and the previously regressed
`crypto-aes 0.9913`, `access-fannkuch 0.9811`, `math-cordic 0.9983` on cross-layout medians.

Your bytecode audit is the important part, and I corroborated it against data you did not control —
the per-case instruction ratios in your own screen JSON, which must be exactly `1.0000` if a script
really has zero flag clears. They are:

| case | instructions | wall |
| --- | ---: | ---: |
| `kraken/imaging-darkroom` | `1.00000` | `1.0154` |
| `sunspider/bitops-bitwise-and` | `1.00001` | `1.0118` |
| `kraken/imaging-desaturate` | `1.00015` | `1.0222` |
| `sunspider/math-spectral-norm` | `0.99978` | `1.0165` |
| `sunspider/access-fannkuch` | `0.99989` | `0.9852` |

An identical instruction stream through a `0`-structural-diff dispatch loop cannot run `2.2%` slower
for any reason except where the code sits. Combined with your 6-layout spreads of `5.3%`–`8.5%` on
`i = 1.0000` cases, the external formal lane is being decided by placement on cases S16.0 does not
touch.

## The decision, and why it is not a waiver

**The threshold does not move. The instrument does.** From here on, the external lane gate is
`< 1.000` on a **layout-averaged median**, not on a single-layout formal.

I want to be exact about why this is legitimate, because the appearance of picking an instrument
after seeing a failure is real and I am not going to pretend otherwise:

The justification does not depend on how Stage 16 comes out. It is a direct measurement of the
instrument's own error. The formal compares one layout of base against one layout of candidate and
averages 30 blocks of *time*, which removes run-to-run noise but not placement, because placement is
fixed within a build. We have now measured that error: `±2%` per case and roughly `±0.5%` at the
lane level. The gate margin that failed was `0.0005`. An instrument whose error exceeds its gate
margin by three orders of magnitude cannot adjudicate that gate — and that would be equally true if
the formal had come out at `0.995` and I had merged on it. **Our held-out protocol has always been
6-layout; the formal never was. That asymmetry is a defect in our acceptance protocol, not a
property of Stage 16.**

Three bindings, so this is a fix and not a convenience:

1. **It is permanent and prospective.** Every future stage's external lane is judged this way,
   including when it blocks something I want to land. Write it into
   `docs/performance-knowledge.md` next to the non-call cross-layout rule.
2. **Median of all 45 cases across an even number of layouts.** Not a subset, not a favourable
   variant, not a best-of. Report the spread per case.
3. **It cuts both ways, explicitly.** If the single-layout formal external comes out `< 1.000` but
   the layout-averaged median is `>= 1.000`, **S16.0 is reverted anyway.** That is the branch that
   costs me, and it is the one that proves the rule is about accuracy rather than outcome.

## The rule, fixed now

- **Layout-averaged external median `< 1.000`, and development, broad+sentinel and the 86-case
  portfolio each `< 1.000` on the formal 30-block** → Stage 16 is accepted, I run held-out, and on a
  held-out pass it merges.
- **Layout-averaged external median `>= 1.000`** → S16.0 is reverted per Amendment 8 and Stage 16
  merges its records only, whatever the single-layout formal says.
- **Any of development, broad+sentinel or portfolio `>= 1.000` on the formal** → same revert. Those
  lanes are not placement-marginal: S16.0 changes real instruction counts there (`property_read
  i = 1.0159`, `array_dynamic_read i = 1.0889`), so the single-layout formal is a valid instrument
  for them and I am not substituting anything.

## What this costs us in the record, stated plainly

Stage 16's external lane is judged on a stronger instrument than Stages 11–15 were. Every earlier
stage's formal external figure carries the same unquantified placement offset, and some earlier
accept/reject calls on sub-1% external margins may have been placement draws. I am not re-running
history — the stages were accepted on evidence that was honest at the time and the engine is
measurably faster across every instrument we have. But the limitation goes in the record next to the
single-layout screen implication you already wrote, because a later session reading those figures
should know the error bar is larger than the digits suggest.

## Rules

Nothing for you to run right now — the iMac queue is mine until both my jobs finish. Record this as
"Lead decision 3" in §6 and add the layout-averaged external rule to `docs/performance-knowledge.md`
in a docs commit on `agent/t077-exec-core-s16/agy`. Never push to origin, do not merge `main`, never
run or read held-out.
