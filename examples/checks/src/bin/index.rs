//! A failed check that the compiler inserted.
#![no_std]
#![no_main]

use core::hint::black_box;
use hp48_rt::println;

#[unsafe(no_mangle)]
fn main() {
    println!("Before the bad index");
    let numbers = black_box([1, 2, 3]);
    println!("{}", numbers[black_box(3)]);
    println!("WRONG: this must not be here");
}
