# [S] Report exactly what a bounded search checked

## Goal

Make `Exceeded` statistics and documentation match the work done, preserving shortest safety traces.

## Plan

The [README audit](https://github.com/kixel-ai/kla/pull/6) reproduced two discrepancies.

- `max_states(0)` reports zero states and a peak queue of one. Report zero for both and cover the empty
  search through the public API. Update the expected queue in the safety oracle (`src/oracle.rs`) to match.
- On `0 → 1, 0 → 2, 1 → 0` with quiet states allowed and a broken step rule on `1 → 0`, `max_states(2)`
  returns `Exceeded`. Even though both endpoints are admitted, the checker skips that rule because an
  omitted state could have a shorter violation. Clarify which rules run after reaching a bound in the
  builder and `Exceeded` docs. Keep the existing verdict and cover this distinction against the unbounded run.
