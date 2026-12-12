<div align="center">

# kla

### Model check your Rust. Not a separate TLA+ spec.

**Exhaustive safety + TLA+ liveness (`WF` / `SF`) for pure Rust state machines.**  
**100×–220× faster than TLC · ~40 B/state · 2 dependencies · zero macros**

[![crates.io](https://img.shields.io/crates/v/kla.svg)](https://crates.io/crates/kla)
[![docs.rs](https://docs.rs/kla/badge.svg)](https://docs.rs/kla)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)

```sh
cargo add --dev kla
```

</div>

---

TLA+ specs drift the day you merge your next PR. Random fuzzers miss rare interleavings. **`kla` exhaustively checks every reachable state of the actual Rust code production runs**, returning the shortest counterexample trace for safety bugs and minimal lasso cycles for liveness bugs.

- **Zero spec drift:** check any `Clone + Eq + Hash` Rust struct with `Vec`, `BTreeMap`, or production types as-is.
- **Full TLA+ liveness & fairness:** `<>P`, `<>[]P`, `[](P => <>Q)`, and `<>[][A]_vars` under weak (`WF`) and strong (`SF`) fairness.
- **Built for 10M+ states:** 128-bit fingerprints (`~10⁻²³` collision risk at 100M states), parentless BFS (~40 B/state), multi-core sharded search, and symmetry reduction.
- **Tiny footprint:** two dependencies (`hashbrown`, `siphasher`), no proc-macros, no JVM, no config files.

---

## Benchmarks

Every chart below compares tools on **identical state graphs with verified state-for-state parity** (reproducible scripts and raw CSVs in [bench/compare](bench/compare/README.md) and [bench/state-matching](bench/state-matching/README.md)).

### 100×–220× faster and ~200× less RAM than TLC

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://github.com/kixel-ai/kla/raw/HEAD/assets/charts/vs-tlc-dark.svg">
    <img src="https://github.com/kixel-ai/kla/raw/HEAD/assets/charts/vs-tlc-light.svg" alt="kla vs TLC 1.7.4 throughput and peak memory" width="100%">
  </picture>
</p>

On `SendCreditLive` (41,622 states), `kla` finishes safety in **20 ms** (vs. TLC's 3.23 s, **161× faster**) and weak-fairness liveness in **30 ms / 7.9 MB** (vs. TLC's 8.62 s / 3.3 GB, **287× faster and 421× less RAM**).

### Half the memory of Stateright, with 128-bit fingerprints and real liveness

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://github.com/kixel-ai/kla/raw/HEAD/assets/charts/vs-stateright-dark.svg">
    <img src="https://github.com/kixel-ai/kla/raw/HEAD/assets/charts/vs-stateright-light.svg" alt="kla vs Stateright 0.31.0 throughput and peak memory per state" width="100%">
  </picture>
</p>

### 5.26M states/sec across cores at 43.5 bytes/state

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://github.com/kixel-ai/kla/raw/HEAD/assets/charts/scaling-dark.svg">
    <img src="https://github.com/kixel-ai/kla/raw/HEAD/assets/charts/scaling-light.svg" alt="kla multi-core scaling on 10.97M states" width="100%">
  </picture>
</p>

With `.canonical(|s| key)` symmetry reduction, interchangeable peers collapse before expansion (e.g., **295** visited states vs. **1,333** on a 3-subscriber relay).

---

## See it in 30 lines

Implement `Machine` on your state and `Explore` to list environment events. `kla` finds the shortest trace to any broken invariant, transition rule, or deadlock:

```rust
use kla::{Disabled, Explore, Machine};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Counter { n: u8, cap: u8 }

#[derive(Clone, Debug)]
enum Event { Inc, Reset }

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
	// Passes exhaustively across all 4 reachable states.
	let stats = kla::checker(Counter { n: 0, cap: 3 }).check().unwrap();
	assert_eq!(stats.distinct, 4);

	// Fails with the exact 4-step shortest counterexample.
	let kla::Error::Violation(v) = kla::checker(Counter { n: 0, cap: 5 }).check().unwrap_err() else { panic!() };
	assert_eq!(v.rule, "AtMostThree");
	assert_eq!(v.trace.events.len(), 4);
}
```

### Scale up or verify liveness

```rust
// Parallel safety search + symmetry reduction + memory/depth guardrails
let stats = kla::checker(init)
	.canonical(|s| s.normalized_peers())
	.parallel()
	.max_states(5_000_000)
	.check()?;

// Witness search: prove the model actually reaches recovery / completion
let witness = kla::checker(init).find(|s, quiet| quiet && s.done)?;

// TLA+ temporal liveness under weak (WF) and strong (SF) fairness
let stats = kla::checker(init).live(&[
	Property::eventually("Delivered", |s| s.acked),
	Property::leads_to("Progress", |s| s.waiting, |s| s.advanced),
])?;
```

Invalid combinations (like `.parallel().live(...)` or `.canonical(...).live(...)`) are rejected at **compile time**. Need zero collision risk? Add `.exact()` to match by `Eq`. Full API and worked examples live on [docs.rs/kla](https://docs.rs/kla).

---

## How kla stacks up

| | `kla` | TLC (TLA+) | Stateright |
| --- | :---: | :---: | :---: |
| Checks production Rust directly | ✅ | ❌ | ✅ |
| 128-bit fingerprints (or exact `Eq`) | ✅ | 64-bit | 64-bit |
| Shortest traces with O(1)-state replay | ✅ | ✅ | ✅ |
| Deadlock detection by default | ✅ | ✅ | Manual |
| Cycle-aware liveness + lasso traces | ✅ | ✅ | ❌ |
| Weak & strong fairness (`WF` / `SF`) | ✅ | ✅ | ❌ |
| Multi-core BFS & symmetry reduction | ✅ | ✅ | ✅ |
| Zero macros, 2 dependencies | ✅ | JVM | 15+ crates |

---

## Used in production

`kla` powers protocol verification in [MoQ](https://github.com/moq-dev/moq), checking credit accounting, stream scheduling, and bounded group histories directly on the Rust state machines that run in production.

## License

Licensed under either [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
