//! Save as examples/window.rs, then run cargo run --example window.

use kla::{Disabled, Explore, Machine};

#[cfg(test)]
mod test;

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
struct Tx<const FIXED: bool> {
	free: u8,
	pending: bool,
}

#[derive(Clone, Debug)]
enum Event {
	Send,
	Ack,
}

impl<const FIXED: bool> Machine for Tx<FIXED> {
	type Event = Event;
	type Output = ();

	fn step(&mut self, event: Event, _: &mut Vec<()>) -> Result<(), Disabled> {
		match event {
			Event::Send if self.free > 0 => {
				self.free -= 1;
				self.pending = true;
			}
			Event::Ack if self.pending => {
				self.free += 1;
				if FIXED {
					self.pending = false;
				}
			}
			_ => return Err(Disabled),
		}
		Ok(())
	}

	fn invariant(&self) -> Result<(), &'static str> {
		if self.free > 1 { Err("OneSlot") } else { Ok(()) }
	}
}

impl<const FIXED: bool> Explore for Tx<FIXED> {
	fn events(&self, out: &mut Vec<Event>) {
		out.extend([Event::Send, Event::Ack]);
	}
}

fn check<const FIXED: bool>() -> Result<kla::Stats, kla::Error<Tx<FIXED>>> {
	kla::checker(Tx {
		free: 1,
		pending: false,
	})
	.exact()
	.check()
}

fn main() {
	println!("{:?}", check::<false>().unwrap_err());
	let stats = check::<true>().unwrap();
	println!("Fixed sender passed in {} distinct states.", stats.distinct);
}
