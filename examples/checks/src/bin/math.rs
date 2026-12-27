//! Compares arithmetic with known results.
#![no_std]
#![no_main]

use core::hint::black_box;
use hp48_rt::{print, println};

struct Checks {
    done: u32,
    wrong: u32,
}

impl Checks {
    #[inline(never)]
    fn check(&mut self, name: &str, result: u64, expected: u64) {
        self.done += 1;
        if result != expected {
            self.wrong += 1;
            println!("WRONG {name}: {result:x}, not {expected:x}");
        }
    }
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

fn fibonacci(n: u32) -> u32 {
    if n < 2 {
        n
    } else {
        fibonacci(n - 1) + fibonacci(n - 2)
    }
}

fn collatz_steps(mut n: u64) -> u64 {
    let mut steps = 0;
    while n != 1 {
        n = if n % 2 == 0 {
            n / 2
        } else {
            n.wrapping_mul(3) + 1
        };
        steps += 1;
    }
    steps
}

/// The one of `core` is so big that the program would not fit twice.
fn sort(list: &mut [u16]) {
    for end in 1..list.len() {
        let mut i = end;
        while i > 0 && list[i - 1] > list[i] {
            list.swap(i - 1, i);
            i -= 1;
        }
    }
}

#[unsafe(no_mangle)]
fn main() {
    static mut RUNS: u32 = 0;
    // SAFETY: programs have a single thread.
    let runs = unsafe {
        RUNS += 1;
        RUNS
    };

    let mut c = Checks { done: 0, wrong: 0 };
    let a = black_box(0x0123_4567_89AB_CDEF_u64);
    let b = black_box(0xFEDC_BA98_u64);
    c.check("add", a.wrapping_add(b << 32), 0xFFFF_FFFF_89AB_CDEF);
    c.check("sub", b.wrapping_sub(a), 0xFEDC_BA99_7530_ECA9);
    c.check("mul", a.wrapping_mul(b), 0xACF1_3578_AD05_EBE8);
    c.check("div", a / b, 0x0124_9249);
    c.check("rem", a % b, 0x24EF_E897);
    c.check("shl", a << black_box(13), 0x68AC_F135_79BD_E000);
    c.check("shr", a >> black_box(13), 0x091A_2B3C_4D5E);
    c.check(
        "sar",
        (black_box(-1_000_003_i32) >> black_box(5)) as u64,
        0xFFFF_FFFF_FFFF_85ED,
    );
    c.check(
        "idiv",
        (black_box(-1_000_003_i32) / black_box(17)) as u64,
        0xFFFF_FFFF_FFFF_1A39,
    );
    c.check(
        "irem",
        (black_box(-1_000_003_i32) % black_box(17)) as u64,
        0xFFFF_FFFF_FFFF_FFF4,
    );
    c.check(
        "narrow",
        u64::from(black_box(200_u8).wrapping_mul(black_box(3))),
        88,
    );
    c.check(
        "rotate",
        u64::from((a as u32).rotate_left(black_box(7))),
        0xD5E6_F7C4,
    );
    c.check("crc32", crc32(black_box(b"123456789")).into(), 0xCBF4_3926);
    c.check("fibonacci", fibonacci(black_box(15)).into(), 610);
    c.check("collatz", collatz_steps(black_box(27)), 111);
    let mut list = black_box([5_u16, 1, 60000, 7, 7, 0, 999, 32768]);
    sort(&mut list);
    c.check("sort", crc32(&list.map(|n| n as u8)).into(), 0x5D70_06BA);

    println!("Run {runs}, {} checks", c.done);
    print!("{}", if c.wrong == 0 { "All OK" } else { "FAILED" });
}
