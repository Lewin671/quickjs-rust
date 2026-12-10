# Pricing the `1.01` per-case instruction floor against accepted work

v7's per-case `instruction_band` is `1.00080` on median, so
`max(1.01, I_i)` in `layout_rule.py:56` now sits roughly `12x` above the
measured A/A noise. [T022](../../T022-performance-priority-controller.md) asks
whether to lower it. The stated blocker was that nobody had measured how much
past *accepted* work a lower floor would have rejected. This measures it.

- Measured at: `ea772ecd`, local only, read-only over already-collected
  evidence. No host time, no new build, no held-out data used — the floor under
  study governs the 86-case portfolio, and the held-out consequence is
  structural rather than numeric (see §4).
- Sample: the two stages judged on the certified 86-case **cross-layout**
  instrument and then accepted and merged, `86` cases x `6` layouts x `3`
  pairs each: Stage 17 (`20261209T202527Z-t077-s17-stage-xlayout`) and
  Stage 18 (`20261210T065429Z-t077-s18-recert`).

## 1. The floor cannot reject anything on its own

The instruction verdict for a stage is three-tier, per layout, over that
layout's pair ratios, with `limit = max(floor, I_i)`:

| condition | label |
| --- | --- |
| `min(pairs) > limit` **and** `median(pairs) > 1.03` | **reject** |
| `min(pairs) > limit` | control event |
| `median(pairs) > limit` | incomplete — needs longer frozen evidence |

Rejection carries an independent `1.03` hard cap. **No candidate floor down to
`1.0010` rejects a single accepted case in either stage**, because no accepted
case came anywhere near `1.03`. So the durable rule that *a tighter gate
rejects good work* does not apply to this knob: the floor decides **labels**,
`1.03` decides rejection.

That also corrects the framing this task was opened with, which said a lower
floor risked rejecting good work. The real cost is attention and host time, not
lost work.

## 2. What a lower floor would actually have produced

Counts are cases picking up a label in at least one of the six layouts.

| floor | Stage 17 (v7 bands) | Stage 18 (v7 bands) |
| --- | --- | --- |
| `1.0010` | 2 events | **8 events + 1 incomplete** |
| `1.0020` | 1 event | 4 events + 2 incomplete |
| `1.0030` | 1 event | 4 events |
| `1.0050` | 0 | 3 events |
| `1.0100` (today) | 0 | 0 |

`incomplete` is not monotone in the floor, by construction: as the floor drops,
a case escalates from `incomplete` (median-only excess) to `control event`
(every pair in excess), so it leaves the right-hand column by becoming a
stronger signal, not a weaker one.

`incomplete` is the only tier with a real price — it means a case needs longer
frozen evidence, which is host time. At `1.0030` and `1.0050` both stages would
have produced none.

## 3. The finding that makes the question worth asking

Stage 18 shipped two `broad` cases with instruction increases about `10x` v7's
noise floor, neither of which anyone looked at, because `1.01` hid them:

| case | instruction median (6-layout) | v7 band | v6 band |
| --- | --- | --- | --- |
| `broad/string_slice` | `1.00817` | `1.00080`-class | `1.0069` |
| `broad/array_index_of` | `1.00802` | `1.00080`-class | `1.0069` |

Under v6 these were inside the drift allowance and unattributable. Under v7
they are not. Whether they are real work or residual placement effect is
exactly the question the new resolution exists to answer, and today's gate asks
nobody to answer it.

## 4. Why this is not a one-line change

`max(1.01, I_i)` is not an implementation constant. It is written into
[T022's decision rules](../../T022-performance-priority-controller.md) twice,
and the second use is **held-out promotion acceptance** under
`held_out_rule: six-layout-persistence-v4`:

- "A control instruction change opens an event only when every pair exceeds
  `max(1.01,I_i)`."
- "Under v4 a program above `B_i` with every instruction pair above
  `max(1.01,I_i)` rejects."

So lowering the floor changes the published semantics of a versioned
acceptance rule shared by the portfolio and held-out. Doing it honestly means a
new held-out rule version and a republished policy artifact that declares it —
the shape of work [T059](../../archive/T059-held-out-layout-policy-v4.md) and
[T062](../../archive/T062-formal-precision-rule.md) did, not an edit to
`layout_rule.py`. It must not be changed inside a stage.

## 5. What the data supports, if it is done

`1.0030` to `1.0050`. That range surfaces the movement §3 describes, rejects
nothing, and costs no `incomplete` on either stage measured. `1.0010` is too
aggressive: `8` events and an `incomplete` on one stage would bury signal in
labels.

Caveats that bound this, and they are not small:

- **Both samples were measured under `cgu=16`**, whose own band was `1.0069`,
  so each figure carries build drift that v7 removes. The event counts are
  therefore **upper bounds** on what the same floor would raise under v7.
- `n = 2` stages. These are the only two measured on the full 86-case
  cross-layout instrument; earlier stages used single-layout formal runs and
  are not comparable inputs to this question.
- A control event is informative, not punitive. The cost of lowering the floor
  is that someone must look at each one.
