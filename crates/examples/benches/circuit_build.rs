// Copyright 2026 The Binius Developers
//! Head-to-head: two ways to obtain the SHA-256 constraint system in memory.
//!
//!  * `elaborate`   -- build it from scratch via the gadget + `CircuitBuilder` (this is what a
//!                     compact circuit *description* would cost to expand on every cold start).
//!  * `deserialize` -- deserialize the flat, serialized `ConstraintSystem` (what `load-prove`
//!                     does today).
//!
//! If `elaborate` is cheaper than `deserialize`, a zinc+-style compact-description path would
//! speed up cold start as well as shrink artifacts. If not, serializing the flat constraint
//! system is the right call and the compact form only ever helps transmission/storage.
//!
//! Sized for the 128-compression (8176-byte) SHA-256 circuit.

use binius_core::constraint_system::ConstraintSystem;
use binius_examples::{
	ExampleCircuit,
	circuits::sha256::{Params, Sha256Example},
};
use binius_frontend::CircuitBuilder;
use binius_utils::serialization::{DeserializeBytes, SerializeBytes};
use criterion::{Criterion, criterion_group, criterion_main};

/// 128 SHA-256 compressions.
const MAX_LEN_BYTES: usize = 8176;

fn params() -> Params {
	Params {
		max_len_bytes: Some(MAX_LEN_BYTES),
		exact_len: true,
	}
}

/// Build the constraint system from scratch via the gadget.
fn elaborate() -> ConstraintSystem {
	let mut builder = CircuitBuilder::new();
	let _example = Sha256Example::build(params(), &mut builder).expect("build");
	let circuit = builder.build();
	circuit.constraint_system().clone()
}

fn bench_circuit_build(c: &mut Criterion) {
	// Reference artifact: the flat serialized constraint system.
	let cs = elaborate();
	let mut bytes = Vec::new();
	cs.serialize(&mut bytes).expect("serialize");
	eprintln!("serialized constraint system: {} bytes", bytes.len());

	let mut group = c.benchmark_group("circuit_build");
	group.sample_size(10);

	// Expand from the (tiny) description.
	group.bench_function("elaborate", |b| b.iter(|| std::hint::black_box(elaborate())));

	// Deserialize the flat serialized form.
	group.bench_function("deserialize", |b| {
		b.iter(|| {
			std::hint::black_box(
				ConstraintSystem::deserialize(bytes.as_slice()).expect("deserialize"),
			)
		})
	});

	group.finish();
}

criterion_group!(benches, bench_circuit_build);
criterion_main!(benches);
