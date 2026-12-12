<h1 align="center">
  <img src="assets/kla.svg" alt="kla" width="380">
</h1>

<p align="center">
  <strong>Exhaustive model checking for Rust state machines.</strong><br>
  Find the shortest sequence of events that breaks a safety rule.
</p>

<p align="center">
  <a href="https://crates.io/crates/kla"><img src="https://img.shields.io/crates/v/kla.svg" alt="crates.io"></a>
  <a href="https://docs.rs/kla"><img src="https://docs.rs/kla/badge.svg" alt="API docs"></a>
</p>

## One packet, two ACKs

A sender has room for one packet in flight. An acknowledgement (ACK) frees the slot.
What happens if the network delivers the ACK twice?

```text
OneSlot broken after 3 steps:
0: Tx { free: 1, pending: false }
1: Send
   Tx { free: 0, pending: true }
2: Ack
   Tx { free: 1, pending: true }
3: Ack
   Tx { free: 2, pending: true }
```

Step 2 gives it away. The slot is free, but the sender still thinks a packet is pending.
A second ACK gives it a slot it never had.

## Try it

Implement [`Machine`](https://docs.rs/kla/latest/kla/trait.Machine.html) for one deterministic step and
[`Explore`](https://docs.rs/kla/latest/kla/trait.Explore.html) to list possible events.
kla searches breadth-first from the initial state. It runs inside `cargo test` with two dependencies and no config files.

```sh
cargo add --dev kla
```

<details>
<summary><strong>Reproduce the duplicate ACK and fix it in one line</strong></summary>

Save this as `tests/window.rs` and run `cargo test --test window`. The test should fail with the trace above.

```rust
use kla::{Disabled, Explore, Machine};

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
struct Tx {
    free: u8,
    pending: bool,
}

#[derive(Clone, Debug)]
enum Event { Send, Ack }

impl Machine for Tx {
    type Event = Event;
    type Output = ();

    fn step(&mut self, event: Event, _: &mut Vec<()>) -> Result<(), Disabled> {
        match event {
            Event::Send if self.free > 0 => {
                self.free -= 1;
                self.pending = true;
            }
            Event::Ack if self.pending => {
                self.free += 1;
            }
            _ => return Err(Disabled),
        }
        Ok(())
    }

    fn invariant(&self) -> Result<(), &'static str> {
        if self.free > 1 { Err("OneSlot") } else { Ok(()) }
    }
}

impl Explore for Tx {
    fn events(&self, out: &mut Vec<Event>) {
        out.extend([Event::Send, Event::Ack]);
    }
}

#[test]
fn one_slot() {
    let start = Tx { free: 1, pending: false };
    kla::checker(start).exact().check().unwrap();
}
```

Add **`self.pending = false;`** just after `self.free += 1;` and run it again.
Now only two states are reachable, even after arbitrarily many send/ack rounds.
The rule checks slot capacity. To check that an ACK belongs to the right packet, include packet IDs in the model.

</details>

## What can you check?

| Search | Result |
| --- | --- |
| [`check()`](https://docs.rs/kla/latest/kla/struct.Checker.html#method.check) | Coverage statistics or a shortest trace to a broken invariant, transition rule, or deadlock. |
| [`find(goal)`](https://docs.rs/kla/latest/kla/struct.Checker.html#method.find) | A shortest witness to a reachable goal, or `None` after a complete search. Ignores safety rules. |
| [`live(properties)`](https://docs.rs/kla/latest/kla/struct.Checker.html#method.live) | Checks safety, then temporal properties such as “every request gets a reply.” A failure can show a path into a repeating cycle. |
| [`history(model, depth)`](https://docs.rs/kla/latest/kla/fn.history.html) | Checks or finds over every event sequence up to a depth, each replayed once from scratch, for production code that cannot be cloned or hashed. Returns a shortest history. |

[Replay a trace](https://docs.rs/kla/latest/kla/struct.Trace.html#method.replay) to inspect each event, state, and output.
For liveness, [weak and strong fairness](https://docs.rs/kla/latest/kla/trait.Fair.html) let you state what the environment
promises. Weak fairness covers actions that stay enabled. Strong fairness also covers actions that keep becoming enabled.
Without a fairness promise, a behavior may stay in one state forever.

## How MoQ uses kla

[Media over QUIC](https://github.com/moq-dev/moq) uses kla in `moq-net` tests in two ways.

- **Step the production code.** The [subscription model][ranges] tries up to four edits, with delivery between edits.
  It checks that combining pending edits gives the same ranges as applying them one at a time.
- **Replay a history.** The [session model][session] tries up to three events against a fresh publisher and subscriber
  over an in-memory transport with simulated time. It checks that the reader accounts for every group it is owed.
  The event list is the state, so the live session never needs to implement `Clone` or `Hash`.
  [`kla::history`](examples/history.rs) checks such a model directly, replaying each history once and matching nothing.

[ranges]: https://github.com/moq-dev/moq/blob/c0dfa0d0d4f64f553494a65218b3a376cc679d05/rs/moq-net/src/lite/bounds_tests.rs
[session]: https://github.com/moq-dev/moq/blob/c0dfa0d0d4f64f553494a65218b3a376cc679d05/rs/moq-net/src/lite/accounting_model.rs

## What a pass means

- **Bound the model.** Offer every relevant event in a deterministic order and keep the reachable state space finite.
  A refused event (`Disabled`) must leave state and outputs unchanged. If no event is enabled, kla reports a deadlock
  unless [`quiet()`](https://docs.rs/kla/latest/kla/trait.Explore.html#method.quiet) accepts the state.
- **Choose how to compare states.** By default kla uses 128-bit fingerprints. Collisions can hide states, especially
  if a custom `Hash` omits fields. Use `.exact()` to keep each state and compare by `Eq`.
- **Distinguish a limit from a pass.** If `.max_states(n)` or `.max_depth(d)` cuts a search short,
  `Exceeded` includes a trace past the bound. It gives no verdict.

## Performance

On the four-group send-credit benchmark, kla checked **10,969,374 states** in **2.08 seconds** with eight threads.
Keeping full states for exact matching took **3.09 seconds**. Both are medians of three safety runs on Windows 11
with an Intel Core Ultra 7 260K. The TLC and Stateright comparisons below used a separate Linux host.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://github.com/kixel-ai/kla/raw/HEAD/assets/charts/scaling-dark.svg">
  <img src="https://github.com/kixel-ai/kla/raw/HEAD/assets/charts/scaling-light.svg" alt="Eight threads checked 5.26 million states per second with fingerprints and 3.55 million with exact matching." width="100%">
</picture>

Use `.parallel()` for multi-core search or [`.canonical(key)`](https://docs.rs/kla/latest/kla/struct.Checker.html#method.canonical)
to merge interchangeable states. Both work with `check` and `find`. Liveness runs on one thread without symmetry reduction.

[Scaling and memory measurements](bench/state-matching/README.md#parallel-safety-search) ·
[Comparisons with TLC and Stateright](bench/compare/README.md) ·
[Raw timings](bench/state-matching/parallel.csv)

## License

Licensed under either [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
