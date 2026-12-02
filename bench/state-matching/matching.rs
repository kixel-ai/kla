use std::collections::{HashMap, HashSet, hash_map::Entry};
use std::hash::{BuildHasherDefault, Hash, Hasher};

use hashbrown::HashTable;
use siphasher::sip128::{Hasher128, SipHasher13};

use crate::{Fingerprint, fingerprint};

pub trait Matching<M> {
	type Probe: Copy;
	type Set: Default;
	type Index: Default;

	fn probe(state: &M) -> Self::Probe;
	fn visit(set: &mut Self::Set, state: &M, probe: Self::Probe) -> bool;
	fn insert(map: &mut Self::Index, state: &M, probe: Self::Probe, index: u32) -> bool;
	fn get(map: &Self::Index, state: &M, probe: Self::Probe) -> Option<u32>;
}

pub trait Key: Copy + Eq + Hash {
	fn new(state: &impl Hash) -> Self;
}

impl Key for u64 {
	fn new(state: &impl Hash) -> Self {
		fingerprint(state)
	}
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Wide(u64, u64);

impl Key for Wide {
	fn new(state: &impl Hash) -> Self {
		let mut hasher = SipHasher13::new_with_keys(0, 0);
		state.hash(&mut hasher);
		let bits = hasher.finish128();
		Self(bits.h1, bits.h2)
	}
}

impl Hash for Wide {
	fn hash<H: Hasher>(&self, hasher: &mut H) {
		// The table probes with one word; Key equality compares both.
		hasher.write_u64(self.0);
	}
}

impl<M: Hash, K: Key> Matching<M> for K {
	type Probe = K;
	type Set = HashSet<K, BuildHasherDefault<Fingerprint>>;
	type Index = HashMap<K, u32, BuildHasherDefault<Fingerprint>>;

	fn probe(state: &M) -> K {
		K::new(state)
	}

	fn visit(set: &mut Self::Set, _: &M, key: K) -> bool {
		set.insert(key)
	}

	fn insert(map: &mut Self::Index, _: &M, key: K, index: u32) -> bool {
		match map.entry(key) {
			Entry::Occupied(_) => false,
			Entry::Vacant(entry) => {
				entry.insert(index);
				true
			}
		}
	}

	fn get(map: &Self::Index, _: &M, key: K) -> Option<u32> {
		map.get(&key).copied()
	}
}

pub struct Exact;

impl<M: Clone + Eq + Hash> Matching<M> for Exact {
	type Probe = u64;
	type Set = HashTable<M>;
	type Index = HashTable<(M, u32)>;

	fn probe(state: &M) -> u64 {
		fingerprint(state)
	}

	fn visit(set: &mut Self::Set, state: &M, hash: u64) -> bool {
		use hashbrown::hash_table::Entry;
		match set.entry(hash, |old| old == state, fingerprint) {
			Entry::Occupied(_) => false,
			Entry::Vacant(entry) => {
				entry.insert(state.clone());
				true
			}
		}
	}

	fn insert(map: &mut Self::Index, state: &M, hash: u64, index: u32) -> bool {
		use hashbrown::hash_table::Entry;
		match map.entry(hash, |(old, _)| old == state, |(old, _)| fingerprint(old)) {
			Entry::Occupied(_) => false,
			Entry::Vacant(entry) => {
				entry.insert((state.clone(), index));
				true
			}
		}
	}

	fn get(map: &Self::Index, state: &M, hash: u64) -> Option<u32> {
		map.find(hash, |(old, _)| old == state).map(|(_, index)| *index)
	}
}
