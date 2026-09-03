// Copyright 2026 The Binius Developers
//! Iterated word-recurrence proving benchmark.
//!
//! Measures witness-generation, proof-generation and verification cost (plus proof size and peak
//! memory) for `2^LOG_ITERS` iterations of
//! `x_{i+1} = x_i * (x_{i-1} + (x_i AND x_{i-1}))`.
//!
//! Knobs (env vars):
//!  * `LOG_ITERS`    — base-2 log of the iteration count (default 16)
//!  * `LOG_INV_RATE` — log inverse rate of the proof system (default 1)
//!
//! Example: `LOG_ITERS=18 cargo bench --bench recurrence`

mod utils;

use std::{alloc::System, env};

use binius_examples::circuits::recurrence::{Instance, Params, RecurrenceExample};
use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use peakmem_alloc::PeakAlloc;
use utils::{ExampleBenchmark, print_benchmark_header, run_cs_benchmark};

// Global allocator that tracks peak memory usage.
#[global_allocator]
static RECURRENCE_PEAK_ALLOC: PeakAlloc<System> = PeakAlloc::new(System);

const DEFAULT_LOG_ITERS: u32 = 16;
const DEFAULT_LOG_INV_RATE: usize = 1;

struct RecurrenceBenchmark {
	log_iters: u32,
	log_inv_rate: usize,
}

impl RecurrenceBenchmark {
	fn from_env() -> Self {
		let log_iters = env::var("LOG_ITERS")
			.ok()
			.and_then(|s| s.parse::<u32>().ok())
			.unwrap_or(DEFAULT_LOG_ITERS);
		let log_inv_rate = env::var("LOG_INV_RATE")
			.ok()
			.and_then(|s| s.parse::<usize>().ok())
			.unwrap_or(DEFAULT_LOG_INV_RATE);
		Self {
			log_iters,
			log_inv_rate,
		}
	}

	fn n_iters(&self) -> u64 {
		1u64 << self.log_iters
	}
}

impl ExampleBenchmark for RecurrenceBenchmark {
	type Params = Params;
	type Instance = Instance;
	type Example = RecurrenceExample;

	fn create_params(&self) -> Self::Params {
		Params {
			log_iters: self.log_iters,
		}
	}

	fn create_instance(&self) -> Self::Instance {
		Instance {
			x1: Some(1),
			x2: Some(1),
		}
	}

	fn bench_name(&self) -> String {
		format!("log_iters_{}", self.log_iters)
	}

	fn throughput(&self) -> Throughput {
		// One "element" per recurrence iteration → reported as iterations/second.
		Throughput::Elements(self.n_iters())
	}

	fn proof_description(&self) -> String {
		format!("2^{} iterations", self.log_iters)
	}

	fn log_inv_rate(&self) -> usize {
		self.log_inv_rate
	}

	fn print_params(&self) {
		let params_list = vec![
			("Iterations".to_string(), format!("2^{} = {}", self.log_iters, self.n_iters())),
			(
				"Per iteration".to_string(),
				"AND + ADD + MUL  →  2 AND + 1 MUL constraints".to_string(),
			),
			("Log inverse rate".to_string(), self.log_inv_rate.to_string()),
		];
		print_benchmark_header("Iterated recurrence", &params_list);
	}
}

fn bench_recurrence(c: &mut Criterion) {
	let benchmark = RecurrenceBenchmark::from_env();
	run_cs_benchmark(c, benchmark, "recurrence", &RECURRENCE_PEAK_ALLOC);
}

criterion_group!(benches, bench_recurrence);
criterion_main!(benches);
