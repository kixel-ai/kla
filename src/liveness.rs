//! Liveness: properties of whole behaviors, checked under the environment's fairness.
//!
//! A behavior is an infinite path from the initial state. As in TLA+, it may stop stepping
//! (stutter) in any state forever, and fairness is what rules that out: a [`Fair`] machine
//! promises classes of its events weak or strong fairness, as `WF` and `SF` do. A step back
//! into the same state is a stutter too, so it neither takes a class nor enables one.
//!
//! [`Checker::live`] records the state graph while it searches, then finds the strongly connected
//! components (Tarjan) of the states a counterexample may stay in. A component where a weakly
//! fair class is enabled in every state and never taken inside holds no fair cycle, and the
//! states of a component that enable a strongly fair class never taken inside cannot be on
//! one, so they are removed and what remains is split again, until each component left is fair
//! or empty. A fair component that breaks the property yields a lasso: a shortest stem into
//! it and a cycle inside it that takes every class it must, the TLC way.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::hash::Hash;
use std::num::NonZeroU32;

use crate::matching::{Exact, Matching, States, Wide};
use crate::{Bounds, Checker, Error, Explore, Identity, Node, Record, Stats, Step, Violation, path, search, verdict};

/// A machine whose environment promises some of its events fairness.
pub trait Fair: Explore {
	/// Names the class of events one promise covers, such as every step of one stream.
	type Class: Clone + fmt::Debug + Eq + Hash;

	/// The fair class `event` offered in `self` belongs to, if any. A class is enabled where
	/// one of its events steps to another state, and taken by such a step.
	fn fairness(&self, event: &Self::Event) -> Option<Self::Class>;

	/// Whether `class` is strongly fair (`SF`: enabled infinitely often, it is taken infinitely
	/// often) rather than weakly fair (`WF`: enabled in every state from some point on, it is
	/// taken infinitely often).
	fn strong(class: &Self::Class) -> bool;
}

type Predicate<M> = Box<dyn Fn(&M) -> bool>;
type StepPredicate<M> = Box<dyn Fn(&M, &M) -> bool>;

/// A temporal property of every fair behavior, named in a [`Violation`] as a rule is.
pub struct Property<M> {
	name: &'static str,
	kind: Kind<M>,
}

enum Kind<M> {
	Eventually(Predicate<M>),
	Settles(Predicate<M>),
	LeadsTo(Predicate<M>, Predicate<M>),
	StepsSettle(StepPredicate<M>),
}

impl<M> Property<M> {
	/// `<>P`: every behavior reaches a state `p` holds in.
	pub fn eventually(name: &'static str, p: impl Fn(&M) -> bool + 'static) -> Self {
		Self {
			name,
			kind: Kind::Eventually(Box::new(p)),
		}
	}

	/// `<>[]P`: every behavior reaches a point from which `p` holds in every state.
	pub fn settles(name: &'static str, p: impl Fn(&M) -> bool + 'static) -> Self {
		Self {
			name,
			kind: Kind::Settles(Box::new(p)),
		}
	}

	/// `[](P => <>Q)`: every behavior through a state `p` holds in reaches one `q` holds in.
	/// With `p` always true it says `q` keeps coming back (`[]<>Q`): no livelock away from it.
	pub fn leads_to(name: &'static str, p: impl Fn(&M) -> bool + 'static, q: impl Fn(&M) -> bool + 'static) -> Self {
		Self {
			name,
			kind: Kind::LeadsTo(Box::new(p), Box::new(q)),
		}
	}

	/// `<>[][A]_vars`: every behavior reaches a point after which `a` holds on every step from
	/// a state to the next, such as one that leaves a field alone.
	///
	/// A step back into the same state is a stutter that `a` never sees, whatever outputs it
	/// emits, as in TLA+, where outputs are part of the state. A machine whose outputs must
	/// settle too records what it emits in its state.
	pub fn steps_settle(name: &'static str, a: impl Fn(&M, &M) -> bool + 'static) -> Self {
		Self {
			name,
			kind: Kind::StepsSettle(Box::new(a)),
		}
	}
}

impl<M: Fair> Checker<M> {
	/// Visit every reachable state, checking every rule as [`check`](Checker::check) does,
	/// then check each property over every behavior the machine's fairness allows, and stop
	/// at the first broken one with a lasso: a shortest stem and a cycle it repeats forever.
	///
	/// It keeps the state graph, which a safety check does not: a step costs 8 bytes, and a
	/// state about 100 more than in [`check`](Checker::check).
	///
	/// # Panics
	///
	/// If [`step`](crate::Machine::step) changes a machine it refuses an event in, or if a
	/// replay ends somewhere else because [`events`](Explore::events) or `step` is not
	/// deterministic.
	///
	/// ```
	/// use kla::{Disabled, Explore, Fair, Machine, Property};
	///
	/// /// A sender retrying until the peer acknowledges, over a link that may drop each try.
	/// #[derive(Clone, Debug, PartialEq, Eq, Hash)]
	/// struct Link {
	///     sent: bool,
	///     acked: bool,
	///     /// Whether the ack is strongly fair, rather than weakly.
	///     strong: bool,
	/// }
	///
	/// #[derive(Clone, Debug)]
	/// enum Event {
	///     Send,
	///     Drop,
	///     Ack,
	/// }
	///
	/// impl Machine for Link {
	///     type Event = Event;
	///     type Output = ();
	///
	///     fn step(&mut self, event: Event, _: &mut Vec<()>) -> Result<(), Disabled> {
	///         match event {
	///             Event::Send if !self.sent && !self.acked => self.sent = true,
	///             Event::Drop if self.sent && !self.acked => self.sent = false,
	///             Event::Ack if self.sent => self.acked = true,
	///             _ => return Err(Disabled),
	///         }
	///         Ok(())
	///     }
	/// }
	///
	/// impl Explore for Link {
	///     fn events(&self, out: &mut Vec<Event>) {
	///         out.extend([Event::Send, Event::Drop, Event::Ack]);
	///     }
	/// }
	///
	/// #[derive(Clone, Debug, PartialEq, Eq, Hash)]
	/// enum Class {
	///     Send,
	///     WeakAck,
	///     StrongAck,
	/// }
	///
	/// impl Fair for Link {
	///     type Class = Class;
	///
	///     fn fairness(&self, event: &Event) -> Option<Class> {
	///         match event {
	///             Event::Send => Some(Class::Send),
	///             Event::Ack if self.strong => Some(Class::StrongAck),
	///             Event::Ack => Some(Class::WeakAck),
	///             // The link promises nothing about drops.
	///             Event::Drop => None,
	///         }
	///     }
	///
	///     fn strong(class: &Class) -> bool {
	///         matches!(class, Class::StrongAck)
	///     }
	/// }
	///
	/// let acked = || [Property::eventually("Acked", |l: &Link| l.acked)];
	/// let link = |strong| Link { sent: false, acked: false, strong };
	/// kla::checker(link(true)).live(&acked()).unwrap();
	///
	/// // A weakly fair ack is enabled only every other step of send, drop, send, drop, ...
	/// let Err(kla::Error::Violation(violation)) = kla::checker(link(false)).live(&acked()) else {
	///     panic!("expected a broken property");
	/// };
	/// assert_eq!(violation.rule, "Acked");
	/// assert!(violation.trace.steps.is_empty());
	/// assert_eq!(violation.cycle.unwrap().len(), 2);
	/// ```
	pub fn live(self, properties: &[Property<M>]) -> Result<Stats, Error<M>> {
		if self.exact {
			live::<M, Exact>(self.init, self.bounds, properties)
		} else {
			live::<M, Wide>(self.init, self.bounds, properties)
		}
	}
}

fn live<M: Fair, K: Matching<M>>(init: M, bounds: Bounds, properties: &[Property<M>]) -> Result<Stats, Error<M>> {
	let mut graph = Graph::<M, K>::new(properties);
	let mut nodes = Vec::new();
	let done = search(&init, bounds, true, |_, _| false, &Identity, &mut graph, &mut nodes);
	let stats = verdict(&init, &nodes, done)?;
	graph.offsets.push(graph.edges.len());

	// Nodes are in visiting order, so a parent precedes each child.
	let mut depth = vec![0u32; nodes.len()];
	for (i, node) in nodes.iter().enumerate().skip(1) {
		depth[i] = depth[node.parent as usize] + 1;
	}
	for (i, property) in properties.iter().enumerate() {
		if let Some(lasso) = graph.lasso(i, &property.kind, &depth) {
			return Err(Error::Violation(graph.replay(&init, &nodes, lasso, property.name)));
		}
	}
	Ok(stats)
}

/// A fairness class's index into `Graph::strong`, stored one up so an edge's
/// `Option<Class>` packs into 4 bytes.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Class(NonZeroU32);

impl Class {
	fn index(self) -> usize {
		self.0.get() as usize - 1
	}
}

/// A step between two different states.
#[derive(Clone, Copy)]
struct Edge {
	to: u32,
	/// The class it takes, if fair.
	class: Option<Class>,
}

/// The state graph of a liveness search, with what each property reads of it.
struct Graph<'p, M: Fair, K: Matching<M>> {
	properties: &'p [Property<M>],
	/// Each visited state's index.
	index: States<M, K, u32>,
	/// Each state's first edge, then the end of the last state's.
	offsets: Vec<usize>,
	edges: Vec<Edge>,
	classes: HashMap<M::Class, Class>,
	/// Whether each class is strongly fair.
	strong: Vec<bool>,
	/// Per property, per state: bit 0 its first predicate, bit 1 its second.
	marks: Vec<Vec<u8>>,
	/// Per property, per edge: whether its step predicate holds; empty for state properties.
	steps: Vec<Vec<bool>>,
}

impl<M: Fair, K: Matching<M>> Record<M, M, K> for Graph<'_, M, K> {
	fn visit(&mut self, state: &M, probe: K::Probe, index: u32) -> bool {
		self.index.insert(state, probe, index)
	}

	fn seen(&self, state: &M, probe: K::Probe) -> bool {
		self.index.get(state, probe).is_some()
	}

	fn expand(&mut self, state: &M) {
		self.offsets.push(self.edges.len());
		for (property, marks) in self.properties.iter().zip(&mut self.marks) {
			marks.push(match &property.kind {
				Kind::Eventually(p) | Kind::Settles(p) => u8::from(p(state)),
				Kind::LeadsTo(p, q) => u8::from(p(state)) | u8::from(q(state)) << 1,
				Kind::StepsSettle(_) => 0,
			});
		}
	}

	fn step(&mut self, state: &M, event: &M::Event, next: &M, probe: K::Probe) {
		let from = self.offsets.len() - 1;
		let to = *self.index.get(next, probe).expect("a step's target is visited");
		if to as usize == from {
			return;
		}
		let class = state.fairness(event).map(|class| self.class(class));
		self.edges.push(Edge { to, class });
		for (property, steps) in self.properties.iter().zip(&mut self.steps) {
			if let Kind::StepsSettle(a) = &property.kind {
				steps.push(a(state, next));
			}
		}
	}
}

/// What a cycle must pass through to break a property, beyond staying in its region.
enum Need {
	Nothing,
	/// A state whose mark has none of these bits.
	State(u8),
	/// An edge the property's step predicate fails on.
	Edge,
}

/// A requirement a cycle meets by passing through it.
#[derive(Clone, Copy, PartialEq)]
enum Visit {
	/// A step taking this class.
	Takes(Class),
	/// A state not enabling this class.
	Disables(Class),
	/// What the property needs.
	Needed,
}

/// A counterexample as hops along recorded edges: each the state it leaves and the edge's index.
struct Lasso {
	/// The state the stem leaves the search's tree at, reached by its shortest path.
	start: u32,
	stem: Vec<(u32, usize)>,
	cycle: Vec<(u32, usize)>,
}

impl<'p, M: Fair, K: Matching<M>> Graph<'p, M, K> {
	fn new(properties: &'p [Property<M>]) -> Self {
		Self {
			properties,
			index: States::default(),
			offsets: Vec::new(),
			edges: Vec::new(),
			classes: HashMap::new(),
			strong: Vec::new(),
			marks: properties.iter().map(|_| Vec::new()).collect(),
			steps: properties.iter().map(|_| Vec::new()).collect(),
		}
	}

	/// The index of `class`, added on first sight.
	fn class(&mut self, class: M::Class) -> Class {
		if let Some(&index) = self.classes.get(&class) {
			return index;
		}
		self.strong.push(M::strong(&class));
		let count = u32::try_from(self.strong.len()).expect("fewer than 2^32 classes");
		let index = Class(NonZeroU32::new(count).expect("counted one"));
		self.classes.insert(class, index);
		index
	}

	fn out(&self, state: u32) -> std::ops::Range<usize> {
		self.offsets[state as usize]..self.offsets[state as usize + 1]
	}

	fn enables(&self, state: u32, class: Class) -> bool {
		self.out(state).any(|e| self.edges[e].class == Some(class))
	}

	/// A shortest-stemmed lasso breaking property `i`, if any.
	fn lasso(&self, i: usize, kind: &Kind<M>, depth: &[u32]) -> Option<Lasso> {
		let marks = &self.marks[i];
		let n = marks.len();
		// The states a counterexample stays in once started, and what its cycle needs.
		let (region, need): (Box<dyn Fn(u32) -> bool>, Need) = match kind {
			Kind::Eventually(_) => (Box::new(|s| marks[s as usize] & 1 == 0), Need::Nothing),
			Kind::Settles(_) => (Box::new(|_| true), Need::State(1)),
			Kind::LeadsTo(..) => (Box::new(|s| marks[s as usize] & 2 == 0), Need::Nothing),
			Kind::StepsSettle(_) => (Box::new(|_| true), Need::Edge),
		};
		// Where it may start, in index order, which is depth order.
		let starts: Vec<u32> = match kind {
			Kind::LeadsTo(..) => (0..n as u32).filter(|&s| marks[s as usize] == 1).collect(),
			_ if region(0) => vec![0],
			_ => Vec::new(),
		};

		// Breadth first through the region, joined by each start once the search's shortest
		// path reaches it, so `dist` is a shortest stem's length and `via` its last hop's state.
		let mut dist: Vec<Option<u32>> = vec![None; n];
		let mut via: Vec<Option<u32>> = vec![None; n];
		let mut queue: VecDeque<u32> = VecDeque::new();
		let mut seeds = starts.iter().copied().peekable();
		loop {
			let seed = match (seeds.peek(), queue.front()) {
				(Some(&s), Some(&q)) => Some(depth[s as usize]) <= dist[q as usize],
				(Some(_), None) => true,
				(None, Some(_)) => false,
				(None, None) => break,
			};
			if seed {
				let s = seeds.next().expect("peeked");
				if dist[s as usize].is_none() {
					dist[s as usize] = Some(depth[s as usize]);
					queue.push_back(s);
				}
				continue;
			}
			let u = queue.pop_front().expect("nonempty");
			let d = dist[u as usize].expect("queued") + 1;
			for e in self.out(u) {
				let to = self.edges[e].to;
				if dist[to as usize].is_none() && region(to) {
					dist[to as usize] = Some(d);
					via[to as usize] = Some(u);
					queue.push_back(to);
				}
			}
		}

		// Each state's group: the component, or the set awaiting a split, it is in.
		let mut group: Vec<Option<u32>> = dist.iter().map(|d| d.map(|_| 0)).collect();
		let mut work: Vec<Vec<u32>> = vec![(0..n as u32).filter(|&s| group[s as usize].is_some()).collect()];
		let mut groups = 1u32;
		let mut tarjan = Tarjan::new(n);
		let mut tally = Tally::new(self.strong.len());
		// The fair component breaking the property with the nearest entry, and that entry.
		let mut best: Option<(u32, u32)> = None;
		while let Some(set) = work.pop() {
			let Some(&first) = set.first() else {
				continue;
			};
			let id = group[first as usize].expect("grouped");
			let (states, ends) = tarjan.run(self, &set, id, &group);
			let mut begin = 0;
			for &end in &ends {
				let scc = &states[begin..end];
				begin = end;
				let g = groups;
				groups += 1;
				for &s in scc {
					group[s as usize] = Some(g);
				}
				tally.count(self, scc, g, &group);
				let weak_starved = tally.touched.iter().any(|&c| {
					!self.strong[c.index()] && !tally.taken[c.index()] && tally.enabled[c.index()] as usize == scc.len()
				});
				let starved: Vec<Class> = tally
					.touched
					.iter()
					.copied()
					.filter(|&c| self.strong[c.index()] && !tally.taken[c.index()])
					.collect();
				tally.clear();
				if weak_starved {
					// Every subcycle starves the class too.
					for &s in scc {
						group[s as usize] = None;
					}
					continue;
				}
				if !starved.is_empty() {
					// No fair cycle passes a state enabling a starved strong class; split the rest.
					let (out, rest): (Vec<u32>, Vec<u32>) =
						scc.iter().partition(|&&s| starved.iter().any(|&c| self.enables(s, c)));
					for s in out {
						group[s as usize] = None;
					}
					work.push(rest);
					continue;
				}
				let breaks = match need {
					Need::Nothing => true,
					Need::State(bits) => scc.iter().any(|&s| marks[s as usize] & bits == 0),
					Need::Edge => scc.iter().any(|&s| {
						self.out(s)
							.any(|e| group[self.edges[e].to as usize] == Some(g) && !self.steps[i][e])
					}),
				};
				if !breaks {
					continue;
				}
				let entry = *scc.iter().min_by_key(|&&s| (dist[s as usize], s)).expect("nonempty");
				if best.is_none_or(|(_, b)| (dist[entry as usize], entry) < (dist[b as usize], b)) {
					best = Some((g, entry));
				}
			}
		}

		let (g, entry) = best?;
		let mut stem = Vec::new();
		let mut start = entry;
		while let Some(from) = via[start as usize] {
			let e = self.out(from).find(|&e| self.edges[e].to == start).expect("a step in");
			stem.push((from, e));
			start = from;
		}
		stem.reverse();
		let cycle = self.cycle(i, g, entry, &need, &group);
		Some(Lasso { start, stem, cycle })
	}

	/// A cycle from `entry` through fair component `g` that meets every requirement: a step
	/// of each fair class taken inside, a state disabling each weakly fair class enabled
	/// somewhere inside but never taken there, and what the property needs.
	fn cycle(&self, i: usize, g: u32, entry: u32, need: &Need, group: &[Option<u32>]) -> Vec<(u32, usize)> {
		let inside = |s: u32| group[s as usize] == Some(g);
		let members: Vec<u32> = (0..group.len() as u32).filter(|&s| inside(s)).collect();
		let mut taken = vec![false; self.strong.len()];
		let mut enabled = vec![false; self.strong.len()];
		for &s in &members {
			for e in self.out(s) {
				let Edge { to, class: Some(c) } = self.edges[e] else {
					continue;
				};
				enabled[c.index()] = true;
				taken[c.index()] |= inside(to);
			}
		}
		// In class order, not the map's, so a run is reproducible.
		let mut todo: Vec<Visit> = (1..=self.strong.len() as u32)
			.map(|c| Class(NonZeroU32::new(c).expect("from one")))
			.filter_map(|c| match (taken[c.index()], enabled[c.index()]) {
				(true, _) => Some(Visit::Takes(c)),
				// Only weak classes are left enabled but untaken in a fair component.
				(false, true) => Some(Visit::Disables(c)),
				(false, false) => None,
			})
			.collect();
		if !matches!(need, Need::Nothing) {
			todo.push(Visit::Needed);
		}

		let at_state = |s: u32, v: Visit| match v {
			Visit::Disables(c) => !self.enables(s, c),
			Visit::Needed => matches!(need, Need::State(bits) if self.marks[i][s as usize] & bits == 0),
			Visit::Takes(_) => false,
		};
		let at_edge = |e: usize, v: Visit| match v {
			Visit::Takes(c) => self.edges[e].class == Some(c),
			Visit::Needed => matches!(need, Need::Edge) && !self.steps[i][e],
			Visit::Disables(_) => false,
		};

		let mut cycle = Vec::new();
		let mut at = entry;
		todo.retain(|&v| !at_state(at, v));
		let mut parent: Vec<Option<(u32, usize)>> = vec![None; group.len()];
		while !(todo.is_empty() && at == entry) {
			// Breadth first from `at` to the nearest state or step meeting something left, or
			// back to `entry` once nothing is.
			for &s in &members {
				parent[s as usize] = None;
			}
			let mut queue = VecDeque::from([at]);
			let mut end = None;
			'search: while let Some(u) = queue.pop_front() {
				let done = if todo.is_empty() {
					u == entry
				} else {
					todo.iter().any(|&v| at_state(u, v))
				};
				if u != at && done {
					end = Some((u, None));
					break;
				}
				for e in self.out(u) {
					let to = self.edges[e].to;
					if !inside(to) {
						continue;
					}
					if todo.iter().any(|&v| at_edge(e, v)) {
						end = Some((u, Some(e)));
						break 'search;
					}
					if to != at && parent[to as usize].is_none() {
						parent[to as usize] = Some((u, e));
						queue.push_back(to);
					}
				}
			}
			let (u, last) = end.expect("a fair component is strongly connected and meets every requirement");
			let mut hops = Vec::new();
			let mut s = u;
			while s != at {
				let (from, e) = parent[s as usize].expect("on the search's path");
				hops.push((from, e));
				s = from;
			}
			hops.reverse();
			hops.extend(last.map(|e| (u, e)));
			for &(from, e) in &hops {
				let to = self.edges[e].to;
				todo.retain(|&v| !at_state(from, v) && !at_edge(e, v) && !at_state(to, v));
				at = to;
			}
			cycle.extend(hops);
		}
		cycle
	}

	/// Replay a lasso from `init`, finding each hop's event by stepping into its edge's state
	/// with its edge's class.
	fn replay(&self, init: &M, nodes: &[Node], lasso: Lasso, rule: &'static str) -> Violation<M> {
		let mut trace = path(init, nodes, lasso.start);
		let mut state = trace
			.steps
			.last()
			.map_or_else(|| init.clone(), |step| step.state.clone());
		assert!(
			self.index.get(&state, K::probe(&state)) == Some(&lasso.start),
			"a replayed path reached a different state: `events` or `step` is not deterministic"
		);
		let hop = |state: &mut M, e: usize| {
			let Edge { to, class } = self.edges[e];
			let mut events = Vec::new();
			state.events(&mut events);
			let mut outputs = Vec::new();
			for event in events {
				let mut next = state.clone();
				outputs.clear();
				if next.step(event.clone(), &mut outputs).is_err()
					|| self.index.get(&next, K::probe(&next)) != Some(&to)
				{
					continue;
				}
				let recorded = state.fairness(&event).map(|c| self.classes[&c]);
				if recorded == class {
					*state = next.clone();
					return Step {
						event,
						state: next,
						outputs,
					};
				}
			}
			unreachable!("a recorded step replays");
		};
		for (_, e) in lasso.stem {
			trace.steps.push(hop(&mut state, e));
		}
		let cycle = lasso.cycle.into_iter().map(|(_, e)| hop(&mut state, e)).collect();
		Violation {
			rule,
			trace,
			cycle: Some(cycle),
		}
	}
}

/// Per class, what one component's states and internal steps show.
struct Tally {
	/// States enabling it.
	enabled: Vec<u32>,
	/// Whether a step inside takes it.
	taken: Vec<bool>,
	/// The last state counted as enabling it.
	last: Vec<Option<u32>>,
	/// The classes seen, to clear.
	touched: Vec<Class>,
}

impl Tally {
	fn new(classes: usize) -> Self {
		Self {
			enabled: vec![0; classes],
			taken: vec![false; classes],
			last: vec![None; classes],
			touched: Vec::new(),
		}
	}

	fn count<M: Fair>(&mut self, graph: &Graph<'_, M, impl Matching<M>>, scc: &[u32], g: u32, group: &[Option<u32>]) {
		for &s in scc {
			for e in graph.out(s) {
				let Edge { to, class: Some(class) } = graph.edges[e] else {
					continue;
				};
				let c = class.index();
				if self.last[c].is_none() {
					self.touched.push(class);
				}
				if self.last[c] != Some(s) {
					self.last[c] = Some(s);
					self.enabled[c] += 1;
				}
				self.taken[c] |= group[to as usize] == Some(g);
			}
		}
	}

	fn clear(&mut self) {
		for c in self.touched.drain(..) {
			self.enabled[c.index()] = 0;
			self.taken[c.index()] = false;
			self.last[c.index()] = None;
		}
	}
}

/// Tarjan's strongly connected components, iteratively, over one group's states.
struct Tarjan {
	index: Vec<Option<u32>>,
	low: Vec<u32>,
	on_stack: Vec<bool>,
	stack: Vec<u32>,
	/// Each open state and its next edge to follow.
	calls: Vec<(u32, usize)>,
	counter: u32,
}

impl Tarjan {
	fn new(n: usize) -> Self {
		Self {
			index: vec![None; n],
			low: vec![0; n],
			on_stack: vec![false; n],
			stack: Vec::new(),
			calls: Vec::new(),
			counter: 0,
		}
	}

	/// The components of `set`, whose states are all in group `id`, along edges inside it:
	/// their states one after another, and where each ends.
	fn run<M: Fair>(
		&mut self,
		graph: &Graph<'_, M, impl Matching<M>>,
		set: &[u32],
		id: u32,
		group: &[Option<u32>],
	) -> (Vec<u32>, Vec<usize>) {
		for &s in set {
			self.index[s as usize] = None;
		}
		self.counter = 0;
		let mut states = Vec::with_capacity(set.len());
		let mut ends = Vec::new();
		for &root in set {
			if self.index[root as usize].is_some() {
				continue;
			}
			self.open(root, graph);
			while let Some(&(v, pos)) = self.calls.last() {
				let v = v as usize;
				if pos < graph.offsets[v + 1] {
					self.calls.last_mut().expect("nonempty").1 += 1;
					let w = graph.edges[pos].to;
					if group[w as usize] != Some(id) {
						continue;
					}
					match self.index[w as usize] {
						None => self.open(w, graph),
						Some(index) if self.on_stack[w as usize] => self.low[v] = self.low[v].min(index),
						Some(_) => {}
					}
					continue;
				}
				self.calls.pop();
				if let Some(&(u, _)) = self.calls.last() {
					self.low[u as usize] = self.low[u as usize].min(self.low[v]);
				}
				if Some(self.low[v]) == self.index[v] {
					// The component is the stack from `v` up.
					let at = self
						.stack
						.iter()
						.rposition(|&w| w as usize == v)
						.expect("v is on the stack");
					for w in self.stack.drain(at..) {
						self.on_stack[w as usize] = false;
						states.push(w);
					}
					ends.push(states.len());
				}
			}
		}
		(states, ends)
	}

	fn open<M: Fair>(&mut self, v: u32, graph: &Graph<'_, M, impl Matching<M>>) {
		self.index[v as usize] = Some(self.counter);
		self.low[v as usize] = self.counter;
		self.counter += 1;
		self.stack.push(v);
		self.on_stack[v as usize] = true;
		self.calls.push((v, graph.offsets[v as usize]));
	}
}

#[cfg(test)]
mod tests {
	use std::rc::Rc;

	use super::*;
	use crate::tests::{Colliding, violation};
	use crate::{Disabled, Machine, checker};

	/// A fair class of [`Walk`] steps, carrying its strength.
	#[derive(Clone, Debug, PartialEq, Eq, Hash)]
	enum Promise {
		Weak(u8),
		Strong(u8),
	}

	type WalkStep = (u8, u8, Option<Promise>);

	/// A directed graph whose events are its steps, each with the promise it carries.
	struct Spec {
		nodes: u8,
		steps: Vec<WalkStep>,
	}

	/// A walk along a [`Spec`]; only the node is the state.
	#[derive(Clone)]
	struct Walk {
		at: u8,
		spec: Rc<Spec>,
	}

	impl fmt::Debug for Walk {
		fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
			write!(f, "{}", self.at)
		}
	}

	impl PartialEq for Walk {
		fn eq(&self, other: &Self) -> bool {
			self.at == other.at
		}
	}

	impl Eq for Walk {}

	impl Hash for Walk {
		fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
			self.at.hash(state);
		}
	}

	impl Machine for Walk {
		/// The step's index in the spec.
		type Event = usize;
		type Output = usize;

		fn step(&mut self, step: usize, out: &mut Vec<usize>) -> Result<(), Disabled> {
			let (from, to, _) = self.spec.steps[step];
			if from != self.at {
				return Err(Disabled);
			}
			self.at = to;
			out.push(step);
			Ok(())
		}
	}

	impl Explore for Walk {
		fn events(&self, out: &mut Vec<usize>) {
			out.extend(0..self.spec.steps.len());
		}

		fn quiet(&self) -> Result<(), &'static str> {
			Ok(())
		}
	}

	impl Fair for Walk {
		type Class = Promise;

		fn fairness(&self, step: &usize) -> Option<Promise> {
			self.spec.steps[*step].2.clone()
		}

		fn strong(class: &Promise) -> bool {
			matches!(class, Promise::Strong(_))
		}
	}

	impl Fair for Colliding {
		type Class = ();

		fn fairness(&self, _: &u8) -> Option<()> {
			Some(())
		}

		fn strong((): &()) -> bool {
			false
		}
	}

	fn walk(nodes: u8, steps: &[WalkStep]) -> Walk {
		Walk {
			at: 0,
			spec: Rc::new(Spec {
				nodes,
				steps: steps.to_vec(),
			}),
		}
	}

	/// Whether `bit` is in the set `mask`.
	fn has(mask: u64, bit: u8) -> bool {
		mask >> bit & 1 == 1
	}

	/// A property over node sets: the nodes each predicate holds at, or for `StepsSettle` the
	/// steps `from * 8 + to` it fails on.
	#[derive(Clone, Copy, Debug)]
	enum Prop {
		Eventually(u64),
		Settles(u64),
		LeadsTo(u64, u64),
		StepsSettle(u64),
	}

	impl Prop {
		fn property(self) -> Property<Walk> {
			match self {
				Prop::Eventually(p) => Property::eventually("prop", move |w: &Walk| has(p, w.at)),
				Prop::Settles(p) => Property::settles("prop", move |w: &Walk| has(p, w.at)),
				Prop::LeadsTo(p, q) => {
					Property::leads_to("prop", move |w: &Walk| has(p, w.at), move |w: &Walk| has(q, w.at))
				}
				Prop::StepsSettle(bad) => {
					Property::steps_settle("prop", move |a: &Walk, b: &Walk| !has(bad, a.at * 8 + b.at))
				}
			}
		}
	}

	/// The steps that change the node; the rest stutter.
	fn moves(spec: &Spec) -> impl Iterator<Item = &WalkStep> {
		spec.steps.iter().filter(|(from, to, _)| from != to)
	}

	/// The nodes reachable from `from` through nodes in `within`, with their distances.
	fn distances(spec: &Spec, from: u8, within: u64) -> Vec<Option<usize>> {
		let mut dist = vec![None; spec.nodes as usize];
		if !has(within, from) {
			return dist;
		}
		dist[from as usize] = Some(0);
		let mut queue = VecDeque::from([from]);
		while let Some(u) = queue.pop_front() {
			for &(a, b, _) in moves(spec) {
				if a == u && has(within, b) && dist[b as usize].is_none() {
					dist[b as usize] = Some(dist[u as usize].expect("queued") + 1);
					queue.push_back(b);
				}
			}
		}
		dist
	}

	/// Whether `class` is owed a step by a behavior visiting `nodes` infinitely often.
	fn owed(spec: &Spec, class: &Promise, nodes: &[u8]) -> bool {
		let mut enabled = nodes
			.iter()
			.map(|&s| moves(spec).any(|(a, _, c)| *a == s && c.as_ref() == Some(class)));
		match class {
			Promise::Weak(_) => enabled.all(|e| e),
			Promise::Strong(_) => enabled.any(|e| e),
		}
	}

	/// The shortest stem of a lasso breaking `prop`, by trying every set of nodes a behavior
	/// could visit forever, taking every step among them, or `None` if every fair behavior
	/// keeps it.
	fn oracle(spec: &Spec, prop: Prop) -> Option<usize> {
		let all = (1u64 << spec.nodes) - 1;
		let (region, starts): (u64, Vec<(u8, usize)>) = match prop {
			Prop::Eventually(p) => (all & !p, vec![(0, 0)]),
			Prop::Settles(_) | Prop::StepsSettle(_) => (all, vec![(0, 0)]),
			Prop::LeadsTo(p, q) => {
				let depth = distances(spec, 0, all);
				let starts = (0..spec.nodes)
					.filter(|&s| has(p, s) && !has(q, s))
					.filter_map(|s| depth[s as usize].map(|d| (s, d)))
					.collect();
				(all & !q, starts)
			}
		};
		let mut best: Option<usize> = None;
		for set in 1..=all {
			if set & !region != 0 {
				continue;
			}
			let nodes: Vec<u8> = (0..spec.nodes).filter(|&s| has(set, s)).collect();
			let inside = |&&(a, b, _): &&WalkStep| has(set, a) && has(set, b);
			let fair = moves(spec).filter_map(|(_, _, c)| c.as_ref()).all(|class| {
				!owed(spec, class, &nodes) || moves(spec).filter(inside).any(|(_, _, c)| c.as_ref() == Some(class))
			});
			let connected = nodes.iter().all(|&s| {
				let dist = distances(spec, s, set);
				nodes.iter().all(|&t| dist[t as usize].is_some())
			});
			let breaks = match prop {
				Prop::Eventually(_) | Prop::LeadsTo(..) => true,
				Prop::Settles(p) => set & !p != 0,
				Prop::StepsSettle(bad) => moves(spec).filter(inside).any(|&(a, b, _)| has(bad, a * 8 + b)),
			};
			if !fair || !connected || !breaks {
				continue;
			}
			for &(start, depth) in &starts {
				let dist = distances(spec, start, region);
				if let Some(d) = nodes.iter().filter_map(|&s| dist[s as usize]).min() {
					best = Some(best.map_or(depth + d, |b| b.min(depth + d)));
				}
			}
		}
		best
	}

	/// Check a lasso against the machine alone: it replays, its cycle closes, its cycle is
	/// fair, and it breaks `prop`.
	fn validate(init: &Walk, prop: Prop, violation: &Violation<Walk>) {
		let spec = &init.spec;
		let cycle = violation.cycle.as_ref().expect("a lasso");
		let mut at = init.clone();
		assert_eq!(violation.trace.init, at);
		let mut path = vec![at.at];
		for step in violation.trace.steps.iter().chain(cycle) {
			let mut outputs = Vec::new();
			at.step(step.event, &mut outputs).expect("replays");
			assert_eq!(at, step.state);
			assert_eq!(outputs, step.outputs);
			path.push(at.at);
		}
		let stem = violation.trace.steps.len();
		assert_eq!(at.at, path[stem], "the cycle closes");

		let looped = &path[stem..];
		let taken: Vec<&WalkStep> = cycle
			.iter()
			.map(|step| &spec.steps[step.event])
			.filter(|(a, b, _)| a != b)
			.collect();
		for class in moves(spec).filter_map(|(_, _, c)| c.as_ref()) {
			let starved = owed(spec, class, looped) && !taken.iter().any(|(_, _, c)| c.as_ref() == Some(class));
			assert!(!starved, "{class:?} starved");
		}

		match prop {
			Prop::Eventually(p) => assert!(path.iter().all(|&s| !has(p, s))),
			Prop::Settles(p) => assert!(looped.iter().any(|&s| !has(p, s))),
			Prop::LeadsTo(p, q) => {
				assert!(looped.iter().all(|&s| !has(q, s)));
				let answered = path.iter().rposition(|&s| has(q, s)).map_or(0, |i| i + 1);
				assert!(path[answered..].iter().any(|&s| has(p, s)), "a trigger left unanswered");
			}
			Prop::StepsSettle(bad) => assert!(taken.iter().any(|(a, b, _)| has(bad, a * 8 + b))),
		}
	}

	/// Check `prop` on `init` with both fingerprint and exact matching, which must agree,
	/// validating any lasso, and return its stem and cycle as nodes.
	fn run(init: &Walk, prop: Prop) -> Option<(Vec<u8>, Vec<u8>)> {
		let fingerprint = lasso(checker(init.clone()), init, prop);
		let exact = lasso(checker(init.clone()).exact(), init, prop);
		assert_eq!(exact, fingerprint, "exact matching disagrees on {prop:?}");
		fingerprint
	}

	fn lasso(checker: Checker<Walk>, init: &Walk, prop: Prop) -> Option<(Vec<u8>, Vec<u8>)> {
		let result = checker.live(&[prop.property()]);
		if result.is_ok() {
			return None;
		}
		let violation = violation(result);
		validate(init, prop, &violation);
		let nodes = |steps: &[Step<Walk>]| steps.iter().map(|step| step.state.at).collect();
		Some((
			nodes(&violation.trace.steps),
			nodes(violation.cycle.as_ref().expect("a lasso")),
		))
	}

	const W: Option<Promise> = Some(Promise::Weak(0));
	const S: Option<Promise> = Some(Promise::Strong(0));

	#[test]
	fn weak_fairness_forbids_stopping() {
		let at_one = Prop::Eventually(0b10);
		// Unpromised, the walk may stop at 0 forever.
		assert_eq!(run(&walk(2, &[(0, 1, None)]), at_one), Some((vec![], vec![])));
		assert_eq!(run(&walk(2, &[(0, 1, W)]), at_one), None);
	}

	#[test]
	fn strong_fairness_outlasts_flapping_where_weak_starves() {
		// 0 and 1 flap; only 1 may step to 2, so the step is enabled every other state.
		let flap = |fair| walk(3, &[(0, 1, Some(Promise::Weak(1))), (1, 0, None), (1, 2, fair)]);
		let at_two = Prop::Eventually(0b100);
		assert_eq!(run(&flap(W), at_two), Some((vec![], vec![1, 0])));
		assert_eq!(run(&flap(S), at_two), None);
	}

	#[test]
	fn strong_fairness_keeps_the_subcycle_that_never_enables_it() {
		// 1 enables the strongly fair exit to 2; 0 and 3 cycle on a weakly fair class without
		// ever enabling it, so that livelock survives once 1 is pruned.
		let init = walk(
			4,
			&[
				(0, 1, None),
				(1, 0, None),
				(1, 2, S),
				(0, 3, Some(Promise::Weak(1))),
				(3, 0, Some(Promise::Weak(1))),
			],
		);
		assert_eq!(run(&init, Prop::Eventually(0b100)), Some((vec![], vec![3, 0])));
	}

	#[test]
	fn reports_a_flapping_choice_that_never_settles() {
		// A relay fed through 0 or 2 keeps switching, unfed at 1 and 3, as WarmSettle's
		// `Pick` livelock does; both steps are the system's own, so weakly fair.
		let react = Some(Promise::Weak(0));
		let deliver = Some(Promise::Weak(1));
		let flap = walk(
			4,
			&[
				(0, 1, react.clone()),
				(1, 2, deliver.clone()),
				(2, 3, react),
				(3, 0, deliver),
			],
		);
		let fed = Prop::Settles(0b0101);
		assert_eq!(run(&flap, fed), Some((vec![], vec![1, 2, 3, 0])));
		// Each switch changes the route, so the routes never settle either.
		let switch = Prop::StepsSettle(1 << 1 | 1 << (2 * 8 + 3));
		assert_eq!(run(&flap, switch), Some((vec![], vec![1, 2, 3, 0])));

		// Once fed through 2 the relay stays.
		let settled = walk(4, &[(0, 1, Some(Promise::Weak(0))), (1, 2, Some(Promise::Weak(1)))]);
		assert_eq!(run(&settled, fed), None);
		assert_eq!(run(&settled, switch), None);
	}

	#[test]
	fn leads_to_reports_a_shortest_stem_to_the_trigger() {
		// 1 and 3 trigger, and 2 answers.
		let answered = walk(4, &[(0, 1, W), (1, 2, Some(Promise::Weak(1))), (2, 3, W), (3, 2, W)]);
		assert_eq!(run(&answered, Prop::LeadsTo(0b1010, 0b100)), None);
		// An unpromised step to the dead end 3 leaves 1 unanswered; stopping at 1 is unfair.
		let detour = walk(4, &[(0, 1, W), (1, 2, Some(Promise::Weak(1))), (1, 3, None)]);
		assert_eq!(run(&detour, Prop::LeadsTo(0b10, 0b100)), Some((vec![1, 3], vec![])));
		// `[]<>Q`, no livelock away from 2: the answer keeps coming back, unless the walk
		// may stop at 3.
		assert_eq!(run(&answered, Prop::LeadsTo(0b1111, 0b100)), None);
		assert_eq!(run(&detour, Prop::LeadsTo(0b1111, 0b100)), Some((vec![1, 3], vec![])));
	}

	#[test]
	fn checks_rules_before_properties() {
		#[derive(Clone, Debug, PartialEq, Eq, Hash)]
		struct Capped(u8);

		impl Machine for Capped {
			type Event = ();
			type Output = ();

			fn step(&mut self, (): (), _: &mut Vec<()>) -> Result<(), Disabled> {
				self.0 += 1;
				Ok(())
			}

			fn invariant(&self) -> Result<(), &'static str> {
				if self.0 > 2 { Err("cap") } else { Ok(()) }
			}
		}

		impl Explore for Capped {
			fn events(&self, out: &mut Vec<()>) {
				out.push(());
			}
		}

		impl Fair for Capped {
			type Class = ();

			fn fairness(&self, (): &()) -> Option<()> {
				None
			}

			fn strong((): &()) -> bool {
				false
			}
		}

		// The predicates assume the invariant, as a property may, so they never see 3.
		let within = |c: &Capped| {
			assert!(c.0 <= 2, "saw a state breaking the invariant");
			false
		};
		let properties = [
			Property::eventually("never", within),
			Property::steps_settle("still", move |a, b| within(a) || within(b)),
		];
		let violation = violation(checker(Capped(0)).live(&properties));
		assert_eq!(violation.rule, "cap");
		assert!(violation.cycle.is_none());
	}

	#[test]
	fn exact_matching_finds_a_cycle_through_a_hash_collision() {
		let init = Colliding { at: 0, exit: false };
		let at_one = [Property::eventually("AtOne", |c: &Colliding| c.at == 1)];
		let violation = violation(checker(init.clone()).exact().live(&at_one));
		assert_eq!(violation.rule, "AtOne");
		assert!(violation.trace.steps.is_empty());
		let cycle = violation.cycle.expect("a lasso");
		assert_eq!(cycle.iter().map(|step| step.state.at).collect::<Vec<_>>(), [2, 0]);

		// A fingerprint merges 2 into 1, so the cycle through 2 goes unseen.
		let stats = checker(init).live(&at_one).unwrap();
		assert_eq!(stats.distinct, 2);
	}

	#[test]
	fn live_stops_at_a_bound() {
		let ring = walk(3, &[(0, 1, W), (1, 2, W), (2, 0, W)]);
		let Err(Error::Exceeded(exceeded)) = checker(ring).max_states(2).live(&[Prop::Eventually(0b100).property()])
		else {
			panic!("expected the bound exceeded");
		};
		assert_eq!(exceeded.bound, crate::Bound::States(2));
		assert_eq!(exceeded.trace.steps.len(), 2);
	}

	/// Random graphs of up to six nodes, every property kind, against [`oracle`].
	#[test]
	fn matches_brute_force_on_random_graphs() {
		let mut seed = 0x9e37_79b9_7f4a_7c15u64;
		let mut next = move |bound: u64| {
			seed ^= seed << 13;
			seed ^= seed >> 7;
			seed ^= seed << 17;
			seed % bound
		};
		let mut broken = 0;
		let cases = 10_000;
		for _ in 0..cases {
			let nodes = 1 + next(6) as u8;
			let steps: Vec<WalkStep> = (0..next(11))
				.map(|_| {
					let class = match next(5) {
						0 | 1 => None,
						2 => Some(Promise::Weak(next(2) as u8)),
						3 => Some(Promise::Strong(next(2) as u8)),
						_ => Some(Promise::Weak(9)),
					};
					(next(u64::from(nodes)) as u8, next(u64::from(nodes)) as u8, class)
				})
				.collect();
			let init = walk(nodes, &steps);
			let prop = match next(4) {
				0 => Prop::Eventually(next(1 << nodes)),
				1 => Prop::Settles(next(1 << nodes)),
				2 => Prop::LeadsTo(next(1 << nodes), next(1 << nodes)),
				_ => Prop::StepsSettle(next(1 << 48)),
			};
			let expected = oracle(&init.spec, prop);
			let got = run(&init, prop).map(|(stem, _)| stem.len());
			assert_eq!(got, expected, "{prop:?} on {steps:?}");
			broken += usize::from(got.is_some());
		}
		// Both outcomes are well represented.
		assert!(
			(cases / 4..cases * 3 / 4).contains(&broken),
			"{broken} of {cases} broken"
		);
	}
}
