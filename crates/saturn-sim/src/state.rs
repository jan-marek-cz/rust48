//! Architectural state: nibble memory, register fields and the return stack.

/// Addresses are 20 bits wide and select one nibble.
pub const ADDR_MASK: u32 = 0xF_FFFF;

/// The part of a 16-nibble register that an instruction operates on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    /// The nibble selected by the P register.
    P,
    /// Nibbles 0 up to and including P.
    Wp,
    /// Exponent sign, nibble 2.
    Xs,
    /// Exponent, nibbles 0-2.
    X,
    /// Sign, nibble 15.
    S,
    /// Mantissa, nibbles 3-14.
    M,
    /// Byte, nibbles 0-1.
    B,
    /// The whole word.
    W,
    /// Address, nibbles 0-4.
    A,
}

impl Field {
    /// Lowest nibble and nibble count.
    pub fn span(self, p: u8) -> (u32, u32) {
        let p = u32::from(p & 0xF);
        match self {
            Field::P => (p, 1),
            Field::Wp => (0, p + 1),
            Field::Xs => (2, 1),
            Field::X => (0, 3),
            Field::S => (15, 1),
            Field::M => (3, 12),
            Field::B => (0, 2),
            Field::W => (0, 16),
            Field::A => (0, 5),
        }
    }
}

fn low_mask(nibbles: u32) -> u64 {
    u64::MAX >> (64 - 4 * nibbles)
}

/// Reads a field, shifted down to bit 0.
pub fn get_field(reg: u64, field: Field, p: u8) -> u64 {
    let (start, len) = field.span(p);
    (reg >> (4 * start)) & low_mask(len)
}

/// Replaces a field with the low bits of `value`; other nibbles are kept.
pub fn set_field(reg: &mut u64, field: Field, p: u8, value: u64) {
    let (start, len) = field.span(p);
    let mask = low_mask(len) << (4 * start);
    *reg = (*reg & !mask) | ((value << (4 * start)) & mask);
}

/// The full 2^20-nibble address space, as flat RAM.
pub struct Memory(Box<[u8]>);

impl Default for Memory {
    fn default() -> Self {
        Memory(vec![0; ADDR_MASK as usize + 1].into_boxed_slice())
    }
}

impl Memory {
    pub fn nibble(&self, addr: u32) -> u8 {
        self.0[(addr & ADDR_MASK) as usize]
    }

    pub fn set_nibble(&mut self, addr: u32, value: u8) {
        self.0[(addr & ADDR_MASK) as usize] = value & 0xF;
    }

    /// Reads up to 16 nibbles, least significant first.
    pub fn read(&self, addr: u32, nibbles: u32) -> u64 {
        assert!(nibbles <= 16);
        (0..nibbles).fold(0, |v, i| {
            v | u64::from(self.nibble(addr.wrapping_add(i))) << (4 * i)
        })
    }

    pub fn write(&mut self, addr: u32, nibbles: u32, value: u64) {
        assert!(nibbles <= 16);
        for i in 0..nibbles {
            self.set_nibble(addr.wrapping_add(i), (value >> (4 * i)) as u8);
        }
    }
}

/// The 8-level hardware return stack.
///
/// Real hardware silently drops the oldest entry on overflow and yields 0 on
/// underflow. Compiled code must never rely on either, so both also set a
/// sticky flag that tests can check.
#[derive(Clone, Debug, Default)]
pub struct ReturnStack {
    levels: [u32; 8],
    depth: usize,
    pub overflowed: bool,
    pub underflowed: bool,
}

impl ReturnStack {
    pub fn push(&mut self, addr: u32) {
        self.overflowed |= self.depth == 8;
        self.levels.copy_within(0..7, 1);
        self.levels[0] = addr & ADDR_MASK;
        self.depth = (self.depth + 1).min(8);
    }

    pub fn pop(&mut self) -> u32 {
        self.underflowed |= self.depth == 0;
        let top = self.levels[0];
        self.levels.copy_within(1..8, 0);
        self.levels[7] = 0;
        self.depth = self.depth.saturating_sub(1);
        top
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_select_the_right_nibbles() {
        let r = 0xFEDC_BA98_7654_3210;
        assert_eq!(get_field(r, Field::A, 0), 0x43210);
        assert_eq!(get_field(r, Field::M, 0), 0xEDCB_A987_6543);
        assert_eq!(get_field(r, Field::Wp, 7), 0x7654_3210);
        assert_eq!(get_field(r, Field::P, 9), 9);
        assert_eq!(get_field(r, Field::W, 0), r);
    }

    #[test]
    fn writing_a_field_keeps_the_rest() {
        let mut r = u64::MAX;
        set_field(&mut r, Field::X, 0, 0x1_2345);
        assert_eq!(r, 0xFFFF_FFFF_FFFF_F345);
    }

    #[test]
    fn memory_is_little_endian_and_wraps() {
        let mut m = Memory::default();
        m.write(ADDR_MASK, 2, 0xAB);
        assert_eq!((m.nibble(ADDR_MASK), m.nibble(0)), (0xB, 0xA));
        assert_eq!(m.read(ADDR_MASK, 2), 0xAB);
    }

    #[test]
    fn return_stack_flags_overflow_and_underflow() {
        let mut s = ReturnStack::default();
        (1..=8).for_each(|a| s.push(a));
        assert!(!s.overflowed);
        s.push(9);
        assert!(s.overflowed);
        assert_eq!(
            (0..8).map(|_| s.pop()).collect::<Vec<_>>(),
            [9, 8, 7, 6, 5, 4, 3, 2]
        );
        assert!(!s.underflowed);
        assert_eq!(s.pop(), 0);
        assert!(s.underflowed);
    }
}
