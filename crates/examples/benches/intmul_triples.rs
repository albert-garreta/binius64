// Copyright 2026 The Binius Developers
//! End-to-end benchmark for `x_i * y_i = z_i` over `2^LOG_MULS` independent triples.
//!
//! Measures witness-generation, proof-generation and verification cost — plus **proof size** and
//! peak memory — for a circuit that commits `2^LOG_MULS` independent operand pairs and
//! constrains each product with one `imul` (64x64->128) gate.
//!
//! This runs the **complete** proof system: commitment, the AND/MUL reductions, the shift
//! reduction, ring-switching and the PCS opening. Contrast with `binius-prover --bench intmul`,
//! which times the `intmul` GKR reduction alone (no commitment, no PCS opening) and therefore
//! reports a ~10 KB transcript and microsecond verification — not a proof cost.
//!
//! Knobs (env vars):
//!  * `LOG_MULS`     — base-2 log of the triple count (default 20, i.e. ~1M)
//!  * `BITS`         — operand width (default 64). Below 64 the operands are range-constrained,
//!                     which costs 2 extra AND constraints per triple. Narrow operands are NOT
//!                     cheaper: `imul` is always 64x64->128 regardless.
//!  * `LOG_INV_RATE` — log inverse rate of the proof system (default 1)
//!
//! Example: `LOG_MULS=20 BITS=16 cargo bench -p binius-examples --bench intmul_triples`

mod utils;

use std::{alloc::System, env};

use binius_examples::circuits::intmul_triples::{Instance, IntMulTriplesExample, Params};
use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use peakmem_alloc::PeakAlloc;
use utils::{ExampleBenchmark, print_benchmark_header, run_cs_benchmark};

// Global allocator that tracks peak memory usage.
#[global_allocator]
static INTMUL_TRIPLES_PEAK_ALLOC: PeakAlloc<System> = PeakAlloc::new(System);

const DEFAULT_LOG_MULS: u32 = 20;
const DEFAULT_BITS: u32 = 64;
const DEFAULT_LOG_INV_RATE: usize = 1;

struct IntMulTriplesBenchmark {
	log_muls: u32,
	bits: u32,
	log_inv_rate: usize,
}

impl IntMulTriplesBenchmark {
	fn from_env() -> Self {
		let log_muls = env::var("LOG_MULS")
			.ok()
			.and_then(|s| s.parse::<u32>().ok())
			.unwrap_or(DEFAULT_LOG_MULS);
		let bits = env::var("BITS")
			.ok()
			.and_then(|s| s.parse::<u32>().ok())
			.unwrap_or(DEFAULT_BITS);
		let log_inv_rate = env::var("LOG_INV_RATE")
			.ok()
			.and_then(|s| s.parse::<usize>().ok())
			.unwrap_or(DEFAULT_LOG_INV_RATE);
		Self {
			log_muls,
			bits,
			log_inv_rate,
		}
	}

	fn n_muls(&self) -> u64 {
		1u64 << self.log_muls
	}
}

impl ExampleBenchmark for IntMulTriplesBenchmark {
	type Params = Params;
	type Instance = Instance;
	type Example = IntMulTriplesExample;

	fn create_params(&self) -> Self::Params {
		Params {
			log_muls: self.log_muls,
			bits: self.bits,
		}
	}

	fn create_instance(&self) -> Self::Instance {
		Instance { seed: None }
	}

	fn bench_name(&self) -> String {
		format!("log_muls_{}_bits_{}", self.log_muls, self.bits)
	}

	fn throughput(&self) -> Throughput {
		// One "element" per triple → reported as multiplications/second.
		Throughput::Elements(self.n_muls())
	}

	fn proof_description(&self) -> String {
		format!("2^{} independent {}-bit triples", self.log_muls, self.bits)
	}

	fn log_inv_rate(&self) -> usize {
		self.log_inv_rate
	}

	fn print_params(&self) {
		let params_list = vec![
			(
				"Triples (x*y=z)".to_string(),
				format!("2^{} = {}", self.log_muls, self.n_muls()),
			),
			(
				"Operand width".to_string(),
				format!(
					"{0}x{0}->{1} (imul is always 64x64->128; narrow operands are not cheaper)",
					self.bits,
					2 * self.bits
				),
			),
			(
				"Per triple".to_string(),
				if self.bits < 64 {
					"1 MUL + 2 AND (range checks), 2 committed operands".to_string()
				} else {
					"1 MUL, 0 AND, 2 committed operands".to_string()
				},
			),
			(
				"Range-constrained".to_string(),
				if self.bits < 64 { "yes" } else { "no (operands unconstrained)" }.to_string(),
			),
			("Log inverse rate".to_string(), self.log_inv_rate.to_string()),
		];
		print_benchmark_header("Independent multiplication triples (end-to-end)", &params_list);
	}
}

fn bench_intmul_triples(c: &mut Criterion) {
	let benchmark = IntMulTriplesBenchmark::from_env();
	run_cs_benchmark(c, benchmark, "intmul_triples", &INTMUL_TRIPLES_PEAK_ALLOC);
}

criterion_group!(benches, bench_intmul_triples);
criterion_main!(benches);
