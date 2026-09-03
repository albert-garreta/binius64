// Copyright 2026 The Binius Developers
//! Independent integer-multiplication triples — `x_i * y_i = z_i` for `N = 2^log_muls` triples.
//!
//! Every `x_i` and `y_i` is its own committed witness value, and `z_i` is the low 64 bits of the
//! product, constrained by one `imul` (64x64->128) gate. The triples are mutually independent:
//! there is no dependency chain between them, unlike [`crate::circuits::intmul_chain`].
//!
//! ## Constraint cost
//!
//! Exactly `N` MUL constraints and a negligible constant number of AND constraints. `imul`
//! normally costs 1 MUL + 1 AND, but the AND (a security check on the high word) is elided when
//! the `hi` output is unused, so consuming only `lo` keeps this a pure-MUL probe.
//!
//! ## Keeping the gates live
//!
//! Unused `imul` outputs are *not* pruned by `CircuitBuilder::build` — only constant propagation
//! folds gates, and witness operands are never constant — so no accumulator is needed to keep
//! all `N` gates in the constraint system. This matters: an XOR accumulator over the products
//! looks free (`bxor` is documented as one *linear* constraint) but a long `bxor` chain compiles
//! to roughly `N/8` AND constraints, which would contaminate a pure-MUL measurement. Measured at
//! `N = 256`: with an accumulator 32 AND constraints, without it 1.
//!
//! The last product is anchored to a public wire purely so the circuit has a public output.
//!
//! Note that each `z_i` is a committed internal wire constrained by its `imul` gate, so the
//! statement really is "I know `N` triples satisfying `x_i * y_i = z_i`". Supplying the `z_i` as
//! independent committed inputs and checking them with `assert_eq` would be equivalent but costs
//! one extra AND constraint per triple.
//!
//! ## Word size — narrow operands are not cheaper
//!
//! Binius64 fixes the machine word at 64 bits (`LOG_WORD_SIZE_BITS = 6`), so `imul` is always
//! 64x64->128 in the full proof system. A 16x16->32 multiplication therefore costs exactly the
//! same MUL constraint as a 64x64 one — there is no discount for narrow operands, even though
//! the standalone `intmul` GKR reduction does take the width as a parameter and does get
//! cheaper with it.
//!
//! Worse, *proving* that the operands really are narrow costs extra. Setting `bits < 64`
//! range-constrains each operand with `assert_zero(shr(x, bits))`. The two gates fuse into a
//! single AND constraint per operand, so this adds 2 AND constraints per triple (measured: 513
//! AND constraints for 256 triples). Narrow operands are thus strictly more expensive
//! end-to-end than wide ones, not less.
//!
//! Use `bits = 64` (the default) if you only want the multiplication cost and are content to
//! supply narrow values without constraining them; use `bits = 16` if you need the statement
//! "`x_i, y_i < 2^16` and `z_i` is their exact 32-bit product" to actually be proven.

use anyhow::Result;
use binius_core::Word;
use binius_frontend::{CircuitBuilder, Wire, WitnessFiller};
use clap::Args;

use crate::ExampleCircuit;

/// Circuit checking `N` independent multiplication triples.
pub struct IntMulTriplesExample {
	/// Committed left operands.
	xs: Vec<Wire>,
	/// Committed right operands.
	ys: Vec<Wire>,
	/// Public copy of the final product `z_{N-1}`.
	last_z: Wire,
	/// Number of triples (`2^log_muls`).
	n_muls: usize,
	/// Operand width in bits.
	bits: u32,
}

#[derive(Args, Debug, Clone)]
pub struct Params {
	/// Base-2 logarithm of the number of multiplication triples.
	#[arg(long, default_value_t = 20)]
	pub log_muls: u32,

	/// Operand width in bits. Operands are drawn from `[0, 2^bits)`, and when `bits < 64` each
	/// one is *range-constrained* to that width so `z_i` is the exact `2*bits`-wide product
	/// rather than a truncated 64-bit one.
	///
	/// Note that narrowing does not make the multiplication cheaper — Binius64's `imul` is
	/// always 64x64->128 — and the range checks cost 2 extra AND constraints per triple. See the
	/// module docs.
	#[arg(long, default_value_t = 64)]
	pub bits: u32,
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

impl ExampleCircuit for IntMulTriplesExample {
	type Params = Params;
	type Instance = Instance;

	fn build(params: Params, builder: &mut CircuitBuilder) -> Result<Self> {
		let n_muls = 1usize << params.log_muls;
		let bits = params.bits;
		assert!((1..=64).contains(&bits), "bits must be in 1..=64, got {bits}");

		let xs: Vec<Wire> = (0..n_muls).map(|_| builder.add_witness()).collect();
		let ys: Vec<Wire> = (0..n_muls).map(|_| builder.add_witness()).collect();

		// z_i = lo(x_i * y_i). Consuming only `lo` keeps the per-triple cost at one MUL
		// constraint with no AND constraint (the `hi` security check is elided).
		let mut last = None;
		for i in 0..n_muls {
			// Constrain operands to `bits` wide, so that the product is exact rather than
			// truncated mod 2^64. The shr+assert_zero pair fuses into 1 AND per operand.
			if bits < 64 {
				builder.assert_zero("x range", builder.shr(xs[i], bits));
				builder.assert_zero("y range", builder.shr(ys[i], bits));
			}
			let (_hi, lo) = builder.imul(xs[i], ys[i]);
			last = Some(lo);
		}

		let last_z = builder.add_inout();
		builder.assert_eq("last product", last.expect("n_muls >= 1"), last_z);

		Ok(Self {
			xs,
			ys,
			last_z,
			n_muls,
			bits,
		})
	}

	fn populate_witness(&self, instance: Instance, w: &mut WitnessFiller) -> Result<()> {
		let mut state = instance.seed.unwrap_or(0x0123_4567_89ab_cdef);
		let mut last_z = 0u64;
		// Mask operands into the declared width. At bits < 64 the range constraints in the
		// circuit enforce this, so the product below never truncates.
		let mask = if self.bits == 64 {
			u64::MAX
		} else {
			(1u64 << self.bits) - 1
		};

		for i in 0..self.n_muls {
			let x = splitmix64(&mut state) & mask;
			let y = splitmix64(&mut state) & mask;

			w[self.xs[i]] = Word(x);
			w[self.ys[i]] = Word(y);
			last_z = x.wrapping_mul(y);
		}

		w[self.last_z] = Word(last_z);
		Ok(())
	}

	fn param_summary(params: &Self::Params) -> Option<String> {
		Some(format!("2^{} x {}-bit", params.log_muls, params.bits))
	}
}

#[cfg(test)]
mod tests {
	use binius_core::verify::verify_constraints;

	use super::*;

	fn build_bits(log_muls: u32, bits: u32) -> (IntMulTriplesExample, binius_frontend::Circuit) {
		let mut builder = CircuitBuilder::new();
		let example = IntMulTriplesExample::build(Params { log_muls, bits }, &mut builder).unwrap();
		let circuit = builder.build();
		(example, circuit)
	}

	fn build(log_muls: u32) -> (IntMulTriplesExample, binius_frontend::Circuit) {
		build_bits(log_muls, 64)
	}

	#[test]
	fn test_valid() {
		let (example, circuit) = build(5);

		let mut filler = circuit.new_witness_filler();
		example
			.populate_witness(Instance { seed: None }, &mut filler)
			.unwrap();
		circuit.populate_wire_witness(&mut filler).unwrap();

		verify_constraints(circuit.constraint_system(), &filler.into_value_vec()).unwrap();
	}

	/// One MUL constraint per triple, and no AND work that scales with the triple count.
	#[test]
	fn test_constraint_counts_are_pure_mul() {
		let log_muls = 8;
		let n_muls = 1usize << log_muls;
		let (_example, circuit) = build(log_muls);
		let cs = circuit.constraint_system();

		assert_eq!(cs.n_mul_constraints(), n_muls);
		// Only the final assert_eq contributes; nothing that scales with n_muls. In particular
		// this guards against reintroducing a bxor accumulator, which costs ~n_muls/8 ANDs.
		assert!(
			cs.n_and_constraints() <= 4,
			"expected constant AND work, got {} AND vs {} MUL",
			cs.n_and_constraints(),
			n_muls
		);
	}

	/// At 16 bits the products are exact (never truncated mod 2^64), the operands are genuinely
	/// range-constrained, and the range checks cost 4 AND constraints per triple.
	#[test]
	fn test_16_bit_operands() {
		let log_muls = 8;
		let n_muls = 1usize << log_muls;
		let (example, circuit) = build_bits(log_muls, 16);
		let cs = circuit.constraint_system();

		assert_eq!(cs.n_mul_constraints(), n_muls, "narrow operands must not change MUL count");
		// `assert_zero(shr(x, bits))` fuses into a single AND constraint per operand, so the
		// range-check overhead is 2 AND per triple (plus the one final assert_eq).
		let and_overhead = cs.n_and_constraints();
		assert!(
			(2 * n_muls..=2 * n_muls + 8).contains(&and_overhead),
			"expected ~2 AND per triple for range checks, got {and_overhead} for {n_muls} triples"
		);

		let mut filler = circuit.new_witness_filler();
		example
			.populate_witness(Instance { seed: None }, &mut filler)
			.unwrap();
		circuit.populate_wire_witness(&mut filler).unwrap();
		verify_constraints(circuit.constraint_system(), &filler.into_value_vec()).unwrap();
	}

	/// An out-of-range operand must be rejected by the range constraints.
	#[test]
	fn test_out_of_range_operand_rejected() {
		let (example, circuit) = build_bits(5, 16);

		let mut filler = circuit.new_witness_filler();
		example
			.populate_witness(Instance { seed: None }, &mut filler)
			.unwrap();
		// Exceeds 2^16, so the range check must fail.
		filler[example.xs[3]] = Word(1 << 20);
		circuit.populate_wire_witness(&mut filler).unwrap_err();
	}

	#[test]
	fn test_wrong_product_rejected() {
		let (example, circuit) = build(5);

		let mut filler = circuit.new_witness_filler();
		example
			.populate_witness(Instance { seed: None }, &mut filler)
			.unwrap();
		filler[example.last_z] = Word(0xdead_beef);
		circuit.populate_wire_witness(&mut filler).unwrap_err();
	}
}
