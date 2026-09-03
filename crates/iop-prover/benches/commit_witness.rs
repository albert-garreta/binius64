// Copyright 2026 The Binius Developers
//! Benchmark for the witness FRI commitment across power-of-two witness sizes.
//!
//! `commit_interleaved` is the primitive behind the "Commit Witness" / "FRI Commit" span of
//! `Prover::prove`: it Reed-Solomon encodes the packed witness and Merkle-commits the codeword.
//! Its cost depends only on the (power-of-two) witness size, `log_inv_rate`, and `log_batch_size`
//! -- not on circuit semantics -- so this isolates the commit cost the SHA-256 proof pays.
//!
//! The witness is benchmarked as `2^log_msg_len` B128 field elements. SHA-256 proving uses
//! `log_batch_size = 4` and `log_inv_rate = 1`; `log_msg_len = 16` corresponds to the
//! 128-compression (8176-byte) SHA-256 circuit.

use binius_field::{BinaryField128bGhash as B128, arch::OptimalPackedB128 as P};
use binius_hash::StdHashSuite;
use binius_iop::fri::{ConstantArityStrategy, FRIParams};
use binius_iop_prover::{fri::commit_interleaved, merkle_tree::prover::BinaryMerkleTreeProver};
use binius_math::{
	BinarySubspace,
	ntt::{NeighborsLastMultiThread, domain_context::GenericPreExpanded},
	test_utils::random_field_buffer,
};
use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use rand::{SeedableRng, rngs::StdRng};

/// Interleaving batch size used by SHA-256 proving.
const LOG_BATCH_SIZE: usize = 4;
/// Reed-Solomon inverse rate used by SHA-256 proving.
const LOG_INV_RATE: usize = 1;
/// FRI test-query count (irrelevant to commit cost, but required to build `FRIParams`).
const N_TEST_QUERIES: usize = 232;

fn bench_commit_witness(c: &mut Criterion) {
	let mut group = c.benchmark_group("commit_witness");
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

		let mut rng = StdRng::seed_from_u64(0);
		let message = random_field_buffer::<P>(&mut rng, log_msg_len);

		// Throughput in bytes of witness committed (B128 = 16 bytes/element).
		group.throughput(Throughput::Bytes((1u64 << log_msg_len) * 16));

		group.bench_function(BenchmarkId::from_parameter(log_msg_len), |b| {
			b.iter(|| {
				std::hint::black_box(
					commit_interleaved(&params, &ntt, &merkle_prover, message.to_ref()).unwrap(),
				)
			})
		});
	}

	group.finish();
}

criterion_group!(benches, bench_commit_witness);
criterion_main!(benches);
