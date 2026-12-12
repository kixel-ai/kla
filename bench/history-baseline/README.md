# Replay costs on MoQ's history models

moq-net checks two models whose state is the history of calls a track accepted:
[group spans](https://github.com/moq-dev/moq/blob/b73c6234dff349a078f9e9335f558624023250a1/rs/moq-net/src/model/spans_model.rs#L118-L230)
and [proven gaps](https://github.com/moq-dev/moq/blob/b73c6234dff349a078f9e9335f558624023250a1/rs/moq-net/src/model/gaps_model.rs#L229-L339).
Each `step` replays the history plus one call through the real producers to see whether they
accept it, and each `invariant` replays the history again to check the rules. This benchmark
separates the cost of that second replay from the cost of storing and matching histories in
kla's graph search, and records what every search must find, for the
[history checker](/quest/m1/history/serial.md) to reproduce.

## Workloads

Both models run at MoQ revision `b73c6234`, with their real producers, their own depth-based
quiet rules, and the depths and options their MoQ tests check:

| Tree | Model | Histories | Searches |
| --- | --- | ---: | --- |
| `spans` | group spans, four calls, frame rules only | 10,327 | `check` passes |
| `gaps` | proven gaps, three deliveries over two keys | 1,954 | `check` passes |
| `overlap` | group spans, three calls, with the span rules today's producers break | 948 | `find` each span rule's witness; `check` stops at the first broken rule |

Each search runs in two variants, each with kla's default 128-bit fingerprints and with
`.exact()` matching, in the same event order:

- **original**: the model as MoQ wrote it, replaying in both `step` and `invariant`.
- **retained**: the same model keeping the rule verdict from the replay in `step` beside the
  history, so `invariant` replays nothing. The root's verdict comes from one replay as it is
  built. The full accepted history alone is its identity (`Eq` and `Hash`), since the verdict
  follows from it.

[run.py](run.py) builds both variants into a scratch copy of MoQ in `.tmp/kla-history-baseline`
against this checkout's kla, so MoQ stays out of kla's dependency tree and ordinary test runs. It
splits each model's `step` and `invariant` around the replay's observation and counts step
attempts, accepted steps, and replays. The retained variant is [retained.rs](retained.rs),
appended to each model's module.

## What every search must find

Outside timing, [compare.rs](src/bin/compare.rs) enumerates each tree depth first with no
checker, then checks every kla run against that enumeration:

- Each passing `check`, in both variants and both matchings, accepts exactly the enumerated
  histories, refuses exactly the enumerated extensions, reaches the same `invariant` and
  `quiet` verdicts, and checks each history once. It compares sets, not counts: counts alone
  miss a substitution.
- The retained variant's own enumeration agrees with the original's.
- Each `find` and the failing `check` return the same calls in every variant and matching,
  and a fresh replay of those calls breaks the rule they name. A witness is as short as the
  shortest history the enumeration breaks its rule in. A failing `check` is as short as the
  shortest that breaks any rule, counting `quiet` rules.
- Two local mutations of the retained span model must fail the comparison. Withholding the
  enabled `Frame(2, 3)` after `[Append(1), Append(2), Append(3)]` loses that one history.
  Withholding it and also offering `Append(4)` after `[Append(1), Append(2), Finish(0, 3)]`
  keeps every count equal, and the comparison still names the missing and the extra history.

It writes those agreements as listings, whose line counts and SHA-256 digests
[expected.csv](expected.csv) records and every run checks:

- `<tree>.histories.txt`: each accepted history, its `invariant` verdict, and its `quiet`
  verdict where no call is enabled.
- `<tree>.disabled.txt`: each history and a call it refuses.
- `witnesses.txt`: the calls each `find` and the failing `check` return. Both span overlaps
  are three calls: `[Append(1), Append(2), Finish(0, 3)]` breaks `StartOutsideSpans`, and
  `[Append(1), Append(2), Frame(0, 2)]` breaks `FramesBeforeSuccessor`, which `check` reports
  first.
- `counts.txt` and `phases.txt`: the work each search does, below.

## Results

Medians of five [swole](https://github.com/kixel-ai/swole) runs, each timing every benchmark
in its own process by wall clock, on an Apple M5 Pro under macOS 27.2 with Rust 1.100.1 and
kla at `46be4fe`. Every run checked the listings above. See the individual runs in
[results.csv](results.csv). Step attempts, accepted steps, and replays are the same in every
run, and match `counts.txt`, except the failing check's (\* below).

| Search | Variant | Attempts | Accepted | Replays | ms, 128-bit / exact | Peak heap KiB, 128-bit / exact |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `spans` check | original | 20,472 | 10,326 | 30,799 | 150.4 / 149.0 | 2,454 / 3,779 |
| `spans` check | retained | 20,472 | 10,326 | 20,473 | 97.6 / 99.1 | 2,711 / 4,290 |
| `spans` replays alone | | | | 20,473 | 96.0 | |
| `gaps` check | original | 2,880 | 1,953 | 4,531 | 48.6 / 49.2 | 450 / 676 |
| `gaps` check | retained | 2,880 | 1,953 | 2,578 | 26.6 / 27.3 | 481 / 770 |
| `gaps` replays alone | | | | 2,578 | 26.4 | |
| `overlap` find `StartOutsideSpans` | original | 1,695 | 950 | 1,841 | 7.9 / 7.7 | 277 / 404 |
| `overlap` find `StartOutsideSpans` | retained | 1,695 | 950 | 1,696 | 7.2 / 7.3 | 292 / 457 |
| `overlap` find `FramesBeforeSuccessor` | original | 1,695 | 950 | 1,833 | 7.7 / 7.6 | 277 / 404 |
| `overlap` find `FramesBeforeSuccessor` | retained | 1,695 | 950 | 1,696 | 7.3 / 7.3 | 292 / 457 |
| `overlap` check, failing | original | 929 | 439 | 1,205 | 15.6 / 15.6 \* | 126 / 145 \* |
| `overlap` check, failing | retained | 929 | 439 | 930 | 14.6 / 14.4 \* | 128 / 156 \* |

"Replays alone" replays each history the retained check replays, in the same order, once and
without kla. \* The failing check's times and heap, and its rows in results.csv, are from `46be4fe`,
before a failing check [stopped stepping a history once it was not quiet](#where-the-work-went);
its counts are from `counts.txt` after that change, which cut its attempts from 3,387 and its
replays from 3,663 and 3,388. Peak heap is the most bytes allocated at once during a search; the whole process
peaked at 5.2 to 10.1 MiB resident, most of it the process itself.

## Where the work went

**Replaying through MoQ's producers is the whole cost.** The span check's 20,473 replays alone
take 96.0 ms of its 97.6 ms, and the gap check's 2,578 take 26.4 of 26.6 ms. kla's own work,
hashing, matching, queueing and storing about 10,000 histories, is within the spread of runs.
Each replay costs about 4.7 µs for spans and 10.3 µs for gaps, which also subscribes and drains
two readers, and allocates about 120 and 265 times.

**Dropping the second replay saves a third to almost half.** The original variant replays once
per attempt in `step` and once per new history in `invariant`. Keeping `step`'s verdict leaves
one replay per attempt, plus the root's: 33% fewer replays and 35% less time on spans, 43%
fewer and 45% less on gaps, where 303 of the 2,880 attempts are refused before any replay. Half
of the span check's attempts are refusals, 10,146 of them, each a full replay: a history checker
still pays for those.

**Matching changes memory, not time.** Exact matching keeps a clone of each history, 54% more
heap on spans, at the same speed. Keeping a verdict beside each history costs 7 to 10% more
heap with fingerprints and 14% with exact matching. A tree
representation that stores a parent and an event per history needs neither the clones nor the
fingerprints, but it cannot make the replays cheaper. The [earlier spans run](../state-matching/README.md)
found the same 10,327 histories from 10,326 steps at an older MoQ revision.

**A witness search checks few rules.** `find` evaluates its goal only on the histories it takes
from the queue up to the witness, 146 and 138 of them, so retaining the verdict saves 8% of its
replays and 5 to 9% of its time.

**A failing check searches twice.** `check` finds `FramesBeforeSuccessor`
on the 44th three-call history it admits, then searches again from the root keeping each
history's way in, and replays the three calls of the trace. The retained variant's one other
replay builds its root, before either search:

| Variant | Phase | Attempts | Accepted | Replays |
| --- | --- | ---: | ---: | ---: |
| original | first search, to the broken rule | 206 | 137 | 344 |
| original | first search, after it | 257 | 81 | 257 |
| original | second search | 463 | 218 | 601 |
| original | trace | 3 | 3 | 3 |
| retained | first search, to the broken rule | 206 | 137 | 206 |
| retained | first search, after it | 257 | 81 | 257 |
| retained | second search | 463 | 218 | 463 |
| retained | trace | 3 | 3 | 3 |

Each search checks the rules of only 138 histories. After the broken rule, it expands the rest
of that two-call level only to learn whether any of its histories is quiet, which would be a
shorter trace, so it stops offering a history's calls at the first one accepted: 257 calls a
search, where offering all of them took 1,486, then 88% of the failing check's 3,387 attempts.
The verdict, trace, and history, refusal and witness listings are unchanged, and the check now makes 929 attempts, 73% fewer.

## Reproduce

From the repository root on Linux or macOS, with Nix for swole's runner:

```sh
quest gate nix develop --command python3 bench/history-baseline/run.py > bench/history-baseline/results.csv
```

The runner downloads MoQ at the pinned revision, builds the scratch crate into
`.tmp/kla-history-baseline`, runs the comparison, and fails if any listing differs from
[expected.csv](expected.csv). It then runs `swole bench` from swole revision `123c9e7`, the
first with Cargo 1.100's build directory layout, `--runs` times (default five; `0` skips
timing), writing a row per benchmark and run. `--write-expected` records the listings again
after an intended change.
