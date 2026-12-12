# [M] Measure replay costs on MoQ gaps and group spans

## Goal

Separate the cost of replaying production code twice from the cost of storing and matching complete histories. Provide reproducible inputs and expected results for comparing the history checker with today's graph checker.

## Plan

- Pin [gaps](https://github.com/moq-dev/moq/blob/b73c6234dff349a078f9e9335f558624023250a1/rs/moq-net/src/model/gaps_model.rs#L229-L339) and [spans](https://github.com/moq-dev/moq/blob/b73c6234dff349a078f9e9335f558624023250a1/rs/moq-net/src/model/spans_model.rs#L118-L230). Reuse the isolated setup in [state matching](/bench/state-matching/run.py) with the real producers and current quiet rules. The older spans fixture accepts any quiet state. Keep MoQ out of kla's dependency tree and ordinary test runs.
- Compare each existing model with a graph variant retaining the rule verdict from `step`. Keep the full accepted event sequence as its identity. Run exact and default matching at the same depths and event order. Check the root in both variants.
- Outside timing, compare accepted sequences, disabled extensions, verdicts and shortest replayed examples, including the span overlap witnesses. Remove an enabled event locally to show the comparison detects lost coverage. Counts alone miss substitutions.
- Use [Swole](https://github.com/kixel-ai/swole) as a dev dependency of the isolated harness. Record attempts, replay calls, accepted histories, elapsed time and peak process memory with rerun commands and pinned revisions. Separate passing runs from witness searches and failures that trigger graph re-exploration. Explain where the work went.

The [earlier spans run](/bench/state-matching/README.md) found 10,327 states from 10,326 enabled steps. That supports a tree representation but predicts no speedup. Remeasure all variants on the same MoQ revision above. This benchmark changes no public API or wire format.
