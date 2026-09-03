// Copyright 2026 The Binius Developers
//! End-to-end benchmark for wide integer multiplication `x_i * y_i = z_i`.
//!
//! Measures witness-generation, proof-generation and verification cost — plus proof size and peak
//! memory — for `2^LOG_MULS` independent multiplications of `64 * LIMBS`-bit integers producing
//! exact `128 * LIMBS`-bit products. The default `LIMBS=2` gives 128x128->256.
//!
//! Binius64's native `imul` is 64x64->128, so wide multiplication is composed from it: schoolbook
//! below 8 limbs (LIMBS^2 native MULs), Karatsuba above. Unlike the single-word case, both halves
//! of every partial product are consumed, so the `imul` high-word AND check is not elided, and
//! carry propagation through the accumulation costs further AND constraints. Measured for
//! 128x128->256: 4 MUL and 11 AND constraints per multiplication.
//!
//! Knobs (env vars):
//!  * `LOG_MULS`     — base-2 log of the multiplication count (default 11)
//!  * `LIMBS`        — 64-bit limbs per operand (default 2, i.e. 128-bit operands)
//!  * `ZK`           — set to 1 to prove in zero-knowledge (default off)
//!  * `LOG_INV_RATE` — log inverse rate of the proof system (default 1)
//!
//! Example: `LOG_MULS=11 LIMBS=2 cargo bench -p binius-examples --bench bignum_mul`

mod utils;

use std::{alloc::System, env};

use binius_examples::circuits::bignum_mul::{BignumMulExample, Instance, Params};
use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use peakmem_alloc::PeakAlloc;
use utils::{ExampleBenchmark, print_benchmark_header, run_cs_benchmark, run_cs_benchmark_zk};

// Global allocator that tracks peak memory usage.
#[global_allocator]
static BIGNUM_MUL_PEAK_ALLOC: PeakAlloc<System> = PeakAlloc::new(System);

const DEFAULT_LOG_MULS: u32 = 11;
const DEFAULT_LIMBS: usize = 2;
const DEFAULT_LOG_INV_RATE: usize = 1;

struct BignumMulBenchmark {
	log_muls: u32,
	limbs: usize,
	log_inv_rate: usize,
}

impl BignumMulBenchmark {
	fn from_env() -> Self {
		let log_muls = env::var("LOG_MULS")
			.ok()
			.and_then(|s| s.parse::<u32>().ok())
			.unwrap_or(DEFAULT_LOG_MULS);
		let limbs = env::var("LIMBS")
			.ok()
			.and_then(|s| s.parse::<usize>().ok())
			.unwrap_or(DEFAULT_LIMBS);
		let log_inv_rate = env::var("LOG_INV_RATE")
			.ok()
			.and_then(|s| s.parse::<usize>().ok())
			.unwrap_or(DEFAULT_LOG_INV_RATE);
		Self {
			log_muls,
			limbs,
			log_inv_rate,
		}
	}

	fn n_muls(&self) -> u64 {
		1u64 << self.log_muls
	}

	fn bit_width(&self) -> usize {
		64 * self.limbs
	}
}

impl ExampleBenchmark for BignumMulBenchmark {
	type Params = Params;
	type Instance = Instance;
	type Example = BignumMulExample;

	fn create_params(&self) -> Self::Params {
		Params {
			log_muls: self.log_muls,
			limbs: self.limbs,
		}
	}

	fn create_instance(&self) -> Self::Instance {
		Instance { seed: None }
	}

	fn bench_name(&self) -> String {
		format!("log_muls_{}_bits_{}", self.log_muls, self.bit_width())
	}

	fn throughput(&self) -> Throughput {
		// One "element" per wide multiplication.
		Throughput::Elements(self.n_muls())
	}

	fn proof_description(&self) -> String {
		format!("2^{} {}-bit multiplications", self.log_muls, self.bit_width())
	}

	fn log_inv_rate(&self) -> usize {
		self.log_inv_rate
	}

	fn print_params(&self) {
		let w = self.bit_width();
		let params_list = vec![
			(
				"Multiplications".to_string(),
				format!("2^{} = {}", self.log_muls, self.n_muls()),
			),
			("Operand width".to_string(), format!("{0}x{0}->{1} ({2} limbs)", w, 2 * w, self.limbs)),
			(
				"Native MULs each".to_string(),
				format!("{} (schoolbook 64x64->128)", self.limbs * self.limbs),
			),
			("Log inverse rate".to_string(), self.log_inv_rate.to_string()),
		];
		print_benchmark_header("Wide integer multiplication (end-to-end)", &params_list);
	}
}

fn bench_bignum_mul(c: &mut Criterion) {
	let benchmark = BignumMulBenchmark::from_env();
	// `ZK=1` switches to the zero-knowledge prover/verifier pair. The ZK construction is
	// recursive (it proves the inner verifier), so expect a large prover-side cost, not a
	// small delta.
	let zk = env::var("ZK").map(|v| v != "0").unwrap_or(false);
	if zk {
		run_cs_benchmark_zk(c, benchmark, "bignum_mul", &BIGNUM_MUL_PEAK_ALLOC);
	} else {
		run_cs_benchmark(c, benchmark, "bignum_mul", &BIGNUM_MUL_PEAK_ALLOC);
	}
}

criterion_group!(benches, bench_bignum_mul);
criterion_main!(benches);
