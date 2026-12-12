use super::*;

/// The page plays back the real counterexample, including the initial state.
#[test]
fn site_trace() {
	let Err(kla::Error::Violation(failure)) = check::<false>() else {
		panic!("expected a counterexample");
	};
	assert_eq!(failure.rule, "OneSlot");
	let mut trace = failure.replay();
	let mut event = "Start".to_owned();
	let mut rows = include_str!("../../site/index.html").split("data-state=\"").skip(1);
	loop {
		let state = trace.state();
		let row = rows.next().unwrap().split('"').next().unwrap();
		assert_eq!(row, format!("{event} {} {}", state.free, state.pending));
		let Some(next) = trace.step() else { break };
		event = format!("{next:?}");
	}
	assert!(rows.next().is_none());
	assert_eq!(check::<true>().unwrap().distinct, 2);
}
