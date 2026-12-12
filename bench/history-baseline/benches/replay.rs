//! Each search timed by swole, one case a process, with the work its model did recorded beside,
//! and the replays a passing check makes timed alone.

use klaw_history_baseline::{Case, Outcome, cases, gaps_replayed, run, spans_replayed};
use moq_net::{gaps_model as gaps, spans_model as spans};
use swole::{Counter, bench};

#[cfg(feature = "mimalloc")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

static ATTEMPTS: Counter = Counter::new("attempts");
static ACCEPTED: Counter = Counter::new("accepted");
static REPLAYS: Counter = Counter::new("replays");

#[bench(args = cases())]
fn search(case: Case) -> Outcome {
	let outcome = run(case);
	ATTEMPTS.add(outcome.counters.attempts);
	ACCEPTED.add(outcome.counters.accepted);
	REPLAYS.add(outcome.counters.replays);
	outcome
}

/// Each history the span tree's retained check replays, replayed once without klaw.
#[bench(setup = spans_replayed)]
fn replay_spans(histories: &Vec<Vec<spans::Op>>) -> usize {
	REPLAYS.add(histories.len() as u64);
	histories.iter().filter(|ops| spans::accepts(ops)).count()
}

/// Each history the gap tree's retained check replays, replayed once without klaw.
#[bench(setup = gaps_replayed)]
fn replay_gaps(histories: &Vec<Vec<gaps::Op>>) -> usize {
	REPLAYS.add(histories.len() as u64);
	histories.iter().filter(|ops| gaps::accepts(ops)).count()
}

fn main() {
	swole::main();
}
