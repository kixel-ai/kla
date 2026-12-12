# [M] Find a shortest liveness stem when the trigger occurs inside the cycle

## Goal

Return the promised shortest prefix before a fair cycle that violates `leads_to(P, Q)`, including when
the first unanswered `P` occurs inside the cycle.

## Plan

The [README audit](https://github.com/kixel-ai/kla/pull/6) reproduced this on the ring `0 → 1 → 0` with
both edges in one weakly fair class. For `P = at 1` and `Q = false`, kla returns a one-step stem.
Repeating the ring from 0 already breaks the property. The verdict is correct.

Both `Graph::lasso` and the test oracle assume the trigger comes no later than cycle entry. Let the
oracle consider triggers in the recurring set independently. Compare direct entry to a fair component
containing a trigger with the existing paths through a trigger. Replay the result to check that it
actually visits the trigger, stays clear of the response after it, closes and meets fairness.
