# [L] Check exact bounded histories and return shortest examples

## Goal

Make `kla::history(Session::new(), 3).check()?` check every accepted event sequence up to length three and `.find(goal)?` return a shortest witness when one exists. A passing run proves coverage only through the requested depth.

## Plan

✅ Use a dedicated `History` trait. The model owns its configuration and can name the result of a fresh replay. We rejected a closure builder because it would spread that contract across callbacks.

```rust
pub trait History {
    type Event; // The search needs equality for sibling offers and clones for path scratch.
    type Observation;

    fn events(&self, history: &[Self::Event], out: &mut Vec<Self::Event>);
    fn replay(&self, history: &[Self::Event]) -> Result<Self::Observation, Disabled>;
    fn invariant(&self, observation: &Self::Observation) -> Result<(), &'static str>;
}
```

✅ Use an exact breadth-first tree. We rejected a `Machine` wrapper as the implementation because it would copy growing vectors and match states that cannot converge. Store a parent and event per accepted extension, rebuilding paths into reusable scratch space. No global visited set, fingerprints or merging equal observations. Evaluate duplicate offers under the same parent once, at their first position.

- Require deterministic event generation and replay. Evaluate the empty history even at depth zero. A disabled root is an invalid model. Reject disabled extensions without checking or expanding them. Replay each candidate once per search, use its observation immediately, then drop it. Require no `Clone`, `Eq` or `Hash` on observations.
- Check the invariant on every accepted prefix including the horizon. Stop expanding at the requested depth. Earlier, no enabled extension means deadlock. A child failure must wait for shorter deadlocks elsewhere on the current level. Break ties deterministically in model order.
- Let `find` test the replayed observation independently of invariant failures so it can witness a broken rule. Return replayable events for witnesses and violations, including the empty path. Name the broken rule. Report exhaustion without a witness only after the bounded search completes. Keep graph search limits inconclusive.
- Prove this against both independent enumeration of small event sequences and an exact `Machine` keyed by the full history with the horizon in its event and quiet rules. Compare the sets of prefixes on complete runs. On early exits compare verdicts and shortest lengths, then replay the traces. Include two equal observations with different futures, duplicate and refused offers, a non-cloneable observation, and replay counters. Show the tests catch merging those prefixes and checking a prefix twice.
- Run the same comparison on the pinned MoQ models and publish the measured change from both graph baselines. Add a runnable Rust example showing when to choose history over graph search.

✅ Ship serial safety, replay, deadlocks and witnesses first. We rejected parallel execution in the first release to isolate the proof of the new semantics from scheduling. This adds a Rust API without changing the graph checker, wire formats or runtime dependencies.

## Required

- [MoQ replay baseline](/quest/m1/history/baseline.md) - compare identical workloads and coverage before and after the new search.

## Related

- [MoQ adoption](https://github.com/moq-dev/moq/issues/11390) - downstream can migrate once a release contains the serial API.
