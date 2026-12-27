//! Code that the optimiser changes a lot. Compiled for Saturn and for the host,
//! like the other fixtures.

/// What a comparison says about a number allows some subtractions without a
/// check, but not all.
#[unsafe(no_mangle)]
pub fn known_ranges(a: u32, b: u32) -> u32 {
    let (a, b) = (a % 6, b % 6);
    let mut sum = 0;
    if a >= 2 {
        sum += (a - 2) * 10 + (a - 1);
    }
    if a > b {
        sum += a - 1 + (b + 1);
    }
    if b != 0 {
        sum += (b - 1) * 100;
    }
    if b > 2 {
        // This is too much if b is 3.
        sum ^= b - 4;
    }
    sum
}

/// Knowing that one number is less than another says nothing about a third one.
#[unsafe(no_mangle)]
pub fn unrelated_ranges(a: u32, b: u32) -> u32 {
    let other = a | b;
    if a < b {
        other + 1
    } else if b < a {
        // Fine, but the other sum is not always.
        (b + 1) ^ (other + 1)
    } else {
        a
    }
}

/// The variable of a condition changes before the condition is used again.
#[unsafe(no_mangle)]
pub fn changing_ranges(a: u32, b: u32) -> u32 {
    let mut left = a % 50;
    let mut steps = 0;
    while left > 0 {
        left -= 1;
        steps += 1;
        if left > b % 7 {
            left /= 2;
            if left > b % 7 {
                steps += 100;
            }
        }
    }
    steps
}

/// More variables than registers, in nested loops, some of which survive calls.
#[unsafe(no_mangle)]
pub fn nested(a: u32, b: u32) -> u32 {
    #[inline(never)]
    fn call(x: u32, y: u16) -> u32 {
        x.rotate_left(3) ^ y as u32
    }
    let (mut x, mut y, mut z) = (a, b as u16, 0u8);
    for i in 0..a % 9 {
        let mut inner = i;
        for j in (0..5u8).rev() {
            y = y.wrapping_mul(31).wrapping_add(j as u16);
            z ^= j;
            inner = inner.wrapping_add(y as u32);
        }
        x = call(x.wrapping_add(inner), y);
        while inner > 1000 {
            inner >>= 3;
            z = z.wrapping_add(inner as u8);
        }
        x ^= inner;
    }
    x.wrapping_add(y as u32).wrapping_add(z as u32)
}

/// Every checked operation, right at the limits.
#[unsafe(no_mangle)]
pub fn limits(a: u32, b: u32) -> u32 {
    const NEAR: [i32; 6] = [i32::MIN, i32::MIN + 1, -1, 0, 1, i32::MAX];
    let (x, y) = (NEAR[(a % 6) as usize], NEAR[(b % 6) as usize]);
    let value = match a / 6 % 9 {
        0 => x + y,
        1 => x - y,
        2 => x * y,
        3 => (x as i16 + y as i16) as i32,
        4 => (x as i16 - y as i16) as i32,
        5 => (x as i8 * y as i8) as i32,
        6 => (x as u32 + y as u32) as i32,
        7 => (x as u16 * y as u16) as i32,
        _ => (x as u8 - y as u8) as i32,
    };
    value as u32
}

/// Closures that change what they capture, and options that carry values.
#[unsafe(no_mangle)]
pub fn captured(a: u32, b: u32) -> u32 {
    let mut total = 0u32;
    let mut add = |x: u32| {
        total = total.wrapping_add(x);
        (total & 1 == 0).then_some(total)
    };
    let first = add(a);
    let second = add(b).or(first);
    let third = second.and_then(|x| x.checked_sub(b)).map(|x| x.min(77));
    total ^ third.unwrap_or(1 << 20)
}

/// Copies of a few bytes, which may overlap.
#[unsafe(no_mangle)]
pub fn small_copies(a: u32, b: u32) -> u32 {
    let mut bytes = [0u8; 12];
    bytes[..4].copy_from_slice(&a.to_le_bytes());
    bytes[4..8].copy_from_slice(&b.to_le_bytes());
    let shift = (a % 5) as usize;
    let start = bytes.as_mut_ptr();
    // SAFETY: at most 4 + 7 bytes from the start.
    unsafe {
        core::ptr::copy(start.add(shift), start.add(shift + 1), 7);
        core::ptr::copy(start.add(3), start.add(shift), 3);
    }
    bytes.swap(shift, (b % 12) as usize);
    let hash = |hash: u32, byte: &u8| hash.wrapping_mul(33) ^ *byte as u32;
    bytes.iter().fold(5381, hash)
}
