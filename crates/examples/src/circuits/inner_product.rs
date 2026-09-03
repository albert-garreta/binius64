// Copyright 2026 The Binius Developers
//! Integer inner product with a binary witness — `⟨v, w⟩ = c`.
//!
//! Proves knowledge of a bit-vector `w ∈ {0,1}^N`, `N = 2^log_len`, whose integer inner product
//! with a **public** vector `v` of `N` nonnegative integers below `2^bits` (default 110) equals a
//! **public** integer `c = Σ_i w_i·v_i`. Equivalently: a subset of a public list of `bits`-wide
//! integers sums to `c` — [`crate::circuits::subset_sum`] generalized to two-limb values, a
//! multi-limb target and benchmark scale.
//!
//! ## Encoding
//!
//! - Each `v_i` is two public (inout) limbs `(lo, hi)`, little-endian, with `hi < 2^(bits-64)`.
//! - Each witness bit `w_i` is one committed word `sel_i`; its **MSB** is the bit. Masking uses
//!   `select(sel_i, ·, 0)`, which reads only the MSB (via an arithmetic-shift operand), so no
//!   booleanity constraint is needed: whatever word the prover commits, the contribution is
//!   exactly `0` or `v_i`. This is the upstream `subset_sum` convention; note it commits one word
//!   per witness *bit* (a structural 64x blow-up of the committed witness).
//! - `c` is three public limbs (`bits + log_len ≤ 192` covers every practical size).
//!
//! ## Constraint cost
//!
//! Per element: 2 AND (two `select`s) + 2 AND (lo/hi `iadd_cin_cout`) + ~2/7 AND amortized for
//! re-committing the accumulator's inlined linear sum every `MAX_DEPTH` elements — ≈ **4.3 AND
//! constraints per element and 0 MUL**. Committed words per element: ≈ 7 (2 public limbs, 1
//! selector, 2 masked limbs, 2 carry words).
//!
//! ## Overflow soundness without carry asserts
//!
//! Summation runs in two stages. Stage 1 accumulates chunks of `2^(127-bits)` elements in a
//! two-limb accumulator, threading the lo carry-out into the hi add. A chunk sum is below
//! `2^bits · 2^(127-bits) = 2^127` **for every choice of `w`** (the masked value is structurally
//! `0` or `v_i`), so the hi add can never carry out; since `iadd_cin_cout`'s carry word is
//! uniquely determined by its AND constraint, the unused hi carry-out can be dropped without any
//! `assert_false` (which would cost 1 AND each). Stage 2 folds the chunk sums into a three-limb
//! accumulator the same way (its top-limb value is bounded by the chunk count, so the final
//! carry-out is likewise structurally zero for `log_len ≤ 81`).
//!
//! This argument assumes the public `v_i` really are `< 2^bits`. The verifier reads `v` in the
//! clear, so validating the bound belongs to statement formation, not the circuit; pass
//! `--range-check-v` to also enforce it in-circuit (+1 AND per element).

use anyhow::Result;
use binius_core::Word;
use binius_frontend::{CircuitBuilder, Wire, WitnessFiller};
use clap::Args;

use crate::ExampleCircuit;

/// Circuit checking `⟨v, w⟩ = c` for a binary witness vector `w`.
pub struct InnerProductExample {
	/// Public value limbs, little-endian `(lo, hi)`.
	v: Vec<[Wire; 2]>,
	/// Committed selector words; the MSB of `sel[i]` is the witness bit `w_i`.
	sel: Vec<Wire>,
	/// Public inner product, three little-endian limbs.
	c: [Wire; 3],
	/// Number of elements (`2^log_len`).
	len: usize,
	/// Value width in bits.
	bits: u32,
}

#[derive(Args, Debug, Clone)]
pub struct Params {
	/// Base-2 logarithm of the vector length.
	#[arg(long, default_value_t = 16)]
	pub log_len: u32,

	/// Width of the public values in bits (each `v_i < 2^bits`). Must be in 65..=126.
	#[arg(long, default_value_t = 110)]
	pub bits: u32,

	/// Also range-check the public `v_i < 2^bits` in-circuit (+1 AND per element). Off by
	/// default: `v` is public, so the verifier can validate the bound when forming the statement.
	#[arg(long, default_value_t = false)]
	pub range_check_v: bool,
}

#[derive(Args, Debug, Clone)]
pub struct Instance {
	/// Seed for the pseudorandom values and selection bits.
	#[arg(long)]
	pub seed: Option<u64>,
}

/// SplitMix64 — a cheap deterministic generator for benchmark data.
fn splitmix64(state: &mut u64) -> u64 {
	*state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
	let mut z = *state;
	z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
	z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
	z ^ (z >> 31)
}

/// Adds the two-limb value `(lo, hi)` into a three-limb little-endian accumulator.
fn add_into_192(acc: &mut [u64; 3], lo: u64, hi: u64) {
	let (s0, k0) = acc[0].overflowing_add(lo);
	acc[0] = s0;
	let (s1, k1a) = acc[1].overflowing_add(hi);
	let (s1, k1b) = s1.overflowing_add(k0 as u64);
	acc[1] = s1;
	acc[2] = acc[2].wrapping_add(k1a as u64 + k1b as u64);
}

impl ExampleCircuit for InnerProductExample {
	type Params = Params;
	type Instance = Instance;

	fn build(params: Params, builder: &mut CircuitBuilder) -> Result<Self> {
		let bits = params.bits;
		assert!((65..=126).contains(&bits), "bits must be in 65..=126, got {bits}");
		assert!(params.log_len <= 30, "log_len must be <= 30, got {}", params.log_len);
		let len = 1usize << params.log_len;
		let hi_bits = bits - 64;

		let v: Vec<[Wire; 2]> = (0..len)
			.map(|_| [builder.add_inout(), builder.add_inout()])
			.collect();
		let c = [builder.add_inout(), builder.add_inout(), builder.add_inout()];
		let sel: Vec<Wire> = (0..len).map(|_| builder.add_witness()).collect();

		let zero = builder.add_constant(Word::ZERO);

		if params.range_check_v {
			for vi in &v {
				builder.assert_zero("v_hi range", builder.shr(vi[1], hi_bits));
			}
		}

		// Mask each value by the MSB of its selector: 0 or v_i, for any committed selector word.
		let masked: Vec<[Wire; 2]> = v
			.iter()
			.zip(&sel)
			.map(|(vi, &s)| [builder.select(s, vi[0], zero), builder.select(s, vi[1], zero)])
			.collect();

		// Stage 1: two-limb accumulation over chunks small enough that the chunk sum stays below
		// 2^127, so the hi add's carry-out is structurally zero and is dropped unasserted.
		let chunk_size = 1usize << (127 - bits).min(63);
		let chunk_sums: Vec<[Wire; 2]> = masked
			.chunks(chunk_size)
			.map(|chunk| {
				let mut acc = chunk[0];
				for m in &chunk[1..] {
					let (lo, k) = builder.iadd_cin_cout(acc[0], m[0], zero);
					let (hi, _overflow) = builder.iadd_cin_cout(acc[1], m[1], k);
					acc = [lo, hi];
				}
				acc
			})
			.collect();

		// Stage 2: three-limb accumulation of the chunk sums. The top limb counts hi carries
		// (bounded by the chunk count), so the final carry-out is structurally zero as well.
		let mut acc = [chunk_sums[0][0], chunk_sums[0][1], zero];
		for cs in &chunk_sums[1..] {
			let (a0, k0) = builder.iadd_cin_cout(acc[0], cs[0], zero);
			let (a1, k1) = builder.iadd_cin_cout(acc[1], cs[1], k0);
			let (a2, _overflow) = builder.iadd_cin_cout(acc[2], zero, k1);
			acc = [a0, a1, a2];
		}

		builder.assert_eq("inner_product_limb_0", acc[0], c[0]);
		builder.assert_eq("inner_product_limb_1", acc[1], c[1]);
		builder.assert_eq("inner_product_limb_2", acc[2], c[2]);

		Ok(Self {
			v,
			sel,
			c,
			len,
			bits,
		})
	}

	fn populate_witness(&self, instance: Instance, w: &mut WitnessFiller) -> Result<()> {
		let mut state = instance.seed.unwrap_or(0x0123_4567_89ab_cdef);
		let hi_mask = (1u64 << (self.bits - 64)) - 1;
		let mut c = [0u64; 3];

		for i in 0..self.len {
			let lo = splitmix64(&mut state);
			let hi = splitmix64(&mut state) & hi_mask;
			let selected = splitmix64(&mut state) & 1 == 1;

			w[self.v[i][0]] = Word(lo);
			w[self.v[i][1]] = Word(hi);
			w[self.sel[i]] = if selected { Word::ALL_ONE } else { Word::ZERO };
			if selected {
				add_into_192(&mut c, lo, hi);
			}
		}

		for (wire, limb) in self.c.iter().zip(c) {
			w[*wire] = Word(limb);
		}
		Ok(())
	}

	fn param_summary(params: &Self::Params) -> Option<String> {
		Some(format!("2^{}x{}b", params.log_len, params.bits))
	}
}

#[cfg(test)]
mod tests {
	use binius_core::verify::verify_constraints;

	use super::*;

	fn build(log_len: u32, bits: u32) -> (InnerProductExample, binius_frontend::Circuit) {
		let mut builder = CircuitBuilder::new();
		let example = InnerProductExample::build(
			Params {
				log_len,
				bits,
				range_check_v: false,
			},
			&mut builder,
		)
		.unwrap();
		let circuit = builder.build();
		(example, circuit)
	}

	/// Valid witness at the default width, cross-checked against independent u128 arithmetic.
	#[test]
	fn test_valid() {
		let (example, circuit) = build(8, 110);

		let mut filler = circuit.new_witness_filler();
		example
			.populate_witness(Instance { seed: None }, &mut filler)
			.unwrap();

		// Recompute the expected inner product with u128 arithmetic (2^8 values below 2^110 sum
		// to below 2^118, so u128 suffices) and compare with the filled public limbs.
		let mut state = 0x0123_4567_89ab_cdef_u64;
		let hi_mask = (1u64 << 46) - 1;
		let mut expected = 0u128;
		for _ in 0..256 {
			let lo = splitmix64(&mut state);
			let hi = splitmix64(&mut state) & hi_mask;
			if splitmix64(&mut state) & 1 == 1 {
				expected += lo as u128 + ((hi as u128) << 64);
			}
		}
		assert_eq!(filler[example.c[0]], Word(expected as u64));
		assert_eq!(filler[example.c[1]], Word((expected >> 64) as u64));
		assert_eq!(filler[example.c[2]], Word::ZERO);

		circuit.populate_wire_witness(&mut filler).unwrap();
		verify_constraints(circuit.constraint_system(), &filler.into_value_vec()).unwrap();
	}

	/// Multi-chunk stage-2 path: bits = 126 gives chunks of 2 elements, and hand-picked values
	/// near 2^126 exercise carries into the third limb.
	#[test]
	fn test_multi_chunk_wide_values() {
		let (example, circuit) = build(3, 126);

		let mut filler = circuit.new_witness_filler();
		let mut expected = [0u64; 3];
		for i in 0..8u64 {
			let lo = u64::MAX - 3 * i;
			let hi = (1u64 << 62) - 1 - i;
			let selected = i % 3 != 1;
			filler[example.v[i as usize][0]] = Word(lo);
			filler[example.v[i as usize][1]] = Word(hi);
			filler[example.sel[i as usize]] = if selected { Word::ALL_ONE } else { Word::ZERO };
			if selected {
				add_into_192(&mut expected, lo, hi);
			}
		}
		assert!(expected[2] != 0, "test should exercise the third limb");
		for (wire, limb) in example.c.iter().zip(expected) {
			filler[*wire] = Word(limb);
		}

		circuit.populate_wire_witness(&mut filler).unwrap();
		verify_constraints(circuit.constraint_system(), &filler.into_value_vec()).unwrap();
	}

	/// A wrong claimed inner product must be rejected.
	#[test]
	fn test_wrong_result_rejected() {
		let (example, circuit) = build(5, 110);

		let mut filler = circuit.new_witness_filler();
		example
			.populate_witness(Instance { seed: None }, &mut filler)
			.unwrap();
		filler[example.c[0]] = Word(filler[example.c[0]].0.wrapping_add(1));
		circuit.populate_wire_witness(&mut filler).unwrap_err();
	}

	/// A selector with a low bit set but MSB clear contributes 0, not a sliver of `v_i` — the
	/// masking must not let a malicious prover select partial values.
	#[test]
	fn test_partial_selection_rejected() {
		let (example, circuit) = build(3, 110);

		let mut filler = circuit.new_witness_filler();
		example
			.populate_witness(Instance { seed: Some(7) }, &mut filler)
			.unwrap();

		// Flip element 0 from unselected to "selected via a non-MSB bit" and claim its value was
		// added. The select gate reads only the MSB, so the claim must fail.
		let lo0 = filler[example.v[0][0]].0;
		let hi0 = filler[example.v[0][1]].0;
		if filler[example.sel[0]] == Word::ALL_ONE {
			filler[example.sel[0]] = Word(1);
			// c still includes v_0, but the circuit now contributes 0 for it.
		} else {
			filler[example.sel[0]] = Word(1);
			let mut c = [
				filler[example.c[0]].0,
				filler[example.c[1]].0,
				filler[example.c[2]].0,
			];
			add_into_192(&mut c, lo0, hi0);
			for (wire, limb) in example.c.iter().zip(c) {
				filler[*wire] = Word(limb);
			}
		}
		circuit.populate_wire_witness(&mut filler).unwrap_err();
	}

	/// The circuit is pure AND: ~4.3 AND constraints per element and zero MUL constraints.
	#[test]
	fn test_constraint_counts() {
		let log_len = 10;
		let n = 1usize << log_len;
		let (_example, circuit) = build(log_len, 110);
		let cs = circuit.constraint_system();

		assert_eq!(cs.n_mul_constraints(), 0);
		let n_and = cs.n_and_constraints();
		assert!(
			(39 * n / 10..=49 * n / 10).contains(&n_and),
			"expected ~4.3 AND per element, got {n_and} for {n} elements"
		);
	}
}
