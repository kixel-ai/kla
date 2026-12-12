<h1 align="center">
  <a href="https://kla.kixel.me/"><img src="assets/kla.svg" alt="kla" width="380"></a>
</h1>

<p align="center">
  <strong>Prove it holds. Or see it break.</strong><br>
  Model checking for Rust
</p>

<p align="center">
  <a href="https://kla.kixel.me/">Website</a> ·
  <a href="https://docs.rs/kla/">Docs</a> ·
  <a href="https://crates.io/crates/kla">crates.io</a>
</p>

## Catch bugs your tests miss

Some bugs only show up when events happen in just the wrong order.
With kla, you don’t have to guess which order that is.

- **Cover more cases.** Describe what must always be true. kla can check that rule
  across millions of cases in your model without a separate test for each one.
- **Check the Rust you ship.** Your agent builds a model that calls your production
  functions directly. Change a function and the next run checks the updated code.
- **Reproduce rare bugs.** Get the shortest sequence of events that breaks a rule.
  Replay it to see what went wrong and verify your fix.

## Agent prompt

```text
Find all implicit invariants in my Rust code. Build finite models that
call my production code directly. Use kla to formally prove each invariant
within those models or find a replayable counterexample. Report assumptions,
bounds and anything left unproven.
```

## 100x faster than TLC, same results

Both checkers passed MoQ’s SendCreditStreams safety check and counted **296,373 distinct states**.
kla used **under 0.5%** of TLC’s peak memory.

| Checker | Time | Peak memory |
| :--- | ---: | ---: |
| **kla** | **0.159 s** | **15.3 MiB** |
| TLC | 16.293 s | 3.34 GiB |

Medians of three single-worker safety checks on Linux. kla 0.4.0 timed the in-process search with
128-bit fingerprints. Timing for TLC 1.7.4, the TLA+ model checker, includes JVM startup. Memory is peak RSS.

[See the measurements](bench/compare/README.md#methodology) · [Raw results](bench/compare/results.csv)

## How MoQ uses kla

[Media over QUIC](https://github.com/moq-dev/moq) checks [subscription changes][ranges] against the
same Rust functions it ships. Its [session tests][session] replay short event histories on a fresh
publisher and subscriber, so they can check delivery without copying a live connection.

[ranges]: https://github.com/moq-dev/moq/blob/c0dfa0d0d4f64f553494a65218b3a376cc679d05/rs/moq-net/src/lite/bounds_tests.rs
[session]: https://github.com/moq-dev/moq/blob/c0dfa0d0d4f64f553494a65218b3a376cc679d05/rs/moq-net/src/lite/accounting_model.rs

## License

Licensed under either [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
