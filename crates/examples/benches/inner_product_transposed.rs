// Copyright 2026 The Binius Developers
//! End-to-end benchmark for the **transposed** binary-witness integer inner product.
//!
//! Same statement as `benches/inner_product.rs` — `⟨v, w⟩ = c` with `v` public and `w` a private
//! bit-vector — but the optimized encoding: `v` baked as constant bit-masks, `w` committed
//! packed (64 bits/word), and a carry-save popcount reduction. ≈3.7 AND constraints per element
//! (vs 4.25 direct), and both the AND count and the committed value vector drop below the next
//! power-of-two padding boundary, roughly halving what the prover pays for commitment and the
//! BitAnd reduction. See [`binius_examples::circuits::inner_product_transposed`].
//!
//! Knobs (env vars):
//!  * `LOG_LEN`      — base-2 log of the vector length (default 16)
//!  * `BITS`         — public value width in bits (default 110)
//!  * `LOG_INV_RATE` — log inverse rate of the proof system (default 1)
//!
//! Example: `LOG_LEN=20 cargo bench -p binius-examples --bench inner_product_transposed`

mod utils;

use std::{alloc::System, env};

use binius_examples::circuits::inner_product_transposed::{
	InnerProductTransposedExample, Instance, Params,
};
use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use peakmem_alloc::PeakAlloc;
use utils::{ExampleBenchmark, print_benchmark_header, run_cs_benchmark};

// Global allocator that tracks peak memory usage.
#[global_allocator]
static INNER_PRODUCT_T_PEAK_ALLOC: PeakAlloc<System> = PeakAlloc::new(System);

const DEFAULT_LOG_LEN: u32 = 16;
const DEFAULT_BITS: u32 = 110;
const DEFAULT_LOG_INV_RATE: usize = 1;

struct InnerProductTransposedBenchmark {
	log_len: u32,
	bits: u32,
	log_inv_rate: usize,
}

impl InnerProductTransposedBenchmark {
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

impl ExampleBenchmark for InnerProductTransposedBenchmark {
	type Params = Params;
	type Instance = Instance;
	type Example = InnerProductTransposedExample;

	fn create_params(&self) -> Self::Params {
		Params {
			log_len: self.log_len,
			bits: self.bits,
			v_seed: 0x0123_4567_89ab_cdef,
		}
	}

	fn create_instance(&self) -> Self::Instance {
		Instance { seed: None }
	}

	fn bench_name(&self) -> String {
		format!("log_len_{}_bits_{}", self.log_len, self.bits)
	}

	fn throughput(&self) -> Throughput {
		Throughput::Elements(self.len())
	}

	fn proof_description(&self) -> String {
		format!(
			"<v, w> over 2^{} {}-bit values, binary witness (transposed)",
			self.log_len, self.bits
		)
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
			(
				"Value width".to_string(),
				format!("{} bits (constant masks in-circuit)", self.bits),
			),
			(
				"Witness".to_string(),
				"packed bits, 64 per committed word (no selector blow-up)".to_string(),
			),
			(
				"Per element".to_string(),
				format!(
					"~{:.2} AND (masks) + ~{:.2} AND (CSA carries) + ~1/24 AND (recommits), 0 MUL",
					self.bits as f64 / 64.0,
					self.bits as f64 / 64.0
				),
			),
			("Log inverse rate".to_string(), self.log_inv_rate.to_string()),
		];
		print_benchmark_header(
			"Binary-witness integer inner product, transposed encoding (end-to-end)",
			&params_list,
		);
	}
}

fn bench_inner_product_transposed(c: &mut Criterion) {
	let benchmark = InnerProductTransposedBenchmark::from_env();
	run_cs_benchmark(c, benchmark, "inner_product_transposed", &INNER_PRODUCT_T_PEAK_ALLOC);
}

criterion_group!(benches, bench_inner_product_transposed);
criterion_main!(benches);
