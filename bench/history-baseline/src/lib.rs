//! The workloads: MoQ's history models, as written and keeping `step`'s verdict, searched by klaw.

use std::fmt;
use std::hash::Hash;
use std::sync::atomic::{AtomicU64, Ordering};

use klaw::{Explore, Stats};
use moq_net::{gaps_model as gaps, spans_model as spans};

/// A history model: a state is the calls it accepted, replayed through MoQ's real producers.
pub trait Model: Explore<Event: Copy + Eq + Hash + Send + Sync> + fmt::Debug + Send + Sync {
	/// The accepted calls.
	fn history(&self) -> &[Self::Event];

	/// The module's step attempts, accepted steps, and replays so far.
	fn counters() -> Counters;
}

/// Running totals one model module keeps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
	/// `step` calls.
	pub attempts: u64,
	/// `step` calls accepted.
	pub accepted: u64,
	/// Histories replayed through the real producers.
	pub replays: u64,
}

impl std::ops::Sub for Counters {
	type Output = Self;

	fn sub(self, before: Self) -> Self {
		Self {
			attempts: self.attempts - before.attempts,
			accepted: self.accepted - before.accepted,
			replays: self.replays - before.replays,
		}
	}
}

fn read(attempts: &AtomicU64, accepted: &AtomicU64, replays: &AtomicU64) -> Counters {
	Counters {
		attempts: attempts.load(Ordering::Relaxed),
		accepted: accepted.load(Ordering::Relaxed),
		replays: replays.load(Ordering::Relaxed),
	}
}

macro_rules! model {
	($module:ident, $model:ty) => {
		impl Model for $model {
			fn history(&self) -> &[Self::Event] {
				<$model>::history(self)
			}

			fn counters() -> Counters {
				read(&$module::ATTEMPTS, &$module::ACCEPTED, &$module::REPLAYS)
			}
		}
	};
}

model!(spans, spans::Spans);
model!(spans, spans::Retained);
model!(gaps, gaps::Gaps);
model!(gaps, gaps::Retained);

/// A model's root, at the depth and options its MoQ test checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tree {
	/// Every span history of four calls, without the span rules today's producers break.
	Spans,
	/// Every span history of three calls, with the span rules.
	Overlap,
	/// Every gap history of three deliveries over two keys.
	Gaps,
}

impl Tree {
	pub const ALL: [Tree; 3] = [Tree::Spans, Tree::Overlap, Tree::Gaps];

	pub fn name(self) -> &'static str {
		match self {
			Tree::Spans => "spans",
			Tree::Overlap => "overlap",
			Tree::Gaps => "gaps",
		}
	}

	/// Call `visit` with the root of this tree in `variant`, built in the call so a retained
	/// root's replay counts.
	pub fn visit<V: Visit>(self, variant: Variant, visit: V) -> V::Output {
		let spans = |depth, rules| spans::Spans::new(depth, rules);
		match (self, variant) {
			(Tree::Spans, Variant::Original) => visit.visit(spans(4, false)),
			(Tree::Spans, Variant::Retained) => visit.visit(spans::Retained::new(spans(4, false))),
			(Tree::Overlap, Variant::Original) => visit.visit(spans(3, true)),
			(Tree::Overlap, Variant::Retained) => visit.visit(spans::Retained::new(spans(3, true))),
			(Tree::Gaps, Variant::Original) => visit.visit(gaps::Gaps::new(2, 3)),
			(Tree::Gaps, Variant::Retained) => visit.visit(gaps::Retained::new(gaps::Gaps::new(2, 3))),
		}
	}
}

/// Something to do with a tree's root, whichever model type it is.
pub trait Visit {
	type Output;

	fn visit<M: Model>(self, root: M) -> Self::Output;
}

/// How a state checks its rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
	/// As MoQ wrote it: `step` replays to accept a call and `invariant` replays again.
	Original,
	/// `step`'s one replay also decides the rules, kept beside the history.
	Retained,
}

impl Variant {
	pub const ALL: [Variant; 2] = [Variant::Original, Variant::Retained];

	fn name(self) -> &'static str {
		match self {
			Variant::Original => "original",
			Variant::Retained => "retained",
		}
	}
}

/// A search over a tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Search {
	/// `check`, to a pass or the first broken rule.
	Check,
	/// `find` a shortest history breaking this rule.
	Find(&'static str),
}

/// One search, as each process times it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Case {
	pub tree: Tree,
	pub search: Search,
	pub variant: Variant,
	/// Match states by their full value rather than a 128-bit fingerprint.
	pub exact: bool,
}

/// The searches: each passing tree checked, then each overlap witness found, then the first
/// overlap a check stops at and searches again for.
pub const SEARCHES: [(Tree, Search); 5] = [
	(Tree::Spans, Search::Check),
	(Tree::Gaps, Search::Check),
	(Tree::Overlap, Search::Find("StartOutsideSpans")),
	(Tree::Overlap, Search::Find("FramesBeforeSuccessor")),
	(Tree::Overlap, Search::Check),
];

/// Every search in every variant, with both kinds of matching.
pub fn cases() -> Vec<Case> {
	let mut cases = Vec::new();
	for (tree, search) in SEARCHES {
		for variant in Variant::ALL {
			for exact in [false, true] {
				cases.push(Case {
					tree,
					search,
					variant,
					exact,
				});
			}
		}
	}
	cases
}

impl fmt::Display for Case {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		let search = match self.search {
			Search::Check => "check".to_string(),
			Search::Find(rule) => format!("find-{rule}"),
		};
		let matching = if self.exact { "exact" } else { "128" };
		write!(f, "{}-{search}-{}-{matching}", self.tree.name(), self.variant.name())
	}
}

/// What a search returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
	Pass(Stats),
	/// A shortest history `find` reached, its calls formatted.
	Found(Vec<String>),
	/// A rule `check` found broken, and the calls reaching it.
	Broken(&'static str, Vec<String>),
}

/// A search's verdict and the work its model did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
	pub verdict: Verdict,
	pub counters: Counters,
}

/// Search from `root`, as a case does.
pub fn search<M: Model>(root: M, search: Search, exact: bool) -> Verdict {
	let checker = if exact {
		klaw::checker(root).exact()
	} else {
		klaw::checker(root)
	};
	let calls = |events: &[M::Event]| events.iter().map(|event| format!("{event:?}")).collect();
	match search {
		Search::Check => match checker.check() {
			Ok(stats) => Verdict::Pass(stats),
			Err(klaw::Error::Violation(violation)) if violation.cycle.is_none() => {
				Verdict::Broken(violation.rule, calls(&violation.trace.events))
			}
			Err(err) => panic!("unexpected verdict: {err:?}"),
		},
		Search::Find(rule) => match checker.find(|state, _| state.invariant() == Err(rule)) {
			Ok(Some(trace)) => Verdict::Found(calls(&trace.events)),
			Ok(None) => panic!("no history breaks {rule}"),
			Err(err) => panic!("unexpected bound: {err:?}"),
		},
	}
}

/// Run `case`, counting what its model did.
pub fn run(case: Case) -> Outcome {
	struct Run(Search, bool);

	impl Visit for Run {
		type Output = Verdict;

		fn visit<M: Model>(self, root: M) -> Verdict {
			search(root, self.0, self.1)
		}
	}

	// Counted around building the root too, since a retained root replays its history.
	let counters = || match case.tree {
		Tree::Gaps => gaps::Gaps::counters(),
		Tree::Spans | Tree::Overlap => spans::Spans::counters(),
	};
	let before = counters();
	let verdict = case.tree.visit(case.variant, Run(case.search, case.exact));
	Outcome {
		verdict,
		counters: counters() - before,
	}
}

/// Every history a check from `root` replays, in the order it replays them: the root, then
/// each candidate `step` replays to accept or refuse a call, found by enumerating the tree
/// breadth first with no checker involved.
pub fn replayed<M: Model>(root: M) -> Vec<Vec<M::Event>> {
	let mut replayed = vec![root.history().to_vec()];
	let mut queue = std::collections::VecDeque::from([root]);
	let mut events = Vec::new();
	while let Some(state) = queue.pop_front() {
		events.clear();
		state.events(&mut events);
		for &event in &events {
			let before = M::counters();
			let mut next = state.clone();
			let accepted = next.step(event, &mut Vec::new()).is_ok();
			if M::counters().replays > before.replays {
				replayed.push([state.history(), &[event]].concat());
			}
			if accepted {
				queue.push_back(next);
			}
		}
	}
	replayed
}

/// The histories a check of the span tree replays, for timing those replays alone.
pub fn spans_replayed() -> Vec<Vec<spans::Op>> {
	replayed(spans::Spans::new(4, false))
}

/// The histories a check of the gap tree replays.
pub fn gaps_replayed() -> Vec<Vec<gaps::Op>> {
	replayed(gaps::Gaps::new(2, 3))
}
