// Copyright 2025 Irreducible Inc.
//! Common benchmark runner for constraint system benchmarks

use std::{error::Error, time::Instant};

use binius_examples::{ExampleCircuit, setup};
use binius_frontend::{CircuitBuilder, CircuitStat};
use binius_hash::StdHashSuite;
use binius_utils::{platform_diagnostics::PlatformDiagnostics, serialization::SerializeBytes};
use binius_verifier::{
	config::StdChallenger,
	transcript::{ProverTranscript, VerifierTranscript},
};
use criterion::{BenchmarkId, Criterion, Throughput};
use peakmem_alloc::PeakAllocTrait;

/// Trait for standardized constraint system benchmarks
pub trait ExampleBenchmark {
	/// Type for circuit parameters
	type Params: Clone;
	/// Type for circuit instance
	type Instance: Clone;
	/// Type for the example circuit
	type Example: ExampleCircuit<Instance = Self::Instance, Params = Self::Params>;

	/// Create benchmark parameters from environment/config
	fn create_params(&self) -> Self::Params;

	/// Create benchmark instance
	fn create_instance(&self) -> Self::Instance;

	/// Build the example circuit - has default implementation that calls Example::build
	fn build_example_circuit(
		params: Self::Params,
		builder: &mut CircuitBuilder,
	) -> Result<Self::Example, Box<dyn Error>> {
		Self::Example::build(params, builder).map_err(Into::into)
	}

	/// Get benchmark name for reporting
	fn bench_name(&self) -> String;

	/// Get throughput for benchmarking (e.g., bytes, elements)
	fn throughput(&self) -> Throughput;

	/// Get description for proof size reporting
	fn proof_description(&self) -> String;

	/// Get log inverse rate
	fn log_inv_rate(&self) -> usize;

	/// Print benchmark-specific parameters
	fn print_params(&self);
}

/// Run a complete benchmark suite for a constraint system
pub fn run_cs_benchmark<B: ExampleBenchmark>(
	c: &mut Criterion,
	benchmark: B,
	group_prefix: &str,
	peak_alloc: &impl PeakAllocTrait,
) {
	use super::reporting::{print_env_help, print_memory_stats, print_proof_size};

	// Check for help
	print_env_help();

	// Gather and print platform diagnostics
	let diagnostics = PlatformDiagnostics::gather();
	diagnostics.print();

	// Print benchmark-specific parameters
	benchmark.print_params();

	// Setup phase
	let params = benchmark.create_params();
	let instance = benchmark.create_instance();

	let mut builder = CircuitBuilder::new();
	let example = B::build_example_circuit(params.clone(), &mut builder).unwrap();
	let circuit = builder.build();
	let cs = circuit.constraint_system().clone();

	// Collect circuit stats so we can report committed/scratch sizes for the witness.
	let stat = CircuitStat::collect(&circuit);

	let setup_start = Instant::now();
	let (verifier, prover) = setup::<StdHashSuite>(cs, benchmark.log_inv_rate(), None).unwrap();
	let setup_elapsed = setup_start.elapsed();

	// Measure the serialized size of the prover's KeyCollection — the bulk of preprocessing
	// data produced by `Prover::setup`. (`Verifier::setup` is cheap; the heavy work is the
	// per-shift key collection built from the constraint system.)
	let mut key_collection_bytes = Vec::new();
	prover
		.key_collection()
		.serialize(&mut key_collection_bytes)
		.expect("KeyCollection serialization should not fail");
	let key_collection_size = key_collection_bytes.len();
	drop(key_collection_bytes);

	const BYTES_PER_WORD: usize = 8;
	let witness_committed_bytes = stat.value_vec_len * BYTES_PER_WORD;
	let witness_scratch_bytes = stat.n_scratch * BYTES_PER_WORD;
	let witness_total_bytes = witness_committed_bytes + witness_scratch_bytes;
	super::reporting::print_preprocessing_stats(
		&group_prefix.replace('_', " ").to_uppercase(),
		stat.value_vec_len,
		witness_committed_bytes,
		stat.n_scratch,
		witness_scratch_bytes,
		witness_total_bytes,
		key_collection_size,
		setup_elapsed,
	);

	// Track memory for witness generation
	peak_alloc.reset_peak_memory();
	let mut filler = circuit.new_witness_filler();
	example
		.populate_witness(instance.clone(), &mut filler)
		.unwrap();
	circuit.populate_wire_witness(&mut filler).unwrap();
	let witness = filler.into_value_vec();
	let witness_peak_bytes = peak_alloc.get_peak_memory();

	// Track memory for proof generation
	peak_alloc.reset_peak_memory();
	let mut prover_transcript_mem = ProverTranscript::new(StdChallenger::default());
	prover
		.prove(witness.clone(), &mut prover_transcript_mem)
		.unwrap();
	let proof_bytes_mem = prover_transcript_mem.finalize();
	let proof_peak_bytes = peak_alloc.get_peak_memory();

	// Track memory for verification
	peak_alloc.reset_peak_memory();
	let mut verifier_transcript_mem =
		VerifierTranscript::new(StdChallenger::default(), proof_bytes_mem.clone());
	verifier
		.verify(witness.public(), &mut verifier_transcript_mem)
		.unwrap();
	verifier_transcript_mem.finalize().unwrap();
	let verify_peak_bytes = peak_alloc.get_peak_memory();

	let feature_suffix = diagnostics.get_feature_suffix();
	let bench_name = format!("{}_{}", benchmark.bench_name(), feature_suffix);

	// Benchmark witness generation
	{
		let mut group = c.benchmark_group(format!("{}_witness_generation", group_prefix));
		group.throughput(benchmark.throughput());
		group.sample_size(10);
		group.warm_up_time(std::time::Duration::from_secs(2));

		group.bench_function(BenchmarkId::from_parameter(&bench_name), |b| {
			b.iter(|| {
				let mut filler = circuit.new_witness_filler();
				example
					.populate_witness(instance.clone(), &mut filler)
					.unwrap();
				circuit.populate_wire_witness(&mut filler).unwrap();
				filler.into_value_vec()
			})
		});

		group.finish();
	}

	// Benchmark proof generation
	{
		let mut group = c.benchmark_group(format!("{}_proof_generation", group_prefix));
		group.throughput(benchmark.throughput());
		group.sample_size(10);
		group.warm_up_time(std::time::Duration::from_secs(2));

		group.bench_function(BenchmarkId::from_parameter(&bench_name), |b| {
			b.iter(|| {
				let mut prover_transcript = ProverTranscript::new(StdChallenger::default());
				prover
					.prove(witness.clone(), &mut prover_transcript)
					.unwrap();
				prover_transcript
			})
		});

		group.finish();
	}

	// Generate proof for verification and size measurement
	let mut prover_transcript = ProverTranscript::new(StdChallenger::default());
	prover
		.prove(witness.clone(), &mut prover_transcript)
		.unwrap();
	let proof_bytes = prover_transcript.finalize();
	let proof_size = proof_bytes.len();

	// Benchmark proof verification
	{
		let mut group = c.benchmark_group(format!("{}_proof_verification", group_prefix));
		group.throughput(benchmark.throughput());
		group.sample_size(10);
		group.warm_up_time(std::time::Duration::from_secs(2));

		group.bench_function(BenchmarkId::from_parameter(&bench_name), |b| {
			b.iter(|| {
				let mut verifier_transcript =
					VerifierTranscript::new(StdChallenger::default(), proof_bytes.clone());
				verifier
					.verify(witness.public(), &mut verifier_transcript)
					.unwrap();
				verifier_transcript.finalize().unwrap()
			})
		});

		group.finish();
	}

	// Report proof size
	print_proof_size(
		&group_prefix.replace('_', " ").to_uppercase(),
		&benchmark.proof_description(),
		proof_size,
	);

	// Print memory statistics
	print_memory_stats(
		&group_prefix.replace('_', " ").to_uppercase(),
		witness_peak_bytes,
		proof_peak_bytes,
		verify_peak_bytes,
	);
}

/// Run a complete benchmark suite for a constraint system in **zero-knowledge** mode.
///
/// Mirrors [`run_cs_benchmark`] but drives the ZK prover/verifier pair from
/// [`binius_examples::setup_zk`]. The ZK construction is recursive: it symbolically executes the
/// inner verifier to derive an outer Spartan constraint system, proves that with blinding, and
/// commits through the BaseFold ZK compiler. Prover cost is therefore *not* a small delta over
/// the non-ZK path — it includes proving the inner verifier.
///
/// The `rng` supplies the blinding randomness. It is constructed inside the timed closure exactly
/// as a real prover would, so its cost is included.
pub fn run_cs_benchmark_zk<B: ExampleBenchmark>(
	c: &mut Criterion,
	benchmark: B,
	group_prefix: &str,
	peak_alloc: &impl PeakAllocTrait,
) {
	use binius_examples::setup_zk;

	use super::reporting::{print_env_help, print_memory_stats, print_proof_size};

	print_env_help();

	let diagnostics = PlatformDiagnostics::gather();
	diagnostics.print();
	benchmark.print_params();

	let params = benchmark.create_params();
	let instance = benchmark.create_instance();

	let mut builder = CircuitBuilder::new();
	let example = B::build_example_circuit(params.clone(), &mut builder).unwrap();
	let circuit = builder.build();
	let cs = circuit.constraint_system().clone();

	let stat = CircuitStat::collect(&circuit);

	let setup_start = Instant::now();
	let (verifier, prover) = setup_zk::<StdHashSuite>(cs, benchmark.log_inv_rate()).unwrap();
	let setup_elapsed = setup_start.elapsed();

	let mut key_collection_bytes = Vec::new();
	prover
		.key_collection()
		.serialize(&mut key_collection_bytes)
		.expect("KeyCollection serialization should not fail");
	let key_collection_size = key_collection_bytes.len();
	drop(key_collection_bytes);

	const BYTES_PER_WORD: usize = 8;
	let witness_committed_bytes = stat.value_vec_len * BYTES_PER_WORD;
	let witness_scratch_bytes = stat.n_scratch * BYTES_PER_WORD;
	let witness_total_bytes = witness_committed_bytes + witness_scratch_bytes;
	super::reporting::print_preprocessing_stats(
		&group_prefix.replace('_', " ").to_uppercase(),
		stat.value_vec_len,
		witness_committed_bytes,
		stat.n_scratch,
		witness_scratch_bytes,
		witness_total_bytes,
		key_collection_size,
		setup_elapsed,
	);

	// Track memory for witness generation
	peak_alloc.reset_peak_memory();
	let mut filler = circuit.new_witness_filler();
	example
		.populate_witness(instance.clone(), &mut filler)
		.unwrap();
	circuit.populate_wire_witness(&mut filler).unwrap();
	let witness = filler.into_value_vec();
	let witness_peak_bytes = peak_alloc.get_peak_memory();

	// Track memory for ZK proof generation
	peak_alloc.reset_peak_memory();
	let mut prover_transcript_mem = ProverTranscript::new(StdChallenger::default());
	prover
		.prove(witness.clone(), &mut rand::rng(), &mut prover_transcript_mem)
		.unwrap();
	let proof_bytes_mem = prover_transcript_mem.finalize();
	let proof_peak_bytes = peak_alloc.get_peak_memory();

	// Track memory for verification
	peak_alloc.reset_peak_memory();
	let mut verifier_transcript_mem =
		VerifierTranscript::new(StdChallenger::default(), proof_bytes_mem.clone());
	verifier
		.verify(witness.public(), &mut verifier_transcript_mem)
		.unwrap();
	verifier_transcript_mem.finalize().unwrap();
	let verify_peak_bytes = peak_alloc.get_peak_memory();

	let feature_suffix = diagnostics.get_feature_suffix();
	let bench_name = format!("{}_zk_{}", benchmark.bench_name(), feature_suffix);

	// Benchmark witness generation
	{
		let mut group = c.benchmark_group(format!("{}_witness_generation", group_prefix));
		group.throughput(benchmark.throughput());
		group.sample_size(10);
		group.warm_up_time(std::time::Duration::from_secs(2));

		group.bench_function(BenchmarkId::from_parameter(&bench_name), |b| {
			b.iter(|| {
				let mut filler = circuit.new_witness_filler();
				example
					.populate_witness(instance.clone(), &mut filler)
					.unwrap();
				circuit.populate_wire_witness(&mut filler).unwrap();
				filler.into_value_vec()
			})
		});

		group.finish();
	}

	// Benchmark ZK proof generation
	{
		let mut group = c.benchmark_group(format!("{}_proof_generation", group_prefix));
		group.throughput(benchmark.throughput());
		group.sample_size(10);
		group.warm_up_time(std::time::Duration::from_secs(2));

		group.bench_function(BenchmarkId::from_parameter(&bench_name), |b| {
			b.iter(|| {
				let mut prover_transcript = ProverTranscript::new(StdChallenger::default());
				prover
					.prove(witness.clone(), &mut rand::rng(), &mut prover_transcript)
					.unwrap();
				prover_transcript
			})
		});

		group.finish();
	}

	// Generate proof for verification and size measurement
	let mut prover_transcript = ProverTranscript::new(StdChallenger::default());
	prover
		.prove(witness.clone(), &mut rand::rng(), &mut prover_transcript)
		.unwrap();
	let proof_bytes = prover_transcript.finalize();
	let proof_size = proof_bytes.len();

	// Benchmark proof verification
	{
		let mut group = c.benchmark_group(format!("{}_proof_verification", group_prefix));
		group.throughput(benchmark.throughput());
		group.sample_size(10);
		group.warm_up_time(std::time::Duration::from_secs(2));

		group.bench_function(BenchmarkId::from_parameter(&bench_name), |b| {
			b.iter(|| {
				let mut verifier_transcript =
					VerifierTranscript::new(StdChallenger::default(), proof_bytes.clone());
				verifier
					.verify(witness.public(), &mut verifier_transcript)
					.unwrap();
				verifier_transcript.finalize().unwrap()
			})
		});

		group.finish();
	}

	print_proof_size(
		&group_prefix.replace('_', " ").to_uppercase(),
		&format!("{} [ZK]", benchmark.proof_description()),
		proof_size,
	);

	print_memory_stats(
		&group_prefix.replace('_', " ").to_uppercase(),
		witness_peak_bytes,
		proof_peak_bytes,
		verify_peak_bytes,
	);
}
