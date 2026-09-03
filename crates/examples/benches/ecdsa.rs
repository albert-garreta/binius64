// Copyright 2025 Irreducible Inc.
//! Bare ECDSA (secp256k1) signature verification benchmark — ecrecover only, no in-circuit
//! hashing.

mod utils;

use std::alloc::System;

use binius_examples::circuits::ecdsa::{EcdsaExample, Instance, Params};
use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use peakmem_alloc::PeakAlloc;
use utils::{ExampleBenchmark, SignBenchConfig, print_benchmark_header, run_cs_benchmark};

// Global allocator that tracks peak memory usage
#[global_allocator]
static ECDSA_PEAK_ALLOC: PeakAlloc<System> = PeakAlloc::new(System);

struct EcdsaBenchmark {
	config: SignBenchConfig,
}

impl EcdsaBenchmark {
	fn new() -> Self {
		let config = SignBenchConfig::from_env(1); // default: 1 signature
		Self { config }
	}
}

impl ExampleBenchmark for EcdsaBenchmark {
	type Params = Params;
	type Instance = Instance;
	type Example = EcdsaExample;

	fn create_params(&self) -> Self::Params {
		Params {
			n_signatures: self.config.n_signatures,
		}
	}

	fn create_instance(&self) -> Self::Instance {
		Instance {}
	}

	fn bench_name(&self) -> String {
		format!("sig_{}", self.config.n_signatures)
	}

	fn throughput(&self) -> Throughput {
		Throughput::Elements(self.config.n_signatures as u64)
	}

	fn proof_description(&self) -> String {
		format!("{} signatures", self.config.n_signatures)
	}

	fn log_inv_rate(&self) -> usize {
		self.config.log_inv_rate
	}

	fn print_params(&self) {
		let params_list = vec![
			("Signatures".to_string(), self.config.n_signatures.to_string()),
			("Log inverse rate".to_string(), self.config.log_inv_rate.to_string()),
		];
		print_benchmark_header("Ecdsa", &params_list);
	}
}

fn bench_ecdsa_signatures(c: &mut Criterion) {
	let benchmark = EcdsaBenchmark::new();
	run_cs_benchmark(c, benchmark, "ecdsa", &ECDSA_PEAK_ALLOC);
}

criterion_group!(ecdsa, bench_ecdsa_signatures);
criterion_main!(ecdsa);
