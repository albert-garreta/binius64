// Copyright 2026 The Binius Developers
//! Benchmark for the BaseFold PCS opening across power-of-two witness sizes.
//!
//! After the witness is committed, the prover *opens* the polynomial commitment at the
//! evaluation point produced by the constraint-system sumchecks. This is the "Basefold" span of
//! `Prover::prove` -- the dominant part of the "PCS Opening" phase -- consisting of `log_msg_len`
//! rounds of bivariate-product sumcheck interleaved with FRI folding, followed by the FRI query
//! phase. (The rest of the "PCS Opening" phase is the ring-switching reduction, which lives in
//! `binius-prover` and is not measured here.)
//!
//! Witness size is `2^log_msg_len` B128 field elements; `log_msg_len = 16` corresponds to the
//! 128-compression (8176-byte) SHA-256 circuit. SHA-256 proving uses `log_batch_size = 4` and
//! `log_inv_rate = 1`.

use binius_field::{BinaryField128bGhash as B128, arch::OptimalPackedB128 as P};
use binius_hash::{StdDigest, StdHashSuite};
use binius_iop::fri::{ConstantArityStrategy, FRIParams};
use binius_iop_prover::{
	basefold::BaseFoldProver,
	fri::{CommitOutput, FRIFoldProver, commit_interleaved},
	merkle_tree::prover::BinaryMerkleTreeProver,
};
use binius_math::{
	BinarySubspace,
	ntt::{NeighborsLastMultiThread, domain_context::GenericPreExpanded},
	test_utils::{random_field_buffer, random_scalars},
};
use binius_transcript::{ProverTranscript, fiat_shamir::HasherChallenger};
use criterion::{BatchSize, BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use rand::{SeedableRng, rngs::StdRng};

/// Interleaving batch size used by SHA-256 proving.
const LOG_BATCH_SIZE: usize = 4;
/// Reed-Solomon inverse rate used by SHA-256 proving.
const LOG_INV_RATE: usize = 1;
/// FRI test-query count for 96-bit security at `log_inv_rate = 1`.
const N_TEST_QUERIES: usize = 232;

type Challenger = HasherChallenger<StdDigest>;

fn bench_pcs_open(c: &mut Criterion) {
	let mut group = c.benchmark_group("pcs_open");
	group.sample_size(10);

	// Witness size = 2^log_msg_len B128 elements. log_msg_len = log_dim + LOG_BATCH_SIZE.
	for log_msg_len in 12..=20 {
		let log_dim = log_msg_len - LOG_BATCH_SIZE;

		// NTT over the codeword evaluation domain (dimension = log_dim + log_inv_rate).
		let subspace = BinarySubspace::<B128>::with_dim(log_dim + LOG_INV_RATE);
		let domain_context = GenericPreExpanded::generate_from_subspace(&subspace);
		let log_num_shares =
			(binius_utils::rayon::current_num_threads().ilog2() as usize).min(log_dim);
		let ntt = NeighborsLastMultiThread::new(domain_context, log_num_shares);

		let merkle_prover = BinaryMerkleTreeProver::<B128, StdHashSuite>::new();

		let params = FRIParams::with_strategy(
			&ntt.domain_context,
			merkle_prover.scheme(),
			log_msg_len,
			Some(LOG_BATCH_SIZE),
			LOG_INV_RATE,
			N_TEST_QUERIES,
			&ConstantArityStrategy::new(2),
		)
		.expect("valid FRI params");

		group.throughput(Throughput::Bytes((1u64 << log_msg_len) * 16));

		group.bench_function(BenchmarkId::from_parameter(log_msg_len), |b| {
			b.iter_batched(
				|| {
					// Untimed: fresh witness + transparent poly + a real FRI commitment.
					// (The opening's cost is size-driven, not value-dependent, so random
					// inputs and an arbitrary claim measure the same work as a real proof.)
					let mut rng = StdRng::seed_from_u64(0);
					let multilinear = random_field_buffer::<P>(&mut rng, log_msg_len);
					let transparent = random_field_buffer::<P>(&mut rng, log_msg_len);
					let claim = random_scalars::<B128>(&mut rng, 1)[0];
					let CommitOutput {
						committed, codeword, ..
					} = commit_interleaved(&params, &ntt, &merkle_prover, multilinear.to_ref())
						.expect("commit");
					let transcript = ProverTranscript::new(Challenger::default());
					(multilinear, transparent, claim, codeword, committed, transcript)
				},
				|(multilinear, transparent, claim, codeword, committed, mut transcript)| {
					let fri_folder =
						FRIFoldProver::new(&params, &ntt, &merkle_prover, codeword, &committed)
							.expect("fri folder");
					let prover = BaseFoldProver::new(multilinear, transparent, claim, fri_folder);
					prover.prove(&mut transcript).expect("basefold prove");
				},
				BatchSize::PerIteration,
			)
		});
	}

	group.finish();
}

criterion_group!(benches, bench_pcs_open);
criterion_main!(benches);
