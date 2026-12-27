//! Replaces a whole number on level 1 by the next prime.
#![no_std]
#![no_main]

use hp48_rt::Real;
use hp48_rt::stack::{self, Object};

fn is_prime(number: u32) -> bool {
    let mut factor = 2;
    while factor * factor <= number {
        if number % factor == 0 {
            return false;
        }
        factor += if factor == 2 { 1 } else { 2 };
    }
    number > 1
}

#[unsafe(no_mangle)]
fn main() {
    let Some(Object::Real(number)) = stack::pop() else {
        panic!("no number on level 1");
    };
    let Some(number @ 0..1_000_000_000) = number.to_int() else {
        panic!("{number} is not possible");
    };
    let mut prime = number as u32 + 1;
    while !is_prime(prime) {
        prime += 1;
    }
    stack::push(Real::from(prime));
}
