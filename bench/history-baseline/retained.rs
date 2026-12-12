// Appended by klaw's history baseline (bench/history-baseline/run.py), with `MODEL` naming the model.

use std::hash::Hasher;
use std::sync::atomic::{AtomicU64, Ordering};

/// Every `step` call on either variant, accepted or refused.
pub static ATTEMPTS: AtomicU64 = AtomicU64::new(0);
/// Every `step` call either variant accepted.
pub static ACCEPTED: AtomicU64 = AtomicU64::new(0);
/// Every replay of a history through the real producers.
pub static REPLAYS: AtomicU64 = AtomicU64::new(0);

impl MODEL {
	/// The accepted calls.
	pub fn history(&self) -> &[Op] {
		&self.ops
	}

	/// Take `op` as `step` does, counting the attempt and whether it was accepted.
	fn attempt(&mut self, op: Op) -> Result<Observation, Disabled> {
		ATTEMPTS.fetch_add(1, Ordering::Relaxed);
		let observation = self.observe(op)?;
		ACCEPTED.fetch_add(1, Ordering::Relaxed);
		Ok(observation)
	}
}

/// [`MODEL`] keeping the verdict of the one replay that accepted its last call, so `invariant`
/// replays nothing. The accepted calls alone are its identity: the verdict follows from them.
#[derive(Clone, Debug)]
pub struct Retained {
	model: MODEL,
	verdict: Result<(), &'static str>,
}

impl Retained {
	/// The model's root, its verdict checked by one replay of the empty history.
	pub fn new(model: MODEL) -> Self {
		let verdict = model.invariant();
		Self { model, verdict }
	}

	/// The accepted calls.
	pub fn history(&self) -> &[Op] {
		&self.model.ops
	}
}

impl PartialEq for Retained {
	fn eq(&self, other: &Self) -> bool {
		self.model == other.model
	}
}

impl Eq for Retained {}

impl std::hash::Hash for Retained {
	fn hash<H: Hasher>(&self, state: &mut H) {
		self.model.hash(state);
	}
}

impl Machine for Retained {
	type Event = Op;
	type Output = ();

	fn step(&mut self, op: Op, _: &mut Vec<()>) -> Result<(), Disabled> {
		let observation = self.model.attempt(op)?;
		self.verdict = self.model.rules(&observation);
		Ok(())
	}

	fn invariant(&self) -> Result<(), &'static str> {
		self.verdict
	}
}

impl Explore for Retained {
	fn quiet(&self) -> Result<(), &'static str> {
		self.model.quiet()
	}

	fn events(&self, out: &mut Vec<Op>) {
		self.model.events(out);
	}
}

/// Whether the producers accept every call of `ops`, replaying them once as `step` does.
pub fn accepts(ops: &[Op]) -> bool {
	replay(ops).is_some()
}
