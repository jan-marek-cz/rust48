//! Replaces the number on level 1 of the stack by its square.
#![no_std]
#![no_main]

use hp48_rt::Real;
use hp48_rt::stack::{self, Object};

#[unsafe(no_mangle)]
fn main() {
    let Some(Object::Real(number)) = stack::pop() else {
        panic!("no number on level 1");
    };
    let Some(number @ -30_000..=30_000) = number.to_int() else {
        panic!("{number} is not possible");
    };
    let number = number as i32;
    stack::push(Real::from(number * number));
}
