// Copyright 2026 The Binius Developers
//! Transposed encoding of the binary-witness integer inner product `⟨v, w⟩ = c` — the optimized
//! sibling of [`crate::circuits::inner_product`].
//!
//! Instead of masking each 110-bit value with its selector and integer-adding the copies, this
//! circuit transposes the **public** matrix of value bits at build time:
//!
//! > `⟨v, w⟩ = Σ_b 2^b · popcount(w ∧ m_b)`,
//!
//! where `m_b` is the constant bit-mask holding bit `b` of every `v_i` (one mask word per 64
//! elements per bit position). The witness `w` is committed **packed**, 64 bits per word — no
//! selector-word-per-bit blow-up and no booleanity constraints (every bit of a committed word is
//! a witness bit by construction).
//!
//! The masked words are then reduced with carry-save full adders in popcount semantics: for
//! words at weight level `b`, `pc(a) + pc(b) + pc(c) = pc(a⊕b⊕c) + 2·pc(MAJ(a,b,c))`, so one
//! [`CircuitBuilder::fax`] gate (`MAJ(s,u1,u2) = ((s⊕u2) ∧ (u1⊕u2)) ⊕ u2`, 1 AND constraint,
//! committed output) compresses two new words into a running sum per level and emits one carry
//! word to level `b+1`. Each level keeps a single running-sum chain (`bxor_multi`, one linear
//! node per step) so inlined operands stay small and the compiler re-commits the sum only every
//! ~6 steps. The ~2 leftover words per level are popcounted (13 ANDs each, SWAR) and folded into
//! a three-limb accumulator that is asserted against the public `c`.
//!
//! ## Constraint cost
//!
//! Per element: `bits/64` AND (masking) + `bits/64` AND (full-adder carries) + ~`bits/384` AND
//! (recommitted sums) ≈ **3.7 AND constraints per element at bits = 110, 0 MUL**, plus a ~4k
//! fixed tail (popcounts + weighted accumulation). Committed words ≈ 5.8 per element, of which
//! 1.72 are the *public constants* holding `v` — the value vector and the AND count both drop
//! below the next power-of-two boundary relative to the direct encoding, so the prover pays half
//! the padded commitment and half the padded BitAnd reduction.
//!
//! ## Trade-off
//!
//! `v` is baked into the circuit as constants, so the circuit (and the prover/verifier setup)
//! depends on `v`; the direct encoding keeps `v` as inout wires and one circuit serves all
//! statements of a given shape. Both represent "`v` public" faithfully — this variant matches
//! systems whose preprocessing is per-statement. Overflow is a non-issue by construction: the
//! carry-save reduction is exact bit accounting, valid for any `bits + log_len ≤ 185`.

use anyhow::Result;
use binius_core::Word;
use binius_frontend::{CircuitBuilder, Wire, WitnessFiller};
use clap::Args;

use crate::ExampleCircuit;

/// Circuit checking `⟨v, w⟩ = c` via the transposed, carry-save encoding.
pub struct InnerProductTransposedExample {
	/// Packed witness bits, 64 per word.
	w_words: Vec<Wire>,
	/// Public inner product, three little-endian limbs.
	c: [Wire; 3],
	/// The public values baked into the circuit, `(lo, hi)` per element.
	v: Vec<(u64, u64)>,
	/// Number of elements (`2^log_len`).
	len: usize,
}

#[derive(Args, Debug, Clone)]
pub struct Params {
	/// Base-2 logarithm of the vector length.
	#[arg(long, default_value_t = 16)]
	pub log_len: u32,

	/// Width of the public values in bits (each `v_i < 2^bits`). Must satisfy
	/// `bits + log_len <= 185`.
	#[arg(long, default_value_t = 110)]
	pub bits: u32,

	/// Seed for the pseudorandom public values. Part of the circuit parameters, not the
	/// instance: the transposed encoding bakes `v` into the constraint system as constants.
	#[arg(long, default_value_t = 0x0123_4567_89ab_cdef)]
	pub v_seed: u64,
}

#[derive(Args, Debug, Clone)]
pub struct Instance {
	/// Seed for the pseudorandom witness bits.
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

/// SWAR popcount of a 64-bit word: 13 AND constraints, result in the low 7 bits.
fn popcount(b: &CircuitBuilder, x: Wire, zero: Wire) -> Wire {
	let m1 = b.add_constant_64(0x5555_5555_5555_5555);
	let m2 = b.add_constant_64(0x3333_3333_3333_3333);
	let m4 = b.add_constant_64(0x0f0f_0f0f_0f0f_0f0f);

	let (s1, _) = b.iadd_cin_cout(b.band(x, m1), b.band(b.shr(x, 1), m1), zero);
	let (s2, _) = b.iadd_cin_cout(b.band(s1, m2), b.band(b.shr(s1, 2), m2), zero);
	let (s4, _) = b.iadd_cin_cout(b.band(s2, m4), b.band(b.shr(s2, 4), m4), zero);
	let (s8, _) = b.iadd_cin_cout(s4, b.shr(s4, 8), zero);
	let (s16, _) = b.iadd_cin_cout(s8, b.shr(s8, 16), zero);
	let (s32, _) = b.iadd_cin_cout(s16, b.shr(s16, 32), zero);
	b.band(s32, b.add_constant_64(0x7f))
}

/// Adds `pc · 2^level` (with `pc < 2^7`) into a three-limb accumulator. The dropped carry-outs
/// are structurally zero: the running total is the exact inner product, below `2^192`.
fn add_weighted(b: &CircuitBuilder, acc: &mut [Wire; 3], pc: Wire, level: usize, zero: Wire) {
	let lane = level / 64;
	let off = (level % 64) as u32;
	let lo = if off == 0 { pc } else { b.shl(pc, off) };
	let hi = if off == 0 { zero } else { b.shr(pc, 64 - off) };

	let (a, k) = b.iadd_cin_cout(acc[lane], lo, zero);
	acc[lane] = a;
	if lane + 1 < 3 {
		let (a, k) = b.iadd_cin_cout(acc[lane + 1], hi, k);
		acc[lane + 1] = a;
		if lane + 2 < 3 {
			let (a, _) = b.iadd_cin_cout(acc[lane + 2], zero, k);
			acc[lane + 2] = a;
		}
	}
}

impl ExampleCircuit for InnerProductTransposedExample {
	type Params = Params;
	type Instance = Instance;

	fn build(params: Params, builder: &mut CircuitBuilder) -> Result<Self> {
		let bits = params.bits as usize;
		assert!(bits >= 1, "bits must be >= 1");
		assert!(
			bits + params.log_len as usize <= 185,
			"bits + log_len must be <= 185 for the 3-limb result"
		);
		assert!(params.log_len <= 30, "log_len must be <= 30");
		let len = 1usize << params.log_len;
		let n_words = len.div_ceil(64);

		// Public values, baked into the circuit below as transposed constant masks.
		let mut state = params.v_seed;
		let hi_mask = if bits > 64 { (1u64 << (bits - 64)) - 1 } else { 0 };
		let lo_mask = if bits >= 64 { u64::MAX } else { (1u64 << bits) - 1 };
		let v: Vec<(u64, u64)> = (0..len)
			.map(|_| {
				let lo = splitmix64(&mut state) & lo_mask;
				let hi = splitmix64(&mut state) & hi_mask;
				(lo, hi)
			})
			.collect();

		let w_words: Vec<Wire> = (0..n_words).map(|_| builder.add_witness()).collect();
		let c = [builder.add_inout(), builder.add_inout(), builder.add_inout()];
		let zero = builder.add_constant(Word::ZERO);

		// Masking: pools[b] holds the words whose set bits each count 2^b.
		let mut pools: Vec<Vec<Wire>> = vec![Vec::new(); bits + 1];
		for b in 0..bits {
			for j in 0..n_words {
				let mut mask = 0u64;
				for k in 0..64.min(len - j * 64) {
					let (lo, hi) = v[j * 64 + k];
					let bit = if b < 64 { (lo >> b) & 1 } else { (hi >> (b - 64)) & 1 };
					mask |= bit << k;
				}
				if mask != 0 {
					pools[b].push(builder.band(w_words[j], builder.add_constant_64(mask)));
				}
			}
		}

		// Carry-save reduction, level by level. Each step folds two queue words into a running
		// sum with one fax (the majority carry, 1 AND, committed) and one bxor_multi (the sum,
		// linear); the carry moves one level up. Popcount arithmetic is exact, so there is no
		// overflow to reason about.
		let mut leftovers: Vec<(Wire, usize)> = Vec::new();
		let mut b = 0;
		while b < pools.len() {
			let queue = std::mem::take(&mut pools[b]);
			match queue.len() {
				0 => {
					b += 1;
					continue;
				}
				1 => {
					leftovers.push((queue[0], b));
					b += 1;
					continue;
				}
				_ => {}
			}
			if b + 1 == pools.len() {
				pools.push(Vec::new());
			}
			let mut sum = queue[0];
			let mut i = 1;
			while i + 1 < queue.len() {
				let (u1, u2) = (queue[i], queue[i + 1]);
				i += 2;
				// carry = MAJ(sum, u1, u2) = ((sum ⊕ u2) ∧ (u1 ⊕ u2)) ⊕ u2 — one AND via fax.
				let carry = builder.fax(builder.bxor(sum, u2), builder.bxor(u1, u2), u2);
				pools[b + 1].push(carry);
				sum = builder.bxor_multi(&[sum, u1, u2]);
			}
			leftovers.push((sum, b));
			if i < queue.len() {
				leftovers.push((queue[i], b));
			}
			b += 1;
		}

		// Tail: popcount the ≤2 leftover words per level and fold them, weighted by 2^level,
		// into a three-limb accumulator.
		let mut acc = [zero, zero, zero];
		for (word, level) in leftovers {
			let pc = popcount(builder, word, zero);
			add_weighted(builder, &mut acc, pc, level, zero);
		}

		builder.assert_eq("inner_product_limb_0", acc[0], c[0]);
		builder.assert_eq("inner_product_limb_1", acc[1], c[1]);
		builder.assert_eq("inner_product_limb_2", acc[2], c[2]);

		Ok(Self {
			w_words,
			c,
			v,
			len,
		})
	}

	fn populate_witness(&self, instance: Instance, w: &mut WitnessFiller) -> Result<()> {
		let mut state = instance.seed.unwrap_or(0xfeed_5eed_0123_4567);
		let mut c = [0u64; 3];

		for (j, wire) in self.w_words.iter().enumerate() {
			let word = splitmix64(&mut state);
			w[*wire] = Word(word);
			for k in 0..64.min(self.len - j * 64) {
				if (word >> k) & 1 == 1 {
					let (lo, hi) = self.v[j * 64 + k];
					add_into_192(&mut c, lo, hi);
				}
			}
		}

		for (wire, limb) in self.c.iter().zip(c) {
			w[*wire] = Word(limb);
		}
		Ok(())
	}

	fn param_summary(params: &Self::Params) -> Option<String> {
		Some(format!("2^{}x{}bT", params.log_len, params.bits))
	}
}

#[cfg(test)]
mod tests {
	use binius_core::verify::verify_constraints;

	use super::*;

	fn build(log_len: u32, bits: u32) -> (InnerProductTransposedExample, binius_frontend::Circuit) {
		let mut builder = CircuitBuilder::new();
		let example = InnerProductTransposedExample::build(
			Params {
				log_len,
				bits,
				v_seed: 0x0123_4567_89ab_cdef,
			},
			&mut builder,
		)
		.unwrap();
		let circuit = builder.build();
		(example, circuit)
	}

	fn prove_check(log_len: u32, bits: u32) -> (InnerProductTransposedExample, [u64; 3]) {
		let (example, circuit) = build(log_len, bits);
		let mut filler = circuit.new_witness_filler();
		example
			.populate_witness(Instance { seed: None }, &mut filler)
			.unwrap();
		let c = [
			filler[example.c[0]].0,
			filler[example.c[1]].0,
			filler[example.c[2]].0,
		];
		circuit.populate_wire_witness(&mut filler).unwrap();
		verify_constraints(circuit.constraint_system(), &filler.into_value_vec()).unwrap();
		(example, c)
	}

	/// Valid witness at the default width, cross-checked against independent u128 arithmetic.
	#[test]
	fn test_valid() {
		let (example, c) = prove_check(8, 110);

		// Independent recomputation: u128 suffices (2^8 values below 2^110 sum below 2^118).
		let mut w_state = 0xfeed_5eed_0123_4567_u64;
		let mut expected = 0u128;
		for j in 0..4usize {
			let word = splitmix64(&mut w_state);
			for k in 0..64 {
				if (word >> k) & 1 == 1 {
					let (lo, hi) = example.v[j * 64 + k];
					expected += lo as u128 + ((hi as u128) << 64);
				}
			}
		}
		assert_eq!(c[0], expected as u64);
		assert_eq!(c[1], (expected >> 64) as u64);
		assert_eq!(c[2], 0);
	}

	/// Narrow values exercise the single-limb mask path.
	#[test]
	fn test_narrow_bits() {
		prove_check(6, 8);
		prove_check(7, 64);
	}

	/// Wide values exercise carries into the third limb.
	#[test]
	fn test_wide_bits() {
		let (_, c) = prove_check(8, 126);
		assert!(c[2] != 0, "test should exercise the third limb");
	}

	/// A wrong claimed inner product must be rejected.
	#[test]
	fn test_wrong_result_rejected() {
		let (example, circuit) = build(7, 110);
		let mut filler = circuit.new_witness_filler();
		example
			.populate_witness(Instance { seed: None }, &mut filler)
			.unwrap();
		filler[example.c[0]] = Word(filler[example.c[0]].0.wrapping_add(1));
		circuit.populate_wire_witness(&mut filler).unwrap_err();
	}

	/// Flipping one witness bit after filling must be rejected.
	#[test]
	fn test_tampered_witness_rejected() {
		let (example, circuit) = build(7, 110);
		let mut filler = circuit.new_witness_filler();
		example
			.populate_witness(Instance { seed: None }, &mut filler)
			.unwrap();
		filler[example.w_words[1]] = Word(filler[example.w_words[1]].0 ^ (1 << 17));
		circuit.populate_wire_witness(&mut filler).unwrap_err();
	}

	/// ~3.7 AND per element at scale (plus a fixed popcount tail), and zero MUL constraints.
	#[test]
	fn test_constraint_counts() {
		let log_len = 12;
		let n = 1usize << log_len;
		let (_example, circuit) = build(log_len, 110);
		let cs = circuit.constraint_system();

		assert_eq!(cs.n_mul_constraints(), 0);
		let n_and = cs.n_and_constraints();
		// 2·(110/64)·n ≈ 3.44n for masks + carries, ~n/24 recommits, ~4k fixed tail.
		assert!(
			(34 * n / 10..=55 * n / 10).contains(&n_and),
			"expected ~3.7 AND per element + fixed tail, got {n_and} for {n} elements"
		);
	}
}
