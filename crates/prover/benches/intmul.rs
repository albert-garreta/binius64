// Copyright 2025 Irreducible Inc.
//! Benchmark for the `intmul` GKR reduction **in isolation**.
//!
//! IMPORTANT — the proof size and verification time reported here are NOT the cost of proving
//! integer multiplication. This benchmark covers only the GKR/sumcheck reduction: there is no
//! commitment and no PCS opening anywhere in it. `verify` returns *unchecked evaluation claims*
//! on the multilinear extensions of `a`, `b`, `c_lo`, `c_hi`; discharging those claims against
//! committed data is what the full system does (`binius_verifier::verify` → shift reduction →
//! ring-switching → PCS opening), and that step dominates both proof size and verify time.
//!
//! Consequently the transcript here is ~10 KB and grows only logarithmically in the number of
//! multiplications, and verification takes tens of microseconds. For end-to-end numbers — the
//! ones to quote — use `cargo bench -p binius-examples --bench intmul_chain`.
use binius_field::{BinaryField128bGhash, PackedBinaryGhash1x128b};
use binius_prover::protocols::intmul::{prove::IntMulProver, witness::Witness};
use binius_transcript::{ProverTranscript, VerifierTranscript};
use binius_verifier::{config::StdChallenger, protocols::intmul::verify};
use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use rand::prelude::*;

type P = PackedBinaryGhash1x128b;

/// 16-bit multiplicands, 32-bit product (16x16->32).
const LOG_BITS: usize = 4;
const BITS: u32 = 1 << LOG_BITS;

fn generate_test_data(log_num: usize) -> (Vec<u64>, Vec<u64>, Vec<u64>, Vec<u64>) {
	let num_exponents = 1 << log_num;
	let mut rng = StdRng::seed_from_u64(0);

	let mut a = Vec::with_capacity(num_exponents);
	let mut b = Vec::with_capacity(num_exponents);
	let mut c_lo = Vec::with_capacity(num_exponents);
	let mut c_hi = Vec::with_capacity(num_exponents);

	for _ in 0..num_exponents {
		let a_i = rng.random_range(1..1u64 << BITS);
		let b_i = rng.random_range(1..1u64 << BITS);

		let full_result = a_i * b_i;

		let c_lo_i = full_result & ((1 << BITS) - 1);
		let c_hi_i = full_result >> BITS;

		a.push(a_i);
		b.push(b_i);
		c_lo.push(c_lo_i);
		c_hi.push(c_hi_i);
	}

	(a, b, c_lo, c_hi)
}

fn bench_intmul_prove(c: &mut Criterion) {
	let mut group = c.benchmark_group("intmul_phases");
	group.sample_size(10);

	let log_num = 20;
	group.throughput(Throughput::Elements(1 << log_num));
	let num_exponents = 1 << log_num;
	let (a, b, c_lo, c_hi) = generate_test_data(log_num);

	group.bench_with_input(
		BenchmarkId::new("witness", num_exponents),
		&num_exponents,
		|bencher, _| {
			bencher.iter(|| Witness::<P, _, _>::new(LOG_BITS, &a, &b, &c_lo, &c_hi).unwrap())
		},
	);

	// prove
	let witness = Witness::<P, _, _>::new(LOG_BITS, &a, &b, &c_lo, &c_hi).unwrap();

	group.bench_with_input(
		BenchmarkId::new("prove", num_exponents),
		&witness,
		|bencher, witness| {
			bencher.iter_with_setup(
				|| {
					let prover_transcript = ProverTranscript::<StdChallenger>::default();
					(witness.clone(), prover_transcript)
				},
				|(witness, mut prover_transcript)| {
					let mut intmul_prover = IntMulProver::new(0, &mut prover_transcript);
					intmul_prover.prove(witness).unwrap();
				},
			)
		},
	);

	// execute + prove
	group.bench_with_input(
		BenchmarkId::new("combined", num_exponents),
		&num_exponents,
		|bencher, _| {
			bencher.iter(|| {
				let witness = Witness::<P, _, _>::new(LOG_BITS, &a, &b, &c_lo, &c_hi).unwrap();

				let mut prover_transcript = ProverTranscript::<StdChallenger>::default();
				let mut intmul_prover = IntMulProver::new(0, &mut prover_transcript);
				intmul_prover.prove(witness).unwrap();
			})
		},
	);

	// Prove once out-of-band to obtain the proof, report its size, and benchmark verification.
	let proof = {
		let mut prover_transcript = ProverTranscript::<StdChallenger>::default();
		let mut intmul_prover = IntMulProver::new(0, &mut prover_transcript);
		intmul_prover.prove(witness.clone()).unwrap();
		prover_transcript.finalize()
	};
	println!(
		"\n!! REDUCTION ONLY — no commitment, no PCS opening. Not a full proof.\n\
		 !! For end-to-end cost run: cargo bench -p binius-examples --bench intmul_chain\n"
	);
	println!(
		"intmul reduction transcript ({} mults, {}x{}->{} bit): {} bytes ({:.2} KiB)",
		num_exponents,
		1 << LOG_BITS,
		1 << LOG_BITS,
		1 << (LOG_BITS + 1),
		proof.len(),
		proof.len() as f64 / 1024.0
	);

	let verifier_template = VerifierTranscript::new(StdChallenger::default(), proof);
	group.bench_with_input(
		BenchmarkId::new("verify", num_exponents),
		&verifier_template,
		|bencher, template| {
			bencher.iter_with_setup(
				|| template.clone(),
				|mut verifier_transcript| {
					verify::<BinaryField128bGhash, _>(LOG_BITS, log_num, &mut verifier_transcript)
						.unwrap();
					verifier_transcript.finalize().unwrap();
				},
			)
		},
	);

	group.finish();
}

criterion_group!(intmul_benches, bench_intmul_prove);
criterion_main!(intmul_benches);
