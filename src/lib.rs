//! An exhaustive, breadth-first model checker for pure state machines.
//!
//! A [`Machine`] is a value advanced one event at a time by [`Machine::step`], which
//! appends what it asks of its environment to an output list and never blocks, sleeps,
//! or reads a clock. Close it with an abstract environment that lists every event it
//! may offer ([`Explore`]). A [`checker`] from an initial state then searches every state
//! reachable from it. [`Checker::check`] checks the machine's
//! [invariant](Machine::invariant), its [step rule](Explore::transition), and its
//! [quiet-state rule](Explore::quiet) on each, and returns the shortest trace to the first
//! rule broken. As in TLC, a state where no event is enabled is a deadlock unless the machine
//! says what such a state may look like. [`Checker::find`] returns the shortest trace to a state a goal holds in
//! instead, a witness that the search reaches the behavior a rule is about.
//! [`Checker::live`] checks the rules too, then temporal
//! [properties](Property) of whole behaviors, such as "every behavior eventually settles", under
//! the weak and strong fairness a [`Fair`] machine promises its events, and returns a lasso,
//! a stem and a cycle repeated forever, for the first one broken.
//!
//! The checker needs only `Clone + Eq + Hash` state, so the machine production runs, with
//! `Vec`, `BTreeMap`, and `u64` fields, checks as it is. The environment bounds the
//! search: offer events that keep the reachable states finite, such as a cap on
//! arrivals, or the search never ends. [`max_states`](Checker::max_states) and
//! [`max_depth`](Checker::max_depth) stop a search that outgrows what it was meant to cover
//! with a trace into the excess, rather than letting it exhaust memory.
//!
//! Like TLC, it keeps a fingerprint of every visited state rather than the state itself,
//! here 128 bits, so a state costs a fingerprint and the event that reached it once
//! expanded, and it expands states level by level, so the first trace it finds to a broken
//! rule is a shortest one. A trace is replayed from the initial state, as TLC re-explores.
//! "Every reachable state" holds up to fingerprint collisions, because the checker expands
//! only the first state with a given fingerprint. For `n` states the chance of any collision
//! is about `n² / 2¹²⁹`, about 10⁻²³ at 100 M states, where TLC's 64 bits give about 1 in
//! 3,700. Fingerprints use fixed-key SipHash, so a run is reproducible.
//!
//! **`Hash` must feed the fingerprint every field that steps or rules read**, as the
//! estimate assumes.
//! States that differ only in a field it skips feed it the same input and share a
//! fingerprint however wide, so all but the first go unchecked. A machine whose `Hash` skips
//! such a field, or a run that wants no collision risk at all, asks for
//! [`exact`](Checker::exact) matching: the checker then keeps a clone of every visited state
//! and tells states apart by `Eq`, which on moq's largest model took 1.4 to 2.4 times the
//! memory and 1.4 to 1.9 times as long.
//!
//! ```
//! use kla::{Disabled, Explore, Machine};
//!
//! /// A counter that a reset sends back to zero.
//! #[derive(Clone, Debug, PartialEq, Eq, Hash)]
//! struct Counter {
//!     n: u8,
//!     cap: u8,
//! }
//!
//! #[derive(Clone, Debug)]
//! enum Event {
//!     Inc,
//!     Reset,
//! }
//!
//! impl Machine for Counter {
//!     type Event = Event;
//!     type Output = ();
//!
//!     fn step(&mut self, event: Event, _: &mut Vec<()>) -> Result<(), Disabled> {
//!         match event {
//!             Event::Inc if self.n == self.cap => return Err(Disabled),
//!             Event::Inc => self.n += 1,
//!             Event::Reset => self.n = 0,
//!         }
//!         Ok(())
//!     }
//!
//!     fn invariant(&self) -> Result<(), &'static str> {
//!         if self.n > 3 { Err("AtMostThree") } else { Ok(()) }
//!     }
//! }
//!
//! impl Explore for Counter {
//!     fn events(&self, out: &mut Vec<Event>) {
//!         out.extend([Event::Inc, Event::Reset]);
//!     }
//! }
//!
//! let stats = kla::checker(Counter { n: 0, cap: 3 }).check().unwrap();
//! assert_eq!(stats.distinct, 4);
//!
//! let Err(kla::Error::Violation(violation)) = kla::checker(Counter { n: 0, cap: 5 }).check() else {
//!     panic!("expected a broken invariant");
//! };
//! assert_eq!(violation.rule, "AtMostThree");
//! assert_eq!(violation.trace.steps.len(), 4);
//! ```

#![doc(test(attr(deny(warnings))))]

mod liveness;
mod matching;

pub use liveness::{Fair, Property};

use std::collections::VecDeque;
use std::fmt;
use std::hash::Hash;

use matching::{Exact, Matching, States, Wide};

/// A pure state machine: a value advanced one event at a time.
///
/// Its `Hash` must feed the hasher every field that `Eq` compares, so that unequal states
/// hash unequal input; the checker takes states with equal fingerprints to be equal unless
/// run [`exact`](Checker::exact).
pub trait Machine: Clone + Eq + Hash {
	/// What the environment tells the machine.
	type Event: Clone + fmt::Debug;
	/// What the machine asks of the environment.
	type Output: fmt::Debug;

	/// Apply `event`, appending the machine's requests to `out`, or refuse it, leaving the
	/// machine and `out` as they were, where it cannot happen. The checker offers the next
	/// event to the same refused copy rather than cloning the state again, and panics if a
	/// refusal changed it.
	fn step(&mut self, event: Self::Event, out: &mut Vec<Self::Output>) -> Result<(), Disabled>;

	/// Check the rules every reachable state keeps, naming the first one broken.
	fn invariant(&self) -> Result<(), &'static str> {
		Ok(())
	}
}

/// An event that cannot happen in the state it was offered to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Disabled;

/// A machine composed with its environment, closed so the checker can enumerate its steps.
pub trait Explore: Machine {
	/// Push every event that may be enabled here; [`Machine::step`] refuses the rest. A refusal
	/// costs a step attempt and no clone in a release build, so offering a superset is cheap
	/// where refusing is.
	fn events(&self, out: &mut Vec<Self::Event>);

	/// Check a rule about an enabled `event`, the state it reaches, and the outputs it emits.
	fn transition(&self, _event: &Self::Event, _next: &Self, _out: &[Self::Output]) -> Result<(), &'static str> {
		Ok(())
	}

	/// Check a rule about a state where no event is enabled, such as what it may leave undone.
	/// By default every such state is a `"Deadlock"`, as in TLC; a machine meant to stop
	/// overrides this to accept the states it may stop in.
	fn quiet(&self) -> Result<(), &'static str> {
		Err("Deadlock")
	}
}

/// What a complete search covered.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stats {
	/// States visited, each once.
	pub distinct: usize,
	/// Steps taken, counting each step into an already visited state.
	pub generated: usize,
	/// The longest of the shortest paths to a state, in steps.
	pub depth: usize,
	/// The most states waiting to be expanded at once.
	pub queue: usize,
}

/// A path from the initial state.
#[non_exhaustive]
pub struct Trace<M: Machine> {
	/// Where the path starts.
	pub init: M,
	/// The steps in the order they occurred.
	pub steps: Vec<Step<M>>,
}

/// One event, the state it reached, and the outputs it emitted.
#[non_exhaustive]
pub struct Step<M: Machine> {
	/// The event applied to the machine.
	pub event: M::Event,
	/// The machine's state after the event.
	pub state: M,
	/// The outputs emitted by this event, in order.
	pub outputs: Vec<M::Output>,
}

impl<M: Machine + fmt::Debug> Step<M> {
	fn write(&self, f: &mut fmt::Formatter<'_>, index: usize) -> fmt::Result {
		writeln!(f, "{index}: {:?}\n   {:?}", self.event, self.state)?;
		if !self.outputs.is_empty() {
			writeln!(f, "   outputs: {:?}", self.outputs)?;
		}
		Ok(())
	}
}

impl<M: Machine + fmt::Debug> fmt::Display for Trace<M> {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		writeln!(f, "0: {:?}", self.init)?;
		for (i, step) in self.steps.iter().enumerate() {
			step.write(f, i + 1)?;
		}
		Ok(())
	}
}

/// A broken rule or property, and a shortest path that breaks it.
#[non_exhaustive]
pub struct Violation<M: Machine> {
	/// The rule's or [property's](Property) name.
	pub rule: &'static str,
	/// The path; for a step rule its last step is the one that breaks it, and for a property
	/// the stem of a lasso, ending where its cycle starts.
	pub trace: Trace<M>,
	/// For a property, the steps from the trace's last state back to it, which the behavior
	/// repeats forever; empty where it stops stepping (stutters) there. `None` for a rule.
	pub cycle: Option<Vec<Step<M>>>,
}

impl<M: Machine + fmt::Debug> fmt::Debug for Violation<M> {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		let Some(cycle) = &self.cycle else {
			return write!(
				f,
				"{} broken after {} steps:\n{}",
				self.rule,
				self.trace.steps.len(),
				self.trace
			);
		};
		write!(f, "{} broken by a lasso of {} steps", self.rule, self.trace.steps.len())?;
		if cycle.is_empty() {
			writeln!(f, " that then stutters forever:\n{}", self.trace)
		} else {
			writeln!(f, " that then repeats {} steps forever:\n{}", cycle.len(), self.trace)?;
			let start = self.trace.steps.len();
			for (i, step) in cycle.iter().enumerate() {
				step.write(f, start + i + 1)?;
			}
			Ok(())
		}
	}
}

/// Why [`check`](Checker::check) or [`live`](Checker::live) gave no pass.
#[non_exhaustive]
pub enum Error<M: Machine> {
	/// A rule or property is broken.
	Violation(Violation<M>),
	/// The search outgrew a bound before reaching a verdict.
	Exceeded(Exceeded<M>),
}

impl<M: Machine + fmt::Debug> fmt::Debug for Error<M> {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::Violation(violation) => violation.fmt(f),
			Self::Exceeded(exceeded) => exceeded.fmt(f),
		}
	}
}

/// A search bound, as set on the [`Checker`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bound {
	/// [`max_states`](Checker::max_states): this many distinct states.
	States(usize),
	/// [`max_depth`](Checker::max_depth): this many steps from the initial state.
	Depth(usize),
}

/// A search that reached past a bound, without a verdict: it admitted no state past it, but
/// checked every state it admitted.
#[non_exhaustive]
pub struct Exceeded<M: Machine> {
	/// The bound passed.
	pub bound: Bound,
	/// What the search covered, the states past the bound excluded.
	pub stats: Stats,
	/// A shortest path to the first state past the bound, which shows what keeps the search
	/// growing.
	pub trace: Trace<M>,
}

impl<M: Machine + fmt::Debug> fmt::Debug for Exceeded<M> {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(
			f,
			"{:?} exceeded after {} distinct states, reaching:\n{}",
			self.bound, self.stats.distinct, self.trace
		)
	}
}

/// A search from `init`, matching visited states by a 128-bit fingerprint until told
/// [`exact`](Checker::exact), and unbounded until told [`max_states`](Checker::max_states) or
/// [`max_depth`](Checker::max_depth).
pub fn checker<M: Machine>(init: M) -> Checker<M> {
	Checker {
		init,
		exact: false,
		bounds: Bounds::default(),
	}
}

/// A search from an initial state, configured and then run by
/// [`check`](Checker::check), [`find`](Checker::find), or [`live`](Checker::live).
#[must_use = "a checker searches only when run"]
pub struct Checker<M> {
	pub(crate) init: M,
	pub(crate) exact: bool,
	pub(crate) bounds: Bounds,
}

/// The bounds a search stops at.
#[derive(Clone, Copy, Default)]
pub(crate) struct Bounds {
	states: Option<usize>,
	depth: Option<usize>,
}

impl<M: Machine> Checker<M> {
	/// Tell visited states apart by `Eq`, keeping a clone of each, rather than by a 128-bit
	/// fingerprint of their `Hash`. Required where unequal states can feed `Hash` the same
	/// input, which a fingerprint of any width cannot tell apart.
	pub fn exact(self) -> Self {
		Self { exact: true, ..self }
	}

	/// Admit at most `n` distinct states, ending with [`Error::Exceeded`] once a step reaches
	/// past them and every admitted state is checked.
	pub fn max_states(mut self, n: usize) -> Self {
		self.bounds.states = Some(n);
		self
	}

	/// Admit no state more than `d` steps from the initial one, ending with [`Error::Exceeded`]
	/// once a step reaches past them and every admitted state is checked.
	pub fn max_depth(mut self, d: usize) -> Self {
		self.bounds.depth = Some(d);
		self
	}
}

impl<M: Explore> Checker<M> {
	/// Visit every reachable state, checking every rule, and stop at the first broken one.
	///
	/// # Panics
	///
	/// If [`step`](Machine::step) changes a machine it refuses an event in.
	pub fn check(self) -> Result<Stats, Error<M>> {
		match self.search(true, |_, _| false) {
			Search::Done(stats, _) => Ok(stats),
			Search::Broken(violation) => Err(Error::Violation(violation)),
			Search::Exceeded(exceeded) => Err(Error::Exceeded(exceeded)),
			Search::Found(_) => unreachable!("nothing to find"),
		}
	}

	/// A shortest path to a state `goal` holds in, told whether no event is enabled there;
	/// `None` once every reachable state is visited without one, or [`Exceeded`] once a set
	/// bound stops the search first. A witness: TLC's expected-to-fail invariant. Rules broken
	/// on the way are ignored.
	///
	/// # Panics
	///
	/// If [`step`](Machine::step) changes a machine it refuses an event in.
	pub fn find(self, goal: impl Fn(&M, bool) -> bool) -> Result<Option<Trace<M>>, Exceeded<M>> {
		match self.search(false, goal) {
			Search::Found(trace) => Ok(Some(trace)),
			Search::Exceeded(exceeded) => Err(exceeded),
			Search::Done(..) | Search::Broken(_) => Ok(None),
		}
	}

	fn search(self, rules: bool, goal: impl Fn(&M, bool) -> bool) -> Search<M> {
		if self.exact {
			search(self.init, self.bounds, rules, goal, &mut Visited::<M, Exact>::default())
		} else {
			search(self.init, self.bounds, rules, goal, &mut Visited::<M, Wide>::default())
		}
	}
}

enum Search<M: Machine> {
	/// Every reachable state visited, with each one's way in, indexed in visiting order.
	Done(Stats, Vec<Node<M::Event>>),
	Broken(Violation<M>),
	Exceeded(Exceeded<M>),
	Found(Trace<M>),
}

/// Each visited state's way in: its parent's index and the event from there.
struct Node<E> {
	parent: u32,
	event: Option<E>,
}

/// What a search keeps of the states it visits beyond each one's way in, telling them apart
/// by `K`.
trait Record<M: Machine, K: Matching<M>> {
	/// Mark `state`, whose probe is `probe`, visited as state `index`, returning whether it is
	/// new.
	fn visit(&mut self, state: &M, probe: K::Probe, index: u32) -> bool;

	/// Whether `state`, whose probe is `probe`, was visited, marking nothing.
	fn seen(&self, state: &M, probe: K::Probe) -> bool;

	/// The next state in index order is about to be expanded.
	fn expand(&mut self, state: &M);

	/// A step of the state being expanded, `state`, by `event` into the visited `next`, whose
	/// probe is `probe`.
	fn step(&mut self, state: &M, event: &M::Event, next: &M, probe: K::Probe);
}

/// The visited set of a safety search.
struct Visited<M, K: Matching<M>>(States<M, K, ()>);

impl<M, K: Matching<M>> Default for Visited<M, K> {
	fn default() -> Self {
		Self(States::default())
	}
}

impl<M: Machine, K: Matching<M>> Record<M, K> for Visited<M, K> {
	fn visit(&mut self, state: &M, probe: K::Probe, _: u32) -> bool {
		self.0.insert(state, probe, ())
	}

	fn seen(&self, state: &M, probe: K::Probe) -> bool {
		self.0.get(state, probe).is_some()
	}

	fn expand(&mut self, _: &M) {}

	fn step(&mut self, _: &M, _: &M::Event, _: &M, _: K::Probe) {}
}

/// Visit every state reachable from `init` until `goal` holds in one, checking the rules if
/// `rules`.
fn search<M: Explore, K: Matching<M>>(
	init: M,
	bounds: Bounds,
	rules: bool,
	goal: impl Fn(&M, bool) -> bool,
	record: &mut impl Record<M, K>,
) -> Search<M> {
	let mut nodes: Vec<Node<M::Event>> = Vec::new();
	let mut queue: VecDeque<(M, u32)> = VecDeque::new();
	let mut stats = Stats {
		distinct: 1,
		generated: 0,
		depth: 0,
		queue: 1,
	};

	// The initial state is past this bound, so none of its rules or goals are checked.
	if bounds.states == Some(0) {
		return Search::Exceeded(Exceeded {
			bound: Bound::States(0),
			stats: Stats { distinct: 0, ..stats },
			trace: trace(&init, &[], 0, None),
		});
	}
	if rules && let Err(rule) = init.invariant() {
		return broken(&init, &[], 0, None, rule);
	}
	record.visit(&init, K::probe(&init), 0);
	nodes.push(Node { parent: 0, event: None });
	queue.push_back((init.clone(), 0));

	let mut events = Vec::new();
	let mut out = Vec::new();
	// The index of the first node a level deeper than the one being expanded.
	let mut level_end = 1;
	// A rule broken by a step out of this level, reported once the level's quiet states and
	// goals, whose traces are a step shorter, are checked.
	let mut deeper = None;
	// The first bound passed, reported once every admitted state is checked without a verdict.
	// Its stats keep the depth of the level that passed it: a step out of a deeper level
	// breaking a rule is ignored, since a state left out may break one with a shorter trace.
	let mut passed: Option<Exceeded<M>> = None;
	while let Some((state, index)) = queue.pop_front() {
		if index as usize >= level_end {
			if let Some(broken) = deeper {
				return broken;
			}
			stats.depth += 1;
			level_end = nodes.len();
		}
		record.expand(&state);
		events.clear();
		state.events(&mut events);
		let mut quiet = true;
		// A copy of `state` to step, kept across refusals, which leave it unchanged, so a
		// refused event costs no clone; `stale` once a step changed it and it was not kept.
		let mut spare: Option<M> = None;
		let mut stale = false;
		for event in events.drain(..) {
			if stale {
				spare.as_mut().expect("a stale copy").clone_from(&state);
				stale = false;
			}
			let next = spare.get_or_insert_with(|| state.clone());
			out.clear();
			if next.step(event.clone(), &mut out).is_err() {
				assert!(
					*next == state && out.is_empty(),
					"`step` refused {event:?} but changed the machine or its outputs"
				);
				continue;
			}
			quiet = false;
			stats.generated += 1;
			stale = true;
			if deeper.is_some() {
				continue;
			}
			if rules
				&& passed.as_ref().is_none_or(|p| p.stats.depth == stats.depth)
				&& let Err(rule) = state.transition(&event, next, &out)
			{
				deeper = Some(broken(&init, &nodes, index, Some(event), rule));
				continue;
			}
			if passed.is_some() {
				// Admitting nothing more, so whether `next` is new does not matter.
				continue;
			}
			let Ok(child) = u32::try_from(nodes.len()) else {
				panic!("more than 2^32 states");
			};
			let probe = K::probe(next);
			let bound = match bounds {
				Bounds { states: Some(n), .. } if stats.distinct >= n => Some(Bound::States(n)),
				Bounds { depth: Some(d), .. } if stats.depth >= d => Some(Bound::Depth(d)),
				_ => None,
			};
			// At a bound, only look `next` up, so a state past it never grows the table.
			let new = match bound {
				Some(_) => !record.seen(next, probe),
				None => record.visit(next, probe, child),
			};
			if !new {
				record.step(&state, &event, next, probe);
				continue;
			}
			if let Some(bound) = bound {
				passed = Some(Exceeded {
					bound,
					stats,
					trace: trace(&init, &nodes, index, Some(event)),
				});
				continue;
			}
			stale = false;
			let next = spare.take().expect("stepped");
			nodes.push(Node {
				parent: index,
				event: Some(event),
			});
			stats.distinct += 1;
			if rules && let Err(rule) = next.invariant() {
				deeper = Some(broken(&init, &nodes, child, None, rule));
				continue;
			}
			// Recorded once the invariant holds, so a property's step predicate never sees a
			// state that breaks it.
			let event = nodes[child as usize].event.as_ref().expect("just pushed");
			record.step(&state, event, &next, probe);
			queue.push_back((next, child));
		}
		stats.queue = stats.queue.max(queue.len());
		if goal(&state, quiet) {
			return Search::Found(trace(&init, &nodes, index, None));
		}
		if rules
			&& quiet && let Err(rule) = state.quiet()
		{
			return broken(&init, &nodes, index, None, rule);
		}
	}
	if let Some(broken) = deeper {
		return broken;
	}
	match passed {
		Some(exceeded) => Search::Exceeded(Exceeded { stats, ..exceeded }),
		None => Search::Done(stats, nodes),
	}
}

fn broken<M: Explore>(
	init: &M,
	nodes: &[Node<M::Event>],
	index: u32,
	last: Option<M::Event>,
	rule: &'static str,
) -> Search<M> {
	Search::Broken(Violation {
		rule,
		trace: trace(init, nodes, index, last),
		cycle: None,
	})
}

/// Replay the path to node `index` from `init`, then `last` if any.
fn trace<M: Machine>(init: &M, nodes: &[Node<M::Event>], index: u32, last: Option<M::Event>) -> Trace<M> {
	let mut events: Vec<M::Event> = last.into_iter().collect();
	let mut at = index as usize;
	while let Some(node) = nodes.get(at)
		&& let Some(event) = &node.event
	{
		events.push(event.clone());
		at = node.parent as usize;
	}
	events.reverse();

	let mut state = init.clone();
	let steps = events
		.into_iter()
		.map(|event| {
			let mut outputs = Vec::new();
			state
				.step(event.clone(), &mut outputs)
				.expect("a recorded step replays");
			Step {
				event,
				state: state.clone(),
				outputs,
			}
		})
		.collect();
	Trace {
		init: init.clone(),
		steps,
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// A walk along a fixed directed graph, each event the node it moves to, whose rules
	/// break at chosen nodes.
	#[derive(Clone, Debug, PartialEq, Eq, Hash)]
	struct Graph {
		at: u8,
		edges: &'static [(u8, u8)],
		/// Each rule that breaks, and the node it breaks at.
		broken: &'static [(Rule, u8)],
	}

	#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
	enum Rule {
		Invariant,
		/// A step into the node.
		Transition,
		Quiet,
	}

	/// Two paths from 0 to 3, then on to 4.
	const DIAMOND: &[(u8, u8)] = &[(0, 1), (0, 2), (1, 3), (2, 3), (3, 4)];

	impl Graph {
		fn new(edges: &'static [(u8, u8)], broken: &'static [(Rule, u8)]) -> Self {
			Self { at: 0, edges, broken }
		}

		fn breaks(&self, rule: Rule) -> bool {
			self.broken.contains(&(rule, self.at))
		}
	}

	impl Machine for Graph {
		type Event = u8;
		type Output = u8;

		fn step(&mut self, to: u8, out: &mut Vec<u8>) -> Result<(), Disabled> {
			// The checker hands each step an empty list.
			assert!(out.is_empty());
			if !self.edges.contains(&(self.at, to)) {
				return Err(Disabled);
			}
			self.at = to;
			out.push(to);
			Ok(())
		}

		fn invariant(&self) -> Result<(), &'static str> {
			if self.breaks(Rule::Invariant) {
				Err("invariant")
			} else {
				Ok(())
			}
		}
	}

	impl Explore for Graph {
		fn events(&self, out: &mut Vec<u8>) {
			// Every node, so the machine refuses most.
			out.extend(0..8);
		}

		fn transition(&self, _: &u8, next: &Self, _: &[u8]) -> Result<(), &'static str> {
			if next.breaks(Rule::Transition) {
				Err("transition")
			} else {
				Ok(())
			}
		}

		fn quiet(&self) -> Result<(), &'static str> {
			if self.breaks(Rule::Quiet) { Err("quiet") } else { Ok(()) }
		}
	}

	/// A walk from 0 to 1 or 2, then from 2 back to 0 or, if `exit`, on to 3, which breaks the
	/// invariant. 1 and 2 feed `Hash` the same input, so only exact matching tells them apart.
	#[derive(Clone, Debug, PartialEq, Eq)]
	pub(crate) struct Colliding {
		pub(crate) at: u8,
		pub(crate) exit: bool,
	}

	impl Hash for Colliding {
		fn hash<H: std::hash::Hasher>(&self, hasher: &mut H) {
			self.at.min(1).hash(hasher);
		}
	}

	impl Machine for Colliding {
		type Event = u8;
		type Output = ();

		fn step(&mut self, to: u8, _: &mut Vec<()>) -> Result<(), Disabled> {
			self.at = to;
			Ok(())
		}

		fn invariant(&self) -> Result<(), &'static str> {
			if self.at == 3 { Err("NoThree") } else { Ok(()) }
		}
	}

	impl Explore for Colliding {
		fn events(&self, out: &mut Vec<u8>) {
			match self.at {
				0 => out.extend([1, 2]),
				2 if self.exit => out.push(3),
				2 => out.push(0),
				_ => {}
			}
		}

		fn quiet(&self) -> Result<(), &'static str> {
			Ok(())
		}
	}

	/// The violation `result` must be.
	pub(crate) fn violation<M: Machine>(result: Result<Stats, Error<M>>) -> Violation<M> {
		match result {
			Err(Error::Violation(violation)) => violation,
			Err(Error::Exceeded(_)) => panic!("exceeded a bound instead of breaking a rule"),
			Ok(_) => panic!("passed instead of breaking a rule"),
		}
	}

	#[test]
	fn exact_matching_tells_states_with_equal_hash_input_apart() {
		let exit = Colliding { at: 0, exit: true };
		let back = Colliding { at: 0, exit: false };
		let violation = violation(checker(exit.clone()).exact().check());
		assert_eq!(violation.rule, "NoThree");
		assert_eq!(
			violation.trace.steps.iter().map(|step| step.event).collect::<Vec<_>>(),
			[2, 3]
		);
		assert!(checker(back.clone()).exact().find(|c, _| c.at == 2).unwrap().is_some());

		// A fingerprint, however wide, merges 2 into 1, never expanding it.
		let stats = checker(exit).check().unwrap();
		assert_eq!((stats.distinct, stats.generated), (2, 2));
		assert!(checker(back).find(|c, _| c.at == 2).unwrap().is_none());
	}

	fn path(trace: &Trace<Graph>) -> Vec<u8> {
		trace.steps.iter().map(|step| step.event).collect()
	}

	#[derive(Clone, Copy, Debug, PartialEq, Eq)]
	enum Open {
		Request,
		Retry,
	}

	#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
	enum Check {
		Wake,
		Retry,
	}

	#[derive(Clone, Debug, PartialEq, Eq, Hash)]
	struct Subscription {
		open: bool,
		check: Check,
	}

	#[derive(Debug, PartialEq, Eq)]
	struct Wake(u8);

	impl Machine for Subscription {
		type Event = Open;
		type Output = Wake;

		fn step(&mut self, event: Open, out: &mut Vec<Wake>) -> Result<(), Disabled> {
			if self.open {
				return Err(Disabled);
			}
			self.open = true;
			out.push(Wake(1));
			out.push(match event {
				Open::Request => Wake(2),
				Open::Retry => Wake(3),
			});
			Ok(())
		}
	}

	impl Explore for Subscription {
		fn events(&self, out: &mut Vec<Open>) {
			out.extend([Open::Request, Open::Retry]);
		}

		fn transition(&self, event: &Open, _: &Self, out: &[Wake]) -> Result<(), &'static str> {
			match self.check {
				Check::Wake if out != [Wake(1), Wake(2)] => Err("wrong subscription"),
				Check::Retry if *event == Open::Retry => Err("unexpected retry"),
				_ => Ok(()),
			}
		}
	}

	#[test]
	fn checks_outputs_into_a_visited_state() {
		// Request opens the subscription first. Retry reaches the same state with a different wake.
		let violation = violation(
			checker(Subscription {
				open: false,
				check: Check::Wake,
			})
			.check(),
		);
		assert_eq!(violation.rule, "wrong subscription");
		let [step] = violation.trace.steps.as_slice() else {
			panic!("expected a one-step trace: {violation:?}");
		};
		assert_eq!(step.event, Open::Retry);
		assert!(step.state.open);
		assert_eq!(step.outputs, [Wake(1), Wake(3)]);
		assert!(format!("{violation:?}").contains("   outputs: [Wake(1), Wake(3)]\n"));
	}

	#[test]
	fn checks_the_triggering_event() {
		let violation = violation(
			checker(Subscription {
				open: false,
				check: Check::Retry,
			})
			.check(),
		);
		assert_eq!(violation.rule, "unexpected retry");
		assert_eq!(violation.trace.steps[0].event, Open::Retry);
	}

	#[test]
	fn visits_each_state_once() {
		let stats = checker(Graph::new(DIAMOND, &[])).check().unwrap();
		// Each edge is one step, the second step into 3 included.
		assert_eq!(
			stats,
			Stats {
				distinct: 5,
				generated: 5,
				depth: 3,
				queue: 2,
			}
		);
	}

	#[test]
	fn reports_a_shortest_trace() {
		for broken in [&[(Rule::Invariant, 4)], &[(Rule::Transition, 4)]] {
			let violation = violation(checker(Graph::new(DIAMOND, broken)).check());
			// Breadth first, so the first of the two shortest paths, in event order.
			assert_eq!(path(&violation.trace), [1, 3, 4], "{violation:?}");
		}
	}

	#[test]
	fn breaks_an_initial_invariant_with_no_steps() {
		let violation = violation(checker(Graph::new(DIAMOND, &[(Rule::Invariant, 0)])).check());
		assert_eq!(violation.rule, "invariant");
		assert!(violation.trace.steps.is_empty());
	}

	#[test]
	fn checks_quiet_only_where_no_event_is_enabled() {
		checker(Graph::new(DIAMOND, &[(Rule::Quiet, 3)])).check().unwrap();
		let violation = violation(checker(Graph::new(DIAMOND, &[(Rule::Quiet, 4)])).check());
		assert_eq!(violation.rule, "quiet");
		assert_eq!(path(&violation.trace), [1, 3, 4]);
	}

	#[test]
	fn reports_a_quiet_state_before_a_longer_step_trace() {
		// Node 1, expanded first, steps into 3, breaking a rule a step deeper than quiet 2.
		const FORK: &[(u8, u8)] = &[(0, 1), (0, 2), (1, 3)];
		for broken in [
			&[(Rule::Invariant, 3), (Rule::Quiet, 2)],
			&[(Rule::Transition, 3), (Rule::Quiet, 2)],
		] {
			let violation = violation(checker(Graph::new(FORK, broken)).check());
			assert_eq!(violation.rule, "quiet", "{violation:?}");
			assert_eq!(path(&violation.trace), [2]);
		}
	}

	/// A countdown that stops at zero, with no quiet rule of its own.
	#[derive(Clone, Debug, PartialEq, Eq, Hash)]
	struct Countdown {
		n: u8,
		/// Whether a refused tick still counts down, breaking `step`'s contract.
		leaky: bool,
	}

	impl Machine for Countdown {
		type Event = ();
		type Output = ();

		fn step(&mut self, (): (), _: &mut Vec<()>) -> Result<(), Disabled> {
			if self.n == 0 {
				return Err(Disabled);
			}
			self.n -= 1;
			if self.leaky && self.n == 0 {
				return Err(Disabled);
			}
			Ok(())
		}
	}

	impl Explore for Countdown {
		fn events(&self, out: &mut Vec<()>) {
			out.push(());
		}
	}

	#[test]
	fn reports_a_deadlock_by_default() {
		let violation = violation(checker(Countdown { n: 3, leaky: false }).check());
		assert_eq!(violation.rule, "Deadlock");
		assert_eq!(violation.trace.steps.len(), 3);
	}

	#[test]
	#[should_panic(expected = "`step` refused () but changed the machine")]
	fn panics_where_a_refusal_changes_the_machine() {
		let _ = checker(Countdown { n: 2, leaky: true }).check();
	}

	#[test]
	fn stops_at_the_first_state_past_a_bound() {
		let diamond = || checker(Graph::new(DIAMOND, &[]));
		diamond().max_states(5).max_depth(3).check().unwrap();
		for (checker, bound, distinct) in [
			(diamond().max_states(4), Bound::States(4), 4),
			(diamond().max_depth(2), Bound::Depth(2), 4),
		] {
			let Err(Error::Exceeded(exceeded)) = checker.check() else {
				panic!("expected {bound:?} exceeded");
			};
			assert_eq!(exceeded.bound, bound);
			assert_eq!(exceeded.stats.distinct, distinct);
			assert_eq!(path(&exceeded.trace), [1, 3, 4]);
		}
		let Err(Error::Exceeded(exceeded)) = diamond().max_states(0).check() else {
			panic!("expected the initial state past the bound");
		};
		assert!(exceeded.trace.steps.is_empty());
		// A search that stops short has not ruled the goal out.
		let Err(exceeded) = diamond().max_depth(1).find(|g, _| g.at == 7) else {
			panic!("expected the depth bound exceeded");
		};
		assert_eq!(exceeded.bound, Bound::Depth(1));
		assert!(diamond().max_depth(2).find(|g, _| g.at == 3).unwrap().is_some());
		// 3 is admitted as the fourth state before 4 reaches past the bound, so it is checked.
		const SPLIT: &[(u8, u8)] = &[(0, 1), (0, 2), (1, 3), (2, 4)];
		let split = || checker(Graph::new(SPLIT, &[(Rule::Quiet, 3)]));
		assert!(split().max_states(4).find(|g, _| g.at == 3).unwrap().is_some());
		assert_eq!(violation(split().max_states(4).check()).rule, "quiet");
		// 2 is left out at depth 1, so a step out of 1 breaking a rule may not be a shortest
		// violation: the search reports the bound instead.
		const FORK: &[(u8, u8)] = &[(0, 1), (0, 2), (1, 3)];
		let fork = checker(Graph::new(FORK, &[(Rule::Transition, 3)]));
		let Err(Error::Exceeded(exceeded)) = fork.max_states(2).check() else {
			panic!("expected the state bound exceeded");
		};
		assert_eq!(exceeded.bound, Bound::States(2));
		// Past the bound, the initial state's own rules go unchecked too.
		let broken_init = checker(Graph::new(DIAMOND, &[(Rule::Invariant, 0)]));
		let Err(Error::Exceeded(_)) = broken_init.max_states(0).check() else {
			panic!("expected the initial state past the bound");
		};
	}

	#[test]
	fn finds_a_witness_or_none() {
		let end = |g: &Graph, quiet: bool| quiet && g.at == 4;
		let trace = checker(Graph::new(DIAMOND, &[])).find(end).unwrap().unwrap();
		assert_eq!(path(&trace), [1, 3, 4]);
		assert_eq!(
			trace
				.steps
				.iter()
				.map(|step| step.outputs.as_slice())
				.collect::<Vec<_>>(),
			[&[1], &[3], &[4]]
		);
		assert!(trace.to_string().contains("   outputs: [4]\n"));
		// Rules are ignored on the way.
		assert!(
			checker(Graph::new(DIAMOND, &[(Rule::Invariant, 3)]))
				.find(end)
				.unwrap()
				.is_some()
		);
		assert!(
			checker(Graph::new(DIAMOND, &[]))
				.find(|g, _| g.at == 7)
				.unwrap()
				.is_none()
		);
	}
}
