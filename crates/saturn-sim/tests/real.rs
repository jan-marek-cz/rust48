//! Compares the arithmetic for real numbers with exact results.

use saturn_sim::{Cpu, Trap};

const CODE: &str = include_str!("../../saturn-asm/src/hp48/real.s");
const STACK: u32 = 0x90000;
const LIMIT: i128 = 1_000_000_000_000;

/// `mantissa * 10^exponent`, where the mantissa has 12 digits or is 0.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Number(i128, i32);

/// 0, or a number whose first digit is not 0, as the calculator has it.
fn bits(Number(mantissa, exponent): Number) -> u64 {
    if mantissa == 0 {
        return 0;
    }
    let digits = |mut n: u64| {
        (0..12).fold(0, |bits, i| {
            let digit = n % 10;
            n /= 10;
            bits | digit << (4 * i)
        })
    };
    let sign = if mantissa < 0 { 9 } else { 0 };
    let exponent = (exponent + 11).rem_euclid(1000);
    sign << 60 | digits(mantissa.unsigned_abs() as u64) << 12 | digits(exponent as u64)
}

/// Rounds an exact number, or one whose further digits do not matter.
fn round(Number(mut mantissa, mut exponent): Number) -> u64 {
    let mut last = 0;
    if mantissa == 0 {
        return 0;
    }
    while mantissa.abs() >= LIMIT {
        last = mantissa % 10;
        mantissa /= 10;
        exponent += 1;
    }
    mantissa += last / 5;
    while mantissa.abs() < LIMIT / 10 {
        mantissa *= 10;
        exponent -= 1;
    }
    if mantissa.abs() == LIMIT {
        mantissa /= 10;
        exponent += 1;
    }
    match exponent + 11 {
        500.. => u64::MAX,
        ..-499 => 0,
        _ => bits(Number(mantissa, exponent)),
    }
}

fn add(a: Number, b: Number) -> u64 {
    if a.0 == 0 || b.0 == 0 {
        return bits(if a.0 == 0 { b } else { a });
    }
    let (large, small) = if a.1 > b.1 { (a, b) } else { (b, a) };
    let distance = large.1 - small.1;
    if distance > 20 {
        let tiny = small.0.signum();
        return round(Number(large.0 * 10_i128.pow(20) + tiny, large.1 - 20));
    }
    round(Number(
        large.0 * 10_i128.pow(distance as u32) + small.0,
        small.1,
    ))
}

fn multiply(a: Number, b: Number) -> u64 {
    round(Number(a.0 * b.0, a.1 + b.1))
}

fn divide(a: Number, b: Number) -> u64 {
    round(Number(a.0 * 10_i128.pow(20) / b.0, a.1 - b.1 - 20))
}

/// Ignores `b`.
fn sqrt(a: Number, _b: Number) -> u64 {
    // At least 13 digits, and an even exponent.
    let more = if a.1 % 2 == 0 { 14 } else { 15 };
    round(Number(
        (a.0 * 10_i128.pow(more)).isqrt(),
        (a.1 - more as i32) / 2,
    ))
}

struct Random(u64);

impl Random {
    fn next(&mut self, below: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 8) % below
    }

    fn number(&mut self) -> Number {
        let mantissa = match self.next(8) {
            0 => return Number(0, 0),
            1 => 100_000_000_000,
            2 => 999_999_999_999,
            // Few digits, so that results are exact, or in the middle of two.
            3 | 4 => (1 + self.next(99)) * 10_000_000_000,
            5 => 100_000_000_000 + self.next(20),
            _ => 100_000_000_000 + self.next(900_000_000_000),
        };
        let mantissa = if mantissa < LIMIT as u64 / 10 {
            mantissa * 10
        } else {
            mantissa
        };
        let exponent = match self.next(10) {
            0 => self.next(999) as i32 - 499,
            1 => 499 - self.next(2) as i32,
            2 => self.next(12) as i32 - 499,
            _ => self.next(30) as i32 - 15,
        };
        let sign = if self.next(2) == 0 { 1 } else { -1 };
        Number(sign * i128::from(mantissa), exponent - 11)
    }
}

#[test]
fn arithmetic_is_exact_and_rounded() {
    type Function = fn(Number, Number) -> u64;
    let functions: [(&str, Function); 4] = [
        ("add", add),
        ("multiply", multiply),
        ("divide", divide),
        ("sqrt", sqrt),
    ];
    for (name, expected) in functions {
        let symbol = format!("__hp48_real_{name}");
        let program = saturn_asm::link(&[CODE], &[&symbol], 0x1000).unwrap();
        let mut cpu = Cpu::default();
        cpu.load(&program);
        let mut random = Random(0x9E37_79B9_7F4A_7C15);
        let (mut most, mut sum) = (0, 0);
        let count = 100_000;
        let mut kinds = [0; 3];
        for _ in 0..count {
            let (mut a, mut b) = (random.number(), random.number());
            // Often about as large, for sums at the limits and differences near 0.
            if a.0 != 0 && b.0 != 0 && random.next(3) == 0 {
                b.1 = (a.1 + random.next(3) as i32 - 1).clamp(-510, 488);
            }
            if name == "divide" && b.0 == 0 {
                continue;
            }
            if name == "sqrt" {
                a.0 = a.0.abs();
            }
            cpu.regs = [0xDEAD_BEEF_DEAD_BEEF; 4];
            cpu.scratch = [0xDEAD_BEEF_DEAD_BEEF; 5];
            cpu.hst = 0xF;
            cpu.st = 0xFFF;
            cpu.ptrs = [0x12345, STACK];
            cpu.mem.write(STACK - 16, 16, bits(a));
            cpu.mem.write(STACK - 32, 16, bits(b));
            cpu.mem.write(STACK, 8, 0x1234_5678);
            cpu.mem.write(STACK + 24, 8, 0x1234_5678);
            let start = cpu.cycles;
            cpu.call(program.symbols[&*symbol], 100_000).unwrap();
            let cycles = cpu.cycles - start;
            (most, sum) = (cycles.max(most), sum + cycles);
            let result = cpu.mem.read(STACK + 8, 16);
            let correct = expected(a, b);
            assert_eq!(
                result, correct,
                "{name} {a:?} {b:?}: {result:X} {correct:X}"
            );
            kinds[if correct == 0 {
                0
            } else if correct == u64::MAX {
                1
            } else {
                2
            }] += 1;
            assert_eq!((cpu.p, cpu.decimal, cpu.ptrs[1]), (0, false, STACK));
            for outside in [STACK, STACK + 24] {
                assert_eq!(cpu.mem.read(outside, 8), 0x1234_5678);
            }
        }
        // No root is too large.
        let possible = |kind: usize| name != "sqrt" || kind != 1;
        let mut tested = (0..3).filter(|kind| possible(*kind));
        assert!(tested.all(|kind| kinds[kind] > 200), "{kinds:?}");
        println!("{name}: {} cycles, at most {most}; {kinds:?}", sum / count);
    }
}

#[test]
fn decimal_mode_needs_decimal_digits() {
    let run = |body: &str| {
        let source = format!(".global test\n SETDEC\n{body}\n SETHEX\n RTN\n");
        let program = saturn_asm::link(&[&source], &["test"], 0x1000).unwrap();
        let mut cpu = Cpu::default();
        cpu.load(&program);
        cpu.call(program.symbols["test"], 1000)
            .map(|()| (cpu.regs[2], cpu.carry))
    };
    assert_eq!(run(" LC(3) #999\n C=C+1 X"), Ok((0, true)));
    assert_eq!(run(" LC(3) #199\n C=C+1 X"), Ok((0x200, false)));
    assert_eq!(run(" C=0 W\n C=C-1 X"), Ok((0x999, true)));
    assert_eq!(run(" LC(3) #250\n C=-C X"), Ok((0x750, true)));
    assert_eq!(run(" LC(3) #250\n C=-C-1 X"), Ok((0x749, false)));
    assert_eq!(run(" LC(3) #25A\n C=C+1 X"), Err(Trap::NotDecimal));
}
