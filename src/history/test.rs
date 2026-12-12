//! The history search checked two independent ways: against a brute-force enumeration of
//! every event sequence over a small alphabet, and against the graph checker on a machine
//! whose state is the full history. Graph machines that merge equal observations or check a
//! history twice show the comparisons catch both. On several threads, it must report exactly
//! what one thread does, however the threads finish.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use super::*;
use crate::{Error, Explore, Machine, checker};

/// A history model the tests can also ask for a goal, and for a key a broken checker would
/// merge equal observations by.
trait Probe: History<Event = u8> {
	fn goal(&self, observation: &Self::Observation) -> bool;

	fn key(&self, observation: &Self::Observation) -> u64;
}

fn splitmix(mut z: u64) -> u64 {
	z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
	z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
	z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
	z ^ (z >> 31)
}

/// A number drawn from `seed`, `history`, and what it is for.
fn draw(seed: u64, history: &[u8], salt: u8) -> u64 {
	let mut x = splitmix(seed ^ u64::from(salt) << 56);
	for &event in history {
		x = splitmix(x ^ (u64::from(event) + 1));
	}
	splitmix(x ^ history.len() as u64)
}

const ALPHABET: u8 = 3;

/// A model drawn from a seed: which events each history offers, in which order and with which
/// repeated, which extensions it refuses, and what each observes, all follow from hashing it.
struct Tiny {
	seed: u64,
}

/// What a [`Tiny`] history observes, with no derives: the search may not clone, compare, or
/// hash it.
struct Seen {
	/// Few classes, so many histories observe the same.
	class: u64,
	bad: bool,
	odd: bool,
	goal: bool,
}

impl History for Tiny {
	type Event = u8;
	type Observation = Seen;

	fn events(&self, history: &[u8], out: &mut Vec<u8>) {
		out.extend((0..ALPHABET).filter(|&event| !draw(self.seed, history, event).is_multiple_of(4)));
		if draw(self.seed, history, 10).is_multiple_of(2) {
			out.reverse();
		}
		if let Some(&first) = out.first()
			&& draw(self.seed, history, 11).is_multiple_of(3)
		{
			out.push(first);
		}
	}

	fn replay(&self, history: &[u8]) -> Result<Seen, Disabled> {
		if !history.is_empty() && draw(self.seed, history, 20).is_multiple_of(3) {
			return Err(Disabled);
		}
		Ok(Seen {
			class: draw(self.seed, history, 30) % 3,
			bad: draw(self.seed, history, 31).is_multiple_of(7),
			odd: draw(self.seed, history, 32).is_multiple_of(11),
			goal: draw(self.seed, history, 33).is_multiple_of(5),
		})
	}

	fn invariant(&self, seen: &Seen) -> Result<(), &'static str> {
		match seen {
			Seen { bad: true, .. } => Err("Bad"),
			Seen { odd: true, .. } => Err("Odd"),
			_ => Ok(()),
		}
	}
}

impl Probe for Tiny {
	fn goal(&self, seen: &Seen) -> bool {
		seen.goal
	}

	fn key(&self, seen: &Seen) -> u64 {
		seen.class
	}
}

/// What a search asked of a [`Recorded`] model.
#[derive(Debug, Default)]
struct Log {
	/// Each history replayed, how many times, and whether it was accepted.
	replays: BTreeMap<Vec<u8>, (usize, bool)>,
	/// `invariant` calls.
	invariants: usize,
}

/// `model`, logging every replay and invariant check into a log the test keeps.
struct Recorded<P> {
	model: P,
	log: Arc<Mutex<Log>>,
}

impl<P: Probe> Recorded<P> {
	fn new(model: P) -> (Self, Arc<Mutex<Log>>) {
		let log = Arc::default();
		(
			Self {
				model,
				log: Arc::clone(&log),
			},
			log,
		)
	}
}

/// The log of a search that has dropped its model.
fn unwrap(log: Arc<Mutex<Log>>) -> Log {
	let log = Arc::try_unwrap(log).expect("the search dropped the model");
	log.into_inner().expect("no replay panicked")
}

impl<P: Probe> History for Recorded<P> {
	type Event = u8;
	type Observation = P::Observation;

	fn events(&self, history: &[u8], out: &mut Vec<u8>) {
		self.model.events(history, out);
	}

	fn replay(&self, history: &[u8]) -> Result<P::Observation, Disabled> {
		let result = self.model.replay(history);
		let mut log = self.log.lock().unwrap();
		log.replays.entry(history.to_vec()).or_insert((0, result.is_ok())).0 += 1;
		result
	}

	fn invariant(&self, observation: &P::Observation) -> Result<(), &'static str> {
		self.log.lock().unwrap().invariants += 1;
		self.model.invariant(observation)
	}
}

impl<P: Probe> Probe for Recorded<P> {
	fn goal(&self, observation: &P::Observation) -> bool {
		self.model.goal(observation)
	}

	fn key(&self, observation: &P::Observation) -> u64 {
		self.model.key(observation)
	}
}

/// What a fresh replay says of an accepted history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Judged {
	invariant: Result<(), &'static str>,
	goal: bool,
}

/// What every event sequence up to a depth says of a model, found by trying each sequence
/// over the alphabet from scratch, with no tree.
#[derive(Debug)]
struct Oracle {
	accepted: BTreeMap<Vec<u8>, Judged>,
	/// Each history whose last event its prefix offers and the model refuses.
	refused: BTreeSet<Vec<u8>>,
	/// Each accepted history shorter than the depth that no event extends.
	deadlocks: BTreeSet<Vec<u8>>,
}

impl Oracle {
	fn new<P: Probe>(model: &P, depth: usize) -> Self {
		let mut sequences = vec![Vec::new()];
		let mut last = sequences.clone();
		for _ in 0..depth {
			last = (last.iter())
				.flat_map(|sequence: &Vec<u8>| (0..ALPHABET).map(move |event| [&sequence[..], &[event]].concat()))
				.collect();
			sequences.extend(last.iter().cloned());
		}
		let offered = |history: &[u8], event: u8| {
			let mut out = Vec::new();
			model.events(history, &mut out);
			out.contains(&event)
		};
		let mut oracle = Self {
			accepted: BTreeMap::new(),
			refused: BTreeSet::new(),
			deadlocks: BTreeSet::new(),
		};
		for sequence in &sequences {
			// Every shorter prefix offers its next event and replays.
			let reaches = (1..sequence.len())
				.all(|n| offered(&sequence[..n - 1], sequence[n - 1]) && model.replay(&sequence[..n]).is_ok());
			let last_offered = sequence
				.split_last()
				.is_none_or(|(&event, prefix)| offered(prefix, event));
			if !reaches || !last_offered {
				continue;
			}
			match model.replay(sequence) {
				Ok(observation) => {
					let judged = Judged {
						invariant: model.invariant(&observation),
						goal: model.goal(&observation),
					};
					oracle.accepted.insert(sequence.clone(), judged);
				}
				Err(Disabled) => {
					assert!(!sequence.is_empty(), "the empty history replays");
					oracle.refused.insert(sequence.clone());
				}
			}
		}
		for history in oracle.accepted.keys() {
			let extended = (0..ALPHABET).any(|event| oracle.accepted.contains_key(&[&history[..], &[event]].concat()));
			if history.len() < depth && !extended {
				oracle.deadlocks.insert(history.clone());
			}
		}
		oracle
	}

	fn deepest(&self) -> usize {
		self.accepted.keys().map(Vec::len).max().expect("the empty history")
	}

	fn shortest(&self, mut holds: impl FnMut(&Vec<u8>, &Judged) -> bool) -> Option<usize> {
		(self.accepted.iter())
			.filter(|(history, judged)| holds(history, judged))
			.map(|(history, _)| history.len())
			.min()
	}

	/// Whether `check` returned what the sequences say: a pass covering every accepted
	/// history, or a shortest broken invariant, else a shortest deadlock, whose events a fresh
	/// replay breaks.
	fn expect_check<P: Probe>(&self, model: &P, got: &Result<Stats, Broken<u8>>) -> Result<(), String> {
		let invariant = self.shortest(|_, judged| judged.invariant.is_err());
		let deadlock = self.shortest(|history, _| self.deadlocks.contains(history));
		let want = match (invariant, deadlock) {
			(None, None) => {
				let Ok(stats) = got else {
					return Err(format!("expected a pass, got {got:?}"));
				};
				let want = (self.accepted.len(), self.deepest());
				if (stats.distinct, stats.depth) != want {
					return Err(format!("expected {want:?} histories and depth, got {stats:?}"));
				}
				return Ok(());
			}
			(Some(invariant), deadlock) if deadlock.is_none_or(|deadlock| invariant <= deadlock) => (invariant, false),
			(_, Some(deadlock)) => (deadlock, true),
			(Some(_), None) => unreachable!("an invariant alone breaks first"),
		};
		let Err(broken) = got else {
			return Err(format!("expected a broken rule at {want:?}, got {got:?}"));
		};
		if broken.events.len() != want.0 {
			return Err(format!("not a shortest history: {broken:?}, want {want:?}"));
		}
		let breaks = match (model.replay(&broken.events), want.1) {
			(Ok(_), true) => broken.rule == "Deadlock" && self.deadlocks.contains(&broken.events),
			(Ok(observation), false) => model.invariant(&observation) == Err(broken.rule),
			(Err(Disabled), _) => false,
		};
		if !breaks || !self.accepted.contains_key(&broken.events) {
			return Err(format!("{broken:?} does not break its rule"));
		}
		Ok(())
	}

	/// Whether `find` returned a shortest history its goal holds of, or exhaustion once there
	/// is none.
	fn expect_find<P: Probe>(&self, model: &P, got: &Result<Vec<u8>, Unreached>) -> Result<(), String> {
		match (self.shortest(|_, judged| judged.goal), got) {
			(None, Err(Unreached { stats })) => {
				let want = (self.accepted.len(), self.deepest());
				if (stats.distinct, stats.depth) != want {
					return Err(format!("expected {want:?} histories and depth, got {stats:?}"));
				}
				Ok(())
			}
			(Some(len), Ok(events)) => {
				let holds = model.replay(events).is_ok_and(|observation| model.goal(&observation));
				if events.len() != len || !holds || !self.accepted.contains_key(events) {
					return Err(format!("{events:?} is not a shortest witness of {len} events"));
				}
				Ok(())
			}
			(want, got) => Err(format!("expected a witness of {want:?} events, got {got:?}")),
		}
	}

	/// Whether a search that covered every history replayed exactly the accepted and refused
	/// histories, each once.
	fn expect_coverage(&self, log: &Log) -> Result<(), String> {
		let mut errors = Vec::new();
		let accepted: BTreeSet<_> = (log.replays.iter())
			.filter(|(_, (_, ok))| *ok)
			.map(|(h, _)| h)
			.collect();
		let refused: BTreeSet<_> = (log.replays.iter())
			.filter(|(_, (_, ok))| !*ok)
			.map(|(h, _)| h)
			.collect();
		let missing: Vec<_> = (self.accepted.keys()).filter(|h| !accepted.contains(h)).collect();
		let extra: Vec<_> = accepted.iter().filter(|h| !self.accepted.contains_key(**h)).collect();
		let unrefused: Vec<_> = self.refused.iter().filter(|h| !refused.contains(h)).collect();
		let wrongly: Vec<_> = refused.iter().filter(|h| !self.refused.contains(**h)).collect();
		let twice: Vec<_> = (log.replays.iter())
			.filter(|(_, (n, _))| *n > 1)
			.map(|(h, _)| h)
			.collect();
		for (what, list) in [
			("missing", format!("{missing:?}")),
			("extra", format!("{extra:?}")),
			("refusals not seen", format!("{unrefused:?}")),
			("refusals not expected", format!("{wrongly:?}")),
			("replayed twice", format!("{twice:?}")),
		] {
			if list != "[]" {
				errors.push(format!("{what}: {list}"));
			}
		}
		if errors.is_empty() {
			Ok(())
		} else {
			Err(errors.join("; "))
		}
	}
}

/// How a [`Graphed`] machine tells states apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Variant {
	/// By the full history: the exact graph equivalent of the history search.
	Exact,
	/// By observation, merging histories that observe the same.
	Merge,
	/// By the full history, but replaying it again to check the invariant.
	Twice,
}

/// A [`Probe`] as a graph machine whose state is the history, with the depth in its events
/// and quiet rule.
struct Graphed<P> {
	model: Rc<P>,
	depth: usize,
	variant: Variant,
	history: Vec<u8>,
	invariant: Result<(), &'static str>,
	goal: bool,
	key: u64,
}

impl<P: Probe> Graphed<P> {
	fn new(model: Rc<P>, depth: usize, variant: Variant) -> Self {
		let observation = model.replay(&[]).expect("the empty history replays");
		let mut root = Self {
			model,
			depth,
			variant,
			history: Vec::new(),
			invariant: Ok(()),
			goal: false,
			key: 0,
		};
		root.observe(&observation);
		root
	}

	fn observe(&mut self, observation: &P::Observation) {
		if self.variant != Variant::Twice {
			self.invariant = self.model.invariant(observation);
		}
		self.goal = self.model.goal(observation);
		self.key = self.model.key(observation);
	}

	fn identity(&self) -> (Option<&[u8]>, u64) {
		match self.variant {
			Variant::Merge => (None, self.key),
			Variant::Exact | Variant::Twice => (Some(self.history.as_slice()), 0),
		}
	}
}

impl<P> Clone for Graphed<P> {
	fn clone(&self) -> Self {
		Self {
			model: Rc::clone(&self.model),
			history: self.history.clone(),
			..*self
		}
	}
}

impl<P: Probe> PartialEq for Graphed<P> {
	fn eq(&self, other: &Self) -> bool {
		self.identity() == other.identity()
	}
}

impl<P: Probe> Eq for Graphed<P> {}

impl<P: Probe> Hash for Graphed<P> {
	fn hash<H: Hasher>(&self, hasher: &mut H) {
		self.identity().hash(hasher);
	}
}

impl<P: Probe> Machine for Graphed<P> {
	type Event = u8;
	type Output = ();

	fn step(&mut self, event: u8, _: &mut Vec<()>) -> Result<(), Disabled> {
		self.history.push(event);
		match self.model.replay(&self.history) {
			Ok(observation) => {
				self.observe(&observation);
				Ok(())
			}
			Err(Disabled) => {
				self.history.pop();
				Err(Disabled)
			}
		}
	}

	fn invariant(&self) -> Result<(), &'static str> {
		match self.variant {
			Variant::Twice => {
				let observation = self.model.replay(&self.history).expect("an accepted history replays");
				self.model.invariant(&observation)
			}
			Variant::Exact | Variant::Merge => self.invariant,
		}
	}
}

impl<P: Probe> Explore for Graphed<P> {
	fn events(&self, out: &mut Vec<u8>) {
		if self.history.len() < self.depth {
			self.model.events(&self.history, out);
		}
	}

	fn quiet(&self) -> Result<(), &'static str> {
		if self.history.len() < self.depth {
			Err("Deadlock")
		} else {
			Ok(())
		}
	}
}

/// A graph check of `model` as a [`Graphed`] machine, as `check` returns it.
fn graph_check<P: Probe>(model: P, depth: usize, variant: Variant) -> (Result<Stats, Broken<u8>>, Arc<Mutex<Log>>) {
	let (model, log) = Recorded::new(model);
	let result = match checker(Graphed::new(Rc::new(model), depth, variant)).exact().check() {
		Ok(stats) => Ok(stats),
		Err(Error::Violation(violation)) => Err(Broken {
			rule: violation.rule,
			events: violation.trace.events,
		}),
		Err(Error::Exceeded(_)) => unreachable!("unbounded"),
	};
	(result, log)
}

fn graph_find<P: Probe>(model: P, depth: usize) -> Option<Vec<u8>> {
	let root = Graphed::new(Rc::new(model), depth, Variant::Exact);
	match checker(root).exact().find(|state, _| state.goal) {
		Ok(found) => found.map(|trace| trace.events),
		Err(_) => unreachable!("unbounded"),
	}
}

fn check<P: Probe>(model: P, depth: usize) -> (Result<Stats, Broken<u8>>, Log) {
	let (model, log) = Recorded::new(model);
	let result = history(model, depth).check();
	(result, unwrap(log))
}

fn find<P: Probe>(model: P, depth: usize) -> (Result<Vec<u8>, Unreached>, Log) {
	let (model, log) = Recorded::new(model);
	let result = history(model, depth).find(|model, observation| model.goal(observation));
	(result, unwrap(log))
}

/// A search of `model` on `threads` threads, each level spread over all of them however few
/// histories it holds.
fn on<H: History + Sync>(model: H, depth: usize, threads: usize) -> Histories<H, Safety>
where
	H::Event: Send + Sync,
{
	Histories {
		model,
		depth,
		searches: Safety {
			threads: NonZeroUsize::new(threads).unwrap(),
			spread: 1,
		},
	}
}

fn check_on<P: Probe + Sync>(model: P, depth: usize, threads: usize) -> (Result<Stats, Broken<u8>>, Log) {
	let (model, log) = Recorded::new(model);
	let result = on(model, depth, threads).check();
	(result, unwrap(log))
}

fn find_on<P: Probe + Sync>(model: P, depth: usize, threads: usize) -> (Result<Vec<u8>, Unreached>, Log) {
	let (model, log) = Recorded::new(model);
	let result = on(model, depth, threads).find(|model, observation| model.goal(observation));
	(result, unwrap(log))
}

/// Whether a `check` replayed what it must: when it passes, exactly the accepted and refused
/// histories and an invariant check for each accepted one, and in any case none twice.
fn expect_checked<P: Probe>(
	oracle: &Oracle,
	model: &P,
	result: &Result<Stats, Broken<u8>>,
	log: &Log,
) -> Result<(), String> {
	oracle.expect_check(model, result)?;
	if result.is_ok() {
		oracle.expect_coverage(log)?;
		if log.invariants != oracle.accepted.len() {
			return Err(format!("{} invariant checks", log.invariants));
		}
	} else if log.replays.values().any(|&(n, _)| n > 1) {
		return Err("replayed twice".to_string());
	}
	Ok(())
}

/// Whether a `find` replayed what it must: when it finds nothing, exactly the accepted and
/// refused histories, in any case none twice, and no rule.
fn expect_found<P: Probe>(
	oracle: &Oracle,
	model: &P,
	result: &Result<Vec<u8>, Unreached>,
	log: &Log,
) -> Result<(), String> {
	oracle.expect_find(model, result)?;
	match result {
		Err(_) => oracle.expect_coverage(log)?,
		Ok(_) if log.replays.values().any(|&(n, _)| n > 1) => return Err("replayed twice".to_string()),
		Ok(_) => {}
	}
	if log.invariants != 0 {
		return Err("find checks no rules".to_string());
	}
	Ok(())
}

const SEEDS: u64 = 1500;

/// What `check` returned, of which the graph checker counts the same: a pass's histories and
/// depth, or the broken rule and its history.
fn summary(result: &Result<Stats, Broken<u8>>) -> Result<(usize, usize), &Broken<u8>> {
	result.as_ref().map(|stats| (stats.distinct, stats.depth))
}

/// A label for the coverage tally.
fn kind(result: &Result<Stats, Broken<u8>>) -> String {
	match result {
		Ok(_) => "pass".to_string(),
		Err(broken) if broken.events.is_empty() => format!("{} at 0", broken.rule),
		Err(broken) => broken.rule.to_string(),
	}
}

/// Every small drawn model at every depth up to three: `check` and `find` report what the
/// enumeration of its sequences says, replay each history at most once and, when they cover
/// every history, exactly the accepted and refused ones, and agree exactly with the graph
/// checker on a machine keyed by the full history.
#[test]
fn verdicts_match_every_small_history() {
	let mut seen = BTreeMap::<String, usize>::new();
	for seed in 0..SEEDS {
		for depth in 0..=3 {
			let oracle = Oracle::new(&Tiny { seed }, depth);
			let context = || format!("seed {seed} depth {depth}: {oracle:?}");
			let tally = |seen: &mut BTreeMap<_, _>, kind: String| *seen.entry(kind).or_insert(0) += 1;
			if oracle.accepted.keys().any(|history| {
				let mut out = Vec::new();
				Tiny { seed }.events(history, &mut out);
				history.len() < depth && out.iter().enumerate().any(|(i, e)| out[..i].contains(e))
			}) {
				tally(&mut seen, "repeated offer".to_string());
			}
			if !oracle.refused.is_empty() {
				tally(&mut seen, "refusal".to_string());
			}

			let (checked, log) = check(Tiny { seed }, depth);
			tally(&mut seen, kind(&checked));
			if let Err(error) = expect_checked(&oracle, &Tiny { seed }, &checked, &log) {
				panic!("check: {error}\n{}", context());
			}
			let (graph, _) = graph_check(Tiny { seed }, depth, Variant::Exact);
			assert_eq!(
				summary(&checked),
				summary(&graph),
				"the graph checker disagrees: {}",
				context()
			);

			let (found, log) = find(Tiny { seed }, depth);
			tally(
				&mut seen,
				match &found {
					Ok(events) if events.is_empty() => "found at 0".to_string(),
					Ok(_) => "found".to_string(),
					Err(_) => "unreached".to_string(),
				},
			);
			if let Err(error) = expect_found(&oracle, &Tiny { seed }, &found, &log) {
				panic!("find: {error}\n{}", context());
			}
			assert_eq!(
				found.ok(),
				graph_find(Tiny { seed }, depth),
				"the graph finder disagrees: {}",
				context()
			);
		}
	}
	for kind in [
		"pass",
		"Bad at 0",
		"Odd at 0",
		"Deadlock at 0",
		"Bad",
		"Odd",
		"Deadlock",
		"found at 0",
		"found",
		"unreached",
		"repeated offer",
		"refusal",
	] {
		assert!(seen.get(kind).is_some_and(|&n| n >= 20), "{kind}: {seen:?}");
	}
}

/// The same comparisons fail a graph search that merges histories observing the same, and
/// one that replays a history again to check it, or replays a repeated offer.
#[test]
fn comparisons_catch_merged_and_rechecked_histories() {
	let (mut merged, mut passes) = (0, 0);
	for seed in 0..SEEDS {
		for depth in 1..=3 {
			let oracle = Oracle::new(&Tiny { seed }, depth);
			let (result, log) = graph_check(Tiny { seed }, depth, Variant::Merge);
			let caught = oracle
				.expect_check(&Tiny { seed }, &result)
				.and_then(|()| match result {
					Ok(_) => oracle.expect_coverage(&log.lock().unwrap()),
					Err(_) => Ok(()),
				});
			merged += usize::from(caught.is_err());

			let (result, log) = graph_check(Tiny { seed }, depth, Variant::Twice);
			if result.is_ok() {
				passes += 1;
				let caught = oracle
					.expect_coverage(&log.lock().unwrap())
					.expect_err("a second replay is caught");
				assert!(caught.contains("replayed twice"), "{caught}");
			}
		}
	}
	assert!(merged >= 100, "merging went unnoticed: {merged}");
	assert!(passes >= 100, "{passes}");

	// The exact graph search replays an offer repeated under one history once each time.
	let (result, log) = graph_check(Offers, 1, Variant::Exact);
	assert!(result.is_ok());
	let caught = Oracle::new(&Offers, 1)
		.expect_coverage(&log.lock().unwrap())
		.expect_err("caught");
	assert_eq!(caught, "replayed twice: [[0], [2]]");
}

/// Two histories observing the same, `[0]` and `[1]`, of which only the second leads to a
/// broken rule, at `[1, 2]`.
struct Fork;

/// The history's length, and whether it is `[1, 2]`.
struct Forked {
	len: usize,
	bad: bool,
}

impl History for Fork {
	type Event = u8;
	type Observation = Forked;

	fn events(&self, history: &[u8], out: &mut Vec<u8>) {
		match history {
			[] => out.extend([0, 1]),
			[0] => out.push(0),
			[1] => out.push(2),
			_ => {}
		}
	}

	fn replay(&self, history: &[u8]) -> Result<Forked, Disabled> {
		Ok(Forked {
			len: history.len(),
			bad: history == [1, 2],
		})
	}

	fn invariant(&self, forked: &Forked) -> Result<(), &'static str> {
		if forked.bad { Err("Bad") } else { Ok(()) }
	}
}

impl Probe for Fork {
	fn goal(&self, forked: &Forked) -> bool {
		forked.bad
	}

	fn key(&self, forked: &Forked) -> u64 {
		forked.len as u64 * 2 + u64::from(forked.bad)
	}
}

#[test]
fn histories_observing_the_same_keep_their_own_futures() {
	let (result, _) = check(Fork, 2);
	assert_eq!(result.unwrap_err().events, [1, 2]);
	assert_eq!(find(Fork, 2).0, Ok(vec![1, 2]));
	let (graph, _) = graph_check(Fork, 2, Variant::Exact);
	assert_eq!(graph.unwrap_err().events, [1, 2]);

	// Merging `[1]` into `[0]` never extends it, so the rule goes unchecked.
	let (merged, _) = graph_check(Fork, 2, Variant::Merge);
	assert!(merged.is_ok());
	assert!(Oracle::new(&Fork, 2).expect_check(&Fork, &merged).is_err());
}

/// One level of offers, repeated and refused: `[2, 0, 2, 1, 0]`, refusing `0`.
struct Offers;

impl History for Offers {
	type Event = u8;
	type Observation = ();

	fn events(&self, _: &[u8], out: &mut Vec<u8>) {
		out.extend([2, 0, 2, 1, 0]);
	}

	fn replay(&self, history: &[u8]) -> Result<(), Disabled> {
		if history == [0] { Err(Disabled) } else { Ok(()) }
	}
}

impl Probe for Offers {
	fn goal(&self, (): &()) -> bool {
		true
	}

	fn key(&self, (): &()) -> u64 {
		0
	}
}

#[test]
fn evaluates_a_repeated_offer_once_at_its_first_position() {
	let (result, log) = check(Offers, 1);
	let stats = result.unwrap();
	assert_eq!(
		(stats.distinct, stats.generated, stats.depth, stats.queue),
		(3, 2, 1, 1)
	);
	let replays: Vec<_> = log.replays.into_iter().collect();
	assert_eq!(
		replays,
		[
			(vec![], (1, true)),
			(vec![0], (1, false)),
			(vec![1], (1, true)),
			(vec![2], (1, true))
		]
	);
	// The first history the goal holds of beyond the empty one is the first offered.
	let first = history(Offers, 1).find(|_, ()| true).unwrap();
	assert!(first.is_empty());
	struct Deeper(Offers);
	impl History for Deeper {
		type Event = u8;
		type Observation = usize;

		fn events(&self, history: &[u8], out: &mut Vec<u8>) {
			self.0.events(history, out);
		}

		fn replay(&self, history: &[u8]) -> Result<usize, Disabled> {
			self.0.replay(history).map(|()| history.len())
		}
	}
	assert_eq!(history(Deeper(Offers), 1).find(|_, len| *len == 1), Ok(vec![2]));
}

/// Three histories of one event: `[0]` leads to a broken rule, `[1]` refuses its first offer
/// and accepts its second, and `[2]` deadlocks where `deadlock` is set.
struct Level {
	deadlock: bool,
}

impl History for Level {
	type Event = u8;
	type Observation = bool;

	fn events(&self, history: &[u8], out: &mut Vec<u8>) {
		match history {
			[] => out.extend([0, 1, 2]),
			[0] => out.extend([5, 6]),
			[1] => out.extend([3, 4, 7]),
			[2] => out.push(8),
			_ => {}
		}
	}

	fn replay(&self, history: &[u8]) -> Result<bool, Disabled> {
		match history {
			[1, 3] => Err(Disabled),
			[2, 8] if self.deadlock => Err(Disabled),
			_ => Ok(history == [0, 5]),
		}
	}

	fn invariant(&self, bad: &bool) -> Result<(), &'static str> {
		if *bad { Err("Bad") } else { Ok(()) }
	}
}

impl Probe for Level {
	fn goal(&self, bad: &bool) -> bool {
		*bad
	}

	fn key(&self, _: &bool) -> u64 {
		0
	}
}

/// Once a child breaks a rule, each later history of its parent's level is offered events
/// only until one is accepted, which shows it is not a deadlock: a shorter deadlock still wins.
#[test]
fn a_shorter_deadlock_later_in_the_level_wins() {
	let (result, log) = check(Level { deadlock: true }, 2);
	assert_eq!(
		result,
		Err(Broken {
			rule: "Deadlock",
			events: vec![2]
		})
	);
	let replayed: Vec<_> = log.replays.keys().cloned().collect();
	// Neither `[0, 6]` nor `[1, 7]` is replayed.
	let want: [&[u8]; 8] = [&[], &[0], &[0, 5], &[1], &[1, 3], &[1, 4], &[2], &[2, 8]];
	assert_eq!(replayed, want);
	assert_eq!(graph_check(Level { deadlock: true }, 2, Variant::Exact).0, result);

	let (result, log) = check(Level { deadlock: false }, 2);
	assert_eq!(
		result,
		Err(Broken {
			rule: "Bad",
			events: vec![0, 5]
		})
	);
	assert_eq!(log.replays.len(), 8);
	assert_eq!(graph_check(Level { deadlock: false }, 2, Variant::Exact).0, result);
	// One event short of the broken rule, the search passes.
	assert!(check(Level { deadlock: false }, 1).0.is_ok());
}

#[test]
fn checks_the_empty_history_at_depth_zero() {
	let (result, log) = check(Offers, 0);
	let stats = result.unwrap();
	assert_eq!(
		(stats.distinct, stats.generated, stats.depth, stats.queue),
		(1, 0, 0, 0)
	);
	assert_eq!(log.replays.len(), 1);
	assert_eq!(history(Offers, 0).find(|_, ()| true), Ok(vec![]));

	struct Broke;
	impl History for Broke {
		type Event = u8;
		type Observation = ();

		fn events(&self, _: &[u8], _: &mut Vec<u8>) {
			unreachable!("nothing is extended at depth zero");
		}

		fn replay(&self, _: &[u8]) -> Result<(), Disabled> {
			Ok(())
		}

		fn invariant(&self, (): &()) -> Result<(), &'static str> {
			Err("Never")
		}
	}
	assert_eq!(
		history(Broke, 0).check(),
		Err(Broken {
			rule: "Never",
			events: vec![]
		})
	);
	let unreached = history(Broke, 0).find(|_, ()| false).unwrap_err();
	assert_eq!(unreached.stats.distinct, 1);
}

#[test]
#[should_panic(expected = "the empty history is disabled")]
fn panics_where_the_empty_history_is_disabled() {
	struct Never;
	impl History for Never {
		type Event = u8;
		type Observation = ();

		fn events(&self, _: &[u8], _: &mut Vec<u8>) {}

		fn replay(&self, _: &[u8]) -> Result<(), Disabled> {
			Err(Disabled)
		}
	}
	let _ = history(Never, 1).check();
}

/// A counter its model caps at `limit`, whose increments never check it.
struct Counter {
	limit: usize,
}

impl History for Counter {
	type Event = ();
	type Observation = usize;

	fn events(&self, _: &[()], out: &mut Vec<()>) {
		out.push(());
	}

	fn replay(&self, history: &[()]) -> Result<usize, Disabled> {
		Ok(history.len())
	}

	fn invariant(&self, count: &usize) -> Result<(), &'static str> {
		if *count > self.limit {
			Err("AtMostLimit")
		} else {
			Ok(())
		}
	}
}

/// A goal reads the model's own configuration to witness a broken rule, and the search goes
/// on past one.
#[test]
fn find_witnesses_a_broken_rule_and_goes_past_it() {
	let broken = history(Counter { limit: 2 }, 5)
		.find(|model, count| model.invariant(count) == Err("AtMostLimit"))
		.unwrap();
	assert_eq!(broken.len(), 3);
	assert_eq!(
		history(Counter { limit: 2 }, 5)
			.find(|_, count| *count == 5)
			.unwrap()
			.len(),
		5
	);
	let unreached = history(Counter { limit: 2 }, 5)
		.find(|_, count| *count == 6)
		.unwrap_err();
	assert_eq!((unreached.stats.distinct, unreached.stats.depth), (6, 5));
	assert_eq!(
		unreached.to_string(),
		"no history reaches the goal: checked 6 histories, the longest of 5 events"
	);

	let broken = history(Counter { limit: 2 }, 5).check().unwrap_err();
	assert_eq!(broken.to_string(), "AtMostLimit broken after 3 events: [(), (), ()]");
	let error: Box<dyn std::error::Error> = Box::new(broken);
	assert!(error.to_string().starts_with("AtMostLimit"));
}

/// Every small drawn model at every depth up to three, on one to eight threads with every
/// level spread over all of them, so each parent is its own claim and every refusal and
/// broken rule falls on a boundary between threads: `check` and `find` report exactly what
/// one thread does, and what the enumeration says, and replay no history twice.
#[test]
fn threads_report_what_one_thread_does() {
	for seed in 0..SEEDS / 3 {
		for depth in 0..=3 {
			let oracle = Oracle::new(&Tiny { seed }, depth);
			let (one, _) = check(Tiny { seed }, depth);
			let (one_found, _) = find(Tiny { seed }, depth);
			for threads in [1, 2, 3, 8] {
				let context = || format!("seed {seed} depth {depth} threads {threads}: {oracle:?}");
				let (checked, log) = check_on(Tiny { seed }, depth, threads);
				assert_eq!(checked, one, "check differs from one thread: {}", context());
				if let Err(error) = expect_checked(&oracle, &Tiny { seed }, &checked, &log) {
					panic!("check: {error}\n{}", context());
				}
				let (found, log) = find_on(Tiny { seed }, depth, threads);
				assert_eq!(found, one_found, "find differs from one thread: {}", context());
				if let Err(error) = expect_found(&oracle, &Tiny { seed }, &found, &log) {
					panic!("find: {error}\n{}", context());
				}
			}
		}
	}
}

/// A drawn model offering each of eight events in a drawn order, wide enough that a level holds
/// hundreds of histories and each thread claims several parents at once.
struct Wide {
	seed: u64,
}

impl History for Wide {
	type Event = u8;
	type Observation = (bool, bool);

	fn events(&self, history: &[u8], out: &mut Vec<u8>) {
		out.extend(0..8);
		if draw(self.seed, history, 10).is_multiple_of(2) {
			out.reverse();
		}
	}

	fn replay(&self, history: &[u8]) -> Result<(bool, bool), Disabled> {
		if !history.is_empty() && draw(self.seed, history, 20).is_multiple_of(6) {
			return Err(Disabled);
		}
		let bad = history.len() > 2 && draw(self.seed, history, 31).is_multiple_of(5000);
		let goal = history.len() > 2 && draw(self.seed, history, 33).is_multiple_of(3000);
		Ok((bad, goal))
	}

	fn invariant(&self, &(bad, _): &(bool, bool)) -> Result<(), &'static str> {
		if bad { Err("Bad") } else { Ok(()) }
	}
}

impl Probe for Wide {
	fn goal(&self, &(_, goal): &(bool, bool)) -> bool {
		goal
	}

	fn key(&self, _: &(bool, bool)) -> u64 {
		0
	}
}

/// Levels of hundreds of histories, which each thread claims several at a time: `check` and
/// `find` on several threads report what one thread does, and a passing or unreached search
/// replays exactly the histories one thread does, each once.
#[test]
fn threads_claiming_several_parents_report_what_one_thread_does() {
	let (mut wide, mut stopped) = (0, 0);
	for seed in 0..40 {
		let depth = 4;
		let (one, one_log) = check(Wide { seed }, depth);
		let (one_found, one_found_log) = find(Wide { seed }, depth);
		// Two threads claim a level's parents 32nds of it at a time.
		wide += usize::from(one.as_ref().is_ok_and(|stats| stats.queue >= 2 * 32 * 2));
		stopped += usize::from(one.is_err()) + usize::from(one_found.is_ok());
		for threads in [2, 3, 8] {
			let (checked, log) = check_on(Wide { seed }, depth, threads);
			assert_eq!(checked, one, "seed {seed} threads {threads}");
			let (found, found_log) = find_on(Wide { seed }, depth, threads);
			assert_eq!(found, one_found, "seed {seed} threads {threads}");
			for (complete, log, one_log) in [
				(checked.is_ok(), &log, &one_log),
				(found.is_err(), &found_log, &one_found_log),
			] {
				assert!(log.replays.values().all(|&(n, _)| n == 1), "seed {seed}");
				if complete {
					assert_eq!(log.replays, one_log.replays, "seed {seed} threads {threads}");
				}
			}
		}
	}
	assert!(wide >= 10, "{wide}");
	assert!(stopped >= 10, "{stopped}");
}

/// A scripted model whose replay of one history may wait until another history's rule is
/// checked or its replay refused, so a thread holding a later history finishes first.
struct Gated {
	script: Script,
	/// The history whose replay waits, and the one it waits for.
	hold: Option<(&'static [u8], &'static [u8])>,
	/// Each history whose rule was checked or whose replay was refused, in the order they
	/// finished.
	finished: Mutex<Vec<Vec<u8>>>,
	changed: Condvar,
}

/// What a [`Gated`] model offers, which rules its histories break, and which it refuses.
#[derive(Clone, Copy)]
struct Script {
	offers: fn(&[u8]) -> &'static [u8],
	rules: fn(&[u8]) -> Result<(), &'static str>,
	refused: fn(&[u8]) -> bool,
}

impl Gated {
	fn new(script: Script, hold: Option<(&'static [u8], &'static [u8])>) -> Self {
		Self {
			script,
			hold,
			finished: Mutex::default(),
			changed: Condvar::new(),
		}
	}

	fn finish(&self, history: &[u8]) {
		self.finished.lock().unwrap().push(history.to_vec());
		self.changed.notify_all();
	}

	/// The rules of `history`, recorded as finished.
	fn judge(&self, history: &[u8]) -> Result<(), &'static str> {
		let verdict = (self.script.rules)(history);
		self.finish(history);
		verdict
	}
}

impl History for Gated {
	type Event = u8;
	/// The history replayed.
	type Observation = Vec<u8>;

	fn events(&self, history: &[u8], out: &mut Vec<u8>) {
		out.extend((self.script.offers)(history));
	}

	fn replay(&self, history: &[u8]) -> Result<Vec<u8>, Disabled> {
		if let Some((held, until)) = self.hold
			&& history == held
		{
			let finished = self.finished.lock().unwrap();
			// Only a search that never runs the two histories at once waits this long.
			let (finished, waited) = (self.changed)
				.wait_timeout_while(finished, Duration::from_secs(60), |finished| {
					!finished.iter().any(|done| done == until)
				})
				.unwrap();
			assert!(!waited.timed_out(), "{until:?} never finished");
			drop(finished);
		}
		if (self.script.refused)(history) {
			self.finish(history);
			return Err(Disabled);
		}
		Ok(history.to_vec())
	}

	fn invariant(&self, history: &Vec<u8>) -> Result<(), &'static str> {
		self.judge(history)
	}
}

/// A model the test keeps a handle to while a search owns it.
struct Shared<H>(Arc<H>);

impl<H: History> History for Shared<H> {
	type Event = H::Event;
	type Observation = H::Observation;

	fn events(&self, history: &[H::Event], out: &mut Vec<H::Event>) {
		self.0.events(history, out);
	}

	fn replay(&self, history: &[H::Event]) -> Result<H::Observation, Disabled> {
		self.0.replay(history)
	}

	fn invariant(&self, observation: &H::Observation) -> Result<(), &'static str> {
		self.0.invariant(observation)
	}
}

/// `script` held as `hold` says, searched on two threads, one for each history of one event,
/// and the histories that finished, in order.
fn held<T>(
	script: Script,
	hold: (&'static [u8], &'static [u8]),
	search: impl FnOnce(Histories<Shared<Gated>, Safety>) -> T,
) -> (T, Vec<Vec<u8>>) {
	let model = Arc::new(Gated::new(script, Some(hold)));
	let result = search(on(Shared(Arc::clone(&model)), 2, 2));
	(result, model.finished.lock().unwrap().clone())
}

/// Two histories of two events breaking rules, `[0, 5]` breaking `First` and `[1, 6]`
/// breaking `Second`, the second checked first: `check` and `find` still return the first,
/// as one thread does, where taking the first thread to finish would return the second.
#[test]
fn the_first_history_wins_whichever_thread_finishes_first() {
	let script = Script {
		offers: |history| match history {
			[] => &[0, 1],
			[0] => &[5],
			[1] => &[6],
			_ => &[],
		},
		rules: |history| match history {
			[0, 5] => Err("First"),
			[1, 6] => Err("Second"),
			_ => Ok(()),
		},
		refused: |_| false,
	};
	let hold = (&[0, 5][..], &[1, 6][..]);
	let first = Broken {
		rule: "First",
		events: vec![0, 5],
	};
	assert_eq!(history(Gated::new(script, None), 2).check(), Err(first.clone()));
	let (checked, finished) = held(script, hold, |search| search.check());
	assert_eq!(checked, Err(first));
	let order = |finished: &[Vec<u8>]| finished.iter().rev().take(2).rev().cloned().collect::<Vec<_>>();
	assert_eq!(
		order(&finished),
		[vec![1, 6], vec![0, 5]],
		"the later history finished first"
	);

	let goal = |model: &Shared<Gated>, history: &Vec<u8>| model.0.judge(history).is_err();
	let one = history(Gated::new(script, None), 2).find(|model, history| model.judge(history).is_err());
	assert_eq!(one, Ok(vec![0, 5]));
	let (found, finished) = held(script, hold, |search| search.find(goal));
	assert_eq!(found, one);
	assert_eq!(order(&finished), [vec![1, 6], vec![0, 5]]);
}

/// A later parent's deadlock at one event, found only after a child of an earlier parent breaks
/// a rule at two: the shorter deadlock still wins, as on one thread.
#[test]
fn a_deadlock_found_last_still_wins() {
	let script = Script {
		offers: |history| match history {
			[] => &[0, 1],
			[0] => &[5],
			[1] => &[7],
			_ => &[],
		},
		rules: |history| if history == [0, 5] { Err("Bad") } else { Ok(()) },
		refused: |history| history == [1, 7],
	};
	let deadlock = Broken {
		rule: "Deadlock",
		events: vec![1],
	};
	assert_eq!(history(Gated::new(script, None), 2).check(), Err(deadlock.clone()));
	let (checked, finished) = held(script, (&[1, 7], &[0, 5]), |search| search.check());
	assert_eq!(checked, Err(deadlock));
	let at = |history: &[u8]| finished.iter().position(|done| done == history).unwrap();
	assert!(
		at(&[0, 5]) < at(&[1, 7]),
		"the broken rule finished first: {finished:?}"
	);
}

#[test]
#[should_panic(expected = "a replay panicked")]
fn a_panic_on_any_thread_reaches_the_caller() {
	struct Poisoned;
	impl History for Poisoned {
		type Event = u8;
		type Observation = ();

		fn events(&self, history: &[u8], out: &mut Vec<u8>) {
			match history {
				[] => out.extend([0, 1, 2, 3]),
				[_] => out.push(0),
				_ => {}
			}
		}

		fn replay(&self, history: &[u8]) -> Result<(), Disabled> {
			assert_ne!(history, [2, 0], "a replay panicked");
			Ok(())
		}
	}
	let _ = on(Poisoned, 2, 4).check();
}
