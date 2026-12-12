//! Check every search against a brute-force enumeration of the same tree, outside any timing,
//! and write what they agree on as listings: the expected results for another checker.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Write as _};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use kla::{Disabled, Explore, Machine};
use kla_history_baseline::{
	Case, Counters, Model, SEARCHES, Search, Tree, Variant, Verdict, Visit, cases, gaps_replayed, run, search,
	spans_replayed,
};

/// What one enumeration of a tree saw, keyed by each history's formatted calls.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Log {
	/// Each accepted history: what `invariant` said, and what `quiet` said where nothing is
	/// enabled.
	histories: BTreeMap<String, (String, Option<String>)>,
	/// Each history and the call it refused.
	disabled: BTreeSet<(String, String)>,
	/// Histories `invariant` was asked about more than once.
	rechecked: BTreeSet<String>,
	/// The model's counters each time a search checked the root, as each search starts.
	roots: Vec<Counters>,
}

impl Log {
	/// The difference from `want`, or `None` if they agree.
	fn diff(&self, want: &Log) -> Option<String> {
		let mut out = String::new();
		let missing: Vec<_> = want
			.histories
			.keys()
			.filter(|h| !self.histories.contains_key(*h))
			.collect();
		let extra: Vec<_> = self
			.histories
			.keys()
			.filter(|h| !want.histories.contains_key(*h))
			.collect();
		let changed: Vec<_> = (self.histories.iter())
			.filter(|(h, v)| want.histories.get(*h).is_some_and(|w| w != *v))
			.collect();
		let unrefused: Vec<_> = want.disabled.difference(&self.disabled).collect();
		let refused: Vec<_> = self.disabled.difference(&want.disabled).collect();
		let rechecked: Vec<_> = self.rechecked.iter().collect();
		for (what, empty, list) in [
			("missing histories", missing.is_empty(), format!("{missing:?}")),
			("extra histories", extra.is_empty(), format!("{extra:?}")),
			("changed verdicts", changed.is_empty(), format!("{changed:?}")),
			("refusals not seen", unrefused.is_empty(), format!("{unrefused:?}")),
			("refusals not expected", refused.is_empty(), format!("{refused:?}")),
			(
				"histories checked twice",
				rechecked.is_empty(),
				format!("{rechecked:?}"),
			),
		] {
			if !empty {
				writeln!(out, "{what}: {list}").unwrap();
			}
		}
		(!out.is_empty()).then_some(out)
	}

	/// The listings another checker's run must reproduce.
	fn write(&self, dir: &Path, tree: Tree) {
		let mut histories = String::new();
		for (history, (verdict, quiet)) in &self.histories {
			writeln!(histories, "{history}\t{verdict}\t{}", quiet.as_deref().unwrap_or("-")).unwrap();
		}
		std::fs::write(dir.join(format!("{}.histories.txt", tree.name())), histories).unwrap();
		let mut disabled = String::new();
		for (history, call) in &self.disabled {
			writeln!(disabled, "{history}\t{call}").unwrap();
		}
		std::fs::write(dir.join(format!("{}.disabled.txt", tree.name())), disabled).unwrap();
	}

	/// The lengths of the shortest histories `invariant` reports each broken rule for.
	fn shortest(&self) -> BTreeMap<String, usize> {
		let mut shortest = BTreeMap::new();
		for (history, (verdict, _)) in &self.histories {
			if verdict != "ok" {
				let len = calls(history);
				shortest
					.entry(verdict.clone())
					.and_modify(|n: &mut usize| *n = (*n).min(len))
					.or_insert(len);
			}
		}
		shortest
	}
}

/// How many calls a formatted history holds.
fn calls(history: &str) -> usize {
	if history == "[]" {
		0
	} else {
		history.matches("), ").count() + 1
	}
}

fn verdict(result: Result<(), &'static str>) -> String {
	match result {
		Ok(()) => "ok".to_string(),
		Err(rule) => rule.to_string(),
	}
}

fn format<E: fmt::Debug>(history: &[E]) -> String {
	format!("{history:?}")
}

/// Every history reachable from `root`, by depth-first enumeration of the model's own calls
/// with no checker involved.
fn enumerate<M: Model>(root: M) -> Log {
	let mut log = Log::default();
	let mut stack = vec![root];
	let mut events = Vec::new();
	while let Some(state) = stack.pop() {
		let history = format(state.history());
		events.clear();
		state.events(&mut events);
		let mut quiet = true;
		for &event in &events {
			let mut next = state.clone();
			match next.step(event, &mut Vec::new()) {
				Ok(()) => {
					quiet = false;
					stack.push(next);
				}
				Err(Disabled) => {
					log.disabled.insert((history.clone(), format!("{event:?}")));
				}
			}
		}
		let quiet = quiet.then(|| verdict(state.quiet()));
		let old = log
			.histories
			.insert(history.clone(), (verdict(state.invariant()), quiet));
		assert!(old.is_none(), "{history} reached twice");
	}
	log
}

/// A local change to a model's calls, to show the comparison catches lost coverage.
#[derive(Debug)]
struct Mutation<E> {
	/// Where an enabled call is no longer offered, and that call.
	cut: (Vec<E>, E),
	/// Where a call no root offers is offered as well, and that call.
	add: Option<(Vec<E>, E)>,
}

/// `model`, recording what a checker asks of it.
#[derive(Clone, Debug)]
struct Recorded<M: Model> {
	model: M,
	log: Arc<Mutex<Log>>,
	mutation: Option<Arc<Mutation<M::Event>>>,
}

impl<M: Model> PartialEq for Recorded<M> {
	fn eq(&self, other: &Self) -> bool {
		self.model == other.model
	}
}

impl<M: Model> Eq for Recorded<M> {}

impl<M: Model> Hash for Recorded<M> {
	fn hash<H: Hasher>(&self, state: &mut H) {
		self.model.hash(state);
	}
}

impl<M: Model> Machine for Recorded<M> {
	type Event = M::Event;
	type Output = M::Output;

	fn step(&mut self, event: M::Event, out: &mut Vec<M::Output>) -> Result<(), Disabled> {
		let history = format(self.model.history());
		let result = self.model.step(event, out);
		if result.is_err() {
			self.log
				.lock()
				.unwrap()
				.disabled
				.insert((history, format!("{event:?}")));
		}
		result
	}

	fn invariant(&self) -> Result<(), &'static str> {
		if self.model.history().is_empty() {
			self.log.lock().unwrap().roots.push(M::counters());
		}
		let result = self.model.invariant();
		let history = format(self.model.history());
		let mut log = self.log.lock().unwrap();
		if log.histories.insert(history.clone(), (verdict(result), None)).is_some() {
			log.rechecked.insert(history);
		}
		result
	}
}

impl<M: Model> Explore for Recorded<M> {
	fn events(&self, out: &mut Vec<M::Event>) {
		self.model.events(out);
		let Some(mutation) = &self.mutation else {
			return;
		};
		let history = self.model.history();
		if history == mutation.cut.0 {
			out.retain(|event| *event != mutation.cut.1);
		}
		if let Some((at, event)) = &mutation.add
			&& history == at
		{
			out.push(*event);
		}
	}

	fn quiet(&self) -> Result<(), &'static str> {
		let result = self.model.quiet();
		let history = format(self.model.history());
		let mut log = self.log.lock().unwrap();
		log.histories
			.get_mut(&history)
			.expect("checked before it is expanded")
			.1 = Some(verdict(result));
		result
	}
}

impl<M: Model> Model for Recorded<M> {
	fn history(&self) -> &[M::Event] {
		self.model.history()
	}

	fn counters() -> Counters {
		M::counters()
	}
}

/// Check `root` with kla, recording it, and return what it saw beside the stats.
fn recorded<M: Model>(root: M, exact: bool, mutation: Option<Mutation<M::Event>>) -> (Verdict, Log) {
	let log = Arc::new(Mutex::new(Log::default()));
	let root = Recorded {
		model: root,
		log: log.clone(),
		mutation: mutation.map(Arc::new),
	};
	let verdict = search(root, Search::Check, exact);
	let log = log.lock().unwrap().clone();
	(verdict, log)
}

/// The brute-force enumeration of a tree in the variant MoQ wrote.
struct Enumerate;

impl Visit for Enumerate {
	type Output = Log;

	fn visit<M: Model>(self, root: M) -> Log {
		enumerate(root)
	}
}

/// A passing check of a tree, recorded and compared with `want`.
struct Compare<'a> {
	want: &'a Log,
	exact: bool,
}

impl Visit for Compare<'_> {
	type Output = ();

	fn visit<M: Model>(self, root: M) {
		let (verdict, log) = recorded(root, self.exact, None);
		let Verdict::Pass(stats) = verdict else {
			panic!("expected a pass, got {verdict:?}");
		};
		assert_eq!(stats.distinct, self.want.histories.len(), "{stats:?}");
		assert_eq!(
			stats.generated,
			self.want.histories.len() - 1,
			"a tree has one way into each history"
		);
		if let Some(diff) = log.diff(self.want) {
			panic!("kla's check differs from the enumeration:\n{diff}");
		}
	}
}

/// Replay `history`'s formatted calls from a fresh root, and return the rule the last breaks.
struct Replay<'a>(&'a [String]);

impl Visit for Replay<'_> {
	type Output = String;

	fn visit<M: Model>(self, root: M) -> String {
		let mut state = root;
		let mut events = Vec::new();
		for call in self.0 {
			events.clear();
			state.events(&mut events);
			let event = *events
				.iter()
				.find(|event| format!("{event:?}") == *call)
				.expect("offered");
			state.step(event, &mut Vec::new()).expect("accepted");
		}
		verdict(state.invariant())
	}
}

/// Split a check that stops into the search that found the broken rule and the second
/// search, with the trace's replay, that recovers its path.
struct Phases;

impl Visit for Phases {
	type Output = String;

	fn visit<M: Model>(self, root: M) -> String {
		let (verdict, log) = recorded(root, false, None);
		let end = M::counters();
		let Verdict::Broken(_, calls) = verdict else {
			panic!("{verdict:?}");
		};
		let [first, second] = log.roots[..] else {
			panic!("expected two searches, saw {}", log.roots.len());
		};
		let row = |c: Counters| format!("{}	{}	{}", c.attempts, c.accepted, c.replays);
		// The replay steps each of the trace's calls once, offering no other.
		let calls = calls.len() as u64;
		let trace = Counters {
			attempts: calls,
			accepted: calls,
			replays: calls,
		};
		format!(
			"first	{}
second	{}
trace	{}
",
			row(second - first),
			row(end - second - trace),
			row(trace)
		)
	}
}

/// Lose coverage on purpose and show the comparison notices.
fn mutated(want: &Log) {
	use moq_net::spans_model::{Op, Retained, Spans};

	let history = vec![Op::Append(1), Op::Append(2), Op::Append(3)];
	let cut = (history.clone(), Op::Frame(2, 3));
	assert!(
		want.histories.contains_key(&format(&[&history[..], &[cut.1]].concat())),
		"cut call is enabled"
	);
	let root = || Retained::new(Spans::new(4, false));
	// Removing one enabled call at a depth-three history loses one history.
	let (verdict, log) = recorded(
		root(),
		false,
		Some(Mutation {
			cut: cut.clone(),
			add: None,
		}),
	);
	let Verdict::Pass(stats) = verdict else {
		panic!("{verdict:?}");
	};
	assert_eq!(stats.distinct, want.histories.len() - 1);
	let diff = log.diff(want).expect("a removed call is caught");
	println!("Removed {:?} after {history:?}:\n{diff}", cut.1);

	// Offering a call no history offers elsewhere keeps every count, and only the sets differ.
	let add = (vec![Op::Append(1), Op::Append(2), Op::Finish(0, 3)], Op::Append(4));
	let (verdict, log) = recorded(
		root(),
		false,
		Some(Mutation {
			cut,
			add: Some(add.clone()),
		}),
	);
	let Verdict::Pass(swapped) = verdict else {
		panic!("{verdict:?}");
	};
	assert_eq!(
		(swapped.distinct, swapped.generated),
		(want.histories.len(), want.histories.len() - 1)
	);
	assert_eq!(log.disabled.len(), want.disabled.len(), "the same number of refusals");
	let diff = log.diff(want).expect("a substituted call is caught");
	println!("Substituted {:?} after {:?}, with equal counts:\n{diff}", add.1, add.0);
}

fn main() {
	let dir = PathBuf::from(std::env::args_os().nth(1).expect("expected: <results dir>"));
	std::fs::create_dir_all(&dir).unwrap();
	let mut witnesses = String::new();
	let mut logs = BTreeMap::new();
	for tree in Tree::ALL {
		let want = tree.visit(Variant::Original, Enumerate);
		want.write(&dir, tree);
		// Retaining the verdict must change nothing the rules or calls decide.
		assert!(
			tree.visit(Variant::Retained, Enumerate) == want,
			"{}: retained enumeration differs",
			tree.name()
		);
		logs.insert(tree.name(), want);
	}

	for (tree, search) in SEARCHES {
		let want = &logs[tree.name()];
		let mut found: Option<Verdict> = None;
		for case in cases()
			.into_iter()
			.filter(|case| case.tree == tree && case.search == search)
		{
			let Case { variant, exact, .. } = case;
			if search == Search::Check && tree != Tree::Overlap {
				tree.visit(variant, Compare { want, exact });
				println!("{case}: matches the enumeration");
				continue;
			}
			let verdict = run(case).verdict;
			let (rule, calls) = match (&verdict, search) {
				(Verdict::Found(calls), Search::Find(rule)) => (rule, calls),
				(Verdict::Broken(rule, calls), Search::Check) => (*rule, calls),
				_ => panic!("{case}: unexpected {verdict:?}"),
			};
			// The rule a fresh replay names, at the shortest length the enumeration found it.
			assert_eq!(tree.visit(Variant::Original, Replay(calls)), rule, "{case}");
			let shortest = want.shortest();
			match search {
				Search::Find(_) => assert_eq!(calls.len(), shortest[rule], "{case}: not a shortest witness"),
				Search::Check => {
					assert_eq!(
						calls.len(),
						*shortest.values().min().unwrap(),
						"{case}: not a shortest violation"
					)
				}
			}
			match &found {
				None => {
					let search = match search {
						Search::Check => "check".to_string(),
						Search::Find(rule) => format!("find {rule}"),
					};
					writeln!(witnesses, "{}\t{search}\t{rule}\t[{}]", tree.name(), calls.join(", ")).unwrap();
					found = Some(verdict.clone());
				}
				Some(first) => assert_eq!(*first, verdict, "{case}: every variant and matching agrees"),
			}
			println!("{case}: {rule} in {} calls", calls.len());
		}
	}
	std::fs::write(dir.join("witnesses.txt"), witnesses).unwrap();

	mutated(&logs["spans"]);

	let mut phases = String::from(
		"variant	phase	attempts	accepted	replays
",
	);
	for variant in Variant::ALL {
		for line in Tree::Overlap.visit(variant, Phases).lines() {
			writeln!(phases, "{variant:?}	{line}").unwrap();
		}
	}
	print!("{phases}");
	std::fs::write(dir.join("phases.txt"), phases).unwrap();

	// What each search did, counted outside any timing: the same in every run.
	let mut counts = String::from("case\tverdict\tattempts\taccepted\treplays\n");
	for case in cases() {
		let outcome = run(case);
		let verdict = match &outcome.verdict {
			Verdict::Pass(stats) => format!("pass {} histories", stats.distinct),
			Verdict::Found(calls) => format!("found in {}", calls.len()),
			Verdict::Broken(rule, calls) => format!("{rule} in {}", calls.len()),
		};
		let c = outcome.counters;
		writeln!(
			counts,
			"{case}\t{verdict}\t{}\t{}\t{}",
			c.attempts, c.accepted, c.replays
		)
		.unwrap();
	}
	// The replay-only benchmarks replay exactly what a retained check does.
	for (tree, replayed) in [
		(Tree::Spans, spans_replayed().len()),
		(Tree::Gaps, gaps_replayed().len()),
	] {
		let case = Case {
			tree,
			search: Search::Check,
			variant: Variant::Retained,
			exact: false,
		};
		assert_eq!(replayed as u64, run(case).counters.replays, "{case}");
	}
	print!("{counts}");
	std::fs::write(dir.join("counts.txt"), counts).unwrap();
}
