//! An exhaustive, breadth-first model checker for pure state machines.
//!
//! A [`Machine`] is a value advanced one event at a time by [`Machine::step`], which
//! appends what it asks of its environment to an output list and never blocks, sleeps,
//! or reads a clock. Close it with an abstract environment that lists every event it
//! may offer ([`Explore`]). A [`checker`] from an initial state then searches every state
//! reachable from it. [`Checker::check`] checks the machine's
//! [invariant](Machine::invariant), its [step rule](Explore::transition), and its
//! [quiet-state rule](Explore::quiet) on each, and returns the shortest trace to the first
//! rule broken. [`Checker::find`] returns the shortest trace to a state a goal holds in
//! instead, a witness that the search reaches the behavior a rule is about.
//! [`Checker::live`] checks the rules too, then temporal
//! [properties](Property) of whole behaviors, such as "every behavior eventually settles", under
//! the weak and strong fairness a [`Fair`] machine promises its events, and returns a lasso,
//! a stem and a cycle repeated forever, for the first one broken.
//!
//! The checker needs only `Clone + Eq + Hash` state, so the machine production runs, with
//! `Vec`, `BTreeMap`, and `u64` fields, checks as it is. The environment bounds the
//! search: offer events that keep the reachable states finite, such as a cap on
//! arrivals, or the search never ends.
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
//! The estimate assumes `Hash` feeds the fingerprint every field that steps or rules read.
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
//! let violation = kla::checker(Counter { n: 0, cap: 5 }).check().unwrap_err();
//! assert_eq!(violation.rule, "AtMostThree");
//! assert_eq!(violation.trace.steps.len(), 4);
//! ```

#![doc(test(attr(deny(warnings))))]

mod liveness;
mod matching;

pub use liveness::{Fair, Fairness, Property};

use std::collections::VecDeque;
use std::fmt;
use std::hash::Hash;

use matching::{Exact, Matching, States, Wide};

/// A pure state machine: a value advanced one event at a time.
pub trait Machine: Clone + Eq + Hash {
	/// What the environment tells the machine.
	type Event: Clone + fmt::Debug;
	/// What the machine asks of the environment.
	type Output: fmt::Debug;

	/// Apply `event`, appending the machine's requests to `out`, or refuse it, leaving the
	/// machine and `out` as they were, where it cannot happen.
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
	/// Push every event that may be enabled here; [`Machine::step`] refuses the rest.
	fn events(&self, out: &mut Vec<Self::Event>);

	/// Check a rule about an enabled `event`, the state it reaches, and the outputs it emits.
	fn transition(&self, _event: &Self::Event, _next: &Self, _out: &[Self::Output]) -> Result<(), &'static str> {
		Ok(())
	}

	/// Check a rule about a state where no event is enabled, such as what it may leave undone.
	fn quiet(&self) -> Result<(), &'static str> {
		Ok(())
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

/// A search from `init`, matching visited states by a 128-bit fingerprint until told
/// [`exact`](Checker::exact).
pub fn checker<M: Machine>(init: M) -> Checker<M> {
	Checker { init, exact: false }
}

/// A search from an initial state, configured and then run by
/// [`check`](Checker::check), [`find`](Checker::find), or [`live`](Checker::live).
#[must_use = "a checker searches only when run"]
pub struct Checker<M> {
	pub(crate) init: M,
	pub(crate) exact: bool,
}

impl<M: Machine> Checker<M> {
	/// Tell visited states apart by `Eq`, keeping a clone of each, rather than by a 128-bit
	/// fingerprint of their `Hash`. Required where unequal states can feed `Hash` the same
	/// input, which a fingerprint of any width cannot tell apart.
	pub fn exact(self) -> Self {
		Self { exact: true, ..self }
	}
}

impl<M: Explore> Checker<M> {
	/// Visit every reachable state, checking every rule, and stop at the first broken one.
	pub fn check(self) -> Result<Stats, Violation<M>> {
		match self.search(true, |_, _| false) {
			Search::Done(stats, _) => Ok(stats),
			Search::Broken(violation) => Err(violation),
			Search::Found(_) => unreachable!("nothing to find"),
		}
	}

	/// A shortest path to a state `goal` holds in, told whether no event is enabled there;
	/// `None` once every reachable state is visited without one. A witness: TLC's
	/// expected-to-fail invariant. Rules broken on the way are ignored.
	pub fn find(self, goal: impl Fn(&M, bool) -> bool) -> Option<Trace<M>> {
		match self.search(false, goal) {
			Search::Found(trace) => Some(trace),
			Search::Done(..) | Search::Broken(_) => None,
		}
	}

	fn search(self, rules: bool, goal: impl Fn(&M, bool) -> bool) -> Search<M> {
		if self.exact {
			search(self.init, rules, goal, &mut Visited::<M, Exact>::default())
		} else {
			search(self.init, rules, goal, &mut Visited::<M, Wide>::default())
		}
	}
}

enum Search<M: Machine> {
	/// Every reachable state visited, with each one's way in, indexed in visiting order.
	Done(Stats, Vec<Node<M::Event>>),
	Broken(Violation<M>),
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

	fn expand(&mut self, _: &M) {}

	fn step(&mut self, _: &M, _: &M::Event, _: &M, _: K::Probe) {}
}

/// Visit every state reachable from `init` until `goal` holds in one, checking the rules if
/// `rules`.
fn search<M: Explore, K: Matching<M>>(
	init: M,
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
	// A rule broken by a step out of this level, reported once the level's quiet states,
	// whose traces are a step shorter, are checked.
	let mut deeper = None;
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
		for event in events.drain(..) {
			let mut next = state.clone();
			out.clear();
			if next.step(event.clone(), &mut out).is_err() {
				continue;
			}
			quiet = false;
			stats.generated += 1;
			if deeper.is_some() {
				continue;
			}
			if rules && let Err(rule) = state.transition(&event, &next, &out) {
				deeper = Some(broken(&init, &nodes, index, Some(event), rule));
				continue;
			}
			let Ok(child) = u32::try_from(nodes.len()) else {
				panic!("more than 2^32 states");
			};
			let probe = K::probe(&next);
			if !record.visit(&next, probe, child) {
				record.step(&state, &event, &next, probe);
				continue;
			}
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
	deeper.unwrap_or(Search::Done(stats, nodes))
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
	}

	#[test]
	fn exact_matching_tells_states_with_equal_hash_input_apart() {
		let exit = Colliding { at: 0, exit: true };
		let back = Colliding { at: 0, exit: false };
		let violation = checker(exit.clone()).exact().check().unwrap_err();
		assert_eq!(violation.rule, "NoThree");
		assert_eq!(
			violation.trace.steps.iter().map(|step| step.event).collect::<Vec<_>>(),
			[2, 3]
		);
		assert!(checker(back.clone()).exact().find(|c, _| c.at == 2).is_some());

		// A fingerprint, however wide, merges 2 into 1, never expanding it.
		let stats = checker(exit).check().unwrap();
		assert_eq!((stats.distinct, stats.generated), (2, 2));
		assert!(checker(back).find(|c, _| c.at == 2).is_none());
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
		let violation = checker(Subscription {
			open: false,
			check: Check::Wake,
		})
		.check()
		.unwrap_err();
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
		let violation = checker(Subscription {
			open: false,
			check: Check::Retry,
		})
		.check()
		.unwrap_err();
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
			let violation = checker(Graph::new(DIAMOND, broken)).check().unwrap_err();
			// Breadth first, so the first of the two shortest paths, in event order.
			assert_eq!(path(&violation.trace), [1, 3, 4], "{violation:?}");
		}
	}

	#[test]
	fn breaks_an_initial_invariant_with_no_steps() {
		let violation = checker(Graph::new(DIAMOND, &[(Rule::Invariant, 0)]))
			.check()
			.unwrap_err();
		assert_eq!(violation.rule, "invariant");
		assert!(violation.trace.steps.is_empty());
	}

	#[test]
	fn checks_quiet_only_where_no_event_is_enabled() {
		checker(Graph::new(DIAMOND, &[(Rule::Quiet, 3)])).check().unwrap();
		let violation = checker(Graph::new(DIAMOND, &[(Rule::Quiet, 4)])).check().unwrap_err();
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
			let violation = checker(Graph::new(FORK, broken)).check().unwrap_err();
			assert_eq!(violation.rule, "quiet", "{violation:?}");
			assert_eq!(path(&violation.trace), [2]);
		}
	}

	#[test]
	fn finds_a_witness_or_none() {
		let end = |g: &Graph, quiet: bool| quiet && g.at == 4;
		let trace = checker(Graph::new(DIAMOND, &[])).find(end).unwrap();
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
				.is_some()
		);
		assert!(checker(Graph::new(DIAMOND, &[])).find(|g, _| g.at == 7).is_none());
	}
}
