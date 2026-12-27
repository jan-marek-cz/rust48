//! Reverses the string on level 1.
#![no_std]
#![no_main]

use hp48_rt::stack::{self, Object};

#[unsafe(no_mangle)]
fn main() {
    let Some(Object::Text(text)) = stack::pop() else {
        panic!("no string on level 1");
    };
    let mut buffer = [0; 500];
    let length = text.len();
    let Some(result) = buffer.get_mut(..length) else {
        panic!("{length} characters are too many");
    };
    for (to, from) in result.iter_mut().rev().zip(text) {
        *to = from;
    }
    stack::push_text(result);
}
