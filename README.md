# kla

An exhaustive, breadth-first model checker for pure Rust state machines.

A `Machine` is a `Clone + Eq + Hash` value advanced one event at a time, which never blocks,
sleeps, or reads a clock. `Explore` closes it with an environment that lists every event it may
offer, and `kla::checker(init).check()` visits every reachable state. It checks the machine's
invariant, a rule about each step's event, resulting state, and outputs, and a rule about each
state where nothing is enabled, which by default reports every such state as a deadlock, as TLC
does; a machine meant to stop overrides it. A broken rule comes back with a shortest trace to it.
`find` returns a shortest trace to a state a goal holds in, a witness that the search reaches
what a rule is about. A trace keeps its initial state and events and replays them one step
at a time, lending each state reached and its outputs in emission order, so it holds one state
however long it runs; `replay().steps()` clones every state where that is wanted. A trace's
`Display` and a violation's `Debug` show only the first 16 and last 48 steps of a longer one. `.max_states(n)` and `.max_depth(d)` stop a search that outgrows what its model
was meant to cover with a trace into the excess, rather than letting it exhaust memory.
`.parallel()` and `.threads(n)` run `check` and `find` on several threads, all expanding one
level at a time over a sharded visited set, for the same verdict, trace, and counts as one
thread, but for a passing search's `queue`, the largest level. Only they need a `Send + Sync` machine, and `live` after them does not compile, since it
runs on one thread. On a 10.97 M-state model of moq's send credit, 8 threads checked it 5.6
times as fast as one.

`.canonical(|state| key)` is a symmetry reduction: it matches visited states by the key each
maps to, such as the state with its interchangeable peers sorted, so a search visits one state
of each set sharing a key. It still steps the states themselves, so traces need no unrenaming
and the same model checks with and without it. The keys must name a true symmetry, which the
checker takes on trust: rules and goals answer the same across a key, and renaming a state
renames its steps. It composes with `.exact()`, which then keeps keys, and with `.threads(n)`,
and `live` after it does not compile. On a relay deduplicating three interchangeable
subscribers, it visits 295 states of the 1,333 reachable.

A machine's `Hash` must feed every field its `Eq` compares: the checker takes states with equal
fingerprints to be equal unless told `.exact()`.

It explores as TLC does: fingerprints of visited states, level by level, with traces replayed
from the initial state. Its fingerprints are 128 bits, where TLC's 64 give about a 1 in 3,700
chance of a collision at 100 M states. `kla::checker(init).exact()` tells states apart by `Eq`
instead, at the cost of keeping each one, which a run needs where unequal states feed `Hash`
the same input. It checks the Rust that production runs, so there is no separate spec to drift.
On moq's `SendCredit.tla` it reaches exactly TLC's distinct states, 250 to 2,900 times faster
than single-worker TLC ([kixel-ai/kio#26](https://github.com/kixel-ai/kio/pull/26)).

`live` checks the same rules, then temporal properties of whole behaviors: `<>P`
(eventually), `<>[]P` (settles), `[](P => <>Q)` (leads to, and with `P` always true `[]<>Q`,
no livelock), and `<>[][A]_vars` (steps settle). Behaviors follow TLA+: one may stop
stepping in any state, and the weak and strong fairness a `Fair` machine promises classes of
its events, as `WF` and `SF` do, rules out the behaviors that starve them. The checker
records the state graph while it searches, splits it into strongly connected components, and
prunes the parts no fair behavior can stay in until a fixed point, as TLC does. A broken
property comes back as a lasso: a shortest stem, then a cycle repeated forever that takes
every class it owes. A brute-force differential test over random graphs checks that verdict and
stem length, and every lasso is replayed and checked against the machine.

On a 1.9 M-state machine, `live` took 1.7 times as long as `check` and four times its memory
(345 MB against 87 MB), since it keeps every step; `check` keeps fingerprints only, and runs as
fast as before liveness was added.

The API documentation has worked examples.

## Compared with stateright

[stateright](https://github.com/stateright/stateright) (0.31, compared at
[`ab8c8be`](https://github.com/stateright/stateright/commit/ab8c8be9341505e0f71edbe5dd88ed275bd976a4))
is a Rust model checker for actor systems, with parallel breadth- and depth-first search,
symmetry reduction, and a web explorer. Its `Property::eventually` does not cover liveness
as kla's `live` does: it is checked only on paths that end, at a state with no successors or
the search's boundary. A path closing a cycle is not treated as one that ends, so a behavior
looping forever without reaching the condition passes, a false negative its documentation
states, and a state reached by two paths keeps only the first path's progress. It has no
fairness, so it cannot say a cycle is one the environment rules out, which every moq
liveness spec needs (`WarmSettle` and `ReceiveCredit` are fair only to the system's own
steps).

So kla builds liveness itself rather than adopting stateright. Nothing of stateright's
liveness carries over. Its symmetry reduction, like TLC's for moq's `SubscribeDedup.tla`,
is what kla's `.canonical` does, for safety searches only.
