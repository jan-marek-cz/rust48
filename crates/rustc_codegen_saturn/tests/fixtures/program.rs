//! Programs for the calculator, one for every value of `case`.
#![no_std]
#![no_main]
#![allow(unexpected_cfgs, unused_imports)]

use core::hint::black_box;
use hp48_rt::{print, println};

#[cfg(case = "nothing")]
#[unsafe(no_mangle)]
fn main() {}

#[cfg(case = "exit")]
#[unsafe(no_mangle)]
fn main() {
    print!("before");
    if black_box(true) {
        hp48_rt::exit();
    }
    print!("after");
}

#[cfg(case = "message")]
#[unsafe(no_mangle)]
fn main() {
    println!("before");
    // The test knows this line.
    panic!("number {}", black_box(42));
}

#[cfg(case = "overflow")]
#[unsafe(no_mangle)]
fn main() {
    #[inline(never)]
    fn add(a: u8, b: u8) -> u8 {
        a + b
    }
    println!("before");
    print!("{}", add(black_box(200), black_box(100)));
}

#[cfg(case = "long")]
#[unsafe(no_mangle)]
fn main() {
    hp48_rt::Output.write_bytes(b"0123456");
    hp48_rt::Output.write_bytes(b"789abc");
    hp48_rt::Output.write_bytes(b"def");
}

#[cfg(case = "unwrap")]
#[unsafe(no_mangle)]
fn main() {
    // The test knows this line.
    black_box(None::<u32>).unwrap();
}

#[cfg(case = "step")]
#[unsafe(no_mangle)]
fn main() {
    let mut steps = (0..3u32).step_by(black_box(0));
    print!("{:?}", steps.next());
}
