# [M] Prevent a large liveness graph from passing unchecked

## Goal

Every successful `live` search checks every requested property, including at the limit of the graph's index type.
Stop explicitly if a graph or analysis counter cannot be represented.

## Plan

The [README audit](https://github.com/kixel-ai/kla/pull/6) found that `search` can admit index `u32::MAX`.
At exactly 2³² states, `Graph::lasso` casts the length to `u32` and enumerates zero states. An exact counter
from zero to `u32::MAX` that accepts the final quiet state can pass `leads_to(true, false)`. Reducing the index
width to eight bits reproduced this false pass at 256 states. At 255 singleton components the group counter
also overflowed in debug mode.

Check count conversions and arithmetic for state ranges, distances and component IDs, including repeated
fairness splits. Test the boundaries without a huge allocation and compare small graphs against the independent
liveness oracle. Preserve compact edge storage.
