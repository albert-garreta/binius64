// Copyright 2026 The Binius Developers
//! Wide integer multiplication — `x_i * y_i = z_i` for `N = 2^log_muls` independent triples of
//! multi-limb integers.
//!
//! Each operand is a [`BigUint`] of `limbs` 64-bit limbs, so the operands are `64 * limbs` bits
//! wide and each product `z_i` is the exact `128 * limbs`-bit result. The default `limbs = 2`
//! gives 128x128->256.
//!
//! ## How wide multiplication is built
//!
//! Binius64's native `imul` is 64x64->128, so a wider multiplication is composed from it.
//! [`optimal_mul`] dispatches on limb count: below 8 limbs it uses schoolbook, which costs
//! `limbs^2` MUL constraints (4 for 128-bit) plus the AND constraints needed to consume both
//! halves of each partial product and to propagate carries through the accumulation. Above 8
//! limbs it switches to Karatsuba. Unlike the single-word case in
//! [`crate::circuits::intmul_triples`], the `hi` output of every partial product is genuinely
//! consumed here, so the `imul` high-word check is no longer elided.
//!
//! ## No range checks needed
//!
//! Every limb is a full 64-bit committed word, so a `limbs`-limb operand spans exactly its
//! declared width by construction — there is nothing to range-constrain. This is the same reason
//! `bits = 64` needs no range check in [`crate::circuits::intmul_triples`], and it means wide
//! multiplication carries none of that overhead.
//!
//! ## Keeping the gates live
//!
//! As with the single-word circuit, unused outputs are not pruned, but the final product is
//! anchored to public wires so the circuit has a public output.

use anyhow::Result;
use binius_circuits::bignum::{self, BigUint, optimal_mul};
use binius_core::Word;
use binius_frontend::{CircuitBuilder, WitnessFiller};
use clap::Args;

use crate::ExampleCircuit;

/// Circuit checking `N` independent wide multiplication triples.
pub struct BignumMulExample {
	xs: Vec<BigUint>,
	ys: Vec<BigUint>,
	/// Public copy of the final product.
	last_z: BigUint,
	n_muls: usize,
	limbs: usize,
}

#[derive(Args, Debug, Clone)]
pub struct Params {
	/// Base-2 logarithm of the number of multiplications.
	#[arg(long, default_value_t = 11)]
	pub log_muls: u32,

	/// Number of 64-bit limbs per operand. `2` gives 128x128->256.
	#[arg(long, default_value_t = 2)]
	pub limbs: usize,
}

#[derive(Args, Debug, Clone)]
pub struct Instance {
	/// Seed for the pseudorandom operands.
	#[arg(long)]
	pub seed: Option<u64>,
}

/// SplitMix64 — a cheap deterministic generator for benchmark operands.
fn splitmix64(state: &mut u64) -> u64 {
	*state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
	let mut z = *state;
	z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
	z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
	z ^ (z >> 31)
}

/// Schoolbook multiplication of little-endian limb vectors, used to fill the witness.
fn mul_limbs(a: &[u64], b: &[u64]) -> Vec<u64> {
	let mut out = vec![0u64; a.len() + b.len()];
	for (i, &ai) in a.iter().enumerate() {
		let mut carry = 0u128;
		for (j, &bj) in b.iter().enumerate() {
			let t = (ai as u128) * (bj as u128) + (out[i + j] as u128) + carry;
			out[i + j] = t as u64;
			carry = t >> 64;
		}
		let mut k = i + b.len();
		while carry > 0 {
			let t = (out[k] as u128) + carry;
			out[k] = t as u64;
			carry = t >> 64;
			k += 1;
		}
	}
	out
}

impl ExampleCircuit for BignumMulExample {
	type Params = Params;
	type Instance = Instance;

	fn build(params: Params, builder: &mut CircuitBuilder) -> Result<Self> {
		let n_muls = 1usize << params.log_muls;
		let limbs = params.limbs;
		assert!(limbs >= 1, "limbs must be >= 1");

		let xs: Vec<BigUint> = (0..n_muls)
			.map(|_| BigUint::new_witness(builder, limbs))
			.collect();
		let ys: Vec<BigUint> = (0..n_muls)
			.map(|_| BigUint::new_witness(builder, limbs))
			.collect();

		let mut last = None;
		for i in 0..n_muls {
			last = Some(optimal_mul(builder, &xs[i], &ys[i]));
		}

		let last_z = BigUint::new_inout(builder, 2 * limbs);
		bignum::assert_eq(builder, "last product", &last.expect("n_muls >= 1"), &last_z);

		Ok(Self {
			xs,
			ys,
			last_z,
			n_muls,
			limbs,
		})
	}

	fn populate_witness(&self, instance: Instance, w: &mut WitnessFiller) -> Result<()> {
		let mut state = instance.seed.unwrap_or(0x0123_4567_89ab_cdef);
		let mut last = vec![0u64; 2 * self.limbs];

		for i in 0..self.n_muls {
			let x: Vec<u64> = (0..self.limbs).map(|_| splitmix64(&mut state)).collect();
			let y: Vec<u64> = (0..self.limbs).map(|_| splitmix64(&mut state)).collect();

			self.xs[i].populate_limbs(w, &x);
			self.ys[i].populate_limbs(w, &y);
			last = mul_limbs(&x, &y);
		}

		for (&wire, &v) in self.last_z.limbs.iter().zip(last.iter()) {
			w[wire] = Word::from_u64(v);
		}
		Ok(())
	}

	fn param_summary(params: &Self::Params) -> Option<String> {
		Some(format!("2^{} x {}-bit", params.log_muls, 64 * params.limbs))
	}
}

#[cfg(test)]
mod tests {
	use binius_core::verify::verify_constraints;

	use super::*;

	fn build(log_muls: u32, limbs: usize) -> (BignumMulExample, binius_frontend::Circuit) {
		let mut builder = CircuitBuilder::new();
		let example =
			BignumMulExample::build(Params { log_muls, limbs }, &mut builder).unwrap();
		let circuit = builder.build();
		(example, circuit)
	}

	#[test]
	fn test_valid_128bit() {
		let (example, circuit) = build(5, 2);

		let mut filler = circuit.new_witness_filler();
		example
			.populate_witness(Instance { seed: None }, &mut filler)
			.unwrap();
		circuit.populate_wire_witness(&mut filler).unwrap();

		verify_constraints(circuit.constraint_system(), &filler.into_value_vec()).unwrap();
	}

	/// 128x128->256 is schoolbook over 2x2 limbs: exactly 4 MUL constraints per multiplication.
	#[test]
	fn test_128bit_constraint_counts() {
		let log_muls = 6;
		let n_muls = 1usize << log_muls;
		let (_example, circuit) = build(log_muls, 2);
		let cs = circuit.constraint_system();

		assert_eq!(
			cs.n_mul_constraints(),
			4 * n_muls,
			"128x128 should cost 4 native 64x64 MULs each"
		);
		println!(
			"128x128->256: {} MUL, {} AND for {} muls => {:.2} MUL, {:.2} AND each",
			cs.n_mul_constraints(),
			cs.n_and_constraints(),
			n_muls,
			cs.n_mul_constraints() as f64 / n_muls as f64,
			cs.n_and_constraints() as f64 / n_muls as f64,
		);
	}

	/// A wrong claimed product must be rejected.
	#[test]
	fn test_wrong_product_rejected() {
		let (example, circuit) = build(4, 2);

		let mut filler = circuit.new_witness_filler();
		example
			.populate_witness(Instance { seed: None }, &mut filler)
			.unwrap();
		filler[example.last_z.limbs[0]] = Word(0xdead_beef);
		circuit.populate_wire_witness(&mut filler).unwrap_err();
	}
}
