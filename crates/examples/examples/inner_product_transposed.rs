// Copyright 2026 The Binius Developers
use anyhow::Result;
use binius_examples::{Cli, circuits::inner_product_transposed::InnerProductTransposedExample};

fn main() -> Result<()> {
	Cli::<InnerProductTransposedExample>::new("inner_product_transposed")
		.about("Transposed (constant-mask + carry-save) encoding of the integer inner product <v, w> = c with a private bit-vector w")
		.run()
}
