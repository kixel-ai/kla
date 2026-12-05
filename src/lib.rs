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
//! here 128 bits, so a state [`check`](Checker::check) has expanded costs only its
//! fingerprint, and it expands states level by level, so the first trace it finds to a broken
//! rule is a shortest one. A check that stops searches again to where it stopped, keeping each
//! state's parent and which of its events led there, and replays the trace from the initial
//! state, as TLC re-explores.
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
//! and tells states apart by `Eq`, which on moq's largest model took 1.4 to 2.8 times the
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
	/// where refusing is. Equal states must push the same events in the same order: a trace
	/// replays each step by its event's position here, and the checker panics where a replay
	/// goes another way.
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
	/// For a second search, the deepest level the first one expanded.
	levels: Option<usize>,
}

impl<M: Machine> Checker<M> {
	/// Tell visited states apart by `Eq`, keeping a clone of each, rather than by a 128-bit
	/// fingerprint of their `Hash`. Required where unequal states can feed `Hash` the same
	/// input, which a fingerprint of any width cannot tell apart.
	pub fn exact(self) -> Self {
		Self { exact: true, ..self }
	}

	/// Admit at most `n` distinct states, ending with [`Error::Exceeded`] once a step reaches
	/// past them and every admitted state is checked. Like any check that stops,
	/// [`check`](Checker::check) then searches the admitted states again to build its trace.
	pub fn max_states(mut self, n: usize) -> Self {
		self.bounds.states = Some(n);
		self
	}

	/// Admit no state more than `d` steps from the initial one, ending with [`Error::Exceeded`]
	/// once a step reaches past them and every admitted state is checked. Like any check that
	/// stops, [`check`](Checker::check) then searches the admitted states again to build its
	/// trace.
	pub fn max_depth(mut self, d: usize) -> Self {
		self.bounds.depth = Some(d);
		self
	}
}

impl<M: Explore> Checker<M> {
	/// Visit every reachable state, checking every rule, and stop at the first broken one.
	///
	/// A passing check keeps no path to any state. One that stops searches again up to where
	/// it stopped, keeping each state's way in, to replay the trace.
	///
	/// # Panics
	///
	/// If [`step`](Machine::step) changes a machine it refuses an event in, or if the second
	/// search or the replay ends somewhere else because [`events`](Explore::events) or `step`
	/// is not deterministic.
	pub fn check(self) -> Result<Stats, Error<M>> {
		if self.exact {
			check::<M, Exact>(&self.init, self.bounds)
		} else {
			check::<M, Wide>(&self.init, self.bounds)
		}
	}

	/// A shortest path to a state `goal` holds in, told whether no event is enabled there;
	/// `None` once every reachable state is visited without one, or [`Exceeded`] once a set
	/// bound stops the search first. A witness: TLC's expected-to-fail invariant. Rules broken
	/// on the way are ignored.
	///
	/// # Panics
	///
	/// If [`step`](Machine::step) changes a machine it refuses an event in, or if the replay
	/// ends somewhere else because [`events`](Explore::events) or `step` is not deterministic.
	pub fn find(self, goal: impl Fn(&M, bool) -> bool) -> Result<Option<Trace<M>>, Exceeded<M>> {
		let mut nodes = Vec::new();
		let found = if self.exact {
			search(
				&self.init,
				self.bounds,
				false,
				goal,
				&mut Visited::<M, Exact>::default(),
				&mut nodes,
			)
		} else {
			search(
				&self.init,
				self.bounds,
				false,
				goal,
				&mut Visited::<M, Wide>::default(),
				&mut nodes,
			)
		};
		match found {
			Search::Found(end) => Ok(Some(trace(&self.init, &nodes, end))),
			Search::Exceeded(bound, stats, end) => Err(Exceeded {
				bound,
				stats,
				trace: trace(&self.init, &nodes, end),
			}),
			Search::Done(_) => Ok(None),
			Search::Broken(..) => unreachable!("rules are not checked"),
		}
	}
}

fn check<M: Explore, K: Matching<M>>(init: &M, bounds: Bounds) -> Result<Stats, Error<M>> {
	// The visited set is a temporary, so it and the frontier are freed before a replay
	// allocates its own.
	let first = search(
		init,
		bounds,
		true,
		|_, _| false,
		&mut Visited::<M, K>::default(),
		&mut (),
	);
	if let Search::Done(stats) = first {
		return Ok(stats);
	}
	// The search is deterministic, so a second one ends at the same verdict and depth, and
	// keeping each state's way in costs only the states up to there.
	let (Search::Broken(_, stats, _) | Search::Exceeded(_, stats, _)) = &first else {
		unreachable!("nothing to find");
	};
	let bounds = Bounds {
		levels: Some(stats.depth),
		..bounds
	};
	let mut nodes = Vec::new();
	let replay = search(
		init,
		bounds,
		true,
		|_, _| false,
		&mut Visited::<M, K>::default(),
		&mut nodes,
	);
	assert!(
		replay.same(&first),
		"a second search reached a different verdict: `events` or `step` is not deterministic"
	);
	verdict(init, &nodes, replay)
}

/// How a search ended, at the state its trace ends at.
enum Search<M: Machine> {
	/// Every reachable state visited.
	Done(Stats),
	/// A rule broken, with what the search covered until then.
	Broken(&'static str, Stats, End<M>),
	Exceeded(Bound, Stats, End<M>),
	Found(End<M>),
}

impl<M: Machine> Search<M> {
	/// Whether a second search ended as this one did; the last event, which need not be
	/// `Eq`, is not compared.
	fn same(&self, other: &Self) -> bool {
		match (self, other) {
			(Self::Broken(rule, stats, end), Self::Broken(other_rule, other_stats, other_end)) => {
				rule == other_rule && stats == other_stats && end.same(other_end)
			}
			(Self::Exceeded(bound, stats, end), Self::Exceeded(other_bound, other_stats, other_end)) => {
				bound == other_bound && stats == other_stats && end.same(other_end)
			}
			_ => false,
		}
	}
}

/// Where a trace ends: visited state `index`, which is `state`, then a step by `last` if any.
struct End<M: Machine> {
	index: u32,
	state: M,
	last: Option<M::Event>,
}

impl<M: Machine> End<M> {
	fn same(&self, other: &Self) -> bool {
		self.index == other.index && self.state == other.state && self.last.is_some() == other.last.is_some()
	}
}

/// A visited state's way in: its parent's index, and the position in the parent's
/// [`events`](Explore::events) of the event from there, so it holds no event.
#[derive(Clone, Copy)]
struct Node {
	parent: u32,
	event: u32,
}

/// What a search keeps of each visited state's way in.
trait Tree {
	/// The next state visited was reached from state `parent` by its `event`th event.
	fn add(&mut self, parent: u32, event: u32);
}

/// Nothing, for a search that builds no trace unless it stops.
impl Tree for () {
	fn add(&mut self, _: u32, _: u32) {}
}

/// Each state's [`Node`], indexed in visiting order; the initial state is its own parent.
impl Tree for Vec<Node> {
	fn add(&mut self, parent: u32, event: u32) {
		self.push(Node { parent, event });
	}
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
/// `rules`, and keeping each state's way in in `tree`.
fn search<M: Explore, K: Matching<M>>(
	init: &M,
	bounds: Bounds,
	rules: bool,
	goal: impl Fn(&M, bool) -> bool,
	record: &mut impl Record<M, K>,
	tree: &mut impl Tree,
) -> Search<M> {
	let mut queue: VecDeque<(M, u32)> = VecDeque::new();
	let mut stats = Stats {
		distinct: 1,
		generated: 0,
		depth: 0,
		queue: 1,
	};
	let root = || End {
		index: 0,
		state: init.clone(),
		last: None,
	};

	// The initial state is past this bound, so none of its rules or goals are checked.
	if bounds.states == Some(0) {
		return Search::Exceeded(Bound::States(0), Stats { distinct: 0, ..stats }, root());
	}
	if rules && let Err(rule) = init.invariant() {
		return Search::Broken(rule, stats, root());
	}
	record.visit(init, K::probe(init), 0);
	tree.add(0, 0);
	queue.push_back((init.clone(), 0));

	let mut events = Vec::new();
	let mut out = Vec::new();
	// The index of the first state a level deeper than the one being expanded.
	let mut level_end = 1;
	// A rule broken by a step out of this level, reported once the level's quiet states and
	// goals, whose traces are a step shorter, are checked.
	let mut deeper: Option<(&'static str, End<M>)> = None;
	// The first bound passed and the depth of the level that passed it, reported once every
	// admitted state is checked without a verdict. A step out of a deeper level breaking a rule
	// is ignored, since a state left out may break one with a shorter trace.
	let mut passed: Option<(Bound, usize, End<M>)> = None;
	while let Some((state, index)) = queue.pop_front() {
		if index as usize >= level_end {
			if let Some((rule, end)) = deeper {
				return Search::Broken(rule, stats, end);
			}
			if bounds.levels == Some(stats.depth) {
				// A second search that would go deeper than the first went another way.
				return Search::Done(stats);
			}
			stats.depth += 1;
			level_end = stats.distinct;
		}
		record.expand(&state);
		events.clear();
		state.events(&mut events);
		let mut quiet = true;
		// A copy of `state` to step, kept across refusals, which leave it unchanged, so a
		// refused event costs no clone; `stale` once a step changed it and it was not kept.
		let mut spare: Option<M> = None;
		let mut stale = false;
		for (position, event) in events.drain(..).enumerate() {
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
				&& passed.as_ref().is_none_or(|(_, depth, _)| *depth == stats.depth)
				&& let Err(rule) = state.transition(&event, next, &out)
			{
				let end = End {
					index,
					state: state.clone(),
					last: Some(event),
				};
				deeper = Some((rule, end));
				continue;
			}
			if passed.is_some() {
				// Admitting nothing more, so whether `next` is new does not matter.
				continue;
			}
			let Ok(child) = u32::try_from(stats.distinct) else {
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
				let end = End {
					index,
					state: state.clone(),
					last: Some(event),
				};
				passed = Some((bound, stats.depth, end));
				continue;
			}
			stale = false;
			let next = spare.take().expect("stepped");
			let Ok(position) = u32::try_from(position) else {
				panic!("more than 2^32 events");
			};
			tree.add(index, position);
			stats.distinct += 1;
			if rules && let Err(rule) = next.invariant() {
				let end = End {
					index: child,
					state: next,
					last: None,
				};
				deeper = Some((rule, end));
				continue;
			}
			// Recorded once the invariant holds, so a property's step predicate never sees a
			// state that breaks it.
			record.step(&state, &event, &next, probe);
			queue.push_back((next, child));
		}
		stats.queue = stats.queue.max(queue.len());
		let end = |state| End {
			index,
			state,
			last: None,
		};
		if goal(&state, quiet) {
			return Search::Found(end(state));
		}
		if rules
			&& quiet && let Err(rule) = state.quiet()
		{
			return Search::Broken(rule, stats, end(state));
		}
	}
	if let Some((rule, end)) = deeper {
		return Search::Broken(rule, stats, end);
	}
	match passed {
		Some((bound, _, end)) => Search::Exceeded(bound, stats, end),
		None => Search::Done(stats),
	}
}

/// A search's verdict, its trace replayed along `nodes`.
fn verdict<M: Explore>(init: &M, nodes: &[Node], search: Search<M>) -> Result<Stats, Error<M>> {
	match search {
		Search::Done(stats) => Ok(stats),
		Search::Broken(rule, _, end) => Err(Error::Violation(Violation {
			rule,
			trace: trace(init, nodes, end),
			cycle: None,
		})),
		Search::Exceeded(bound, stats, end) => Err(Error::Exceeded(Exceeded {
			bound,
			stats,
			trace: trace(init, nodes, end),
		})),
		Search::Found(_) => unreachable!("nothing to find"),
	}
}

/// Replay the path to `end` from `init`.
fn trace<M: Explore>(init: &M, nodes: &[Node], end: End<M>) -> Trace<M> {
	let mut trace = path(init, nodes, end.index);
	let reached = trace.steps.last().map_or(&trace.init, |step| &step.state);
	assert!(
		*reached == end.state,
		"a replayed path reached a different state: `events` or `step` is not deterministic"
	);
	if let Some(event) = end.last {
		let mut state = end.state;
		let mut outputs = Vec::new();
		state
			.step(event.clone(), &mut outputs)
			.expect("a recorded step replays");
		trace.steps.push(Step { event, state, outputs });
	}
	trace
}

/// Replay the path to state `index` from `init`, offering each state its events again to
/// find the one at each node's position.
fn path<M: Explore>(init: &M, nodes: &[Node], index: u32) -> Trace<M> {
	let mut positions = Vec::new();
	let mut at = index;
	while at != 0 {
		let node = nodes[at as usize];
		positions.push(node.event);
		at = node.parent;
	}

	let mut state = init.clone();
	let mut events = Vec::new();
	let steps = positions
		.into_iter()
		.rev()
		.map(|position| {
			events.clear();
			state.events(&mut events);
			assert!(
				(position as usize) < events.len(),
				"a replayed state offered fewer events: `events` is not deterministic"
			);
			let event = events.swap_remove(position as usize);
			let mut outputs = Vec::new();
			state
				.step(event.clone(), &mut outputs)
				.expect("a recorded step replays: `events` or `step` is not deterministic");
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
	use std::cell::Cell;
	use std::collections::HashMap;
	use std::rc::Rc;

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

	/// A walk along a random graph whose events are its edges, whose rules break at chosen
	/// nodes, and whose `Hash` may merge nodes, so fingerprint and exact matching differ.
	#[derive(Clone)]
	struct Net {
		at: u8,
		spec: Rc<Spec>,
	}

	struct Spec {
		edges: Vec<(u8, u8)>,
		broken: Vec<(Rule, u8)>,
		/// Nodes `Hash` reads as one, the rest by themselves.
		merged: u8,
	}

	impl fmt::Debug for Net {
		fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
			write!(f, "{}", self.at)
		}
	}

	impl PartialEq for Net {
		fn eq(&self, other: &Self) -> bool {
			self.at == other.at
		}
	}

	impl Eq for Net {}

	impl Hash for Net {
		fn hash<H: std::hash::Hasher>(&self, hasher: &mut H) {
			self.at.min(self.spec.merged).hash(hasher);
		}
	}

	impl Net {
		fn breaks(&self, rule: Rule) -> bool {
			self.spec.broken.contains(&(rule, self.at))
		}
	}

	impl Machine for Net {
		/// The edge's index.
		type Event = usize;
		type Output = u8;

		fn step(&mut self, edge: usize, out: &mut Vec<u8>) -> Result<(), Disabled> {
			let (from, to) = self.spec.edges[edge];
			if from != self.at {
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

	impl Explore for Net {
		fn events(&self, out: &mut Vec<usize>) {
			out.extend(0..self.spec.edges.len());
		}

		fn transition(&self, _: &usize, next: &Self, _: &[u8]) -> Result<(), &'static str> {
			if next.breaks(Rule::Transition) {
				Err("transition")
			} else {
				Ok(())
			}
		}

		fn quiet(&self) -> Result<(), &'static str> {
			if self.breaks(Rule::Quiet) {
				Err("Deadlock")
			} else {
				Ok(())
			}
		}
	}

	/// A verdict with every trace step's event, state, and outputs.
	fn outcome(result: Result<Stats, Error<Net>>) -> String {
		let steps = |trace: &Trace<Net>| -> Vec<(usize, u8, Vec<u8>)> {
			assert_eq!(trace.init.at, 0);
			trace
				.steps
				.iter()
				.map(|step| (step.event, step.state.at, step.outputs.clone()))
				.collect()
		};
		match result {
			Ok(stats) => format!("pass {stats:?}"),
			Err(Error::Violation(violation)) => format!("{} {:?}", violation.rule, steps(&violation.trace)),
			Err(Error::Exceeded(exceeded)) => {
				format!("{:?} {:?} {:?}", exceeded.bound, exceeded.stats, steps(&exceeded.trace))
			}
		}
	}

	/// What a search keeping each state's way in from the start reports.
	fn direct<K: Matching<Net>>(init: &Net, bounds: Bounds) -> String {
		let mut nodes = Vec::new();
		let done = search(
			init,
			bounds,
			true,
			|_, _| false,
			&mut Visited::<Net, K>::default(),
			&mut nodes,
		);
		outcome(verdict(init, &nodes, done))
	}

	/// Random graphs, rules, and bounds: `check`, which keeps no way into any state until it
	/// stops, reports exactly what a search keeping them from the start does.
	#[test]
	fn check_replays_what_a_search_keeping_parents_reports() {
		let mut seed = 0x2545_f491_4f6c_dd1du64;
		let mut next = move |bound: u64| {
			seed ^= seed << 13;
			seed ^= seed >> 7;
			seed ^= seed << 17;
			seed % bound
		};
		let mut seen = HashMap::<String, usize>::new();
		for _ in 0..5_000 {
			let nodes = 1 + next(8);
			let edges = (0..next(16)).map(|_| (next(nodes) as u8, next(nodes) as u8)).collect();
			let rules = [Rule::Invariant, Rule::Transition, Rule::Quiet];
			let broken = (0..next(4))
				.map(|_| (rules[next(3) as usize], next(nodes) as u8))
				.collect();
			let merged = if next(2) == 0 { u8::MAX } else { next(nodes) as u8 };
			let spec = Spec { edges, broken, merged };
			let init = Net {
				at: 0,
				spec: Rc::new(spec),
			};
			let bounds = Bounds {
				states: (next(3) == 0).then(|| next(nodes + 1) as usize),
				depth: (next(3) == 0).then(|| next(4) as usize),
				levels: None,
			};
			for exact in [false, true] {
				let checker = Checker {
					init: init.clone(),
					exact,
					bounds,
				};
				let got = outcome(checker.check());
				let expected = if exact {
					direct::<Exact>(&init, bounds)
				} else {
					direct::<Wide>(&init, bounds)
				};
				assert_eq!(got, expected, "{:?} {:?}", init.spec.edges, init.spec.broken);
				let kind = match got.split_once(' ') {
					Some(("invariant", "[]")) => "initial invariant",
					Some((kind, _)) if kind.starts_with("States") => "States",
					Some((kind, _)) if kind.starts_with("Depth") => "Depth",
					Some((kind, _)) => kind,
					None => unreachable!(),
				};
				*seen.entry(kind.to_string()).or_default() += 1;
			}
		}
		// Every verdict is well represented.
		for kind in [
			"pass",
			"initial invariant",
			"invariant",
			"transition",
			"Deadlock",
			"States",
			"Depth",
		] {
			assert!(seen.get(kind).is_some_and(|&n| n >= 200), "{kind}: {seen:?}");
		}
	}

	/// A choice between 1 and 2, listed in the opposite order on each call, so a second
	/// search or a replay goes another way. 2 breaks the invariant.
	#[derive(Clone, Debug)]
	struct Fickle {
		at: u8,
		calls: Rc<Cell<usize>>,
	}

	impl PartialEq for Fickle {
		fn eq(&self, other: &Self) -> bool {
			self.at == other.at
		}
	}

	impl Eq for Fickle {}

	impl Hash for Fickle {
		fn hash<H: std::hash::Hasher>(&self, hasher: &mut H) {
			self.at.hash(hasher);
		}
	}

	impl Machine for Fickle {
		type Event = u8;
		type Output = ();

		fn step(&mut self, to: u8, _: &mut Vec<()>) -> Result<(), Disabled> {
			if self.at != 0 {
				return Err(Disabled);
			}
			self.at = to;
			Ok(())
		}

		fn invariant(&self) -> Result<(), &'static str> {
			if self.at == 2 { Err("NoTwo") } else { Ok(()) }
		}
	}

	impl Explore for Fickle {
		fn events(&self, out: &mut Vec<u8>) {
			self.calls.set(self.calls.get() + 1);
			if self.calls.get() % 2 == 1 {
				out.extend([1, 2]);
			} else {
				out.extend([2, 1]);
			}
		}

		fn quiet(&self) -> Result<(), &'static str> {
			Ok(())
		}
	}

	fn fickle() -> Fickle {
		Fickle {
			at: 0,
			calls: Rc::default(),
		}
	}

	#[test]
	#[should_panic(expected = "a second search reached a different verdict")]
	fn check_panics_where_events_are_not_deterministic() {
		let _ = checker(fickle()).check();
	}

	#[test]
	#[should_panic(expected = "a replayed path reached a different state")]
	fn find_panics_where_events_are_not_deterministic() {
		let _ = checker(fickle()).find(|f, _| f.at == 2);
	}
}
