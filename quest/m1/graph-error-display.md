# [S] Make the graph checker errors implement std::error::Error

## Goal

`klaw::checker(m).check()?` compiles in a function returning `Result<(), Box<dyn std::error::Error>>`, as the history search's `check()?` and `find(goal)?` already do since [kixel-ai/klaw#15](https://github.com/kixel-ai/klaw/pull/15).

- Implement `Display` and `std::error::Error` for `Error<M>`, `Violation<M>` and `Exceeded<M>`, with `Display` delegating to the existing elided-trace `Debug` formatting, under the same `M: Machine + Debug` bounds.
- Prove it with a doctest where `klaw::checker(m).check()?` compiles in a `-> Result<(), Box<dyn std::error::Error>>` function.
- Non-goal: `Checker::find` keeps `Result<Option<Trace<M>>, Exceeded<M>>`, because its `Err` is reserved for the inconclusive bound and must not also carry conclusive absence.
