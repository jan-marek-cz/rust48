//! The calculator's real numbers.

use core::cmp::Ordering;
use core::fmt::{self, Write};
use core::ops::{Add, AddAssign, Div, DivAssign, Mul, MulAssign, Neg, Sub, SubAssign};

unsafe extern "C" {
    safe fn __hp48_real_add(a: u64, b: u64) -> u64;
    safe fn __hp48_real_multiply(a: u64, b: u64) -> u64;
    /// `b` must not be 0.
    safe fn __hp48_real_divide(a: u64, b: u64) -> u64;
    /// `a` must not be negative.
    safe fn __hp48_real_sqrt(a: u64) -> u64;
}

const DIGITS: u32 = 12;
/// 1 with twelve zeros. Mantissas are below this.
const LIMIT: u64 = 1_000_000_000_000;

/// A real number like the calculator has them: 12 decimal digits, and an exponent
/// from -499 to 499.
///
/// Results are rounded to 12 digits, half away from zero. Like for integers, `+`, `-`,
/// `*` and `/` panic if a result is too large and for a division by zero, and
/// `checked_add` and the like return `None`. What is too small becomes zero.
///
/// The digits are available, too: a number is `mantissa() * 10^exponent()`.
//
// The nibbles from the lowest are three digits of the exponent, which is modulo 1000,
// twelve digits with a decimal point after the highest one, and 9 if negative.
#[derive(Clone, Copy)]
pub struct Real(u64);

impl Real {
    pub const ZERO: Real = Real(0);

    /// The number `mantissa * 10^exponent`, rounded to 12 digits. Returns `None` if it
    /// is too large, and zero if it is too small.
    pub fn new(mantissa: i64, exponent: i32) -> Option<Real> {
        let mut digits = mantissa.unsigned_abs();
        if digits == 0 {
            return Some(Real::ZERO);
        }
        let mut exponent = i64::from(exponent);
        let mut last = 0;
        while digits >= LIMIT {
            // A later digit than the last does not matter for rounding half up.
            last = digits % 10;
            digits /= 10;
            exponent += 1;
        }
        digits += u64::from(last >= 5);
        if digits == LIMIT {
            digits /= 10;
            exponent += 1;
        }
        // Now as decimal digits, with the first one where it has to be.
        let mut decimal = 0;
        for place in 0..DIGITS {
            decimal |= (digits % 10) << (4 * place);
            digits /= 10;
        }
        exponent += i64::from(DIGITS) - 1;
        while decimal >> (4 * (DIGITS - 1)) == 0 {
            decimal <<= 4;
            exponent -= 1;
        }
        if exponent > 499 {
            return None;
        }
        if exponent < -499 {
            return Some(Real::ZERO);
        }
        let exponent = if exponent < 0 {
            exponent + 1000
        } else {
            exponent
        } as u64;
        let (high, middle, low) = (exponent / 100, exponent / 10 % 10, exponent % 10);
        let exponent = high << 8 | middle << 4 | low;
        let sign = if mantissa < 0 { 9 } else { 0 };
        Some(Real(sign << 60 | decimal << 12 | exponent))
    }

    /// From the 16 nibbles that the calculator uses, the first one in memory lowest.
    pub const fn from_bits(bits: u64) -> Real {
        Real(bits)
    }

    pub const fn to_bits(self) -> u64 {
        self.0
    }

    pub fn abs(self) -> Real {
        Real(self.0 & u64::MAX >> 4)
    }

    pub fn is_zero(self) -> bool {
        // Without the sign and the exponent.
        self.0 << 4 >> 16 == 0
    }

    pub fn checked_add(self, other: Real) -> Option<Real> {
        valid(__hp48_real_add(self.0, other.0))
    }

    pub fn checked_sub(self, other: Real) -> Option<Real> {
        self.checked_add(-other)
    }

    pub fn checked_mul(self, other: Real) -> Option<Real> {
        valid(__hp48_real_multiply(self.0, other.0))
    }

    /// Returns `None` for a division by zero, too.
    pub fn checked_div(self, other: Real) -> Option<Real> {
        if other.is_zero() {
            return None;
        }
        valid(__hp48_real_divide(self.0, other.0))
    }

    /// The square root. Panics for a negative number.
    #[track_caller]
    pub fn sqrt(self) -> Real {
        match self.checked_sqrt() {
            Some(result) => result,
            None => panic!("square root of a negative number"),
        }
    }

    /// The square root, or `None` for a negative number.
    pub fn checked_sqrt(self) -> Option<Real> {
        if self.is_negative() && !self.is_zero() {
            return None;
        }
        Some(Real(__hp48_real_sqrt(self.0)))
    }

    /// A number that is larger if the real number is.
    fn order(self) -> i64 {
        if self.is_zero() {
            return 0;
        }
        // The exponent as a number from 1 to 999, still in decimal digits.
        let exponent = self.0 & 0xFFF;
        let exponent = if exponent < 0x500 {
            exponent + 0x500
        } else {
            exponent - 0x500
        };
        let size = (exponent << 48 | self.0 << 4 >> 16) as i64;
        if self.is_negative() { -size } else { size }
    }

    pub fn is_negative(self) -> bool {
        self.0 >> 60 != 0
    }

    /// Digit 0 is the one before the decimal point.
    fn digit(self, index: u32) -> u8 {
        (self.0 >> (4 * (14 - index))) as u8 & 0xF
    }

    /// How many digits there are without zeros at the end. At least 1.
    fn count(self) -> u32 {
        let mut count = DIGITS;
        while count > 1 && self.digit(count - 1) == 0 {
            count -= 1;
        }
        count
    }

    /// The exponent for a decimal point after the first digit.
    fn scientific(self) -> i32 {
        let nibble = |place: u32| (self.0 >> (4 * place)) as i32 & 0xF;
        let exponent = 100 * nibble(2) + 10 * nibble(1) + nibble(0);
        if exponent >= 500 {
            exponent - 1000
        } else {
            exponent
        }
    }

    /// All digits as an integer, without zeros at the end.
    pub fn mantissa(self) -> i64 {
        let digits = (0..self.count()).fold(0_i64, |sum, i| sum * 10 + i64::from(self.digit(i)));
        if self.is_negative() { -digits } else { digits }
    }

    /// The power of 10 that goes with `mantissa`.
    pub fn exponent(self) -> i32 {
        self.scientific() + 1 - self.count() as i32
    }

    /// The same number as an integer, if it is one and fits.
    pub fn to_int(self) -> Option<i64> {
        let mut value = self.mantissa();
        if value == 0 {
            return Some(0);
        }
        for _ in 0..u32::try_from(self.exponent()).ok()? {
            if value.unsigned_abs() > i64::MAX as u64 / 10 {
                return None;
            }
            value *= 10;
        }
        Some(value)
    }
}

/// The result of a routine, which has all bits set if it is too large.
fn valid(bits: u64) -> Option<Real> {
    (bits != u64::MAX).then_some(Real(bits))
}

impl PartialEq for Real {
    fn eq(&self, other: &Real) -> bool {
        self.order() == other.order()
    }
}

impl Eq for Real {}

impl PartialOrd for Real {
    fn partial_cmp(&self, other: &Real) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Real {
    fn cmp(&self, other: &Real) -> Ordering {
        self.order().cmp(&other.order())
    }
}

impl Neg for Real {
    type Output = Real;

    fn neg(self) -> Real {
        if self.is_zero() {
            Real::ZERO
        } else if self.is_negative() {
            self.abs()
        } else {
            Real(self.0 | 9 << 60)
        }
    }
}

macro_rules! operators {
    ($($operator:ident $name:ident $assign:ident $assign_name:ident $checked:ident)*) => {$(
        impl $operator for Real {
            type Output = Real;

            #[track_caller]
            fn $name(self, other: Real) -> Real {
                match self.$checked(other) {
                    Some(result) => result,
                    None => too_large(),
                }
            }
        }

        impl $assign for Real {
            #[track_caller]
            fn $assign_name(&mut self, other: Real) {
                *self = $operator::$name(*self, other);
            }
        }
    )*};
}

operators! {
    Add add AddAssign add_assign checked_add
    Sub sub SubAssign sub_assign checked_sub
    Mul mul MulAssign mul_assign checked_mul
}

impl Div for Real {
    type Output = Real;

    #[track_caller]
    fn div(self, other: Real) -> Real {
        match self.checked_div(other) {
            Some(result) => result,
            None if other.is_zero() => panic!("attempt to divide by zero"),
            None => too_large(),
        }
    }
}

impl DivAssign for Real {
    #[track_caller]
    fn div_assign(&mut self, other: Real) {
        *self = *self / other;
    }
}

#[cold]
#[track_caller]
fn too_large() -> ! {
    panic!("the real number is too large")
}

impl From<i32> for Real {
    fn from(value: i32) -> Real {
        // It has at most 10 digits.
        Real::new(value.into(), 0).unwrap_or(Real::ZERO)
    }
}

impl From<u32> for Real {
    fn from(value: u32) -> Real {
        Real::new(value.into(), 0).unwrap_or(Real::ZERO)
    }
}

/// All digits, like the calculator does it with `STD`.
impl fmt::Display for Real {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_negative() {
            f.write_char('-')?;
        }
        let count = self.count() as i32;
        let exponent = self.scientific();
        let digit = |i: i32| char::from(b'0' + self.digit(i as u32));
        // The places of the digits before the decimal point, and of those after it.
        let plain = exponent < DIGITS as i32 && exponent - count >= -(DIGITS as i32) - 1;
        let point = if plain { exponent + 1 } else { 1 };
        if point <= 0 {
            f.write_char('0')?;
        }
        for i in 0..point {
            f.write_char(if i < count { digit(i) } else { '0' })?;
        }
        if count > point {
            f.write_char('.')?;
            for i in point..count {
                f.write_char(if i < 0 { '0' } else { digit(i) })?;
            }
        }
        if plain {
            Ok(())
        } else {
            write!(f, "E{exponent}")
        }
    }
}

impl fmt::Debug for Real {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}
