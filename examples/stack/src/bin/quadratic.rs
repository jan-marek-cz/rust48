//! Takes a, b and c from the stack, and leaves the solutions of ax² + bx + c = 0.
#![no_std]
#![no_main]

use hp48_rt::Real;
use hp48_rt::stack::{self, Object};

fn number() -> Real {
    match stack::pop() {
        Some(Object::Real(number)) => number,
        _ => panic!("a, b and c, please"),
    }
}

#[unsafe(no_mangle)]
fn main() {
    let (c, b, a) = (number(), number(), number());
    if a == Real::ZERO {
        panic!("a must not be 0");
    }
    let Some(root) = (b * b - Real::from(4) * a * c).checked_sqrt() else {
        panic!("no real solution");
    };
    let double = a + a;
    stack::push((root - b) / double);
    stack::push((-root - b) / double);
}
