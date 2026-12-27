//! Ends in a nested call, not by returning from `main`.
#![no_std]
#![no_main]

use core::hint::black_box;
use hp48_rt::{print, println};

#[inline(never)]
fn nested(depth: u32) {
    if depth == 0 {
        print!("exit works");
        hp48_rt::exit();
    }
    nested(black_box(depth - 1));
    println!("WRONG: this must not be here");
}

#[unsafe(no_mangle)]
fn main() {
    nested(black_box(20));
}
