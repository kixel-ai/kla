# Check bounded event histories in Rust

## Goal

Let a model replay production code once per candidate and check the resulting observation directly. Give [moq-net](https://github.com/moq-dev/moq/issues/11390) exact coverage through its chosen depth and shortest reproducible examples without storing live sessions in the search.

## Plan

✅ Add a first-class bounded history API. We rejected a MoQ-only helper because it would leave other consumers implementing history identity, stopping rules and trace recovery. Keep `Machine` and `Explore` for graphs with shared states, cycles, transition rules and fair liveness. A history depth defines the whole model. A graph search limit can leave the result inconclusive.
