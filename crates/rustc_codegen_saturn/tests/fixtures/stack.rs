//! Programs that use the calculator's stack, one for every value of `case`.
#![no_std]
#![no_main]
#![allow(unexpected_cfgs, unused_imports)]

use hp48_rt::stack::{self, Object};
use hp48_rt::{Real, print, println};

/// Takes everything, describes it, and leaves results in the same order.
#[cfg(case = "all")]
#[unsafe(no_mangle)]
fn main() {
    while let Some(object) = stack::pop() {
        print!("{} ", stack::depth());
        match object {
            Object::Real(number) => {
                println!("{number}");
                assert!(stack::push(number));
            }
            Object::Text(text) => {
                let mut buffer = [0; 40];
                let length = text.len();
                buffer.iter_mut().zip(text).for_each(|(to, from)| *to = from);
                println!("{:?}", core::str::from_utf8(&buffer[..length]));
                assert!(stack::push_text(&buffer[..length]));
            }
            object => println!("something else {}", stack::push(object)),
        }
    }
    assert!(stack::pop().is_none());
}

/// Leaves results from inside a function, and no text.
#[cfg(case = "silent")]
#[unsafe(no_mangle)]
fn main() {
    #[inline(never)]
    fn end(depth: u32) {
        stack::push(Real::from(depth));
        if depth == 0 {
            hp48_rt::exit();
        }
        end(depth - 1);
        stack::pop();
    }
    stack::pop();
    end(2);
}

/// Pops and pushes, but then it panics.
#[cfg(case = "panic")]
#[unsafe(no_mangle)]
fn main() {
    let Some(Object::Real(number)) = stack::pop() else {
        panic!("no number");
    };
    stack::push(number);
    panic!("{number} is wrong");
}

/// Leaves as many results as possible, up to the last byte.
#[cfg(case = "full")]
#[unsafe(no_mangle)]
fn main() {
    let mut count = 0;
    while stack::push(Real::from(count)) {
        count += 1;
    }
    while hp48_rt::Output.write_bytes(b".") {}
    assert!(!stack::push_text(b""));
}

/// Every type, on its own and in lists.
#[cfg(case = "types")]
#[unsafe(no_mangle)]
fn main() {
    fn describe(object: Object) {
        match object {
            Object::Real(number) => print!("{number} "),
            Object::Complex(real, imaginary) => print!("({real},{imaginary}) "),
            Object::Integer(number) => print!("{number:X}h "),
            Object::Text(text) => {
                text.for_each(|byte| print!("{}", byte as char));
                print!(" ");
            }
            Object::List(list) => {
                print!("[ ");
                list.for_each(describe);
                print!("] ");
            }
            Object::Other => print!("? "),
        }
    }
    let Some(object) = stack::pop() else {
        panic!("nothing");
    };
    describe(object.clone());
    assert!(stack::push(&object));
    let Object::List(mut list) = object else {
        return;
    };
    // Without the first element, which must not be of a type that is not supported.
    let first = list.next();
    assert!(stack::push(list.clone()));
    assert!(stack::push(first.unwrap()));
    // Its supported elements in a new list, with others.
    let supported = list.filter(|object| !matches!(object, Object::Other));
    let supported = stack::list(supported);
    let one = Real::from(1);
    let mixed: [&dyn stack::Value; 6] =
        [&"abc", &one, &(one, -one), &0xFEDC_BA98_7654_3210_u64, &supported, &stack::list([one; 0])];
    assert!(stack::push(stack::list(mixed)));
    // One that is not possible.
    assert!(!stack::push(stack::list([Object::Integer(1), Object::Other])));
}

/// Computes with two numbers. The order of results is the one of the operators here.
#[cfg(case = "real")]
#[unsafe(no_mangle)]
fn main() {
    let (Some(Object::Real(b)), Some(Object::Real(a))) = (stack::pop(), stack::pop()) else {
        panic!("two numbers, please");
    };
    print!("{:?} {} {}", a.cmp(&b), a == b, a.max(b));
    let mut c = a + b;
    stack::push(c);
    stack::push(a - b);
    c *= -b;
    c -= a;
    stack::push(c);
    stack::push(a / b);
    print!(" {:?}", a.checked_div(Real::ZERO));
    let huge = Real::new(1, 300).unwrap();
    print!(" {:?} {}", huge.checked_mul(huge), Real::from(1) / huge / huge);
    print!(" {} {:?}", b.sqrt(), (-b).checked_sqrt());
    if a == Real::from(5) {
        let _ = huge * huge;
    }
}
