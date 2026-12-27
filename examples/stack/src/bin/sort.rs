//! Sorts a list of numbers.
#![no_std]
#![no_main]

use hp48_rt::Real;
use hp48_rt::stack::{self, Object};

#[unsafe(no_mangle)]
fn main() {
    let Some(Object::List(list)) = stack::pop() else {
        panic!("no list on level 1");
    };
    let mut numbers = [Real::ZERO; 40];
    let mut count = 0;
    for element in list {
        let Object::Real(number) = element else {
            panic!("only numbers, please");
        };
        if count == numbers.len() {
            panic!("more than {count} numbers");
        }
        // Move the larger ones up to make space.
        let mut place = count;
        while place > 0 && numbers[place - 1] > number {
            numbers[place] = numbers[place - 1];
            place -= 1;
        }
        numbers[place] = number;
        count += 1;
    }
    if !stack::push(stack::list(&numbers[..count])) {
        panic!("the list is too long");
    }
}
