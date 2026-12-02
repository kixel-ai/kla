mod send_credit;

use std::hash::{Hash, Hasher};
use std::time::Instant;

use kla::matching::{Exact, Matching, Wide};
use kla::{Disabled, Explore, Fair, Fairness, Machine, Property, check_with, live_with};
use moq_net::matching_spans::Spans;
use send_credit::world::{Action, World, configs};

impl<const S: usize, const G: usize> Fair for World<S, G> {
	type Class = ();

	fn fairness(&self, _: &Action) -> Option<Fairness<()>> {
		// SendCredit.tla promises WF_vars(System), one class for the whole disjunction.
		Some(Fairness::Weak(()))
	}
}

fn credit<K: Matching<World<S, G>>, const S: usize, const G: usize>(mode: &str, world: World<S, G>) {
	let quiet = |world: &World<S, G>| {
		let mut actions = Vec::new();
		world.events(&mut actions);
		!actions.into_iter().any(|action| {
			let mut next = *world;
			next.step(action, &mut Vec::new()).is_ok()
		})
	};
	measure::<_, K>(mode, world, Property::eventually("Quiet", quiet));
}

fn spans<K: Matching<Spans>>(mode: &str) {
	// A bounded history can take only finitely many accepted calls, then stutters.
	let property = Property::steps_settle("CallsStop", |_, _| false);
	measure::<_, K>(mode, Spans::new(4, false), property);
}

fn measure<M: Fair + std::fmt::Debug, K: Matching<M>>(mode: &str, model: M, property: Property<M>) {
	let start = Instant::now();
	let (stats, edges) = match mode {
		"check" => (check_with::<_, K>(model).unwrap(), None),
		"live" => {
			let (stats, edges) = live_with::<_, K>(model, &[property]).unwrap();
			(stats, Some(edges))
		}
		_ => panic!("unknown checker {mode}"),
	};
	let seconds = start.elapsed().as_secs_f64();
	let edges = edges.map_or_else(String::new, |edges| edges.to_string());
	let peak = peak_rss();
	println!(
		"pass,{},{},{},{edges},{seconds:.9},{peak}",
		stats.distinct,
		stats.generated,
		std::mem::size_of::<M>()
	);
}

#[cfg(target_os = "linux")]
fn peak_rss() -> usize {
	// VmHWM tracks this address space since exec, excluding the launcher.
	let status = std::fs::read_to_string("/proc/self/status").expect("read process status");
	let kib = status
		.lines()
		.find_map(|line| line.strip_prefix("VmHWM:"))
		.and_then(|value| value.trim().strip_suffix(" kB"))
		.expect("process status contains VmHWM in KiB");
	kib.trim().parse::<usize>().expect("valid VmHWM") * 1024
}

#[cfg(windows)]
fn peak_rss() -> usize {
	use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
	use windows_sys::Win32::System::Threading::GetCurrentProcess;

	let mut counters = PROCESS_MEMORY_COUNTERS::default();
	let size = std::mem::size_of_val(&counters) as u32;
	// SAFETY: The pseudo-handle names this process, and the buffer holds the documented structure.
	let success = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) };
	assert_ne!(success, 0, "{}", std::io::Error::last_os_error());
	counters.PeakWorkingSetSize
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Colliding {
	at: u8,
	break_rule: bool,
}

impl Hash for Colliding {
	fn hash<H: Hasher>(&self, hasher: &mut H) {
		// States 1 and 2 deliberately feed the same input to any hasher.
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
	fn events(&self, events: &mut Vec<u8>) {
		match self.at {
			0 => events.extend([1, 2]),
			2 if self.break_rule => events.push(3),
			2 => events.push(0),
			_ => {}
		}
	}
}

impl Fair for Colliding {
	type Class = ();

	fn fairness(&self, _: &u8) -> Option<Fairness<()>> {
		Some(Fairness::Weak(()))
	}
}

fn collision<K: Matching<Colliding>>(exact: bool) {
	let init = Colliding {
		at: 0,
		break_rule: false,
	};
	let broken = Colliding {
		break_rule: true,
		..init
	};
	let property = Property::eventually("AtOne", |state: &Colliding| state.at == 1);
	let safety = check_with::<_, K>(broken);
	let liveness = live_with::<_, K>(init.clone(), &[property]);
	let covered = check_with::<_, K>(init).unwrap();
	if exact {
		assert_eq!((covered.distinct, covered.generated), (3, 3));
		let safety = safety.unwrap_err();
		assert_eq!(safety.rule, "NoThree");
		assert!(safety.trace.steps.iter().map(|(event, _)| *event).eq([2, 3]));
		let liveness = liveness.unwrap_err();
		assert_eq!(liveness.rule, "AtOne");
		assert!(liveness.trace.steps.is_empty());
		let cycle = liveness.cycle.unwrap();
		assert!(
			cycle
				.iter()
				.map(|(event, state)| (*event, state.at))
				.eq([(2, 2), (0, 0)])
		);
	} else {
		assert_eq!((covered.distinct, covered.generated), (2, 2));
		assert_eq!(safety.unwrap(), covered);
		assert_eq!(liveness.unwrap(), (covered, 2));
	}
}

fn main() {
	let args: Vec<_> = std::env::args().skip(1).collect();
	if args == ["collision"] {
		collision::<u64>(false);
		collision::<Wide>(false);
		collision::<Exact>(true);
		return;
	}
	let [case, checker, strategy] = args.as_slice() else {
		panic!("expected: <case> <check|live> <64|128|exact>, or collision");
	};
	macro_rules! run {
		($matching:ty) => {
			match case.as_str() {
				"spans" => spans::<$matching>(checker),
				"credit-live" => credit::<$matching, _, _>(checker, configs::live(None)),
				"credit-streams" => credit::<$matching, _, _>(checker, configs::streams(None)),
				"credit-four" => credit::<$matching, _, 4>(
					checker,
					World::new(configs::streams(None).session.shape, [None, None]),
				),
				_ => panic!("unknown case {case}"),
			}
		};
	}
	match strategy.as_str() {
		"64" => run!(u64),
		"128" => run!(Wide),
		"exact" => run!(Exact),
		_ => panic!("unknown matching strategy {strategy}"),
	}
}
