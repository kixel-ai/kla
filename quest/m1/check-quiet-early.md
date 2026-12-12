# [S] Stop offering a state's events once a broken rule leaves only its quietness open

## Goal

Make a failing `check` stop stepping a state of the current level after its first accepted event once a deeper broken rule is pending. Verdicts, rules and traces stay identical, with fewer `step` calls.

## Plan

- In the one-thread `search` in [lib.rs](/src/lib.rs), once `deeper` holds a broken rule, a later state of the level only needs to know whether it is quiet: its transition rules and children are already skipped. Stop offering its remaining events after the first accepted one. The second search and the parallel search's one-thread rerun go through the same code.
- The [history baseline](/bench/history-baseline/README.md) measured MoQ's span overlap `check`: each of its two searches still offers 1,486 calls of the 84 two-call histories after the 44th three-call history breaks `FramesBeforeSuccessor`. Those calls are 88% of its 3,387 step attempts, each a replay through MoQ's producers. Rerun it and record the change in that README: its history, refusal and witness listings must not change, and `--write-expected` records the new counts.
- Extend the deadlock-versus-deeper-failure tests so a shorter deadlock later in the level still wins, and show the tests fail if the early stop also skips a state's first accepted event.

Performance only. No public API or wire changes.

## Related

- [History search](/src/history.rs) - already stops a level's later histories after their first accepted event once a child breaks a rule.
