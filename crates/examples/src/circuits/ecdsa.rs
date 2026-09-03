// Copyright 2025 Irreducible Inc.
use std::{array, iter};

use anyhow::Result;
use binius_circuits::{bignum::BigUint, ecdsa::ecrecover};
use binius_core::word::Word;
use binius_frontend::{CircuitBuilder, Wire, WitnessFiller, util::pack_bytes_into_wires_le};
use clap::Args;
use ethsign::SecretKey;
use rand::prelude::*;

use crate::ExampleCircuit;

struct Signature {
	z: [Wire; 4],
	r: [Wire; 4],
	s: [Wire; 4],
	recid_odd: Wire,
	pk_x: [Wire; 4],
	pk_y: [Wire; 4],
}

/// Example circuit that proves validity of bare ECDSA signatures over secp256k1.
///
/// Unlike [`ethsign`](crate::circuits::ethsign), the message digest `z` is a public input and the
/// recovered public key is compared against a public key provided as a public input — no hashing
/// happens in-circuit, isolating the cost of ECDSA signature verification itself.
pub struct EcdsaExample {
	signatures: Vec<Signature>,
}

#[derive(Args, Debug, Clone)]
pub struct Params {
	/// Number of ECDSA signatures to validate
	#[arg(short = 'n', long, default_value_t = 1)]
	pub n_signatures: usize,
}

#[derive(Args, Debug, Clone)]
pub struct Instance {}

impl ExampleCircuit for EcdsaExample {
	type Params = Params;
	type Instance = Instance;

	fn build(params: Params, builder: &mut CircuitBuilder) -> Result<Self> {
		let signatures = (0..params.n_signatures)
			.map(|_| {
				let z = array::from_fn(|_| builder.add_inout());
				let r = array::from_fn(|_| builder.add_inout());
				let s = array::from_fn(|_| builder.add_inout());
				let recid_odd = builder.add_inout();
				let pk_x: [Wire; 4] = array::from_fn(|_| builder.add_inout());
				let pk_y: [Wire; 4] = array::from_fn(|_| builder.add_inout());

				let recovered = ecrecover(
					builder,
					&BigUint { limbs: z.to_vec() },
					&BigUint { limbs: r.to_vec() },
					&BigUint { limbs: s.to_vec() },
					recid_odd,
				);

				builder.assert_false("recovered_pk_not_pai", recovered.is_point_at_infinity);

				for (i, (&expected, &actual)) in
					iter::zip(&pk_x, &recovered.x.limbs).enumerate()
				{
					builder.assert_eq(format!("pk_x_{i}"), expected, actual);
				}
				for (i, (&expected, &actual)) in
					iter::zip(&pk_y, &recovered.y.limbs).enumerate()
				{
					builder.assert_eq(format!("pk_y_{i}"), expected, actual);
				}

				Signature {
					z,
					r,
					s,
					recid_odd,
					pk_x,
					pk_y,
				}
			})
			.collect();

		Ok(Self { signatures })
	}

	fn populate_witness(&self, _instance: Instance, w: &mut WitnessFiller) -> Result<()> {
		// Generate random initial state with fixed seed for reproducibility
		let mut rng = StdRng::seed_from_u64(42);

		for Signature {
			z,
			r,
			s,
			recid_odd,
			pk_x,
			pk_y,
		} in &self.signatures
		{
			// Random private key
			let sk_bytes: [u8; 32] = rng.random();
			let secret_key = SecretKey::from_raw(&sk_bytes)?;

			// Random message digest, signed with ECDSA
			let mut z_bytes: [u8; 32] = rng.random();
			let mut signature = secret_key.sign(&z_bytes)?;
			let public = secret_key.public();

			// The digest and signature parts are big endian, the circuit wants little endian
			z_bytes.reverse();
			pack_bytes_into_wires_le(w, z, &z_bytes);

			signature.r.reverse();
			pack_bytes_into_wires_le(w, r, &signature.r);

			signature.s.reverse();
			pack_bytes_into_wires_le(w, s, &signature.s);

			// ethsign crate returns 0/1 recid, convert to `recid_odd` boolean
			w[*recid_odd] = if signature.v != 0 {
				Word::ALL_ONE
			} else {
				Word::ZERO
			};

			// Public key bytes are x ‖ y, both big endian
			let pk_bytes = public.bytes();
			let mut x_bytes: [u8; 32] = pk_bytes[..32].try_into().expect("pk is 64 bytes");
			x_bytes.reverse();
			pack_bytes_into_wires_le(w, pk_x, &x_bytes);

			let mut y_bytes: [u8; 32] = pk_bytes[32..].try_into().expect("pk is 64 bytes");
			y_bytes.reverse();
			pack_bytes_into_wires_le(w, pk_y, &y_bytes);
		}

		Ok(())
	}

	fn param_summary(params: &Self::Params) -> Option<String> {
		Some(format!("{}s", params.n_signatures))
	}
}
