# State matching in kla

This experiment compares `kla::check` and `kla::live` with three ways to identify visited states.
All three run the same breadth-first search, rules, and liveness analysis.

| Strategy | Search key | States kept after expansion |
| --- | --- | --- |
| 64-bit | `DefaultHasher` fingerprint, with kla's existing set and map | None |
| 128-bit | One fixed-key SipHash-1-3 128-bit digest, with both words compared | None |
| Exact | The same 64-bit hash and an `Eq` comparison in an open-addressed table | One clone per distinct state |

The exact table clones only on insertion. On growth it recomputes every stored state's hash,
trading extra work for an entry that omits the cached hash. Liveness looks up each edge's
destination and each replayed hop using the selected strategy.

## Workloads

- **Group spans** runs moq-net's depth-four history model through its real group and track producers.
  It checks frame order and frame coverage. The liveness property checks that accepted calls
  eventually stop changing the bounded history, allowing any behavior to stutter.
  [Group spans model](https://github.com/moq-dev/moq/blob/6287d5a4e501103ea420583381a78dd3e3da0389/rs/moq-net/src/model/spans_model.rs)
- **SendCreditLive**, **SendCreditStreams**, and **SendCreditStreams with four groups** use the
  existing Rust port of moq's send-credit spec. The first two have independent TLC state counts.
  The four-group run extends the two-stream configuration from three groups per subscription to
  four. All three check that every fair behavior eventually reaches a quiet state. The fairness
  class covers the entire `System` disjunction, as `WF_vars(System)` does in the spec.
  [Rust model and TLC counts](https://github.com/kixel-ai/kio/blob/83330d603dbf330eee226e95672456e012776d57/lab/pure-machine/src/send_credit/world.rs)
  · [TLA+ specification](https://github.com/moq-dev/moq/blob/356509e8afce8f4de05189cb1fc7be85033aec02/rs/moq-net/verify/credit/SendCredit.tla)

The collision fixture deliberately gives states 1, 2 and 3 the same `Hash` input. Exact matching
visits both states 1 and 2 and finds both failures. The safety counterexample is `0 → 2 → 3`.
The liveness counterexample repeats `0 → 2 → 0`. Fingerprint matching merges states 1 and 2
and reports both checks passing.

## Results

Three sequential runs per strategy and checker on Windows x86-64, with Rust 1.98.1 and an Intel
Core Ultra 7 260K. All 72 runs passed. Each liveness graph contained one edge per generated step.

| Workload | Distinct states | Generated steps | Inline bytes/state |
| --- | ---: | ---: | ---: |
| Group spans | 10,327 | 10,326 | 40 plus heap storage |
| SendCreditLive | 41,622 | 85,347 | 54 |
| SendCreditStreams | 296,373 | 897,885 | 54 |
| SendCreditStreams, four groups | 10,969,374 | 35,233,128 | 56 |

Each cell lists medians in 64-bit / 128-bit / exact order. Peak bytes per state includes the
whole process. Some SendCredit timings varied substantially across repeats. See the
individual runs and peak RSS in [results.csv](results.csv).

| Workload | Checker | States/s | Peak bytes/state |
| --- | --- | ---: | ---: |
| Group spans | Safety | 34,692 / 34,279 / 33,354 | 828.2 / 842.4 / 958.3 |
| Group spans | Liveness | 35,214 / 34,697 / 33,830 | 860.3 / 854.3 / 1,007.8 |
| SendCreditLive | Safety | 1,864,551 / 2,554,782 / 1,303,568 | 175.3 / 183.4 / 280.4 |
| SendCreditLive | Liveness | 1,285,375 / 1,509,219 / 968,257 | 253.1 / 266.8 / 324.9 |
| SendCreditStreams | Safety | 1,127,115 / 1,217,346 / 537,628 | 91.1 / 102.6 / 194.9 |
| SendCreditStreams | Liveness | 556,803 / 852,385 / 614,811 | 166.3 / 180.0 / 244.4 |
| SendCreditStreams, four groups | Safety | 622,734 / 902,658 / 484,436 | 62.4 / 74.7 / 158.7 |
| SendCreditStreams, four groups | Liveness | 495,173 / 554,254 / 388,982 | 146.1 / 158.3 / 213.3 |

On the largest workload, the 128-bit strategy used 20% more peak memory for safety and 8% more
for liveness than the 64-bit baseline. The exact strategy used 2.54× and 1.46× the baseline's
memory and reached 78% and 79% of its median throughput. The largest model stores all state
data inline. Group spans retains heap-backed histories at a smaller scale, and all four
moq workload graphs are acyclic.

Throughput ranges on the four-group workload, in states/s:

| Checker | 64-bit | 128-bit | Exact |
| --- | ---: | ---: | ---: |
| Safety | 502,357–714,932 | 681,808–943,726 | 349,380–560,649 |
| Liveness | 383,353–514,954 | 462,791–698,659 | 222,441–415,171 |

The fingerprint ranges overlap. The standard library's SipHash and the `siphasher` crate
can also handle the model's field writes differently, so the timings compare the complete
strategies. Isolating the throughput effect of fingerprint width would require matching
hasher implementations.

At the scale of moq's 93.8 million-state SubscribeAccounting TLC run, independent uniform
fingerprints give a probability of at least one collision of about 1 in 4,200 with 64 bits and
about 1.3 × 10⁻²³ with 128 bits. The measurements cover the four workloads above.
Widening the fingerprint still merges unequal states with identical `Hash` input.

## Decision

The maintainer chose 128-bit fingerprints as the default for `kla::check` and `kla::live`,
with exact `Eq` matching available on request. The choice lowers accidental collision risk with
the measured memory increases above. Exact matching by default was rejected because it used
more memory and cut median throughput by about 22% on the largest workload. Keeping the 64-bit
default was rejected because it leaves a higher accidental collision risk.
[Maintainer decision](https://github.com/kixel-ai/rust2/pull/1234#issuecomment-7353716093)

The [production implementation](https://github.com/kixel-ai/rust2/issues/1249) will make the
default and API changes. It will account for the adjacent
[transition-output change](https://github.com/kixel-ai/rust2/pull/1227) to `Explore::transition`
and `Trace`. This experiment runs on a pinned checker revision.

## Reproduce

From the repository root on Linux, run:

```sh
quest gate nix develop --command python3 kla/bench/state-matching/run.py
```

On Windows with the repository's pinned Rust toolchain and Python 3.12 or later, run:

```powershell
quest gate python kla/bench/state-matching/run.py
```

The runner builds one release binary with three statically dispatched strategies. It applies
[`checker.patch`](checker.patch) to the pinned kla sources in `.tmp/kla-state-matching`, pulls the
pinned upstream models, and runs the collision fixture before collecting timings. It runs each
sample in a fresh process and rotates the leading strategy across three sequential repeats.
`--case` selects an individual workload and `--runs` changes the repeat count.

Throughput divides distinct states by in-process time for the full search and verdict. Peak RSS
comes from `VmHWM` in `/proc/self/status` on Linux and the peak working set on Windows. It
includes the whole benchmark process, including the frontier and liveness graph.
Peak bytes per state divides that RSS by the distinct-state count. The runner requires counts to
agree across strategies and between check and live. It also checks liveness edge counts across
strategies and that each nonempty group-span history has exactly one predecessor.
