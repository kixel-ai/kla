# [M] Check safety verdicts against tiny graphs independently

## Goal

Catch incorrect passes, missed witnesses and unnecessarily long traces even when every search mode agrees. The existing parent-retaining reference in [lib.rs](/src/lib.rs) calls the same `search` as `check`, and the parallel tests take serial results as their reference.

## Plan

- Enumerate small, ordered, labelled graphs and derive shortest paths directly from their edge lists. Include refusals, loops, converging paths, parallel edges with different outputs, and states with no enabled event. Keep the reference independent of kla's search, matching, verdict and replay helpers.
- For `check`, evaluate the root and reachable invariants, every enabled transition (including revisits), and quiet rules. Make a shorter deadlock compete with a deeper failure. For `find`, evaluate goals including quietness, ignoring broken rules.
- Vary state and depth limits, including zero. Derive the admitted prefixes in event order and where the first omission can hide a shorter answer. Distinguish a conclusive failure or witness from `Exceeded`, a pass and an unreachable goal. Check the first excluded step when one exists.
- Compare serial and threaded `check` and `find` in exact and fingerprint modes on collision-free fixtures. Reuse the existing test setting `spread: 1` so even a tiny level with two states can use multiple workers. Check verdict, shortest length and rule or goal. Replay the events against the graph, including outputs. Respect documented ties and mode-specific queue statistics.
- Keep the existing comparisons for reconstruction and scheduling. Demonstrate the new oracle catches a shared error by temporarily skipping transition rules on edges into visited states.

Test-only work. No public API or wire changes.
