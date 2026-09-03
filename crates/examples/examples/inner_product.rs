// Copyright 2026 The Binius Developers
use anyhow::Result;
use binius_examples::{Cli, circuits::inner_product::InnerProductExample};

fn main() -> Result<()> {
	Cli::<InnerProductExample>::new("inner_product")
		.about("Integer inner product <v, w> = c of a public vector of 2^log_len values below 2^bits with a private bit-vector w")
		.run()
}
