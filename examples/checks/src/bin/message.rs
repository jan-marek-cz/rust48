//! A panic with a message, which must be on the stack afterwards.
#![no_std]
#![no_main]

use core::hint::black_box;
use hp48_rt::println;

#[unsafe(no_mangle)]
fn main() {
    println!("Before the panic");
    panic!("the answer is {}", black_box(42));
}
