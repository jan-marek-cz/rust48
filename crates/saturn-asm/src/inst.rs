//! The instruction set: one description used to encode, decode, print, parse
//! and time instructions.
//!
//! Sources (see docs/SOURCES.md): opcodes, field codes and cycles are from the
//! HP "SASM" manual, mnemonic dictionary and opcode appendix, cross-checked with
//! "HP 48SX MLDL" section 4.4. Instructions that are documented but not needed
//! yet (`r=r+CON`, `ss=r.F`, register bit tests, bus commands) are left out and
//! decode as `None`.

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Reg {
    A,
    B,
    C,
    D,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Ptr {
    D0,
    D1,
}

/// The part of a 16-nibble register that an instruction operates on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Field {
    /// The nibble selected by the P register.
    P,
    /// Nibbles 0 up to and including P.
    WP,
    /// Exponent sign, nibble 2.
    XS,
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
    /// In opcode order: the index is the code "a" of the Field Select Table,
    /// except that field A is encoded as F.
    pub const ALL: [Field; 9] = {
        use Field::*;
        [P, WP, XS, X, S, M, B, W, A]
    };

    /// Lowest nibble and nibble count.
    pub fn span(self, p: u8) -> (u32, u32) {
        let p = u32::from(p & 0xF);
        match self {
            Field::P => (p, 1),
            Field::WP => (0, p + 1),
            Field::XS => (2, 1),
            Field::X => (0, 3),
            Field::S => (15, 1),
            Field::M => (3, 12),
            Field::B => (0, 2),
            Field::W => (0, 16),
            Field::A => (0, 5),
        }
    }

    fn code(self) -> u8 {
        match self {
            Field::A => 0xF,
            f => f as u8,
        }
    }

    fn from_code(code: u8) -> Option<Field> {
        match code {
            0..=7 => Some(Field::ALL[code as usize]),
            0xF => Some(Field::A),
            _ => None,
        }
    }
}

/// How much a memory transfer moves: a field, or `n` nibbles from nibble 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Size {
    Field(Field),
    Nibs(u8),
}

/// Register arithmetic. The first register is the destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Alu {
    Add(Reg, Reg),
    Sub(Reg, Reg),
    /// `d = s - d`
    RevSub(Reg, Reg),
    Inc(Reg),
    Dec(Reg),
    Neg(Reg),
    Not(Reg),
    Zero(Reg),
    Copy(Reg, Reg),
    Swap(Reg, Reg),
    /// Shift left one nibble.
    Shl(Reg),
    /// Shift right one nibble.
    Shr(Reg),
    And(Reg, Reg),
    Or(Reg, Reg),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cond {
    Eq(Reg, Reg),
    Ne(Reg, Reg),
    Gt(Reg, Reg),
    Lt(Reg, Reg),
    Ge(Reg, Reg),
    Le(Reg, Reg),
    IsZero(Reg),
    NonZero(Reg),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Inst {
    Alu(Alu, Field),
    /// Tests are always followed by a 2-nibble GOYES/RTNYES offset, which is
    /// not part of this instruction: see [`Inst::is_test`].
    Test(Cond, Field),
    /// `?P=`
    TestP(u8),
    /// `?P#`
    TestNotP(u8),
    /// `?HS=0`: whether all hardware status bits of the mask are clear.
    TestHstClear(u8),
    /// `?ST=0`
    TestStClear(u8),
    /// `?ST=1`
    TestStSet(u8),
    /// Rotate left one nibble.
    Rol(Reg),
    /// Rotate right one nibble.
    Ror(Reg),
    /// Shift the whole register right one bit.
    ShrBit(Reg),
    /// Memory to A or C.
    Load(Reg, Ptr, Size),
    /// A or C to memory.
    Store(Ptr, Reg, Size),
    SetPtr(Ptr, Reg),
    /// Low 4 nibbles only.
    SetPtrShort(Ptr, Reg),
    SwapPtr(Reg, Ptr),
    /// Low 4 nibbles only.
    SwapPtrShort(Reg, Ptr),
    /// Add 1 to 16.
    AddPtr(Ptr, u8),
    /// Subtract 1 to 16.
    SubPtr(Ptr, u8),
    /// Sets the low 2, 4 or 5 nibbles.
    LoadPtr(Ptr, u8, u32),
    /// Loads 1 to 16 nibbles starting at nibble P.
    LoadConst(Reg, u8, u64),
    ToScratch(u8, Reg),
    FromScratch(Reg, u8),
    SwapScratch(Reg, u8),
    SetP(u8),
    IncP,
    DecP,
    /// `C=P n`
    PToC(u8),
    /// `P=C n`
    CToP(u8),
    /// `CPEX n`
    SwapCP(u8),
    /// `C+P+1`, field A.
    AddPPlus1,
    /// `RSTK=C`
    Push,
    /// `C=RSTK`
    Pop,
    Rtn,
    RtnSetCarry,
    RtnClearCarry,
    RtnSetXm,
    Rti,
    // Relative branches hold the encoded offset; `Inst::branch_base` says what
    // it is relative to. An offset of 0 in GOC/GONC means "return".
    Goc(i32),
    Gonc(i32),
    Goto(i32),
    Golong(i32),
    Govlng(u32),
    Gosub(i32),
    Gosubl(i32),
    Gosbvl(u32),
    /// `PC=(A)`, `PC=(C)`
    JumpIndirect(Reg),
    /// `PC=A`, `PC=C`
    Jump(Reg),
    /// `A=PC`, `C=PC`
    ReadPc(Reg),
    /// `APCEX`, `CPCEX`
    SwapPc(Reg),
    SetSt(u8),
    ClearSt(u8),
    CFromSt,
    StFromC,
    SwapCSt,
    ClearAllSt,
    /// Clears the hardware status bits in the mask (1 XM, 2 SB, 4 SR, 8 MP).
    ClearHst(u8),
    SetHex,
    SetDec,
    IntOn,
    IntOff,
    Rsi,
    OutCs,
    OutC,
    InA,
    InC,
    Unconfig,
    Config,
    ReadId,
    Shutdown,
    Reset,
    Sreq,
}

use Reg::{A, B, C, D};

/// The opcode tables of the arithmetic group; the index is the last nibble.
/// Prefixes for (field A, other fields): (C, Aa), (D, Ab), (E, Ba), (F, Bb),
/// (0EF, 0Ea).
#[rustfmt::skip]
const ALU: [[Alu; 16]; 5] = {
    use Alu::*;
    [
        [Add(A, B), Add(B, C), Add(C, A), Add(D, C), Add(A, A), Add(B, B), Add(C, C), Add(D, D),
         Add(B, A), Add(C, B), Add(A, C), Add(C, D), Dec(A), Dec(B), Dec(C), Dec(D)],
        [Zero(A), Zero(B), Zero(C), Zero(D), Copy(A, B), Copy(B, C), Copy(C, A), Copy(D, C),
         Copy(B, A), Copy(C, B), Copy(A, C), Copy(C, D), Swap(A, B), Swap(B, C), Swap(A, C), Swap(C, D)],
        [Sub(A, B), Sub(B, C), Sub(C, A), Sub(D, C), Inc(A), Inc(B), Inc(C), Inc(D),
         Sub(B, A), Sub(C, B), Sub(A, C), Sub(C, D), RevSub(A, B), RevSub(B, C), RevSub(C, A), RevSub(D, C)],
        [Shl(A), Shl(B), Shl(C), Shl(D), Shr(A), Shr(B), Shr(C), Shr(D),
         Neg(A), Neg(B), Neg(C), Neg(D), Not(A), Not(B), Not(C), Not(D)],
        [And(A, B), And(B, C), And(C, A), And(D, C), And(B, A), And(C, B), And(A, C), And(C, D),
         Or(A, B), Or(B, C), Or(C, A), Or(D, C), Or(B, A), Or(C, B), Or(A, C), Or(C, D)],
    ]
};

/// Register tests. Prefixes for (field A, other fields): (8A, 9a), (8B, 9b).
#[rustfmt::skip]
const TESTS: [[Cond; 16]; 2] = {
    use Cond::*;
    [
        [Eq(A, B), Eq(B, C), Eq(C, A), Eq(D, C), Ne(A, B), Ne(B, C), Ne(C, A), Ne(D, C),
         IsZero(A), IsZero(B), IsZero(C), IsZero(D), NonZero(A), NonZero(B), NonZero(C), NonZero(D)],
        [Gt(A, B), Gt(B, C), Gt(C, A), Gt(D, C), Lt(A, B), Lt(B, C), Lt(C, A), Lt(D, C),
         Ge(A, B), Ge(B, C), Ge(C, A), Ge(D, C), Le(A, B), Le(B, C), Le(C, A), Le(D, C)],
    ]
};

/// Instructions without operands: mnemonic, opcode, cycles.
///
/// The manual gives no cycle count for `PC=r`, `r=PC` and `rPCEX`; the 23 used
/// here is that of the slower `PC=(r)`, as an upper bound.
#[rustfmt::skip]
const FIXED: &[(Inst, &str, &str, u32)] = {
    use Inst::*;
    use Ptr::{D0, D1};
    &[
        (RtnSetXm, "RTNSXM", "00", 9), (Rtn, "RTN", "01", 9),
        (RtnSetCarry, "RTNSC", "02", 9), (RtnClearCarry, "RTNCC", "03", 9),
        (SetHex, "SETHEX", "04", 3), (SetDec, "SETDEC", "05", 3),
        (Push, "RSTK=C", "06", 8), (Pop, "C=RSTK", "07", 8),
        (ClearAllSt, "CLRST", "08", 6), (CFromSt, "C=ST", "09", 6),
        (StFromC, "ST=C", "0A", 6), (SwapCSt, "CSTEX", "0B", 6),
        (IncP, "P=P+1", "0C", 3), (DecP, "P=P-1", "0D", 3), (Rti, "RTI", "0F", 9),
        (ToScratch(0, A), "R0=A", "100", 19), (ToScratch(1, A), "R1=A", "101", 19),
        (ToScratch(2, A), "R2=A", "102", 19), (ToScratch(3, A), "R3=A", "103", 19),
        (ToScratch(4, A), "R4=A", "104", 19),
        (ToScratch(0, C), "R0=C", "108", 19), (ToScratch(1, C), "R1=C", "109", 19),
        (ToScratch(2, C), "R2=C", "10A", 19), (ToScratch(3, C), "R3=C", "10B", 19),
        (ToScratch(4, C), "R4=C", "10C", 19),
        (FromScratch(A, 0), "A=R0", "110", 19), (FromScratch(A, 1), "A=R1", "111", 19),
        (FromScratch(A, 2), "A=R2", "112", 19), (FromScratch(A, 3), "A=R3", "113", 19),
        (FromScratch(A, 4), "A=R4", "114", 19),
        (FromScratch(C, 0), "C=R0", "118", 19), (FromScratch(C, 1), "C=R1", "119", 19),
        (FromScratch(C, 2), "C=R2", "11A", 19), (FromScratch(C, 3), "C=R3", "11B", 19),
        (FromScratch(C, 4), "C=R4", "11C", 19),
        (SwapScratch(A, 0), "AR0EX", "120", 19), (SwapScratch(A, 1), "AR1EX", "121", 19),
        (SwapScratch(A, 2), "AR2EX", "122", 19), (SwapScratch(A, 3), "AR3EX", "123", 19),
        (SwapScratch(A, 4), "AR4EX", "124", 19),
        (SwapScratch(C, 0), "CR0EX", "128", 19), (SwapScratch(C, 1), "CR1EX", "129", 19),
        (SwapScratch(C, 2), "CR2EX", "12A", 19), (SwapScratch(C, 3), "CR3EX", "12B", 19),
        (SwapScratch(C, 4), "CR4EX", "12C", 19),
        (SetPtr(D0, A), "D0=A", "130", 8), (SetPtr(D1, A), "D1=A", "131", 8),
        (SwapPtr(A, D0), "AD0EX", "132", 8), (SwapPtr(A, D1), "AD1EX", "133", 8),
        (SetPtr(D0, C), "D0=C", "134", 8), (SetPtr(D1, C), "D1=C", "135", 8),
        (SwapPtr(C, D0), "CD0EX", "136", 8), (SwapPtr(C, D1), "CD1EX", "137", 8),
        (SetPtrShort(D0, A), "D0=AS", "138", 7), (SetPtrShort(D1, A), "D1=AS", "139", 7),
        (SwapPtrShort(A, D0), "AD0XS", "13A", 7), (SwapPtrShort(A, D1), "AD1XS", "13B", 7),
        (SetPtrShort(D0, C), "D0=CS", "13C", 7), (SetPtrShort(D1, C), "D1=CS", "13D", 7),
        (SwapPtrShort(C, D0), "CD0XS", "13E", 7), (SwapPtrShort(C, D1), "CD1XS", "13F", 7),
        (OutCs, "OUT=CS", "800", 4), (OutC, "OUT=C", "801", 6),
        (InA, "A=IN", "802", 7), (InC, "C=IN", "803", 7),
        (Unconfig, "UNCNFG", "804", 12), (Config, "CONFIG", "805", 11),
        (ReadId, "C=ID", "806", 11), (Shutdown, "SHUTDN", "807", 5),
        (IntOn, "INTON", "8080", 5), (Rsi, "RSI", "80810", 6),
        (JumpIndirect(A), "PC=(A)", "808C", 23), (JumpIndirect(C), "PC=(C)", "808E", 23),
        (IntOff, "INTOFF", "808F", 5),
        (AddPPlus1, "C+P+1", "809", 8), (Reset, "RESET", "80A", 6), (Sreq, "SREQ?", "80E", 7),
        (Rol(A), "ASLC", "810", 21), (Rol(B), "BSLC", "811", 21),
        (Rol(C), "CSLC", "812", 21), (Rol(D), "DSLC", "813", 21),
        (Ror(A), "ASRC", "814", 21), (Ror(B), "BSRC", "815", 21),
        (Ror(C), "CSRC", "816", 21), (Ror(D), "DSRC", "817", 21),
        (Jump(A), "PC=A", "81B2", 23), (Jump(C), "PC=C", "81B3", 23),
        (ReadPc(A), "A=PC", "81B4", 23), (ReadPc(C), "C=PC", "81B5", 23),
        (SwapPc(A), "APCEX", "81B6", 23), (SwapPc(C), "CPCEX", "81B7", 23),
        (ShrBit(A), "ASRB", "81C", 20), (ShrBit(B), "BSRB", "81D", 20),
        (ShrBit(C), "CSRB", "81E", 20), (ShrBit(D), "DSRB", "81F", 20),
        (ClearHst(1), "XM=0", "821", 3), (ClearHst(2), "SB=0", "822", 3),
        (ClearHst(4), "SR=0", "824", 3), (ClearHst(8), "MP=0", "828", 3),
        (ClearHst(15), "CLRHST", "82F", 3),
    ]
};

fn hex(s: &str) -> impl Iterator<Item = u8> + '_ {
    s.bytes()
        .map(|b| (b as char).to_digit(16).expect("opcode table") as u8)
}

/// Appends the low `n` nibbles of `value`, least significant first.
fn push_value(out: &mut Vec<u8>, value: u64, n: u32) {
    out.extend((0..n).map(|i| (value >> (4 * i)) as u8 & 0xF));
}

fn read_value(nibs: &[u8], start: usize, n: usize) -> Option<u64> {
    let nibs = nibs.get(start..start + n)?;
    Some(nibs.iter().rev().fold(0, |v, &x| v << 4 | u64::from(x)))
}

fn sign_extend(value: u64, nibs: u32) -> i32 {
    let shift = 32 - 4 * nibs;
    ((value as u32) << shift) as i32 >> shift
}

/// Second nibble of memory transfers: +0 D0, +1 D1, +2 load, +4 C.
fn transfer_code(load: bool, reg: Reg, ptr: Ptr) -> u8 {
    assert!(matches!(reg, A | C), "only A and C can access memory");
    ptr as u8 + 2 * u8::from(load) + 4 * u8::from(reg == C)
}

impl Inst {
    /// The test that holds exactly when this one does not.
    pub fn opposite(self) -> Option<Inst> {
        use Cond::*;
        Some(match self {
            Inst::Test(cond, field) => {
                let cond = match cond {
                    Eq(a, b) => Ne(a, b),
                    Ne(a, b) => Eq(a, b),
                    Gt(a, b) => Le(a, b),
                    Le(a, b) => Gt(a, b),
                    Lt(a, b) => Ge(a, b),
                    Ge(a, b) => Lt(a, b),
                    IsZero(r) => NonZero(r),
                    NonZero(r) => IsZero(r),
                };
                Inst::Test(cond, field)
            }
            Inst::TestP(n) => Inst::TestNotP(n),
            Inst::TestNotP(n) => Inst::TestP(n),
            Inst::TestStClear(n) => Inst::TestStSet(n),
            Inst::TestStSet(n) => Inst::TestStClear(n),
            _ => return None,
        })
    }

    /// Whether a 2-nibble GOYES/RTNYES offset follows.
    pub fn is_test(&self) -> bool {
        use Inst::*;
        matches!(
            self,
            Test(..) | TestHstClear(_) | TestP(_) | TestNotP(_) | TestStClear(_) | TestStSet(_)
        )
    }

    /// For relative branches: where the offset counts from, relative to the
    /// start of the instruction, and the offset size in nibbles.
    pub fn branch_base(&self) -> Option<(u32, u32)> {
        Some(match self {
            Inst::Goc(_) | Inst::Gonc(_) => (1, 2),
            Inst::Goto(_) => (1, 3),
            Inst::Golong(_) => (2, 4),
            Inst::Gosub(_) => (4, 3),
            Inst::Gosubl(_) => (6, 4),
            _ => return None,
        })
    }

    pub fn encode(&self) -> Vec<u8> {
        use Inst::*;
        if let Some(entry) = FIXED.iter().find(|e| e.0 == *self) {
            return hex(entry.2).collect();
        }
        let mut out = Vec::new();
        match *self {
            Alu(op, field) => {
                let find = |(group, ops): (usize, &[self::Alu; 16])| {
                    ops.iter()
                        .position(|o| *o == op)
                        .map(|low| (group, low as u8))
                };
                let (group, low) = ALU
                    .iter()
                    .enumerate()
                    .find_map(find)
                    .unwrap_or_else(|| panic!("the CPU has no {self}"));
                match (group, field) {
                    (4, _) => out.extend([0x0, 0xE, field.code()]),
                    (_, Field::A) => out.push(0xC + group as u8),
                    _ => out.extend([0xA + group as u8 / 2, field.code() + 8 * (group as u8 % 2)]),
                }
                out.push(low);
            }
            Test(cond, field) => {
                let (group, low) = TESTS
                    .iter()
                    .enumerate()
                    .find_map(|(g, t)| {
                        t.iter()
                            .position(|c| *c == cond)
                            .map(|l| (g as u8, l as u8))
                    })
                    .unwrap_or_else(|| panic!("the CPU has no {self}"));
                match field {
                    Field::A => out.extend([0x8, 0xA + group]),
                    _ => out.extend([0x9, field.code() + 8 * group]),
                }
                out.push(low);
            }
            TestHstClear(n) => out.extend([0x8, 0x3, n]),
            TestStClear(n) => out.extend([0x8, 0x6, n]),
            TestStSet(n) => out.extend([0x8, 0x7, n]),
            TestNotP(n) => out.extend([0x8, 0x8, n]),
            TestP(n) => out.extend([0x8, 0x9, n]),
            Load(reg, ptr, size) | Store(ptr, reg, size) => {
                let code = transfer_code(matches!(self, Load(..)), reg, ptr);
                match size {
                    Size::Field(Field::A) => out.extend([1, 4, code]),
                    Size::Field(Field::B) => out.extend([1, 4, code + 8]),
                    Size::Field(f) => out.extend([1, 5, code, f.code()]),
                    Size::Nibs(n) => out.extend([1, 5, code + 8, n - 1]),
                }
            }
            AddPtr(Ptr::D0, n) => out.extend([1, 0x6, n - 1]),
            AddPtr(Ptr::D1, n) => out.extend([1, 0x7, n - 1]),
            SubPtr(Ptr::D0, n) => out.extend([1, 0x8, n - 1]),
            SubPtr(Ptr::D1, n) => out.extend([1, 0xC, n - 1]),
            LoadPtr(ptr, n, value) => {
                let first = if ptr == Ptr::D0 { 0x9 } else { 0xD };
                let width = [2, 4, 5]
                    .iter()
                    .position(|w| *w == n)
                    .expect("2, 4 or 5 nibbles");
                out.extend([1, first + width as u8]);
                push_value(&mut out, value.into(), n.into());
            }
            LoadConst(reg, n, value) => {
                match reg {
                    A => out.extend([8, 0, 8, 2]),
                    C => out.push(3),
                    _ => panic!("only A and C can load constants"),
                }
                out.push(n - 1);
                push_value(&mut out, value, n.into());
            }
            SetP(n) => out.extend([2, n]),
            PToC(n) => out.extend([8, 0, 0xC, n]),
            CToP(n) => out.extend([8, 0, 0xD, n]),
            SwapCP(n) => out.extend([8, 0, 0xF, n]),
            ClearSt(n) => out.extend([8, 4, n]),
            SetSt(n) => out.extend([8, 5, n]),
            ClearHst(mask) => out.extend([8, 2, mask]),
            Goc(_) => out.push(4),
            Gonc(_) => out.push(5),
            Goto(_) => out.push(6),
            Gosub(_) => out.push(7),
            Golong(_) => out.extend([8, 0xC]),
            Gosubl(_) => out.extend([8, 0xE]),
            Govlng(to) => {
                out.extend([8, 0xD]);
                push_value(&mut out, to.into(), 5);
            }
            Gosbvl(to) => {
                out.extend([8, 0xF]);
                push_value(&mut out, to.into(), 5);
            }
            _ => unreachable!("{self:?} is missing from FIXED"),
        }
        if let (Some((_, n)), Goc(o) | Gonc(o) | Goto(o) | Golong(o) | Gosub(o) | Gosubl(o)) =
            (self.branch_base(), *self)
        {
            push_value(&mut out, o as u64, n);
        }
        out
    }

    /// Decodes the instruction at the start of `nibs`, with its length.
    /// 21 nibbles, the longest instruction, are always enough.
    pub fn decode(nibs: &[u8]) -> Option<(Inst, usize)> {
        use Inst::*;
        let at = |i: usize| nibs.get(i).copied();
        let val = |start, n| read_value(nibs, start, n);
        let rel = |start, n: u32| val(start, n as usize).map(|v| sign_extend(v, n));

        if let Some(e) = FIXED
            .iter()
            .find(|e| nibs.len() >= e.2.len() && hex(e.2).zip(nibs).all(|(want, got)| want == *got))
        {
            return Some((e.0, e.2.len()));
        }
        let alu = |group: usize, field, low: usize| Some(Alu(ALU[group][at(low)? as usize], field));
        let test = |group: usize, field| Some(Test(TESTS[group][at(2)? as usize], field));
        Some(match (at(0)?, at(1)?) {
            (0, 0xE) => (alu(4, Field::from_code(at(2)?)?, 3)?, 4),
            (1, kind @ (4 | 5)) => {
                let code = at(2)?;
                let (size, len) = match (kind, code < 8) {
                    (4, true) => (Size::Field(Field::A), 3),
                    (4, false) => (Size::Field(Field::B), 3),
                    (_, true) => match Field::from_code(at(3)?)? {
                        // These have their own shorter opcodes.
                        Field::A | Field::B => return None,
                        f => (Size::Field(f), 4),
                    },
                    (_, false) => (Size::Nibs(at(3)? + 1), 4),
                };
                let ptr = if code & 1 == 0 { Ptr::D0 } else { Ptr::D1 };
                let reg = if code & 4 == 0 { A } else { C };
                let load = code & 2 != 0;
                (
                    if load {
                        Load(reg, ptr, size)
                    } else {
                        Store(ptr, reg, size)
                    },
                    len,
                )
            }
            (1, 0x6) => (AddPtr(Ptr::D0, at(2)? + 1), 3),
            (1, 0x7) => (AddPtr(Ptr::D1, at(2)? + 1), 3),
            (1, 0x8) => (SubPtr(Ptr::D0, at(2)? + 1), 3),
            (1, 0xC) => (SubPtr(Ptr::D1, at(2)? + 1), 3),
            (1, op @ (0x9..=0xB | 0xD..=0xF)) => {
                let (ptr, width) = if op < 0xC {
                    (Ptr::D0, op - 0x9)
                } else {
                    (Ptr::D1, op - 0xD)
                };
                let n = [2, 4, 5][width as usize];
                (LoadPtr(ptr, n, val(2, n.into())? as u32), 2 + n as usize)
            }
            (2, n) => (SetP(n), 2),
            (3, n) => {
                let n = n + 1;
                (LoadConst(C, n, val(2, n.into())?), 2 + n as usize)
            }
            (4, _) => (Goc(rel(1, 2)?), 3),
            (5, _) => (Gonc(rel(1, 2)?), 3),
            (6, _) => (Goto(rel(1, 3)?), 4),
            (7, _) => (Gosub(rel(1, 3)?), 4),
            (8, 0) => match (at(2)?, at(3)?) {
                (0xC, n) => (PToC(n), 4),
                (0xD, n) => (CToP(n), 4),
                (0xF, n) => (SwapCP(n), 4),
                (8, 2) => {
                    let n = at(4)? + 1;
                    (LoadConst(A, n, val(5, n.into())?), 5 + n as usize)
                }
                _ => return None,
            },
            (8, 2) => (ClearHst(at(2)?), 3),
            (8, 3) => (TestHstClear(at(2)?), 3),
            (8, 4) => (ClearSt(at(2)?), 3),
            (8, 5) => (SetSt(at(2)?), 3),
            (8, 6) => (TestStClear(at(2)?), 3),
            (8, 7) => (TestStSet(at(2)?), 3),
            (8, 8) => (TestNotP(at(2)?), 3),
            (8, 9) => (TestP(at(2)?), 3),
            (8, 0xA) => (test(0, Field::A)?, 3),
            (8, 0xB) => (test(1, Field::A)?, 3),
            (8, 0xC) => (Golong(rel(2, 4)?), 6),
            (8, 0xD) => (Govlng(val(2, 5)? as u32), 7),
            (8, 0xE) => (Gosubl(rel(2, 4)?), 6),
            (8, 0xF) => (Gosbvl(val(2, 5)? as u32), 7),
            (9, a) => (test(a as usize / 8, Field::ALL[a as usize % 8])?, 3),
            (0xA, a) => (alu(a as usize / 8, Field::ALL[a as usize % 8], 2)?, 3),
            (0xB, a) => (alu(2 + a as usize / 8, Field::ALL[a as usize % 8], 2)?, 3),
            (op @ 0xC..=0xF, _) => (alu(op as usize - 0xC, Field::A, 1)?, 2),
            _ => return None,
        })
    }

    /// Execution time. `taken` matters for conditional branches and tests.
    pub fn cycles(&self, p: u8, taken: bool) -> u32 {
        use Inst::*;
        if let Some(entry) = FIXED.iter().find(|e| e.0 == *self) {
            return entry.3;
        }
        let width = |f: Field| f.span(p).1;
        match *self {
            Alu(self::Alu::And(..) | self::Alu::Or(..), f) => 4 + width(f),
            Alu(_, Field::A) => 7,
            Alu(_, f) => 3 + width(f),
            Test(_, f) => width(f) + if taken { 13 } else { 6 },
            TestP(_) | TestNotP(_) | TestHstClear(_) => {
                if taken {
                    13
                } else {
                    6
                }
            }
            TestStClear(_) | TestStSet(_) => {
                if taken {
                    14
                } else {
                    7
                }
            }
            Load(_, _, size) | Store(_, _, size) => {
                let read = u32::from(matches!(self, Load(..)));
                read + match size {
                    Size::Field(Field::A) => 17,
                    Size::Field(Field::B) => 14,
                    Size::Field(f) => 16 + width(f),
                    Size::Nibs(n) => 15 + u32::from(n),
                }
            }
            AddPtr(..) | SubPtr(..) => 7,
            LoadPtr(_, 2, _) => 4,
            LoadPtr(_, 4, _) => 6,
            LoadPtr(..) => 7,
            LoadConst(_, n, _) => 3 + u32::from(n),
            SetP(_) => 2,
            PToC(_) | CToP(_) | SwapCP(_) => 6,
            ClearSt(_) | SetSt(_) => 4,
            ClearHst(_) => 3,
            Goc(_) | Gonc(_) => {
                if taken {
                    10
                } else {
                    3
                }
            }
            Goto(_) => 11,
            Golong(_) | Govlng(_) => 14,
            Gosub(_) => 12,
            Gosubl(_) | Gosbvl(_) => 15,
            _ => unreachable!("{self:?} is missing from FIXED"),
        }
    }

    /// Every instruction whose text is fixed once a field is chosen, for the
    /// parser and for exhaustive tests.
    pub fn enumerate() -> impl Iterator<Item = Inst> {
        let fixed = FIXED.iter().map(|e| e.0);
        let alu = ALU.into_iter().flatten();
        let alu = alu.flat_map(|op| Field::ALL.map(|f| Inst::Alu(op, f)));
        let tests = TESTS.into_iter().flatten();
        let tests = tests.flat_map(|c| Field::ALL.map(|f| Inst::Test(c, f)));
        let status = [1, 2, 4, 8].map(Inst::TestHstClear);
        fixed.chain(alu).chain(tests).chain(status)
    }
}

impl fmt::Display for Alu {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use Alu::*;
        match self {
            Add(d, s) => write!(f, "{d:?}={d:?}+{s:?}"),
            Sub(d, s) => write!(f, "{d:?}={d:?}-{s:?}"),
            RevSub(d, s) => write!(f, "{d:?}={s:?}-{d:?}"),
            Inc(r) => write!(f, "{r:?}={r:?}+1"),
            Dec(r) => write!(f, "{r:?}={r:?}-1"),
            Neg(r) => write!(f, "{r:?}=-{r:?}"),
            Not(r) => write!(f, "{r:?}=-{r:?}-1"),
            Zero(r) => write!(f, "{r:?}=0"),
            Copy(d, s) => write!(f, "{d:?}={s:?}"),
            Swap(a, b) => write!(f, "{a:?}{b:?}EX"),
            Shl(r) => write!(f, "{r:?}SL"),
            Shr(r) => write!(f, "{r:?}SR"),
            And(d, s) => write!(f, "{d:?}={d:?}&{s:?}"),
            Or(d, s) => write!(f, "{d:?}={d:?}!{s:?}"),
        }
    }
}

impl fmt::Display for Cond {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use Cond::*;
        match self {
            Eq(a, b) => write!(f, "?{a:?}={b:?}"),
            Ne(a, b) => write!(f, "?{a:?}#{b:?}"),
            Gt(a, b) => write!(f, "?{a:?}>{b:?}"),
            Lt(a, b) => write!(f, "?{a:?}<{b:?}"),
            Ge(a, b) => write!(f, "?{a:?}>={b:?}"),
            Le(a, b) => write!(f, "?{a:?}<={b:?}"),
            IsZero(r) => write!(f, "?{r:?}=0"),
            NonZero(r) => write!(f, "?{r:?}#0"),
        }
    }
}

impl fmt::Display for Size {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Size::Field(field) => write!(f, "{field:?}"),
            Size::Nibs(n) => write!(f, "{n}"),
        }
    }
}

/// HP mnemonics. Relative branches print their offset as `(*)+n`.
impl fmt::Display for Inst {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use Inst::*;
        if let Some(entry) = FIXED.iter().find(|e| e.0 == *self) {
            return f.write_str(entry.1);
        }
        let base = self.branch_base().map_or(0, |b| b.0 as i32);
        match self {
            Alu(op, field) => write!(f, "{op} {field:?}"),
            Test(cond, field) => write!(f, "{cond} {field:?}"),
            TestP(n) => write!(f, "?P= {n}"),
            TestNotP(n) => write!(f, "?P# {n}"),
            TestHstClear(1) => f.write_str("?XM=0"),
            TestHstClear(2) => f.write_str("?SB=0"),
            TestHstClear(4) => f.write_str("?SR=0"),
            TestHstClear(8) => f.write_str("?MP=0"),
            TestHstClear(n) => write!(f, "?HS=0 {n}"),
            TestStClear(n) => write!(f, "?ST=0 {n}"),
            TestStSet(n) => write!(f, "?ST=1 {n}"),
            Load(r, p, size) => write!(f, "{r:?}=DAT{} {size}", *p as u8),
            Store(p, r, size) => write!(f, "DAT{}={r:?} {size}", *p as u8),
            AddPtr(p, n) => write!(f, "{p:?}={p:?}+ {n}"),
            SubPtr(p, n) => write!(f, "{p:?}={p:?}- {n}"),
            LoadPtr(p, n, v) => write!(f, "{p:?}=({n}) #{v:X}"),
            LoadConst(r, n, v) => write!(f, "L{r:?}({n}) #{v:X}"),
            SetP(n) => write!(f, "P= {n}"),
            PToC(n) => write!(f, "C=P {n}"),
            CToP(n) => write!(f, "P=C {n}"),
            SwapCP(n) => write!(f, "CPEX {n}"),
            SetSt(n) => write!(f, "ST=1 {n}"),
            ClearSt(n) => write!(f, "ST=0 {n}"),
            ClearHst(n) => write!(f, "HS=0 {n}"),
            Goc(0) => write!(f, "RTNC"),
            Gonc(0) => write!(f, "RTNNC"),
            Goc(o) => write!(f, "GOC (*)+{}", o + base),
            Gonc(o) => write!(f, "GONC (*)+{}", o + base),
            Goto(o) => write!(f, "GOTO (*)+{}", o + base),
            Golong(o) => write!(f, "GOLONG (*)+{}", o + base),
            Gosub(o) => write!(f, "GOSUB (*)+{}", o + base),
            Gosubl(o) => write!(f, "GOSUBL (*)+{}", o + base),
            Govlng(to) => write!(f, "GOVLNG #{to:X}"),
            Gosbvl(to) => write!(f, "GOSBVL #{to:X}"),
            _ => write!(f, "{self:?}"),
        }
    }
}
