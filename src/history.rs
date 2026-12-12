//! Exact bounded history search: every accepted event sequence up to a depth, each replayed
//! once from scratch, in a breadth-first tree with no state matching.

use std::fmt;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;

use crate::parallel::{self, Halt};
use crate::{Disabled, Full, Safety, Stats};

/// A model whose state is the events it accepted, checked by replaying each candidate history
/// from scratch, such as production code that cannot be cloned, compared, or hashed.
///
/// Unlike a [`Machine`](crate::Machine), nothing is matched: two histories that observe the same
/// are still two histories, each extended on its own, so the model never needs its own
/// identity. The [depth](history) bounds the whole model, so a search either covers every
/// history up to it or stops at a shortest broken rule or witness. Use a `Machine` instead
/// where states recur, by shared states or cycles, or for transition rules and liveness.
///
/// The search assumes [`events`](History::events) and [`replay`](History::replay) are
/// deterministic: it replays each history once and never checks a second replay agrees.
pub trait History {
	/// What the environment offers. The search compares a history's offers to evaluate equal
	/// ones once, and clones them to build histories, so equal events must replay alike.
	type Event: Clone + Eq + fmt::Debug;
	/// What a replay observed, read by the [invariant](History::invariant) and a
	/// [`find`](Histories::find) goal, then dropped: it need not be `Clone`, `Eq`, or `Hash`.
	type Observation;

	/// Push every event that may extend `history`, in order; [`replay`](History::replay)
	/// refuses the rest. An event offered twice is evaluated once, at its first position.
	fn events(&self, history: &[Self::Event], out: &mut Vec<Self::Event>);

	/// Replay `history` from scratch, returning what it observed, or [`Disabled`] where its last
	/// event cannot happen. The empty history must replay.
	fn replay(&self, history: &[Self::Event]) -> Result<Self::Observation, Disabled>;

	/// Check the rules every accepted history keeps, naming the first one broken.
	fn invariant(&self, _observation: &Self::Observation) -> Result<(), &'static str> {
		Ok(())
	}
}

/// A search of every history of `model` with at most `depth` events, run by
/// [`check`](Histories::check) or [`find`](Histories::find).
///
/// ```
/// use klaw::{Disabled, History};
///
/// /// A stack holding at most `cap` items, whose pushes never check the cap.
/// struct Stack {
///     cap: usize,
/// }
///
/// #[derive(Clone, Debug, PartialEq, Eq)]
/// enum Op {
///     Push,
///     Pop,
/// }
///
/// impl History for Stack {
///     type Event = Op;
///     /// The stack's length; a production model would observe its real object here.
///     type Observation = usize;
///
///     fn events(&self, _: &[Op], out: &mut Vec<Op>) {
///         out.extend([Op::Push, Op::Pop]);
///     }
///
///     fn replay(&self, history: &[Op]) -> Result<usize, Disabled> {
///         let mut len = 0;
///         for op in history {
///             match op {
///                 Op::Push => len += 1,
///                 Op::Pop if len == 0 => return Err(Disabled),
///                 Op::Pop => len -= 1,
///             }
///         }
///         Ok(len)
///     }
///
///     fn invariant(&self, len: &usize) -> Result<(), &'static str> {
///         if *len > self.cap { Err("WithinCap") } else { Ok(()) }
///     }
/// }
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// // Every history of up to two operations: [], [Push], [Push, Push], and [Push, Pop].
/// let stats = klaw::history(Stack { cap: 2 }, 2).check()?;
/// assert_eq!(stats.distinct, 4);
///
/// // A shortest history filling the stack, read against the model's own cap.
/// let full = klaw::history(Stack { cap: 2 }, 2).find(|stack, len| *len == stack.cap)?;
/// assert_eq!(full, [Op::Push, Op::Push]);
///
/// // Three operations overfill it.
/// let broken = klaw::history(Stack { cap: 2 }, 3).check().unwrap_err();
/// assert_eq!(broken.rule, "WithinCap");
/// assert_eq!(broken.events, [Op::Push, Op::Push, Op::Push]);
///
/// // Two operations never reach three items.
/// let missing = klaw::history(Stack { cap: 2 }, 2).find(|_, len| *len == 3);
/// assert_eq!(missing.unwrap_err().stats.distinct, 4);
/// # Ok(())
/// # }
/// ```
pub fn history<H: History>(model: H, depth: usize) -> Histories<H> {
	Histories {
		model,
		depth,
		searches: Full,
	}
}

/// A bounded history search, configured by [`history`], where `S` says on how many threads:
/// one ([`Full`]) unless [`threads`](Histories::threads) sets several ([`Safety`]).
#[must_use = "a history search runs only when checked"]
pub struct Histories<H, S = Full> {
	model: H,
	depth: usize,
	searches: S,
}

/// The parents in a level worth another thread: each costs a replay of every event it offers,
/// so a few outweigh spawning a thread. On the MoQ benchmark's host, spawning and joining eight
/// threads took about as long as four of its parents' replays.
const SPREAD: usize = 4;

impl<H: History, S> Histories<H, S>
where
	H: Sync,
	H::Event: Send + Sync,
{
	/// Search on as many threads as the host runs at once
	/// ([`available_parallelism`](std::thread::available_parallelism), or one where that is
	/// unknown), as [`threads`](Histories::threads) does.
	pub fn parallel(self) -> Histories<H, Safety> {
		self.threads(thread::available_parallelism().unwrap_or(NonZeroUsize::MIN))
	}

	/// Search on `n` threads, for the same verdict and history as on one.
	///
	/// Each level's histories are extended on up to `n` threads at once, one for every few
	/// histories, so a level of only a few stays on the caller's thread, then the next level's.
	/// Each thread replays on its own and checks what it observed there, so the
	/// [`Observation`](History::Observation) need not be `Send`, but the model must be `Sync`, its
	/// events `Send + Sync`, and a [`find`](Histories::find) goal `Sync`. Replays run on threads
	/// the search starts, so they must not rely on the caller's thread-local state, such as an
	/// entered async runtime. The threads get Rust's default stack size, which `RUST_MIN_STACK`
	/// raises for a replay that recurses deeply.
	///
	/// Threads pay where replays dominate a long search. On MoQ's models, a passing check of
	/// 100 ms took half as long on eight threads, for nearly four times the CPU, while two threads
	/// and searches of a few milliseconds were slower than one thread: see
	/// [the measurements](https://github.com/kixel-ai/klaw/blob/main/bench/history-baseline/README.md#on-several-threads). The level's verdicts
	/// are combined in the order one thread would reach them, so a passing search reports the
	/// same [`Stats`], and one that stops the same rule and history, as on one thread. A search
	/// that stops may replay histories one thread would not have, past its verdict, but none
	/// twice. A panic on any thread reaches the caller, and may come from such a history.
	///
	/// ```
	/// # use klaw::{Disabled, History};
	/// # struct Stack;
	/// # impl History for Stack {
	/// #     type Event = bool;
	/// #     type Observation = usize;
	/// #     fn events(&self, _: &[bool], out: &mut Vec<bool>) {
	/// #         out.extend([true, false]);
	/// #     }
	/// #     fn replay(&self, history: &[bool]) -> Result<usize, Disabled> {
	/// #         let mut len = 0usize;
	/// #         for &push in history {
	/// #             len = if push { len + 1 } else { len.checked_sub(1).ok_or(Disabled)? };
	/// #         }
	/// #         Ok(len)
	/// #     }
	/// #     fn invariant(&self, len: &usize) -> Result<(), &'static str> {
	/// #         if *len > 2 { Err("WithinCap") } else { Ok(()) }
	/// #     }
	/// # }
	/// let threads = std::num::NonZeroUsize::new(4).unwrap();
	/// let one = klaw::history(Stack, 3).check().unwrap_err();
	/// let many = klaw::history(Stack, 3).threads(threads).check().unwrap_err();
	/// assert_eq!(one, many);
	/// assert_eq!(klaw::history(Stack, 2).parallel().check()?.distinct, 4);
	/// # Ok::<(), klaw::Broken<bool>>(())
	/// ```
	///
	/// A model that is not `Sync`, such as one sharing an [`Rc`](std::rc::Rc), checks on one
	/// thread only:
	///
	/// ```compile_fail,E0599
	/// # use std::rc::Rc;
	/// # use klaw::{Disabled, History};
	/// struct Local {
	///     _shared: Rc<()>,
	/// }
	/// impl History for Local {
	///     type Event = ();
	///     type Observation = ();
	///     fn events(&self, _: &[()], _: &mut Vec<()>) {}
	///     fn replay(&self, _: &[()]) -> Result<(), Disabled> {
	///         Ok(())
	///     }
	/// }
	/// let _ = klaw::history(Local { _shared: Rc::new(()) }, 1).parallel();
	/// ```
	///
	/// while on one thread it needs no bounds beyond [`History`]:
	///
	/// ```
	/// # use std::rc::Rc;
	/// # use klaw::{Disabled, History};
	/// # struct Local {
	/// #     _shared: Rc<()>,
	/// # }
	/// # impl History for Local {
	/// #     type Event = ();
	/// #     type Observation = ();
	/// #     fn events(&self, _: &[()], _: &mut Vec<()>) {}
	/// #     fn replay(&self, _: &[()]) -> Result<(), Disabled> {
	/// #         Ok(())
	/// #     }
	/// # }
	/// assert!(klaw::history(Local { _shared: Rc::new(()) }, 0).check().is_ok());
	/// ```
	pub fn threads(self, n: NonZeroUsize) -> Histories<H, Safety> {
		Histories {
			model: self.model,
			depth: self.depth,
			searches: Safety {
				threads: n,
				spread: SPREAD,
			},
		}
	}
}

impl<H: History> Histories<H, Full> {
	/// Check every accepted history with at most the depth's events, breadth first, and return
	/// a shortest one breaking a rule: the [invariant](History::invariant), or `"Deadlock"` for
	/// a history shorter than the depth that no event extends. A history at the depth is never
	/// extended, so it cannot deadlock. A pass proves the rules only up to the depth.
	///
	/// Of the shortest, a broken invariant comes before a deadlock, then the first in the order
	/// histories are offered. [`Stats::distinct`] counts the histories checked, the empty one
	/// included, and [`Stats::queue`] the widest level kept to extend.
	///
	/// # Panics
	///
	/// If the empty history does not replay, since that model has no history to check, or past
	/// 2^32 histories kept to extend.
	pub fn check(self) -> Result<Stats, Broken<H::Event>> {
		checked(search(&self.model, self.depth, None::<&Rules<H>>, one))
	}

	/// A shortest accepted history with at most the depth's events whose observation `goal`
	/// holds of, the first offered of those, or [`Unreached`] once every one is checked
	/// without it. `goal` also receives the model, so it can ask about any rule, broken or not:
	/// rules are not checked, so the search goes on past a broken one or a deadlock. Unlike
	/// [`Checker::find`](crate::Checker::find), a history search has no inconclusive outcome, so
	/// a missing witness is the `Err`.
	///
	/// # Panics
	///
	/// As [`check`](Histories::check).
	pub fn find(self, goal: impl Fn(&H, &H::Observation) -> bool) -> Result<Vec<H::Event>, Unreached> {
		found(search(&self.model, self.depth, Some(&goal), one))
	}
}

impl<H: History> Histories<H, Safety>
where
	H: Sync,
	H::Event: Send + Sync,
{
	/// As [`check`](Histories::check) on one thread, on the [threads](Histories::threads) set.
	///
	/// # Panics
	///
	/// As on one thread.
	pub fn check(self) -> Result<Stats, Broken<H::Event>> {
		let Safety { threads, spread: n } = self.searches;
		let run = |level: &Level<'_, H, Rules<H>>| spread(level, threads, n);
		checked(search(&self.model, self.depth, None, run))
	}

	/// As [`find`](Histories::find) on one thread, on the [threads](Histories::threads) set.
	///
	/// # Panics
	///
	/// As on one thread.
	pub fn find(self, goal: impl Fn(&H, &H::Observation) -> bool + Sync) -> Result<Vec<H::Event>, Unreached> {
		let Safety { threads, spread: n } = self.searches;
		found(search(&self.model, self.depth, Some(&goal), |level| {
			spread(level, threads, n)
		}))
	}
}

/// The goal type of a search checking the rules, which has none.
type Rules<H> = fn(&H, &<H as History>::Observation) -> bool;

/// What [`check`](Histories::check) reports of a search.
fn checked<E>(outcome: Outcome<E>) -> Result<Stats, Broken<E>> {
	match outcome {
		Outcome::Complete(stats) => Ok(stats),
		Outcome::Broken(rule, events) => Err(Broken { rule, events }),
		Outcome::Found(_) => unreachable!("nothing to find"),
	}
}

/// What [`find`](Histories::find) reports of a search.
fn found<E>(outcome: Outcome<E>) -> Result<Vec<E>, Unreached> {
	match outcome {
		Outcome::Complete(stats) => Err(Unreached { stats }),
		Outcome::Found(events) => Ok(events),
		Outcome::Broken(..) => unreachable!("rules are not checked"),
	}
}

/// A rule an accepted history breaks, and a shortest such history.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Broken<E> {
	/// The rule's name: the invariant's, or `"Deadlock"`.
	pub rule: &'static str,
	/// The history, which [`History::replay`] reproduces.
	pub events: Vec<E>,
}

impl<E: fmt::Debug> fmt::Display for Broken<E> {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(
			f,
			"{} broken after {} events: {:?}",
			self.rule,
			self.events.len(),
			self.events
		)
	}
}

impl<E: fmt::Debug> std::error::Error for Broken<E> {}

/// A [`find`](Histories::find) that checked every history up to its depth without reaching
/// its goal.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unreached {
	/// What the search covered, as [`check`](Histories::check) counts it.
	pub stats: Stats,
}

impl fmt::Display for Unreached {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(
			f,
			"no history reaches the goal: checked {} histories, the longest of {} events",
			self.stats.distinct, self.stats.depth
		)
	}
}

impl std::error::Error for Unreached {}

/// How a search ended.
enum Outcome<E> {
	/// Every history up to the depth checked.
	Complete(Stats),
	Broken(&'static str, Vec<E>),
	Found(Vec<E>),
}

/// An accepted history kept to extend: its parent's index, where the empty history is 0 and
/// the `i`th node is history `i + 1`, and the event extending it.
struct Node<E> {
	parent: u32,
	event: E,
}

/// What checking one replayed history in `path` says: a verdict if it ends the search.
fn judge<H: History>(
	model: &H,
	goal: Option<&impl Fn(&H, &H::Observation) -> bool>,
	path: &[H::Event],
	observation: &H::Observation,
) -> Option<Outcome<H::Event>> {
	match goal {
		Some(goal) => goal(model, observation).then(|| Outcome::Found(path.to_vec())),
		None => (model.invariant(observation).err()).map(|rule| Outcome::Broken(rule, path.to_vec())),
	}
}

/// Search every history of `model` up to `depth` events breadth first, checking the rules
/// unless there is a `goal`, then for the first history whose observation it holds of. `run`
/// extends each level's parents by [claiming](Level::claim) them on one thread or several.
fn search<H: History, G: Fn(&H, &H::Observation) -> bool>(
	model: &H,
	depth: usize,
	goal: Option<&G>,
	mut run: impl FnMut(&Level<'_, H, G>) -> Vec<Claimed<H::Event>>,
) -> Outcome<H::Event> {
	let Ok(observation) = model.replay(&[]) else {
		panic!("the empty history is disabled: a history model must accept it");
	};
	if let Some(outcome) = judge(model, goal, &[], &observation) {
		return outcome;
	}
	drop(observation);

	let mut stats = Stats {
		distinct: 1,
		generated: 0,
		depth: 0,
		queue: usize::from(depth > 0),
	};
	let mut nodes: Vec<Node<H::Event>> = Vec::new();
	// The indices of the histories one event shorter than those being built.
	let mut parents = 0..1;
	for length in 1..=depth {
		let level = Level {
			model,
			goal,
			nodes: &nodes,
			parents: parents.clone(),
			// The last level is checked but never extended, so it is not kept.
			keep: length < depth,
			cursor: AtomicUsize::new(parents.start),
			deadlock: AtomicUsize::new(parents.end),
			ended: AtomicUsize::new(parents.end),
			halt: AtomicBool::new(false),
		};
		let claims = run(&level);
		// Combined in parent order, so whichever thread finishes first, a deadlock wins over every
		// child's verdict, being shorter, and otherwise the first parent's child wins.
		let mut accepted = 0;
		let mut deadlock: Option<(usize, Vec<H::Event>)> = None;
		let mut ended: Option<(usize, Outcome<H::Event>)> = None;
		let mut kept = Vec::new();
		for claimed in claims {
			accepted += claimed.accepted;
			if let Some(found) = claimed.deadlock
				&& deadlock.as_ref().is_none_or(|(at, _)| found.0 < *at)
			{
				deadlock = Some(found);
			}
			if let Some(found) = claimed.ended
				&& ended.as_ref().is_none_or(|(at, _)| found.0 < *at)
			{
				ended = Some(found);
			}
			kept.extend(claimed.kept);
		}
		if let Some((_, path)) = deadlock {
			return Outcome::Broken("Deadlock", path);
		}
		if let Some((_, outcome)) = ended {
			return outcome;
		}
		if accepted > 0 {
			stats.distinct += accepted;
			stats.generated += accepted;
			stats.depth = length;
		}
		kept.sort_unstable_by_key(|&(first, _)| first);
		let start = nodes.len() + 1;
		for (_, run) in kept {
			nodes.extend(run);
		}
		parents = start..nodes.len() + 1;
		if parents.is_empty() {
			break;
		}
		stats.queue = stats.queue.max(parents.len());
	}
	Outcome::Complete(stats)
}

/// One level of a search: the parents to extend, claimed by one thread or several, and what
/// they have found so far, so each can skip what can no longer change the verdict.
struct Level<'a, H: History, G> {
	model: &'a H,
	goal: Option<&'a G>,
	nodes: &'a [Node<H::Event>],
	/// The indices of the histories to extend.
	parents: Range<usize>,
	/// Whether to keep the children to extend, which the deepest level does not.
	keep: bool,
	/// The first parent no thread has claimed.
	cursor: AtomicUsize,
	/// The first parent found deadlocked so far, or the level's end.
	deadlock: AtomicUsize,
	/// The first parent found with a child ending the search so far, by a broken rule or the
	/// goal, or the level's end.
	ended: AtomicUsize,
	/// Set once a thread panics, so the others stop.
	halt: AtomicBool,
}

/// What one thread found claiming parents of a [`Level`].
struct Claimed<E> {
	/// The children to extend of each run of parents claimed, by its first parent.
	kept: Vec<(usize, Vec<Node<E>>)>,
	/// The children accepted.
	accepted: usize,
	/// The first parent claimed that deadlocks, and its history.
	deadlock: Option<(usize, Vec<E>)>,
	/// The first parent claimed with a child ending the search, and how it ends.
	ended: Option<(usize, Outcome<E>)>,
}

impl<H: History, G: Fn(&H, &H::Observation) -> bool> Level<'_, H, G> {
	/// Claim parents `grain` at a time and offer each its events, in order, until none is left or
	/// none left can change the verdict.
	fn claim(&self, grain: usize) -> Claimed<H::Event> {
		let _halt = Halt(&self.halt);
		let mut claimed = Claimed {
			kept: Vec::new(),
			accepted: 0,
			deadlock: None,
			ended: None,
		};
		let mut path = Vec::new();
		let mut events = Vec::new();
		loop {
			let first = self.cursor.fetch_add(grain, Ordering::Relaxed);
			if first >= self.parents.end {
				return claimed;
			}
			let mut kept = Vec::new();
			for parent in first..(first + grain).min(self.parents.end) {
				// Each thread claims parents in increasing order, so once one of these holds, it
				// holds of every later parent too. A deadlock is shorter than any child, and
				// without rules a goal's first child wins.
				let ended = self.ended.load(Ordering::Relaxed);
				if self.halt.load(Ordering::Relaxed)
					|| self.deadlock.load(Ordering::Relaxed) < parent
					|| self.goal.is_some() && ended < parent
				{
					return claimed;
				}
				// With a rule broken earlier in the level, a parent's children only matter to its
				// quietness, which one accepted child settles.
				let judging = parent < ended;
				path.clear();
				let mut at = parent;
				while at != 0 {
					let node = &self.nodes[at - 1];
					path.push(node.event.clone());
					at = node.parent as usize;
				}
				path.reverse();
				events.clear();
				self.model.events(&path, &mut events);
				let mut enabled = false;
				for (position, event) in events.iter().enumerate() {
					if events[..position].contains(event) {
						continue;
					}
					path.push(event.clone());
					let Ok(observation) = self.model.replay(&path) else {
						path.pop();
						continue;
					};
					enabled = true;
					claimed.accepted += 1;
					if !judging {
						path.pop();
						break;
					}
					if let Some(outcome) = judge(self.model, self.goal, &path, &observation) {
						self.ended.fetch_min(parent, Ordering::Relaxed);
						claimed.ended = Some((parent, outcome));
						path.pop();
						break;
					}
					path.pop();
					if self.keep {
						let Ok(parent) = u32::try_from(parent) else {
							panic!("more than 2^32 histories kept to extend");
						};
						kept.push(Node {
							parent,
							event: event.clone(),
						});
					}
				}
				if !enabled && self.goal.is_none() {
					self.deadlock.fetch_min(parent, Ordering::Relaxed);
					claimed.deadlock = Some((parent, path.clone()));
				}
			}
			claimed.kept.push((first, kept));
		}
	}
}

/// Extend `level` on the caller's thread, claiming it whole.
fn one<H: History, G: Fn(&H, &H::Observation) -> bool>(level: &Level<'_, H, G>) -> Vec<Claimed<H::Event>> {
	vec![level.claim(level.parents.len())]
}

/// Extend `level` on up to `threads` threads, one for each `spread` parents.
fn spread<H, G>(level: &Level<'_, H, G>, threads: NonZeroUsize, spread: usize) -> Vec<Claimed<H::Event>>
where
	H: History + Sync,
	H::Event: Send + Sync,
	G: Fn(&H, &H::Observation) -> bool + Sync,
{
	let parents = level.parents.len();
	let workers = (parents / spread).clamp(1, threads.get());
	if workers == 1 {
		return one(level);
	}
	// Small claims balance the threads at the level's end and notice a verdict sooner.
	let grain = (parents / (workers * 16)).clamp(1, 64);
	parallel::spawn(workers, || level.claim(grain)).unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

#[cfg(test)]
mod test;
