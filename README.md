# kla

An exhaustive, breadth-first model checker for pure Rust state machines.

A `Machine` is a `Clone + Eq + Hash` value advanced one event at a time, which never blocks,
sleeps, or reads a clock. `Explore` closes it with an environment that lists every event it may
offer, and `kla::check` visits every reachable state, checking the machine's invariant, a rule
about each step, and a rule about each state where nothing is enabled. A broken rule comes back
with a shortest trace to it. `kla::find` returns a shortest trace to a state a goal holds in, a
witness that the search reaches what a rule is about.

It explores as TLC does: 64-bit fingerprints of visited states, level by level, with traces
replayed from the initial state. It checks the Rust that production runs, so there is no
separate spec to drift. On moq's `SendCredit.tla` it reaches exactly TLC's distinct states,
250 to 2,900 times faster than single-worker TLC
([kixel-ai/kio#26](https://github.com/kixel-ai/kio/pull/26)).

The API documentation has a worked example. It checks safety only: liveness under fairness
is not checked yet.
