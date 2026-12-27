//! Fills the stack. Without a check, that would crash the calculator.
#![no_std]
#![no_main]

use core::hint::black_box;
use hp48_rt::{print, println};

#[inline(never)]
fn sum(n: u32) -> u32 {
    if n == 0 { 0 } else { n + sum(n - 1) }
}

#[unsafe(no_mangle)]
fn main() {
    println!("1 to 20: {}", sum(black_box(20)));
    print!("1 to 5000: {}", sum(black_box(5000)));
}
