// Copyright 2026 The Binius Developers

//! Zip+ polynomial commitment scheme over GF(2^128) (Milestone 0).
//!
//! This is a standalone, Brakedown/Ligero-style **point-evaluation** polynomial
//! commitment scheme for multilinears whose coefficient/evaluation vector lives in
//! `BinaryField128bGhash` (B128 = GF(2^128)). It commits by Reed–Solomon-encoding the
//! rows of a `num_rows x row_len` matrix layout and Merkle-committing the codeword
//! *columns*, then opens an evaluation `f(z) = y` with the classic two-row Brakedown
//! protocol (an evaluation row and a random proximity row), checked at `t` random
//! columns.
//!
//! Reused binius64 machinery:
//! - Reed–Solomon encoder + additive NTT ([`binius_math::ReedSolomonCode`]). Because the
//!   RS encoder is B128-*linear* (not merely F2-linear), the same `encode` map serves the
//!   prover and the verifier's re-encoding of the combination rows — there is no lift.
//! - Merkle column commitment ([`crate::merkle_tree::MerkleTreeProver::commit`] with
//!   `batch_size = num_rows`, so each leaf is exactly one Brakedown column) and the
//!   verifier-side [`binius_iop::merkle_tree::MerkleTreeScheme`].
//! - Fiat–Shamir transcript ([`binius_transcript`]).
//!
//! Scope of M0: a *point-evaluation* PCS only (no embedded sumcheck, no channel wiring,
//! non-hiding). The inner-product reduction and the `IOP*Channel` adapters are later
//! milestones; the verifier here also lives in this prover crate for now and will move to
//! `binius_iop` when wired into the verifier.
//!
//! Soundness: proven unique-decoding regime. The Reed–Solomon code meets the Singleton
//! bound, so its relative minimum distance is `delta = 1 - rate = 1 - 2^-log_inv_rate`; the
//! per-query testing radius is `delta/2`, giving column-test error `(1 - delta/2)^t`. See
//! [`ZipParams::recommended_n_queries`].

use binius_field::{BinaryField128bGhash as B128, Field};
use binius_iop::merkle_tree::MerkleTreeScheme;
use binius_math::{
	FieldBuffer, ReedSolomonCode,
	ntt::{NeighborsLastSingleThread, domain_context::GenericPreExpanded},
};
use binius_transcript::{
	ProverTranscript, VerifierTranscript,
	fiat_shamir::{CanSample, CanSampleBits, Challenger},
};
use binius_utils::{DeserializeBytes, SerializeBytes};

use crate::merkle_tree::MerkleTreeProver;

/// Errors produced by the Zip+ verifier.
#[derive(Debug)]
pub enum ZipError {
	/// A Merkle-tree operation failed.
	Merkle(binius_iop::merkle_tree::Error),
	/// A transcript read failed.
	Transcript(binius_transcript::Error),
	/// `<c_eval, q1> != y`: the claimed evaluation is inconsistent with the evaluation row.
	EvalMismatch,
	/// Evaluation-row encoding disagrees with the opened column at the given index.
	ProximityEval { index: usize },
	/// Proximity-row encoding disagrees with the opened column at the given index.
	ProximityTest { index: usize },
}

impl From<binius_iop::merkle_tree::Error> for ZipError {
	fn from(e: binius_iop::merkle_tree::Error) -> Self {
		ZipError::Merkle(e)
	}
}

impl From<binius_transcript::Error> for ZipError {
	fn from(e: binius_transcript::Error) -> Self {
		ZipError::Transcript(e)
	}
}

/// The `num_rows x row_len` matrix layout of the committed multilinear.
///
/// The committed vector has `2^(log_num_rows + log_row_len)` elements laid out row-major:
/// element index `i * row_len + j` is matrix entry `M[i][j]`. The low `log_row_len`
/// variables of the multilinear index the columns; the high `log_num_rows` variables index
/// the rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZipShape {
	/// log2 of the number of rows (= number of matrix rows / codeword rows).
	pub log_num_rows: usize,
	/// log2 of the message row length (= number of matrix columns).
	pub log_row_len: usize,
}

impl ZipShape {
	pub fn num_rows(&self) -> usize {
		1 << self.log_num_rows
	}

	pub fn row_len(&self) -> usize {
		1 << self.log_row_len
	}

	/// log2 of the committed multilinear's length.
	pub fn log_msg_len(&self) -> usize {
		self.log_num_rows + self.log_row_len
	}

	/// The committed multilinear's length, `num_rows * row_len`.
	pub fn msg_len(&self) -> usize {
		1 << self.log_msg_len()
	}
}

/// Parameters for a Zip+ commitment: the matrix shape, the Reed–Solomon rate, the number of
/// column-opening queries, and the (owned) RS encoder shared by the prover and verifier.
#[derive(Debug)]
pub struct ZipParams {
	shape: ZipShape,
	log_inv_rate: usize,
	n_queries: usize,
	rs_code: ReedSolomonCode<B128>,
	ntt: NeighborsLastSingleThread<GenericPreExpanded<B128>>,
}

impl ZipParams {
	/// Builds parameters for the given shape, inverse-rate, and query count.
	pub fn new(shape: ZipShape, log_inv_rate: usize, n_queries: usize) -> Self {
		let rs_code = ReedSolomonCode::<B128>::new(shape.log_row_len, log_inv_rate);
		let domain_context = GenericPreExpanded::<B128>::generate_from_subspace(rs_code.subspace());
		let ntt = NeighborsLastSingleThread::new(domain_context);
		Self {
			shape,
			log_inv_rate,
			n_queries,
			rs_code,
			ntt,
		}
	}

	pub fn shape(&self) -> ZipShape {
		self.shape
	}

	pub fn n_queries(&self) -> usize {
		self.n_queries
	}

	/// The codeword length per row, `row_len << log_inv_rate`.
	pub fn codeword_len(&self) -> usize {
		self.rs_code.len()
	}

	/// log2 of the codeword length per row (= Merkle tree depth).
	pub fn log_codeword_len(&self) -> usize {
		self.shape.log_row_len + self.log_inv_rate
	}

	/// Reed–Solomon-encodes a single message row (length `row_len`) into a codeword
	/// (length `codeword_len`). B128-linear.
	pub fn encode_row(&self, row: &[B128]) -> Vec<B128> {
		assert_eq!(row.len(), self.shape.row_len(), "row length must equal row_len");
		let msg = FieldBuffer::<B128>::from_values(row);
		let codeword = self.rs_code.encode_batch(&self.ntt, msg.to_ref(), 0);
		codeword.iter_scalars().collect()
	}

	/// Number of column openings `t` for `security_bits` bits in the proven
	/// unique-decoding regime: the smallest `t` with `(1 - delta/2)^t <= 2^-security_bits`,
	/// where `delta = 1 - 2^-log_inv_rate` is the RS relative minimum distance.
	pub fn recommended_n_queries(log_inv_rate: usize, security_bits: usize) -> usize {
		// rate = 2^-log_inv_rate; delta = 1 - rate; testing radius e = delta/2.
		let rate = 1.0_f64 / ((1u64 << log_inv_rate) as f64);
		let e = (1.0 - rate) / 2.0;
		// (1 - e)^t <= 2^-security_bits  <=>  t >= security_bits / -log2(1 - e)
		let per_query = -(1.0 - e).log2();
		(security_bits as f64 / per_query).ceil() as usize
	}
}

/// Prover's retained data after [`commit`]: the Merkle commitment and the material needed
/// to answer column openings.
pub struct ZipCommitData<MTP: MerkleTreeProver<B128>> {
	/// The Merkle root (the commitment).
	pub root: <MTP::Scheme as MerkleTreeScheme<B128>>::Digest,
	/// The Merkle tree depth, `log_codeword_len`.
	pub depth: usize,
	committed: MTP::Committed,
	/// Codeword columns, flat with each column's `num_rows` values contiguous:
	/// `columns[j * num_rows + i] = encode(M[i])[j]`.
	columns: Vec<B128>,
}

/// Commits to the multilinear `f` (length `num_rows * row_len`, row-major).
///
/// Encodes each matrix row with the RS code, lays the codeword out column-major
/// (each column = the `num_rows` codeword symbols at one position), Merkle-commits the
/// columns, observes the root into the transcript, and returns the opening hint.
pub fn commit<C, MTP>(
	params: &ZipParams,
	merkle_prover: &MTP,
	transcript: &mut ProverTranscript<C>,
	f: &[B128],
) -> Result<ZipCommitData<MTP>, ZipError>
where
	C: Challenger,
	MTP: MerkleTreeProver<B128>,
	<MTP::Scheme as MerkleTreeScheme<B128>>::Digest: SerializeBytes,
{
	let num_rows = params.shape.num_rows();
	let row_len = params.shape.row_len();
	let n = params.codeword_len();
	assert_eq!(f.len(), num_rows * row_len, "f length must equal num_rows * row_len");

	// columns[j * num_rows + i] = encode(M[i])[j]
	let mut columns = vec![B128::ZERO; n * num_rows];
	for i in 0..num_rows {
		let row = &f[i * row_len..(i + 1) * row_len];
		let codeword = params.encode_row(row);
		for j in 0..n {
			columns[j * num_rows + i] = codeword[j];
		}
	}

	// One leaf per codeword position, each holding that position's `num_rows` column values.
	let (commitment, committed) = merkle_prover.commit(&columns, num_rows)?;

	// Observe the root so the proximity challenge and query indices are bound to it.
	transcript.message().write(&commitment.root);

	Ok(ZipCommitData {
		root: commitment.root,
		depth: commitment.depth,
		committed,
		columns,
	})
}

/// Opens the evaluation `f(z)` and writes the proof to the transcript. Returns the claimed
/// value `y = f(z)`.
///
/// Transcript order (after the root, observed in [`commit`]): evaluation row `c_eval`
/// (observed) -> sample `gamma` -> proximity row `c_test` (observed) -> sample `t` column
/// indices -> Merkle layer digests + opened columns (decommitments).
pub fn open<C, MTP>(
	params: &ZipParams,
	merkle_prover: &MTP,
	transcript: &mut ProverTranscript<C>,
	commit_data: &ZipCommitData<MTP>,
	f: &[B128],
	z: &[B128],
) -> Result<B128, ZipError>
where
	C: Challenger,
	MTP: MerkleTreeProver<B128>,
	<MTP::Scheme as MerkleTreeScheme<B128>>::Digest: SerializeBytes,
{
	let num_rows = params.shape.num_rows();
	let row_len = params.shape.row_len();
	let log_n = params.log_codeword_len();
	assert_eq!(z.len(), params.shape.log_msg_len(), "z dimension must equal log_msg_len");
	assert_eq!(f.len(), num_rows * row_len, "f length must equal num_rows * row_len");

	let (z_lo, z_hi) = z.split_at(params.shape.log_row_len);
	let q1 = eq_tensor(z_lo); // length row_len (columns)
	let q0 = eq_tensor(z_hi); // length num_rows (rows)

	// Evaluation row c_eval = q0^T M = sum_i q0[i] * M[i][.]; claimed value y = <c_eval, q1>.
	let c_eval = combine_rows(f, num_rows, row_len, &q0);
	let y = dot(&c_eval, &q1);
	transcript.message().write_scalar_slice(&c_eval);

	// Proximity row c_test = gamma^T M with a transcript-fresh gamma.
	let gamma: Vec<B128> = transcript.sample_vec(num_rows);
	let c_test = combine_rows(f, num_rows, row_len, &gamma);
	transcript.message().write_scalar_slice(&c_test);

	// Column query indices, drawn after both rows are observed.
	let indices: Vec<usize> = (0..params.n_queries)
		.map(|_| transcript.sample_bits(log_n) as usize)
		.collect();

	// Merkle: write the once-verified layer, then each queried column + its branch.
	let layer_depth = merkle_prover
		.scheme()
		.optimal_verify_layer(params.n_queries, commit_data.depth);
	let layer = merkle_prover.layer(&commit_data.committed, layer_depth)?;
	transcript.decommitment().write_slice(layer);

	for &index in &indices {
		let column = &commit_data.columns[index * num_rows..(index + 1) * num_rows];
		let mut decommitment = transcript.decommitment();
		decommitment.write_scalar_slice(column);
		merkle_prover.prove_opening(&commit_data.committed, layer_depth, index, &mut decommitment)?;
	}

	Ok(y)
}

/// Verifies an evaluation proof that the committed multilinear evaluates to `y` at `z`.
///
/// Replays the prover's transcript order, then runs the three Brakedown checks at each
/// queried column: Merkle authenticity, evaluation-row encoding consistency, and
/// proximity-row encoding consistency, plus the global `<c_eval, q1> = y` check.
pub fn verify<C, MTScheme>(
	params: &ZipParams,
	merkle_scheme: &MTScheme,
	transcript: &mut VerifierTranscript<C>,
	z: &[B128],
	y: B128,
) -> Result<(), ZipError>
where
	C: Challenger,
	MTScheme: MerkleTreeScheme<B128>,
	MTScheme::Digest: SerializeBytes + DeserializeBytes,
{
	let num_rows = params.shape.num_rows();
	let row_len = params.shape.row_len();
	let log_n = params.log_codeword_len();
	let tree_depth = log_n;
	assert_eq!(z.len(), params.shape.log_msg_len(), "z dimension must equal log_msg_len");

	let root: MTScheme::Digest = transcript.message().read()?;

	let (z_lo, z_hi) = z.split_at(params.shape.log_row_len);
	let q1 = eq_tensor(z_lo);
	let q0 = eq_tensor(z_hi);

	// Evaluation row and the global evaluation check.
	let c_eval = transcript.message().read_scalar_slice::<B128>(row_len)?;
	if dot(&c_eval, &q1) != y {
		return Err(ZipError::EvalMismatch);
	}

	// Proximity row, bound by gamma sampled after c_eval.
	let gamma: Vec<B128> = transcript.sample_vec(num_rows);
	let c_test = transcript.message().read_scalar_slice::<B128>(row_len)?;

	let indices: Vec<usize> = (0..params.n_queries)
		.map(|_| transcript.sample_bits(log_n) as usize)
		.collect();

	// Once-verified Merkle layer.
	let layer_depth = merkle_scheme.optimal_verify_layer(params.n_queries, tree_depth);
	let layer_digests: Vec<MTScheme::Digest> =
		transcript.decommitment().read_vec(1 << layer_depth)?;
	merkle_scheme.verify_layer(&root, layer_depth, &layer_digests)?;

	// The verifier re-encodes both combination rows once (B128-linear RS encode).
	let enc_eval = params.encode_row(&c_eval);
	let enc_test = params.encode_row(&c_test);

	for &index in &indices {
		let mut decommitment = transcript.decommitment();
		let column = decommitment.read_scalar_slice::<B128>(num_rows)?;
		merkle_scheme.verify_opening(
			index,
			&column,
			layer_depth,
			tree_depth,
			&layer_digests,
			&mut decommitment,
		)?;

		// enc(c_eval)[index] = sum_i q0[i] * column[i]; enc(c_test)[index] = sum_i gamma[i] * column[i].
		let mut acc_eval = B128::ZERO;
		let mut acc_test = B128::ZERO;
		for i in 0..num_rows {
			acc_eval += q0[i] * column[i];
			acc_test += gamma[i] * column[i];
		}
		if enc_eval[index] != acc_eval {
			return Err(ZipError::ProximityEval { index });
		}
		if enc_test[index] != acc_test {
			return Err(ZipError::ProximityTest { index });
		}
	}

	Ok(())
}

/// `out[j] = sum_i coeffs[i] * M[i][j]`, the `coeffs`-weighted combination of the matrix's
/// rows (a length-`row_len` message row).
fn combine_rows(f: &[B128], num_rows: usize, row_len: usize, coeffs: &[B128]) -> Vec<B128> {
	let mut out = vec![B128::ZERO; row_len];
	for i in 0..num_rows {
		let c = coeffs[i];
		let row = &f[i * row_len..(i + 1) * row_len];
		for j in 0..row_len {
			out[j] += c * row[j];
		}
	}
	out
}

/// The multilinear equality-indicator tensor of `point`: `out[idx] = prod_b factor` where
/// the bit `b` of `idx` selects `point[b]` (bit set) or `1 - point[b]` (bit clear). Length
/// `2^point.len()`.
fn eq_tensor(point: &[B128]) -> Vec<B128> {
	let mut tensor = vec![B128::ONE];
	for &r in point {
		let one_minus_r = B128::ONE - r;
		let half = tensor.len();
		let mut next = vec![B128::ZERO; half * 2];
		for (idx, &val) in tensor.iter().enumerate() {
			next[idx] = val * one_minus_r;
			next[idx + half] = val * r;
		}
		tensor = next;
	}
	tensor
}

/// Inner product `sum_k a[k] * b[k]` over B128.
fn dot(a: &[B128], b: &[B128]) -> B128 {
	a.iter()
		.zip(b.iter())
		.fold(B128::ZERO, |acc, (&x, &y)| acc + x * y)
}

#[cfg(test)]
mod tests {
	use binius_field::BinaryField128bGhash as B128;
	use binius_hash::{StdDigest, StdHashSuite};
	use binius_math::test_utils::random_scalars;
	use binius_transcript::{ProverTranscript, fiat_shamir::HasherChallenger};
	use rand::{SeedableRng, rngs::StdRng};

	use super::*;
	use crate::merkle_tree::prover::BinaryMerkleTreeProver;

	type StdChallenger = HasherChallenger<StdDigest>;

	/// Naive multilinear evaluation `f(z) = sum_x eq(z, x) * f[x]`.
	fn naive_eval(f: &[B128], z: &[B128]) -> B128 {
		dot(&eq_tensor(z), f)
	}

	fn run_roundtrip(log_num_rows: usize, log_row_len: usize, log_inv_rate: usize, seed: u64) {
		let shape = ZipShape {
			log_num_rows,
			log_row_len,
		};
		let params = ZipParams::new(shape, log_inv_rate, 32);
		let merkle_prover = BinaryMerkleTreeProver::<B128, StdHashSuite>::new();

		let mut rng = StdRng::seed_from_u64(seed);
		let f = random_scalars::<B128>(&mut rng, shape.msg_len());
		let z = random_scalars::<B128>(&mut rng, shape.log_msg_len());

		let mut transcript = ProverTranscript::new(StdChallenger::default());
		let commit_data = commit(&params, &merkle_prover, &mut transcript, &f).unwrap();
		let y = open(&params, &merkle_prover, &mut transcript, &commit_data, &f, &z).unwrap();

		assert_eq!(y, naive_eval(&f, &z), "claimed eval must equal naive MLE eval");

		let mut verifier = transcript.into_verifier();
		verify(&params, merkle_prover.scheme(), &mut verifier, &z, y)
			.expect("honest proof must verify");
		verifier.finalize().unwrap();
	}

	#[test]
	fn roundtrip_square_and_rectangular_shapes() {
		// square, wide, tall, and a couple of rates
		run_roundtrip(3, 3, 1, 1);
		run_roundtrip(2, 5, 1, 2);
		run_roundtrip(5, 2, 1, 3);
		run_roundtrip(4, 4, 2, 4);
		run_roundtrip(1, 6, 1, 5);
	}

	#[test]
	fn roundtrip_single_row() {
		// num_rows = 1: the combination is trivial (gamma is length 1).
		run_roundtrip(0, 4, 1, 7);
	}

	#[test]
	fn rejects_wrong_claimed_value() {
		let shape = ZipShape {
			log_num_rows: 3,
			log_row_len: 3,
		};
		let params = ZipParams::new(shape, 1, 32);
		let merkle_prover = BinaryMerkleTreeProver::<B128, StdHashSuite>::new();

		let mut rng = StdRng::seed_from_u64(10);
		let f = random_scalars::<B128>(&mut rng, shape.msg_len());
		let z = random_scalars::<B128>(&mut rng, shape.log_msg_len());

		let mut transcript = ProverTranscript::new(StdChallenger::default());
		let commit_data = commit(&params, &merkle_prover, &mut transcript, &f).unwrap();
		let y = open(&params, &merkle_prover, &mut transcript, &commit_data, &f, &z).unwrap();

		let mut verifier = transcript.into_verifier();
		let result = verify(&params, merkle_prover.scheme(), &mut verifier, &z, y + B128::ONE);
		assert!(matches!(result, Err(ZipError::EvalMismatch)));
	}

	#[test]
	fn rejects_tampered_combination_rows() {
		// Commit honestly, but open with a tampered witness: the combination rows no longer
		// match the committed columns, which the proximity check must catch.
		let shape = ZipShape {
			log_num_rows: 3,
			log_row_len: 3,
		};
		let params = ZipParams::new(shape, 1, 32);
		let merkle_prover = BinaryMerkleTreeProver::<B128, StdHashSuite>::new();

		let mut rng = StdRng::seed_from_u64(11);
		let f = random_scalars::<B128>(&mut rng, shape.msg_len());
		let mut f_tampered = f.clone();
		f_tampered[0] += B128::ONE;
		let z = random_scalars::<B128>(&mut rng, shape.log_msg_len());

		let mut transcript = ProverTranscript::new(StdChallenger::default());
		let commit_data = commit(&params, &merkle_prover, &mut transcript, &f).unwrap();
		// Open with the tampered witness; y is consistent with the tampered rows (so the
		// EvalMismatch check passes) but the columns are the honest committed ones.
		let y = open(
			&params,
			&merkle_prover,
			&mut transcript,
			&commit_data,
			&f_tampered,
			&z,
		)
		.unwrap();

		let mut verifier = transcript.into_verifier();
		let result = verify(&params, merkle_prover.scheme(), &mut verifier, &z, y);
		assert!(
			matches!(result, Err(ZipError::ProximityEval { .. }) | Err(ZipError::ProximityTest { .. })),
			"tampered rows must be caught by a proximity check, got {result:?}"
		);
	}

	#[test]
	fn rejects_wrong_point() {
		let shape = ZipShape {
			log_num_rows: 3,
			log_row_len: 3,
		};
		let params = ZipParams::new(shape, 1, 32);
		let merkle_prover = BinaryMerkleTreeProver::<B128, StdHashSuite>::new();

		let mut rng = StdRng::seed_from_u64(12);
		let f = random_scalars::<B128>(&mut rng, shape.msg_len());
		let z = random_scalars::<B128>(&mut rng, shape.log_msg_len());
		let z_wrong = random_scalars::<B128>(&mut rng, shape.log_msg_len());

		let mut transcript = ProverTranscript::new(StdChallenger::default());
		let commit_data = commit(&params, &merkle_prover, &mut transcript, &f).unwrap();
		let y = open(&params, &merkle_prover, &mut transcript, &commit_data, &f, &z).unwrap();

		let mut verifier = transcript.into_verifier();
		// Verify against a different point with the same claimed value.
		let result = verify(&params, merkle_prover.scheme(), &mut verifier, &z_wrong, y);
		assert!(result.is_err(), "verifying at the wrong point must fail");
	}

	#[test]
	fn recommended_n_queries_matches_unique_decoding() {
		// rate 1/2: delta = 1/2, e = 1/4, per-query = -log2(3/4) ~ 0.415, t ~ ceil(128/0.415) = 309.
		let t = ZipParams::recommended_n_queries(1, 128);
		assert_eq!(t, 309);
		// rate 1/4: delta = 3/4, e = 3/8, per-query = -log2(5/8) ~ 0.678, t ~ ceil(128/0.678) = 189.
		let t = ZipParams::recommended_n_queries(2, 128);
		assert_eq!(t, 189);
	}
}
