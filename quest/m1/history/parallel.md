# [M] Measure parallel replay without changing the chosen trace

## Goal

Establish whether parallel replay reduces end-to-end time for the MoQ history models while preserving serial coverage and the exact shortest witness or failure.

## Plan

✅ Measure parallelism separately after the serial contract is tested. Shipping both together would obscure which optimization paid off.

- Split a breadth-first level into ordered batches. Give each worker private replay scratch and consume its observations locally. Combine results in serial parent and event order. A worker finishing first cannot determine the answer or hide a shorter deadlock.
- Compare with the independent history oracle and serial search across worker counts. Force out-of-order completions with synchronization. Exercise competing witnesses, a shorter deadlock, refusals and failures on batch boundaries. Check replayed events, named rules and coverage. Demonstrate that taking the first worker's verdict fails.
- Measure the same pinned MoQ cases against serial, accounting for startup, extra replay, throughput and peak memory. Record rerunnable results even if serial wins. Keep a parallel path only with a demonstrated benefit on the real workload. Follow the graph checker's opt-in threading convention and keep serial callers free of thread bounds.

Any threading support is additive. Keep the serial default, graph API and wire formats unchanged.

## Related

- [Serial history search](/src/history.rs) - the reference behavior, with its [differential tests](/src/history/test.rs) and [measured serial runs](/bench/history-baseline/README.md).
