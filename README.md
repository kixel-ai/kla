# kla

**Exhaustive, breadth-first model checking for pure Rust state machines.**

[![crates.io](https://img.shields.io/crates/v/kla.svg)](https://crates.io/crates/kla)
[![docs.rs](https://docs.rs/kla/badge.svg)](https://docs.rs/kla)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)

Check the Rust code production actually runs, not a separate TLA+ specification that drifts behind it.

`kla` exhaustively explores every reachable state of a `Clone + Eq + Hash` Rust state machine: checking invariants, transition rules, outputs, deadlocks, witnesses, and TLA+-style temporal liveness under weak and strong fairness (`WF` / `SF`), with **two dependencies** (`hashbrown`, `siphasher`), **zero macros or config files**, and **~40 bytes per state** at 10M+ states.

```sh
cargo add --dev kla
```

---

## Why kla?

| | `kla` | TLC (TLA+) | Stateright |
| --- | --- | --- | --- |
| **Checks production Rust directly** | Yes (`Clone + Eq + Hash`) | No (separate `.tla` spec) | Yes |
| **State identity** | 128-bit SipHash default, or `.exact()` (`Eq`) | 64-bit fingerprint | 64-bit digest |
| **Shortest counterexample traces** | Yes (O(1) state memory via replay) | Yes | Yes |
| **Deadlock detection by default** | Yes (opt-out via `quiet()`) | Yes | Manual property |
| **Cycle-aware liveness (`<>P`, `<>[]P`, `[](P => <>Q)`, `<>[][A]_v`)** | Yes (Tarjan SCC + lasso counterexample) | Yes | No (terminal paths only) |
| **Weak & strong fairness (`WF` / `SF`)** | Yes | Yes | No |
| **Multi-threaded safety BFS** | Yes (`.parallel()` / `.threads(n)`) | Yes | Yes |
| **Symmetry reduction** | Yes (`.canonical(\|s\| key)`) | Yes | Yes |
| **Runtime dependencies** | 2 (`hashbrown`, `siphasher`) | JVM + TLA+ toolbox | 15+ crates |

---

## Benchmarks

Head-to-head on identical state graphs with verified exact distinct-state parity across `kla 0.4.0`, `stateright 0.31.0`, and `TLC 1.7.4` (medians of 3 fresh processes on Linux x86-64, Intel Core Ultra 7 270K Plus, Rust 1.98.1; see [bench/compare](bench/compare/README.md) for raw CSV and repro):

### vs TLC 1.7.4 (`SendCreditStreams`, 296,373 distinct states)

| Check | `kla` (1 thread) | `kla` (8 threads) | `TLC` (1 worker) | `TLC` (8 workers) | Speedup / RAM |
| --- | ---: | ---: | ---: | ---: | --- |
| **Safety** | **0.159 s** (15.3 MB) | **0.058 s** (16.2 MB) | 16.29 s (3,421 MB) | 5.25 s (3,492 MB) | **91×–102× faster, ~220× less RAM** |
| **Liveness (`WF`)** | **0.285 s** (44.1 MB) | *(single-threaded)* | 63.02 s (5,485 MB) | 16.86 s (5,598 MB) | **221× faster (59× vs 8w), 124× less RAM** |

On `SendCreditLive` (41,622 distinct states): `kla` checks safety in **0.020 s** vs TLC's 3.23 s (**161× faster**), and weak-fairness liveness in **0.030 s** (7.9 MB) vs TLC's 8.62 s (3,330 MB, **287× faster, 421× less RAM**).

### vs Stateright 0.31.0 (exact same Rust models, safety BFS)

| Workload | States | `kla` 1T | `stateright` 1T | `kla` 8T | `stateright` 8T | Peak RSS (`kla` vs `stateright`, 1T) |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| `SendCreditStreams` | 296,373 | **0.159 s** | 0.266 s | **0.058 s** | 0.060 s | **15.3 MB** vs 29.2 MB (**1.9× less**) |
| `Alternating bit` (heap `Vec`s) | 810,000 | **1.158 s** | 2.741 s | **0.371 s** | 0.475 s | **29.4 MB** vs 64.8 MB (**2.2× less**) |
| `SendCreditStreams` (4 groups) | 10,969,374 | **9.629 s** | 15.822 s | 3.129 s | **2.435 s** | **408.3 MB** (39 B/state) vs 923.7 MB (**2.3× less**) |

- **Single-threaded:** `kla` is **1.6× to 2.4× faster** than Stateright on every workload, and avoids cloning heap-backed states when events are refused.
- **Memory:** `kla` uses **~2× less RAM** than Stateright even with 128-bit fingerprints (vs Stateright's 64-bit hashes), because safety BFS drops parent pointers and replays traces only on failure.
- **Multi-threaded:** `kla` wins on heap-backed `Alternating bit` (0.37 s vs 0.48 s), ties on `SendCreditStreams`, and trails Stateright on 8-thread 10.97M inline states (3.13 s vs 2.44 s) due to `kla`'s deterministic level-synchronous barriers and 128-bit hashing.
- **Liveness:** Stateright cannot check cyclic liveness or fairness; `kla` checks `Alternating bit` strong-fairness liveness (21 Tarjan SCC passes) in **1.58 s** (171 MB) and 10.97M-state `SendCreditStreams` weak-fairness liveness in **13.6 s** (1.48 GB).

### Scaling & Symmetry

- **Multi-core scaling** ([bench/state-matching](bench/state-matching/README.md#parallel-safety-search)): on 10.97M-state `SendCreditStreams`, 8 threads reach **5.26M states/s** (**2.08 s**, **5.6×** speedup over 1 thread, **43.5 B/state** peak RSS).
- **Symmetry reduction**: on a relay deduplicating 3 interchangeable subscribers, `.canonical(...)` visits **295** states instead of **1,333**.

---

## Quickstart

Implement [`Machine`](https://docs.rs/kla/latest/kla/trait.Machine.html) on your state type and [`Explore`](https://docs.rs/kla/latest/kla/trait.Explore.html) to close it with the events its environment may offer:

```rust
use kla::{Disabled, Explore, Machine};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Counter {
	n: u8,
	cap: u8,
}

#[derive(Clone, Debug)]
enum Event {
	Inc,
	Reset,
}

impl Machine for Counter {
	type Event = Event;
	type Output = ();

	fn step(&mut self, event: Event, _: &mut Vec<()>) -> Result<(), Disabled> {
		match event {
			Event::Inc if self.n == self.cap => return Err(Disabled),
			Event::Inc => self.n += 1,
			Event::Reset => self.n = 0,
		}
		Ok(())
	}

	fn invariant(&self) -> Result<(), &'static str> {
		if self.n > 3 { Err("AtMostThree") } else { Ok(()) }
	}
}

impl Explore for Counter {
	fn events(&self, out: &mut Vec<Event>) {
		out.extend([Event::Inc, Event::Reset]);
	}
}

fn main() {
	// Exhaustively check every reachable state.
	let stats = kla::checker(Counter { n: 0, cap: 3 }).check().unwrap();
	assert_eq!(stats.distinct, 4);

	// A broken invariant returns the shortest trace to it.
	let err = kla::checker(Counter { n: 0, cap: 5 }).check().unwrap_err();
	let kla::Error::Violation(v) = err else { panic!() };
	assert_eq!(v.rule, "AtMostThree");
	assert_eq!(v.trace.events.len(), 4);
}
```

---

## Features

### Safety, Transitions, Deadlocks, and Witnesses

`check()` verifies three rules at every reachable state and returns the shortest trace to the first failure:

- **`Machine::invariant(&self)`**: must hold in every reachable state.
- **`Explore::transition(&self, event, next, outputs)`**: checks each enabled step's triggering event, resulting state, and emitted outputs.
- **`Explore::quiet(&self)`**: runs whenever no event is enabled. Defaults to `Err("Deadlock")` (like TLC); override it to allow valid terminal states.

Use `find(|state, is_quiet| ...)` to search for a **witness** trace proving your model actually reaches interesting states (preemption, backpressure, recovery) rather than passing vacuously:

```rust
let witness = kla::checker(init)
	.find(|state, is_quiet| is_quiet && state.done)
	.unwrap();
assert!(witness.is_some(), "model never reaches completion");
```

### Liveness & Fairness (`WF` / `SF`)

Implement [`Fair`](https://docs.rs/kla/latest/kla/trait.Fair.html) to classify events as weakly fair (`WF`: continuously enabled implies infinitely often taken) or strongly fair (`SF`: infinitely often enabled implies infinitely often taken), then call `.live(&properties)`:

| Constructor | TLA+ equivalent | Meaning |
| --- | --- | --- |
| `Property::eventually(name, p)` | `<>P` | Every fair behavior reaches a state where `P` holds. |
| `Property::settles(name, p)` | `<>[]P` | Every fair behavior reaches a point where `P` holds forever after. |
| `Property::leads_to(name, p, q)` | `[](P => <>Q)` | Whenever `P` holds, `Q` eventually holds (with `P = true`: `[]<>Q`, no livelock). |
| `Property::steps_settle(name, a)` | `<>[][A]_vars` | Every non-stuttering step eventually satisfies `A(prev, next)`. |

```rust
use kla::{Disabled, Explore, Fair, Machine, Property};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Link {
	sent: bool,
	acked: bool,
	strong_ack: bool,
}

#[derive(Clone, Debug)]
enum Event { Send, Drop, Ack }

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Class { Send, WeakAck, StrongAck }

impl Machine for Link {
	type Event = Event;
	type Output = ();

	fn step(&mut self, event: Event, _: &mut Vec<()>) -> Result<(), Disabled> {
		match event {
			Event::Send if !self.sent && !self.acked => self.sent = true,
			Event::Drop if self.sent && !self.acked => self.sent = false,
			Event::Ack if self.sent && !self.acked => self.acked = true,
			_ => return Err(Disabled),
		}
		Ok(())
	}
}

impl Explore for Link {
	fn events(&self, out: &mut Vec<Event>) {
		out.extend([Event::Send, Event::Drop, Event::Ack]);
	}

	fn quiet(&self) -> Result<(), &'static str> {
		if self.acked { Ok(()) } else { Err("Deadlock") }
	}
}

impl Fair for Link {
	type Class = Class;

	fn fairness(&self, event: &Event) -> Option<Class> {
		match event {
			Event::Send => Some(Class::Send),
			Event::Drop => None,
			Event::Ack if self.strong_ack => Some(Class::StrongAck),
			Event::Ack => Some(Class::WeakAck),
		}
	}

	fn strong(class: &Class) -> bool {
		matches!(class, Class::StrongAck)
	}
}

// Weak fairness allows Drop to starve Ack forever -> returns a lasso counterexample!
let delivered = Property::eventually("Delivered", |s: &Link| s.acked);
assert!(kla::checker(Link { sent: false, acked: false, strong_ack: false }).live(&[delivered]).is_err());

// Strong fairness rules out starving Ack -> passes!
let delivered = Property::eventually("Delivered", |s: &Link| s.acked);
assert!(kla::checker(Link { sent: false, acked: false, strong_ack: true }).live(&[delivered]).is_ok());
```

A liveness failure returns a **lasso**: a shortest stem from the initial state into a fair cycle that repeats forever while fulfilling every fairness obligation it owes.

### Parallel BFS, Symmetry, Bounds, and Exact Matching

All search modifiers compose on the `Checker` builder, with invalid combinations rejected at **compile time** via typestate (for example, `.parallel().live(...)` and `.canonical(...).live(...)` do not compile):

```rust
use std::num::NonZeroUsize;

let stats = kla::checker(init)
	.canonical(|s| s.normalized_peers()) // symmetry reduction (safety & find only)
	.parallel()                          // or .threads(NonZeroUsize::new(8).unwrap())
	.max_states(5_000_000)               // stop cleanly with a trace before OOM
	.max_depth(64)
	.check()?;
```

- **128-bit fingerprints (default) vs `.exact()`:** `kla` deduplicates states with fixed-key 128-bit SipHash-1-3 (`~10⁻²³` collision probability at 100M states, vs ~1 in 3,700 for TLC's 64-bit hashes). Ensure `Hash` hashes every field `Eq` compares, or opt into `.exact()` to store clones and compare by `Eq` directly.
- **O(1)-state streaming traces:** a `Trace` stores only the initial state and event sequence. `trace.replay()` steps through one state at a time lending `&state` and `&outputs` (or call `trace.replay().steps()` to collect cloned steps).

---

## How it works

1. **Parentless safety BFS:** `check()` stores only visited fingerprints and the current frontier (no parent pointers or cloned events). On violation, it frees the search state and re-explores with compact 8-byte `(parent, event_idx)` entries to reconstruct a shortest trace.
2. **Sharded concurrent visited set:** `.parallel()` / `.threads(n)` expands one BFS level at a time across 1,024 independently locked shards, producing the same deterministic verdict, trace length, and counts as single-threaded search.
3. **Zero-clone event refusals:** `kla` reuses one scratch copy across refused events (asserting in release builds that `Err(Disabled)` did not mutate state) and restores modified copies via `clone_from`.
4. **Tarjan SCC liveness with fairness pruning:** `live()` records the state graph, decomposes candidate subgraphs with Tarjan's SCC algorithm, and iteratively prunes states/components that starve any `WF` or `SF` class until a fixed point (matching TLC's semantics, verified by brute-force differential tests over random graphs).

---

## Development

```sh
nix develop   # or direnv allow
just ci       # lint, actionlint, cargo-deny, clippy, nextest + doctests, quest check
just bench    # run bench/state-matching/run.py
```

## License

Licensed under either [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
