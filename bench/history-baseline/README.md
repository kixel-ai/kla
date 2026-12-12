# Replay costs on MoQ's history models

moq-net checks two models whose state is the history of calls a track accepted:
[group spans](https://github.com/moq-dev/moq/blob/b73c6234dff349a078f9e9335f558624023250a1/rs/moq-net/src/model/spans_model.rs#L118-L230)
and [proven gaps](https://github.com/moq-dev/moq/blob/b73c6234dff349a078f9e9335f558624023250a1/rs/moq-net/src/model/gaps_model.rs#L229-L339).
Each `step` replays the history plus one call through the real producers to see whether they
accept it, and each `invariant` replays the history again to check the rules. This benchmark
separates the cost of that second replay from the cost of storing and matching histories in
klaw's graph search, records what every search must find, and measures klaw's
[history search](/src/history.rs), which replays each candidate once and matches nothing, against
both.

## Workloads

Both models run at MoQ revision `b73c6234`, with their real producers, their own depth-based
quiet rules, and the depths and options their MoQ tests check:

| Tree | Model | Histories | Searches |
| --- | --- | ---: | --- |
| `spans` | group spans, four calls, frame rules only | 10,327 | `check` passes |
| `gaps` | proven gaps, three deliveries over two keys | 1,954 | `check` passes |
| `overlap` | group spans, three calls, with the span rules today's producers break | 948 | `find` each span rule's witness; `check` stops at the first broken rule |

Each search runs in three variants, in the same event order. klaw's graph checker runs the first
two, each with its default 128-bit fingerprints and with `.exact()` matching:

- **original**: the model as MoQ wrote it, replaying in both `step` and `invariant`.
- **retained**: the same model keeping the rule verdict from the replay in `step` beside the
  history, so `invariant` replays nothing. The root's verdict comes from one replay as it is
  built. The full accepted history alone is its identity (`Eq` and `Hash`), since the verdict
  follows from it.
- **history**: [`klaw::history`](/src/history.rs) to the same depth, over a `History` model whose
  `replay` takes the last call as `step` does and whose `invariant` checks the rules on that
  replay's observation. It keeps each history it will extend as a parent and a call, so there is
  no matching to choose.

[run.py](run.py) builds every variant into a scratch copy of MoQ in `.tmp/klaw-history-baseline`
against this checkout's klaw, so MoQ stays out of klaw's dependency tree and ordinary test runs. It
splits each model's `step` and `invariant` around the replay's observation, which the rules read
by reference, and counts step attempts, accepted steps, and replays. The retained and history
variants are [retained.rs](retained.rs) and [history.rs](history.rs), appended to each model's
module.

## What every search must find

Outside timing, [compare.rs](src/bin/compare.rs) enumerates each tree depth first with no
checker, then checks every klaw run against that enumeration:

- Each passing `check`, in every variant and matching, accepts exactly the enumerated
  histories, refuses exactly the enumerated extensions, reaches the same `invariant` and
  `quiet` verdicts, and checks each history once. It compares sets, not counts: counts alone
  miss a substitution. A history search has no `quiet` rule: a history no accepted call extends
  is quiet, and passes only at the depth.
- A passing history `check` replays exactly what the retained one does: each offered call
  once, and the root.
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
in its own process by wall clock, on an Apple M5 Pro under macOS 27.2.1 with Rust 1.100.1 and
klaw at `6b1c143`, the history search merged onto
[check-quiet-early](https://github.com/kixel-ai/klaw/pull/14). Every run checked the listings
above. See the individual runs in
[results.csv](results.csv). Step attempts, accepted steps, and replays are the same in every
run, and match `counts.txt`.

| Search | Variant | Attempts | Accepted | Replays | ms, 128-bit / exact | Peak heap KiB, 128-bit / exact |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `spans` check | original | 20,472 | 10,326 | 30,799 | 144.1 / 141.1 | 2,454 / 3,779 |
| `spans` check | retained | 20,472 | 10,326 | 20,473 | 96.2 / 93.6 | 2,711 / 4,290 |
| `spans` check | history | 20,472 | 10,326 | 20,473 | 93.6 | 66 |
| `spans` replays alone | | | | 20,473 | 90.1 | |
| `gaps` check | original | 2,880 | 1,953 | 4,531 | 46.2 / 46.1 | 450 / 676 |
| `gaps` check | retained | 2,880 | 1,953 | 2,578 | 25.8 / 25.7 | 481 / 770 |
| `gaps` check | history | 2,880 | 1,953 | 2,578 | 25.9 | 63 |
| `gaps` replays alone | | | | 2,578 | 24.9 | |
| `overlap` find `StartOutsideSpans` | original | 1,695 | 950 | 1,841 | 7.7 / 7.6 | 277 / 404 |
| `overlap` find `StartOutsideSpans` | retained | 1,695 | 950 | 1,696 | 7.3 / 7.0 | 292 / 457 |
| `overlap` find `StartOutsideSpans` | history | 214 | 145 | 215 | 0.8 | 36 |
| `overlap` find `FramesBeforeSuccessor` | original | 1,695 | 950 | 1,833 | 7.7 / 7.5 | 277 / 404 |
| `overlap` find `FramesBeforeSuccessor` | retained | 1,695 | 950 | 1,696 | 7.1 / 7.0 | 292 / 457 |
| `overlap` find `FramesBeforeSuccessor` | history | 206 | 137 | 207 | 0.8 | 36 |
| `overlap` check, failing | original | 929 | 439 | 1,205 | 4.9 / 4.8 | 124 / 143 |
| `overlap` check, failing | retained | 929 | 439 | 930 | 3.8 / 3.7 | 127 / 155 |
| `overlap` check, failing | history | 462 | 217 | 463 | 1.9 | 37 |

"Replays alone" replays each history the retained check replays, in the same order, once and
without klaw. Peak heap is the most bytes allocated at once during a search; the whole process
peaked at 5.1 to 10.4 MiB resident, most of it the process itself.

The history search against each graph variant with fingerprints, in replays, time, and peak
heap:

| Search | vs original | vs retained |
| --- | --- | --- |
| `spans` check | −34%, −35%, −97% | 0%, −3%, −98% |
| `gaps` check | −43%, −44%, −86% | 0%, 0%, −87% |
| `overlap` find `StartOutsideSpans` | −88%, −89%, −87% | −87%, −89%, −88% |
| `overlap` find `FramesBeforeSuccessor` | −89%, −90%, −87% | −88%, −89%, −88% |
| `overlap` check, failing | −62%, −61%, −70% | −50%, −50%, −71% |

## Where the work went

**Replaying through MoQ's producers is the whole cost.** The span check's 20,473 replays alone
take 90.1 ms of its 96.2 ms, and the gap check's 2,578 take 24.9 of 25.8 ms. klaw's own work,
hashing, matching, queueing and storing about 10,000 histories, is a few percent, about the
spread of runs. Each replay costs about 4.4 µs for spans and 9.6 µs for gaps, which also subscribes and drains
two readers, and allocates about 120 and 265 times.

**Dropping the second replay saves a third to almost half.** The original variant replays once
per attempt in `step` and once per new history in `invariant`. Keeping `step`'s verdict leaves
one replay per attempt, plus the root's: 33% fewer replays and 33% less time on spans, 43%
fewer and 44% less on gaps, where 303 of the 2,880 attempts are refused before any replay. Half
of the span check's attempts are refusals, 10,146 of them, each a full replay: a history checker
still pays for those.

**Matching changes memory, not time.** Exact matching keeps a clone of each history, 54% more
heap on spans, at the same speed. Keeping a verdict beside each history costs 7 to 10% more
heap with fingerprints and 14% with exact matching. A tree
representation that stores a parent and an event per history needs neither the clones nor the
fingerprints, but it cannot make the replays cheaper.

**The history search keeps the replays and drops the rest.** Its passing checks replay exactly
what the retained variant does, in the same time within the spread of runs, and peak at 66 and
63 KiB of heap rather than 2,711 and 481 KiB: 98% and 87% less. It keeps one parent index and
one call for each history it will extend, and nothing of the histories at the depth, the
largest level. The [earlier spans run](../state-matching/README.md)
found the same 10,327 histories from 10,326 steps at an older MoQ revision.

**A witness search checks few rules.** `find` evaluates its goal only on the histories it takes
from the queue up to the witness, 146 and 138 of them, so retaining the verdict saves 8% of its
replays and 5 to 7% of its time. The history search asks its goal right after each replay
rather than when it takes a history from the queue, so it stops on the replay that reaches the
witness, the 145th and 137th call accepted, without first offering every call of the shorter
histories: 87 to 88% fewer replays and 89% less time than the retained variant.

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
| history | search, to the broken rule | 206 | 137 | 207 |
| history | search, after it | 256 | 80 | 256 |

Each search checks the rules of only 138 histories. After the broken rule, it expands the rest
of that two-call level only to learn whether any of its histories is quiet, which would be a
shorter trace, so it stops offering a history's calls at the first one accepted: 257 calls a
search, where offering all of them took 1,486, then 88% of the failing check's 3,387 attempts.
The verdict, trace, and history, refusal and witness listings are unchanged.

| Variant | Attempts | Replays | ms, 128-bit / exact | Peak heap KiB, 128-bit / exact |
| --- | ---: | ---: | ---: | ---: |
| original, offering every call | 3,387 | 3,663 | 15.6 / 15.6 | 126 / 145 |
| original, stopping at the first | 929 | 1,205 | 4.9 / 4.8 | 124 / 143 |
| retained, offering every call | 3,387 | 3,388 | 14.6 / 14.4 | 128 / 156 |
| retained, stopping at the first | 929 | 930 | 3.8 / 3.7 | 127 / 155 |

The "offering every call" rows are the medians of five runs at `46be4fe` on the same host, in
results.csv's history. Attempts fall 73%, replays 67% and 73%, and time 69% and 74%: the time follows the
replays, at about 4 µs each. Peak heap barely moves, since neither way admits a history past
the broken rule's level, so the dropped calls only ever allocated a replay's short-lived
producers.

The history search stops the same way, offering 256 calls after the broken rule. It returns the
calls it replayed, so it neither searches again nor replays a trace: 463 replays in all, half
the retained variant's 930.

## Reproduce

From the repository root on Linux or macOS, with Nix for swole's runner:

```sh
quest gate nix develop --command python3 bench/history-baseline/run.py > bench/history-baseline/results.csv
```

The runner downloads MoQ at the pinned revision, builds the scratch crate into
`.tmp/klaw-history-baseline`, runs the comparison, and fails if any listing differs from
[expected.csv](expected.csv). It then runs `swole bench` from swole revision `123c9e7`, the
first with Cargo 1.100's build directory layout, `--runs` times (default five; `0` skips
timing), writing a row per benchmark and run. `--write-expected` records the listings again
after an intended change.
