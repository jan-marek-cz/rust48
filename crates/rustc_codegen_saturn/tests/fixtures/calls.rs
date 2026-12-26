//! Function calls. See milestone1.rs for how fixtures are used.

#[inline(never)]
fn mix(a: u8, b: u64, c: u16, d: i32, e: bool) -> u64 {
    let sum = (a as u64) ^ (b << 3) ^ (c as u64) ^ (d as i64 as u64);
    if e { sum } else { !sum }
}

/// Arguments and results of different sizes, and a call as an argument.
#[unsafe(no_mangle)]
pub fn mixed_sizes(a: u32, b: u32) -> u32 {
    let first = mix(a as u8, b as u64, a as u16, b as i32, a > b);
    let second = mix(
        b as u8,
        mix(1, first, 2, -3, true),
        b as u16,
        a as i32,
        a < b,
    );
    (first ^ second ^ (second >> 32)) as u32
}

/// Far more levels than the 8 of the hardware return stack.
#[unsafe(no_mangle)]
pub fn depth(n: u32, acc: u32) -> u32 {
    if n == 0 {
        acc
    } else {
        depth(n - 1, acc ^ n) ^ 1
    }
}

#[unsafe(no_mangle)]
pub fn fibonacci(n: u32, _unused: u32) -> u32 {
    if n < 2 {
        n
    } else {
        fibonacci(n - 1, 0) + fibonacci(n - 2, 0)
    }
}

#[inline(never)]
fn is_even(n: u32) -> bool {
    if n == 0 { true } else { is_odd(n - 1) }
}

#[inline(never)]
fn is_odd(n: u32) -> bool {
    if n == 0 { false } else { is_even(n - 1) }
}

#[unsafe(no_mangle)]
pub fn mutual(a: u32, b: u32) -> u32 {
    is_even(a) as u32 | (is_odd(b) as u32) << 1
}

trait Shape {
    fn grow(self, by: u32) -> u32;
}

impl Shape for u8 {
    fn grow(self, by: u32) -> u32 {
        self as u32 ^ by
    }
}

impl Shape for u32 {
    fn grow(self, by: u32) -> u32 {
        self | by
    }
}

#[inline(never)]
fn generic<T: Shape>(value: T, _nothing: (), by: u32) -> u32 {
    value.grow(by)
}

#[unsafe(no_mangle)]
pub fn generics(a: u32, b: u32) -> u32 {
    generic(a as u8, (), b) ^ generic(a, (), b)
}

#[inline(never)]
fn plus(a: u32, b: u32) -> u32 {
    a.wrapping_add(b)
}

#[inline(never)]
fn minus(a: u32, b: u32) -> u32 {
    a.wrapping_sub(b)
}

#[inline(never)]
fn apply(f: fn(u32, u32) -> u32, a: u32, b: u32) -> u32 {
    f(a, b)
}

#[unsafe(no_mangle)]
pub fn pointers(a: u32, b: u32) -> u32 {
    let f: fn(u32, u32) -> u32 = if a > b { plus } else { minus };
    apply(f, a, b) ^ apply(plus, b, 1)
}

/// Uses functions from `core`.
#[unsafe(no_mangle)]
pub fn from_core(a: u32, b: u32) -> u32 {
    a.wrapping_sub(b.wrapping_neg()) ^ a.abs_diff(b) ^ (b as i32).wrapping_abs() as u32
}

/// A frame large enough for `D1` to be moved by arithmetic, around a call.
#[unsafe(no_mangle)]
pub fn large_caller(a: u32, b: u32) -> u32 {
    let (c, d, e, f) = (a ^ b, a & b, a | b, a ^ 1);
    let (g, h, i, j) = (c ^ d, d & e, e | f, f ^ c);
    let (k, l, m, n) = (g ^ h, h & i, i | j, j ^ g);
    let (o, p, q, r) = (plus(k, l), plus(m, n), minus(k, m), minus(l, n));
    (a ^ b ^ c ^ d ^ e ^ f) ^ (g ^ h ^ i ^ j) ^ (k ^ l ^ m ^ n) ^ (o ^ p ^ q ^ r)
}
