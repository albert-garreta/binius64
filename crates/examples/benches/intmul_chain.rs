// Copyright 2026 The Binius Developers
//! End-to-end integer-multiplication proving benchmark.
//!
//! Measures witness-generation, proof-generation and verification cost — plus **proof size** and
//! peak memory — for a circuit of `2^LOG_MULS` 64x64->128 multiplications and essentially no
//! other constraints.
//!
//! Unlike `binius-prover --bench intmul`, which times the `intmul` GKR reduction in isolation
//! (no commitment, no PCS opening — hence its ~10 KB transcript and microsecond verify), this
//! benchmark runs the **complete** proof system: commitment, the AND/MUL reductions, the shift
//! reduction, ring-switching and the PCS opening. These are the numbers to quote for "what does
//! it cost to prove N multiplications".
//!
//! Knobs (env vars):
//!  * `LOG_MULS`     — base-2 log of the multiplication count (default 20, i.e. ~1M)
//!  * `LOG_INV_RATE` — log inverse rate of the proof system (default 1)
//!
//! Example: `LOG_MULS=20 cargo bench -p binius-examples --bench intmul_chain`

mod utils;

use std::{alloc::System, env};

use binius_examples::circuits::intmul_chain::{Instance, IntMulChainExample, Params};
use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use peakmem_alloc::PeakAlloc;
use utils::{ExampleBenchmark, print_benchmark_header, run_cs_benchmark};

// Global allocator that tracks peak memory usage.
#[global_allocator]
static INTMUL_CHAIN_PEAK_ALLOC: PeakAlloc<System> = PeakAlloc::new(System);

const DEFAULT_LOG_MULS: u32 = 20;
const DEFAULT_LOG_INV_RATE: usize = 1;

struct IntMulChainBenchmark {
	log_muls: u32,
	log_inv_rate: usize,
}

impl IntMulChainBenchmark {
	fn from_env() -> Self {
		let log_muls = env::var("LOG_MULS")
			.ok()
			.and_then(|s| s.parse::<u32>().ok())
			.unwrap_or(DEFAULT_LOG_MULS);
		let log_inv_rate = env::var("LOG_INV_RATE")
			.ok()
			.and_then(|s| s.parse::<usize>().ok())
			.unwrap_or(DEFAULT_LOG_INV_RATE);
		Self {
			log_muls,
			log_inv_rate,
		}
	}

	fn n_muls(&self) -> u64 {
		1u64 << self.log_muls
	}
}

impl ExampleBenchmark for IntMulChainBenchmark {
	type Params = Params;
	type Instance = Instance;
	type Example = IntMulChainExample;

	fn create_params(&self) -> Self::Params {
		Params {
			log_muls: self.log_muls,
		}
	}

	fn create_instance(&self) -> Self::Instance {
		Instance { x0: None, x1: None }
	}

	fn bench_name(&self) -> String {
		format!("log_muls_{}", self.log_muls)
	}

	fn throughput(&self) -> Throughput {
		// One "element" per multiplication → reported as multiplications/second.
		Throughput::Elements(self.n_muls())
	}

	fn proof_description(&self) -> String {
		format!("2^{} multiplications", self.log_muls)
	}

	fn log_inv_rate(&self) -> usize {
		self.log_inv_rate
	}

	fn print_params(&self) {
		let params_list = vec![
			(
				"Multiplications".to_string(),
				format!("2^{} = {}", self.log_muls, self.n_muls()),
			),
			("Operand width".to_string(), "64x64->128 (Binius64 word size)".to_string()),
			(
				"Per multiplication".to_string(),
				"1 MUL constraint, 0 AND constraints".to_string(),
			),
			("Log inverse rate".to_string(), self.log_inv_rate.to_string()),
		];
		print_benchmark_header("Integer multiplication chain (end-to-end)", &params_list);
	}
}

fn bench_intmul_chain(c: &mut Criterion) {
	let benchmark = IntMulChainBenchmark::from_env();
	run_cs_benchmark(c, benchmark, "intmul_chain", &INTMUL_CHAIN_PEAK_ALLOC);
}

criterion_group!(benches, bench_intmul_chain);
criterion_main!(benches);
