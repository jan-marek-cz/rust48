//! Leaves a text on the calculator's stack.
#![no_std]
#![no_main]

use hp48_rt::{print, println};

fn is_prime(n: u32) -> bool {
    (2..n)
        .take_while(|d| d * d <= n)
        .all(|d| !n.is_multiple_of(d))
}

#[unsafe(no_mangle)]
fn main() {
    println!("Hello from Rust!");
    print!("Primes:");
    for n in (2..30).filter(|n| is_prime(*n)) {
        print!(" {n}");
    }
}
