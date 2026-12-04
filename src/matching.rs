//! How a search tells visited states apart: by a 128-bit fingerprint, or exactly by `Eq`.

use std::hash::{DefaultHasher, Hash, Hasher};

use hashbrown::HashTable;
use hashbrown::hash_table::Entry;
use siphasher::sip128::{Hasher128, SipHasher13};

/// A way to tell visited states apart.
pub(crate) trait Matching<M> {
	/// What a table keeps of each visited state.
	type Key;
	/// What a lookup computes of a state, once for every table it consults.
	type Probe: Copy;

	fn probe(state: &M) -> Self::Probe;

	/// Where a probe looks in a table.
	fn hash(probe: Self::Probe) -> u64;

	/// Whether `key` was kept of `state`, whose probe is `probe`.
	fn matches(key: &Self::Key, state: &M, probe: Self::Probe) -> bool;

	fn key(state: &M, probe: Self::Probe) -> Self::Key;

	/// Where `key` belongs, as a table grows.
	fn rehash(key: &Self::Key) -> u64;
}

/// A 128-bit fingerprint: states with equal fingerprints are taken to be equal.
pub(crate) struct Wide;

impl<M: Hash> Matching<M> for Wide {
	// Two words rather than a `u128`, whose 16-byte alignment would pad a liveness entry.
	type Key = [u64; 2];
	type Probe = [u64; 2];

	fn probe(state: &M) -> [u64; 2] {
		// Fixed keys, so a run is reproducible.
		let mut hasher = SipHasher13::new();
		state.hash(&mut hasher);
		let hash = hasher.finish128();
		[hash.h1, hash.h2]
	}

	fn hash(probe: [u64; 2]) -> u64 {
		probe[0]
	}

	fn matches(key: &[u64; 2], _: &M, probe: [u64; 2]) -> bool {
		*key == probe
	}

	fn key(_: &M, probe: [u64; 2]) -> [u64; 2] {
		probe
	}

	fn rehash(key: &[u64; 2]) -> u64 {
		key[0]
	}
}

/// Exact matching: a table keeps a clone of each state and compares by `Eq`.
pub(crate) struct Exact;

impl<M: Clone + Eq + Hash> Matching<M> for Exact {
	type Key = M;
	type Probe = u64;

	fn probe(state: &M) -> u64 {
		hash(state)
	}

	fn hash(probe: u64) -> u64 {
		probe
	}

	fn matches(key: &M, state: &M, _: u64) -> bool {
		key == state
	}

	fn key(state: &M, _: u64) -> M {
		state.clone()
	}

	fn rehash(key: &M) -> u64 {
		// Recomputed rather than kept, so a state costs only its own size.
		hash(key)
	}
}

fn hash<M: Hash>(state: &M) -> u64 {
	let mut hasher = DefaultHasher::new();
	state.hash(&mut hasher);
	hasher.finish()
}

/// Visited states, each with a value.
pub(crate) struct States<M, K: Matching<M>, V>(HashTable<(K::Key, V)>);

impl<M, K: Matching<M>, V> Default for States<M, K, V> {
	fn default() -> Self {
		Self(HashTable::new())
	}
}

impl<M, K: Matching<M>, V> States<M, K, V> {
	/// Mark `state` visited with `value`, returning whether it is new.
	pub(crate) fn insert(&mut self, state: &M, probe: K::Probe, value: V) -> bool {
		let entry = self.0.entry(
			K::hash(probe),
			|(key, _)| K::matches(key, state, probe),
			|(key, _)| K::rehash(key),
		);
		match entry {
			Entry::Occupied(_) => false,
			Entry::Vacant(entry) => {
				entry.insert((K::key(state, probe), value));
				true
			}
		}
	}

	/// The value `state` was visited with.
	pub(crate) fn get(&self, state: &M, probe: K::Probe) -> Option<&V> {
		self.0
			.find(K::hash(probe), |(key, _)| K::matches(key, state, probe))
			.map(|(_, value)| value)
	}
}
