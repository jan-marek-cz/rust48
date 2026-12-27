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

/// Goes down with small steps, as deep as the number on level 1 says, and there does
/// what the one on level 2 says.
#[cfg(case = "deep")]
#[unsafe(no_mangle)]
fn main() {
    use hp48_rt::stack::{self, Object};

    #[derive(Clone, Copy)]
    struct Big([u32; 40]);

    #[inline(never)]
    fn sum(big: Big) -> u32 {
        big.0.iter().sum()
    }

    /// Calls nothing, but has a large frame.
    #[inline(never)]
    fn leaf(x: u32) -> u32 {
        let mut all = [x; 50];
        let mut i = 1;
        while i < 50 {
            all[black_box(i)] ^= all[i - 1];
            i += 1;
        }
        all[49] ^ all[48]
    }

    #[inline(never)]
    fn frames(n: u32, x: u32) -> u32 {
        let all = black_box([x; 30]);
        if n == 0 { all[7] } else { frames(n - 1, x) ^ all[n as usize] ^ x }
    }

    /// Never returns, so these are only jumps.
    #[inline(never)]
    fn forever(n: u32, x: u32) -> ! {
        if n == 0 {
            print!("{x}");
            hp48_rt::exit();
        }
        forever(n - 1, black_box(x))
    }

    fn many(x: u32) -> [u32; 60] {
        black_box([x; 60])
    }

    trait Down {
        fn down(&self, n: u32, x: u32) -> u32;
    }
    impl Down for u8 {
        fn down(&self, n: u32, x: u32) -> u32 {
            if n == 0 { x } else { black_box(self as &dyn Down).down(n - 1, x) }
        }
    }

    #[inline(never)]
    fn at_the_bottom(what: u32, x: u32) -> u32 {
        match what {
            0 => x,
            1 => sum(black_box(Big([x; 40]))) / 40,
            2 => leaf(x),
            3 => frames(3, x),
            4 => forever(9, x),
            5 => black_box(many as fn(u32) -> [u32; 60])(x)[59],
            6 => 1u8.down(5, x),
            // Formatting has some of the largest frames.
            _ => {
                print!("{x:?}");
                hp48_rt::exit()
            }
        }
    }

    #[inline(never)]
    fn deep(n: u32, what: u32, x: u32) -> u32 {
        if n == 0 { at_the_bottom(what, x) } else { deep(n - 1, what, x ^ n) ^ n }
    }

    let mut next = || {
        let Some(Object::Real(number)) = stack::pop() else {
            panic!("no number");
        };
        number.to_int().unwrap() as u32
    };
    let (n, what) = (next(), next());
    print!("0123456789012345678901234567890123456789 ");
    let x = deep(n, what, 1000);
    print!("{x}");
}
