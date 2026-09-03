// Copyright 2026 The Binius Developers
use anyhow::Result;
use binius_examples::{Cli, circuits::recurrence::RecurrenceExample};

fn main() -> Result<()> {
	Cli::<RecurrenceExample>::new("recurrence")
		.about("Iterated 64-bit word recurrence x_{i+1} = x_i * (x_{i-1} + (x_i AND x_{i-1}))")
		.run()
}
