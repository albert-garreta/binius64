// Copyright 2026 The Binius Developers
//! Iterated 64-bit-word recurrence — a MUL-heavy proving-cost benchmark.
//!
//! Proves `N = 2^log_iters` iterations of the recurrence
//!
//! ```text
//! x_{i+1} = x_i * (x_{i-1} + (x_i AND x_{i-1}))   (mod 2^64)
//! ```
//!
//! seeded with `x_1 = x_2 = 1`. Each iteration compiles to exactly:
//!
//! * one bitwise-AND constraint  — `band(x_i, x_{i-1})`
//! * one integer-add constraint  — `iadd(x_{i-1}, ·)` (mod 2^64; carry word committed)
//! * one 64x64->128 MUL constraint — `imul(x_i, ·)` (we keep the low 64 bits; consuming
//!   only `lo` adds no AND constraint)
//!
//! so the circuit is a clean cost probe with `2*N + 1` AND constraints (one from `band`,
//! one from the adder, plus the final equality check) and exactly `N` MUL constraints.
//! Unlike the hash circuits (which are AND-only), this exercises the MUL (GKR) reduction
//! at scale.
//!
//! ## Why the seeds are runtime inputs
//!
//! The seeds are public (`inout`) wires rather than constants on purpose. If they
//! were `add_constant`s, the whole chain is deterministic and constant
//! propagation in `CircuitBuilder::build` would fold it to a single constant,
//! leaving an empty constraint system. Making the seeds runtime values keeps every
//! iteration in the constraint system. The final value is anchored to a public
//! wire, which also prevents dead-code elimination from pruning the tail of the
//! chain.

use anyhow::Result;
use binius_core::Word;
use binius_frontend::{CircuitBuilder, Wire, WitnessFiller};
use clap::Args;

use crate::ExampleCircuit;

/// Circuit for `2^log_iters` iterations of the word recurrence.
pub struct RecurrenceExample {
	/// First seed `x_1` (public).
	x1: Wire,
	/// Second seed `x_2` (public).
	x2: Wire,
	/// Final word after `n_iters` iterations (public).
	result: Wire,
	/// Number of iterations applied (`2^log_iters`).
	n_iters: usize,
}

#[derive(Args, Debug, Clone)]
pub struct Params {
	/// Base-2 logarithm of the number of iterations: the recurrence is applied `2^log_iters`
	/// times.
	#[arg(long, default_value_t = 16)]
	pub log_iters: u32,
}

#[derive(Args, Debug, Clone)]
pub struct Instance {
	/// First seed `x_1` (defaults to 1).
	#[arg(long)]
	pub x1: Option<u64>,

	/// Second seed `x_2` (defaults to 1).
	#[arg(long)]
	pub x2: Option<u64>,
}

/// Replay the recurrence in the clear, returning the final word after `n_iters` steps.
fn eval_recurrence(mut prev2: u64, mut prev1: u64, n_iters: usize) -> u64 {
	for _ in 0..n_iters {
		let and = prev1 & prev2;
		let sum = prev2.wrapping_add(and);
		let next = prev1.wrapping_mul(sum);
		prev2 = prev1;
		prev1 = next;
	}
	prev1
}

impl ExampleCircuit for RecurrenceExample {
	type Params = Params;
	type Instance = Instance;

	fn build(params: Params, builder: &mut CircuitBuilder) -> Result<Self> {
		let n_iters = 1usize << params.log_iters;

		// Public seeds. Keep them runtime (see module docs) so the chain is not const-folded.
		let x1 = builder.add_inout();
		let x2 = builder.add_inout();

		// x_{i+1} = x_i * (x_{i-1} + (x_i AND x_{i-1}))
		let mut prev2 = x1; // x_{i-1}
		let mut prev1 = x2; // x_i
		for _ in 0..n_iters {
			let and = builder.band(prev1, prev2); // x_i AND x_{i-1}
			let (sum, _carry) = builder.iadd(prev2, and); // x_{i-1} + (x_i AND x_{i-1})
			let (_hi, lo) = builder.imul(prev1, sum); // low 64 bits of x_i * sum
			prev2 = prev1;
			prev1 = lo;
		}

		// Anchor the final value to a public wire. Besides exposing the result, this keeps the
		// whole chain live so nothing is pruned.
		let result = builder.add_inout();
		builder.assert_eq("final result", prev1, result);

		Ok(Self {
			x1,
			x2,
			result,
			n_iters,
		})
	}

	fn populate_witness(&self, instance: Instance, w: &mut WitnessFiller) -> Result<()> {
		let x1 = instance.x1.unwrap_or(1);
		let x2 = instance.x2.unwrap_or(1);
		let result = eval_recurrence(x1, x2, self.n_iters);

		w[self.x1] = Word(x1);
		w[self.x2] = Word(x2);
		w[self.result] = Word(result);

		Ok(())
	}

	fn param_summary(params: &Self::Params) -> Option<String> {
		Some(format!("2^{}", params.log_iters))
	}
}

#[cfg(test)]
mod tests {
	use binius_core::verify::verify_constraints;

	use super::*;

	fn build(log_iters: u32) -> (RecurrenceExample, binius_frontend::Circuit) {
		let mut builder = CircuitBuilder::new();
		let example = RecurrenceExample::build(Params { log_iters }, &mut builder).unwrap();
		let circuit = builder.build();
		(example, circuit)
	}

	#[test]
	fn test_valid() {
		let log_iters = 4;
		let (example, circuit) = build(log_iters);

		let mut filler = circuit.new_witness_filler();
		example
			.populate_witness(
				Instance {
					x1: Some(1),
					x2: Some(1),
				},
				&mut filler,
			)
			.unwrap();
		circuit.populate_wire_witness(&mut filler).unwrap();

		verify_constraints(circuit.constraint_system(), &filler.into_value_vec()).unwrap();
	}

	/// The chain must not be folded away by constant propagation: one MUL constraint per
	/// iteration must survive.
	#[test]
	fn test_constraint_counts_scale() {
		let log_iters = 6;
		let n_iters = 1usize << log_iters;
		let (_example, circuit) = build(log_iters);
		let cs = circuit.constraint_system();

		// One MUL per iteration.
		assert_eq!(cs.n_mul_constraints(), n_iters);
		// One explicit AND + one adder AND per iteration, plus the final equality check.
		assert!(cs.n_and_constraints() >= 2 * n_iters);
	}

	/// A wrong claimed result must be rejected during witness population (the anchoring
	/// `assert_eq` fails).
	#[test]
	fn test_wrong_result_rejected() {
		let (example, circuit) = build(4);

		let mut filler = circuit.new_witness_filler();
		example
			.populate_witness(
				Instance {
					x1: Some(1),
					x2: Some(1),
				},
				&mut filler,
			)
			.unwrap();
		// Corrupt the claimed public result.
		filler[example.result] = Word(0xdead_beef);
		circuit.populate_wire_witness(&mut filler).unwrap_err();
	}
}
