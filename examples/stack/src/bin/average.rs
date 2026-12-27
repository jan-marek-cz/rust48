//! Takes all numbers from the stack and leaves their average.
#![no_std]
#![no_main]

use hp48_rt::Real;
use hp48_rt::stack::{self, Object};

#[unsafe(no_mangle)]
fn main() {
    let mut sum = Real::ZERO;
    let mut count = 0;
    while let Some(object) = stack::pop() {
        let Object::Real(number) = object else {
            panic!("not a number on level {}", count + 1);
        };
        sum += number;
        count += 1;
    }
    if count == 0 {
        panic!("no numbers");
    }
    stack::push(sum / Real::from(count));
}
