# State matching in kla

This benchmark compares kla's two ways to identify visited states on moq's models, running
`kla::checker(init).check()` and `.live()` with and without `.exact()`. Both modes run the
same breadth-first search, rules, and liveness analysis.

| Mode | Search key | States kept after expansion |
| --- | --- | --- |
| 128-bit (default) | One fixed-key SipHash-1-3 128-bit digest, with both words compared | None |
| Exact | A 64-bit SipHash probe and an `Eq` comparison | One clone per distinct state |

The exact table clones only on insertion. On growth it recomputes every stored state's hash,
trading extra work for an entry that omits the cached hash. Liveness looks up each edge's
destination and each replayed hop using the selected mode.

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

kla's unit tests cover a model whose states 1 and 2 deliberately feed `Hash` the same input. Exact
matching finds its safety violation and liveness cycle; fingerprint matching merges the two
states and misses both.

## Results

Three sequential runs per mode and checker on Linux x86-64, with Rust 1.98.1 and an AMD
Ryzen 9 5900XT. All 48 runs passed, and both modes agreed on every count.

| Workload | Distinct states | Generated steps | Inline bytes/state |
| --- | ---: | ---: | ---: |
| Group spans | 10,327 | 10,326 | 40 plus heap storage |
| SendCreditLive | 41,622 | 85,347 | 54 |
| SendCreditStreams | 296,373 | 897,885 | 54 |
| SendCreditStreams, four groups | 10,969,374 | 35,233,128 | 56 |

Each cell lists medians in 128-bit / exact order. Peak bytes per state includes the whole
process. See the individual runs and peak RSS in [results.csv](results.csv).

| Workload | Checker | States/s | Peak bytes/state |
| --- | --- | ---: | ---: |
| Group spans | Safety | 46,146 / 42,506 | 580.3 / 681.8 |
| Group spans | Liveness | 46,763 / 41,477 | 588.2 / 759.5 |
| SendCreditLive | Safety | 1,605,654 / 890,185 | 125.5 / 231.9 |
| SendCreditLive | Liveness | 1,246,250 / 709,254 | 211.0 / 261.5 |
| SendCreditStreams | Safety | 1,380,455 / 679,628 | 85.0 / 184.4 |
| SendCreditStreams | Liveness | 904,921 / 518,890 | 167.7 / 252.6 |
| SendCreditStreams, four groups | Safety | 657,272 / 458,259 | 66.5 / 160.6 |
| SendCreditStreams, four groups | Liveness | 544,488 / 281,180 | 156.7 / 211.2 |

On the largest workload, exact matching used 2.42× and 1.35× the 128-bit memory for safety and
liveness and reached 70% and 52% of its median throughput. The largest model stores all state
data inline. Group spans retains heap-backed histories at a smaller scale, and all four
moq workload graphs are acyclic.

At the scale of moq's 93.8 million-state SubscribeAccounting TLC run, independent uniform
fingerprints give a probability of at least one collision of about 1.3 × 10⁻²³ with 128 bits,
against about 1 in 4,200 with the 64 bits kla used before. Widening the fingerprint still
merges unequal states with identical `Hash` input.

## Decision

The maintainer chose 128-bit fingerprints as the default, with exact `Eq` matching requested per
run through the checker builder. Exact matching by default was rejected for its memory and
throughput cost. Keeping the 64-bit default was rejected because it leaves a higher accidental
collision risk. [Choice of default](https://github.com/kixel-ai/rust2/pull/1234#issuecomment-7353716093)
· [Choice of builder](https://github.com/kixel-ai/rust2/pull/1301#issuecomment-7395664897)
· [64-bit baseline measurement](https://github.com/kixel-ai/rust2/tree/12c8a87e670439699c08c7e3f141cbf9755c1bdc/kla/bench/state-matching)

## Reproduce

From the repository root on Linux, run:

```sh
quest gate nix develop --command python3 kla/bench/state-matching/run.py
```

On Windows with the repository's pinned Rust toolchain and Python 3.12 or later, run:

```powershell
quest gate python kla/bench/state-matching/run.py
```

The runner builds one release binary against this checkout's kla, in
`.tmp/kla-state-matching`, after pulling the pinned upstream models. It runs each sample in a
fresh process and rotates the leading mode across sequential repeats. `--case` selects an
individual workload and `--runs` changes the repeat count.

Throughput divides distinct states by in-process time for the full search and verdict. Peak RSS
comes from `VmHWM` in `/proc/self/status` on Linux and the peak working set on Windows. It
includes the whole benchmark process, including the frontier and liveness graph.
Peak bytes per state divides that RSS by the distinct-state count. The runner requires counts to
agree across modes and between check and live, and that each nonempty group-span history has
exactly one predecessor.
