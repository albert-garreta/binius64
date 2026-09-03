// Copyright 2026 The Binius Developers
//! End-to-end benchmark for the binary-witness integer inner product `⟨v, w⟩ = c`.
//!
//! Measures witness-generation, proof-generation and verification cost — plus **proof size** and
//! peak memory — for a circuit that proves knowledge of a bit-vector `w ∈ {0,1}^N`, `N =
//! 2^LOG_LEN`, whose integer inner product with a public vector of `N` values below `2^BITS`
//! equals a public integer. See [`binius_examples::circuits::inner_product`] for the encoding
//! (≈4.3 AND constraints per element, 0 MUL).
//!
//! This runs the **complete** proof system: commitment, the AND/MUL reductions, the shift
//! reduction, ring-switching and the PCS opening.
//!
//! Knobs (env vars):
//!  * `LOG_LEN`      — base-2 log of the vector length (default 16, i.e. 65536 elements)
//!  * `BITS`         — public value width in bits, 65..=126 (default 110)
//!  * `LOG_INV_RATE` — log inverse rate of the proof system (default 1)
//!
//! Example: `LOG_LEN=20 BITS=110 cargo bench -p binius-examples --bench inner_product`

mod utils;

use std::{alloc::System, env};

use binius_examples::circuits::inner_product::{InnerProductExample, Instance, Params};
use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use peakmem_alloc::PeakAlloc;
use utils::{ExampleBenchmark, print_benchmark_header, run_cs_benchmark};

// Global allocator that tracks peak memory usage.
#[global_allocator]
static INNER_PRODUCT_PEAK_ALLOC: PeakAlloc<System> = PeakAlloc::new(System);

const DEFAULT_LOG_LEN: u32 = 16;
const DEFAULT_BITS: u32 = 110;
const DEFAULT_LOG_INV_RATE: usize = 1;

struct InnerProductBenchmark {
	log_len: u32,
	bits: u32,
	log_inv_rate: usize,
}

impl InnerProductBenchmark {
	fn from_env() -> Self {
		let log_len = env::var("LOG_LEN")
			.ok()
			.and_then(|s| s.parse::<u32>().ok())
			.unwrap_or(DEFAULT_LOG_LEN);
		let bits = env::var("BITS")
			.ok()
			.and_then(|s| s.parse::<u32>().ok())
			.unwrap_or(DEFAULT_BITS);
		let log_inv_rate = env::var("LOG_INV_RATE")
			.ok()
			.and_then(|s| s.parse::<usize>().ok())
			.unwrap_or(DEFAULT_LOG_INV_RATE);
		Self {
			log_len,
			bits,
			log_inv_rate,
		}
	}

	fn len(&self) -> u64 {
		1u64 << self.log_len
	}
}

impl ExampleBenchmark for InnerProductBenchmark {
	type Params = Params;
	type Instance = Instance;
	type Example = InnerProductExample;

	fn create_params(&self) -> Self::Params {
		Params {
			log_len: self.log_len,
			bits: self.bits,
			range_check_v: false,
		}
	}

	fn create_instance(&self) -> Self::Instance {
		Instance { seed: None }
	}

	fn bench_name(&self) -> String {
		format!("log_len_{}_bits_{}", self.log_len, self.bits)
	}

	fn throughput(&self) -> Throughput {
		// One "element" per inner-product term → reported as terms/second.
		Throughput::Elements(self.len())
	}

	fn proof_description(&self) -> String {
		format!("<v, w> over 2^{} {}-bit values, binary witness", self.log_len, self.bits)
	}

	fn log_inv_rate(&self) -> usize {
		self.log_inv_rate
	}

	fn print_params(&self) {
		let params_list = vec![
			(
				"Vector length".to_string(),
				format!("2^{} = {}", self.log_len, self.len()),
			),
			("Value width".to_string(), format!("{} bits (public v_i)", self.bits)),
			(
				"Witness".to_string(),
				"1 committed selector word per bit of w (MSB convention)".to_string(),
			),
			(
				"Per element".to_string(),
				"2 AND (select lo/hi) + 2 AND (iadd lo/hi) + ~2/7 AND (linear spills), 0 MUL"
					.to_string(),
			),
			("Log inverse rate".to_string(), self.log_inv_rate.to_string()),
		];
		print_benchmark_header("Binary-witness integer inner product (end-to-end)", &params_list);
	}
}

fn bench_inner_product(c: &mut Criterion) {
	let benchmark = InnerProductBenchmark::from_env();
	run_cs_benchmark(c, benchmark, "inner_product", &INNER_PRODUCT_PEAK_ALLOC);
}

criterion_group!(benches, bench_inner_product);
criterion_main!(benches);
