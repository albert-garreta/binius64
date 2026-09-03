// Copyright 2026 The Binius Developers
//! Pure integer-multiplication chain — an end-to-end cost probe for MUL constraints.
//!
//! Proves `N = 2^log_muls` applications of the product recurrence
//!
//! ```text
//! (x_{i-1}, x_i)  ->  (x_i, x_{i-1} * x_i mod 2^64)
//! ```
//!
//! Each iteration compiles to exactly one `imul` (64x64->128) constraint. We consume only the
//! low half of the product, which adds no AND constraint, so the resulting constraint system is
//! `N` MUL constraints and a single AND constraint (from the final `assert_eq`).
//!
//! This is deliberately *cleaner* than [`crate::circuits::recurrence`], which carries two AND
//! constraints per MUL (an explicit `band` plus the adder carry). Use this circuit when you want
//! the end-to-end proving cost attributable to integer multiplication alone — proof size and
//! verification time here are dominated by the MUL path rather than shared with a comparable
//! volume of AND work.
//!
//! ## Word size
//!
//! Binius64 fixes the machine word at 64 bits (`LOG_WORD_SIZE_BITS = 6`), so `imul` is always
//! 64x64->128 in the full proof system. Narrower multiplications (e.g. 16x16->32) cost exactly
//! the same here — they are 64-bit multiplications with small operands. Only the standalone
//! `intmul` GKR reduction (`binius-prover`, `--bench intmul`) takes the operand width as a
//! parameter.
//!
//! ## Why the seeds are runtime inputs
//!
//! The seeds are public (`inout`) wires rather than constants so that constant propagation in
//! `CircuitBuilder::build` cannot fold the whole chain into a single value and leave an empty
//! constraint system. Anchoring the final value to a public wire likewise keeps the tail of the
//! chain from being pruned as dead code.

use anyhow::Result;
use binius_core::Word;
use binius_frontend::{CircuitBuilder, Wire, WitnessFiller};
use clap::Args;

use crate::ExampleCircuit;

/// Circuit for a chain of `2^log_muls` 64x64->128 multiplications.
pub struct IntMulChainExample {
	/// First seed `x_0` (public).
	x0: Wire,
	/// Second seed `x_1` (public).
	x1: Wire,
	/// Final word after `n_muls` multiplications (public).
	result: Wire,
	/// Number of multiplications applied (`2^log_muls`).
	n_muls: usize,
}

#[derive(Args, Debug, Clone)]
pub struct Params {
	/// Base-2 logarithm of the number of multiplications.
	#[arg(long, default_value_t = 20)]
	pub log_muls: u32,
}

#[derive(Args, Debug, Clone)]
pub struct Instance {
	/// First seed `x_0` (defaults to an odd constant).
	#[arg(long)]
	pub x0: Option<u64>,

	/// Second seed `x_1` (defaults to an odd constant).
	#[arg(long)]
	pub x1: Option<u64>,
}

/// Default seeds. Odd so the chain never collapses to zero.
const DEFAULT_X0: u64 = 0x9e37_79b9_7f4a_7c15;
const DEFAULT_X1: u64 = 0xbf58_476d_1ce4_e5b9;

/// Replay the product chain in the clear, returning the final word.
fn eval_chain(mut prev2: u64, mut prev1: u64, n_muls: usize) -> u64 {
	for _ in 0..n_muls {
		let next = prev2.wrapping_mul(prev1);
		prev2 = prev1;
		prev1 = next;
	}
	prev1
}

impl ExampleCircuit for IntMulChainExample {
	type Params = Params;
	type Instance = Instance;

	fn build(params: Params, builder: &mut CircuitBuilder) -> Result<Self> {
		let n_muls = 1usize << params.log_muls;

		// Public seeds. Keep them runtime (see module docs) so the chain is not const-folded.
		let x0 = builder.add_inout();
		let x1 = builder.add_inout();

		let mut prev2 = x0;
		let mut prev1 = x1;
		for _ in 0..n_muls {
			// Only the low half is consumed, so this adds no AND constraint.
			let (_hi, lo) = builder.imul(prev2, prev1);
			prev2 = prev1;
			prev1 = lo;
		}

		// Anchor the final value to a public wire so the chain stays live.
		let result = builder.add_inout();
		builder.assert_eq("final result", prev1, result);

		Ok(Self {
			x0,
			x1,
			result,
			n_muls,
		})
	}

	fn populate_witness(&self, instance: Instance, w: &mut WitnessFiller) -> Result<()> {
		let x0 = instance.x0.unwrap_or(DEFAULT_X0);
		let x1 = instance.x1.unwrap_or(DEFAULT_X1);
		let result = eval_chain(x0, x1, self.n_muls);

		w[self.x0] = Word(x0);
		w[self.x1] = Word(x1);
		w[self.result] = Word(result);

		Ok(())
	}

	fn param_summary(params: &Self::Params) -> Option<String> {
		Some(format!("2^{}", params.log_muls))
	}
}

#[cfg(test)]
mod tests {
	use binius_core::verify::verify_constraints;

	use super::*;

	fn build(log_muls: u32) -> (IntMulChainExample, binius_frontend::Circuit) {
		let mut builder = CircuitBuilder::new();
		let example = IntMulChainExample::build(Params { log_muls }, &mut builder).unwrap();
		let circuit = builder.build();
		(example, circuit)
	}

	#[test]
	fn test_valid() {
		let (example, circuit) = build(4);

		let mut filler = circuit.new_witness_filler();
		example
			.populate_witness(Instance { x0: None, x1: None }, &mut filler)
			.unwrap();
		circuit.populate_wire_witness(&mut filler).unwrap();

		verify_constraints(circuit.constraint_system(), &filler.into_value_vec()).unwrap();
	}

	/// The chain must survive constant propagation, and must stay free of incidental AND work:
	/// exactly one MUL per iteration, and a negligible constant number of AND constraints.
	#[test]
	fn test_constraint_counts_are_pure_mul() {
		let log_muls = 6;
		let n_muls = 1usize << log_muls;
		let (_example, circuit) = build(log_muls);
		let cs = circuit.constraint_system();

		assert_eq!(cs.n_mul_constraints(), n_muls);
		// Only the final assert_eq contributes; nothing that scales with n_muls.
		assert!(
			cs.n_and_constraints() < n_muls / 4,
			"expected negligible AND work, got {} AND vs {} MUL",
			cs.n_and_constraints(),
			n_muls
		);
	}

	#[test]
	fn test_wrong_result_rejected() {
		let (example, circuit) = build(4);

		let mut filler = circuit.new_witness_filler();
		example
			.populate_witness(Instance { x0: None, x1: None }, &mut filler)
			.unwrap();
		filler[example.result] = Word(0xdead_beef);
		circuit.populate_wire_witness(&mut filler).unwrap_err();
	}
}
