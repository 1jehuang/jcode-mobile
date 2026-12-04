//! Verus crate root for `src/spin_math.rs` (production module, included by
//! path, never copied). Run: scripts/verify-verus.sh
#![feature(proc_macro_hygiene)]
#![allow(dead_code, unused_imports)]

#[path = "../src/spin_math.rs"]
pub mod spin_math;

fn main() {}
