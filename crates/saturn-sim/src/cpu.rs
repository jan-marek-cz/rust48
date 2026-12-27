//! Instruction execution. Semantics follow the HP SASM manual.

use saturn_asm::{Alu, Cond, Field, Inst, Program, Ptr, Reg, Size};

use crate::state::{ADDR_MASK, Memory, ReturnStack, get_field, set_field};

/// Why the simulator refused to continue. The program counter is left at the
/// offending instruction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trap {
    /// Not an instruction, or one that `saturn-asm` does not know.
    IllegalInstruction,
    /// A valid instruction the simulator does not implement (devices,
    /// interrupts, and reading PC, which is poorly documented).
    Unimplemented(Inst),
    /// Arithmetic in decimal mode on digits above 9.
    NotDecimal,
    ReturnStackOverflow,
    ReturnStackUnderflow,
    CycleLimit,
}

/// Where [`Cpu::call`] makes the called function return to.
const RETURN_ADDRESS: u32 = ADDR_MASK - 1;

#[derive(Default)]
pub struct Cpu {
    /// A, B, C, D.
    pub regs: [u64; 4],
    /// R0 to R4.
    pub scratch: [u64; 5],
    /// D0, D1.
    pub ptrs: [u32; 2],
    pub p: u8,
    pub pc: u32,
    pub carry: bool,
    /// Whether arithmetic is decimal.
    pub decimal: bool,
    pub st: u16,
    /// Hardware status bits: 1 XM, 2 SB, 4 SR, 8 MP.
    pub hst: u8,
    /// The output register, which is connected to the keyboard.
    pub out: u16,
    pub rstk: ReturnStack,
    pub mem: Memory,
    pub cycles: u64,
    decoded: Cache,
}

/// The most nibbles that decoding looks at.
const LONGEST: usize = 21;

/// An instruction, and what it was decoded from.
#[derive(Clone, Copy)]
struct Decoded {
    nibbles: [u8; LONGEST],
    inst: Inst,
    len: u32,
    /// The cycles for P = 0, if a jump is not taken and if it is.
    cycles: [u32; 2],
}

/// Instructions that have been executed before.
#[derive(Default)]
struct Cache {
    /// For every address the index in `entries` plus 1, or 0.
    index: Vec<u32>,
    entries: Vec<Decoded>,
}

impl Cache {
    fn decode(&mut self, mem: &Memory, addr: u32) -> Option<Decoded> {
        let addr = addr & ADDR_MASK;
        let nibbles = std::array::from_fn(|i| mem.nibble(addr + i as u32));
        if self.index.is_empty() {
            self.index = vec![0; ADDR_MASK as usize + 1];
        }
        let index = &mut self.index[addr as usize];
        // The program may have changed its own code.
        if let Some(entry) = self.entries.get((*index as usize).wrapping_sub(1))
            && entry.nibbles == nibbles
        {
            return Some(*entry);
        }
        let (inst, len) = Inst::decode(&nibbles)?;
        self.entries.push(Decoded {
            nibbles,
            inst,
            len: len as u32,
            cycles: [false, true].map(|taken| inst.cycles(0, taken)),
        });
        *index = self.entries.len() as u32;
        self.entries.last().copied()
    }
}

const STICKY_BIT: u8 = 2;

impl Cpu {
    pub fn load(&mut self, program: &Program) {
        for (addr, nib) in (program.origin..).zip(&program.nibbles) {
            self.mem.set_nibble(addr, *nib);
        }
    }

    /// Runs the function at `addr` until it returns, for at most `limit` cycles.
    pub fn call(&mut self, addr: u32, limit: u64) -> Result<(), Trap> {
        self.rstk.push(RETURN_ADDRESS);
        self.pc = addr;
        let end = self.cycles + limit;
        while self.pc != RETURN_ADDRESS {
            if self.cycles >= end {
                return Err(Trap::CycleLimit);
            }
            self.step()?;
        }
        Ok(())
    }

    /// Executes one instruction; a test and its GOYES count as one.
    pub fn step(&mut self) -> Result<(), Trap> {
        let start = self.pc;
        let result = self.execute();
        if result.is_err() {
            self.pc = start;
        }
        result
    }

    fn execute(&mut self) -> Result<(), Trap> {
        let start = self.pc;
        let decoded = self.decoded.decode(&self.mem, start);
        let Decoded {
            inst, len, cycles, ..
        } = decoded.ok_or(Trap::IllegalInstruction)?;
        let next = (start + len) & ADDR_MASK;
        let p = self.p;
        self.pc = next;
        let mut taken = true;

        match inst {
            Inst::Alu(op, field) => self.alu(op, field)?,
            _ if inst.is_test() => {
                taken = self.test(inst);
                self.carry = taken;
                let offset = self.mem.read(next, 2) as u8 as i8;
                self.pc = next + 2;
                if taken && offset == 0 {
                    self.pc = self.pop()?;
                } else if taken {
                    self.pc = next.wrapping_add_signed(offset.into());
                }
            }
            Inst::Goc(offset) | Inst::Gonc(offset) => {
                taken = self.carry == matches!(inst, Inst::Goc(_));
                if taken && offset == 0 {
                    self.pc = self.pop()?;
                } else if taken {
                    self.pc = (start + 1).wrapping_add_signed(offset);
                }
            }
            Inst::Goto(offset) | Inst::Golong(offset) => {
                let (base, _) = inst.branch_base().expect("a relative branch");
                self.pc = (start + base).wrapping_add_signed(offset);
            }
            Inst::Gosub(offset) | Inst::Gosubl(offset) => {
                self.push(next)?;
                self.pc = next.wrapping_add_signed(offset);
            }
            Inst::Govlng(to) => self.pc = to,
            Inst::Gosbvl(to) => {
                self.push(next)?;
                self.pc = to;
            }
            Inst::Jump(r) => self.pc = self.address(r),
            Inst::JumpIndirect(r) => self.pc = self.mem.read(self.address(r), 5) as u32,
            Inst::Rtn => self.pc = self.pop()?,
            Inst::RtnSetCarry | Inst::RtnClearCarry => {
                self.pc = self.pop()?;
                self.carry = inst == Inst::RtnSetCarry;
            }
            Inst::RtnSetXm => {
                self.pc = self.pop()?;
                self.hst |= 1;
            }
            Inst::Push => self.push(self.address(Reg::C))?,
            Inst::Pop => {
                let value = self.pop()?;
                set_field(&mut self.regs[Reg::C as usize], Field::A, p, value.into());
            }
            Inst::Rol(r) => {
                let r = &mut self.regs[r as usize];
                *r = r.rotate_left(4);
            }
            Inst::Ror(r) => {
                let r = &mut self.regs[r as usize];
                self.hst |= if *r & 0xF != 0 { STICKY_BIT } else { 0 };
                *r = r.rotate_right(4);
            }
            Inst::ShrBit(r) => {
                let r = &mut self.regs[r as usize];
                self.hst |= if *r & 1 != 0 { STICKY_BIT } else { 0 };
                *r >>= 1;
            }
            Inst::Load(r, ptr, size) => {
                let addr = self.ptrs[ptr as usize];
                self.each_nibble(size, |cpu, i, n| {
                    let value = cpu.mem.nibble(addr + i);
                    set_field(&mut cpu.regs[r as usize], Field::P, n, value.into());
                });
            }
            Inst::Store(ptr, r, size) => {
                let addr = self.ptrs[ptr as usize];
                self.each_nibble(size, |cpu, i, n| {
                    let value = get_field(cpu.regs[r as usize], Field::P, n);
                    cpu.mem.set_nibble(addr + i, value as u8);
                });
            }
            Inst::SetPtr(ptr, r) => self.ptrs[ptr as usize] = self.address(r),
            Inst::SetPtrShort(ptr, r) => {
                let ptr = &mut self.ptrs[ptr as usize];
                *ptr = *ptr & 0xF_0000 | self.regs[r as usize] as u32 & 0xFFFF;
            }
            Inst::SwapPtr(r, ptr) => {
                let new = self.address(r);
                let old = std::mem::replace(&mut self.ptrs[ptr as usize], new);
                set_field(&mut self.regs[r as usize], Field::A, p, old.into());
            }
            Inst::SwapPtrShort(r, ptr) => {
                let diff = (self.ptrs[ptr as usize] ^ self.address(r)) & 0xFFFF;
                self.ptrs[ptr as usize] ^= diff;
                self.regs[r as usize] ^= u64::from(diff);
            }
            Inst::AddPtr(ptr, n) => {
                let sum = self.ptrs[ptr as usize] + u32::from(n);
                self.carry = sum > ADDR_MASK;
                self.ptrs[ptr as usize] = sum & ADDR_MASK;
            }
            Inst::SubPtr(ptr, n) => {
                let old = self.ptrs[ptr as usize];
                self.carry = old < u32::from(n);
                self.ptrs[ptr as usize] = old.wrapping_sub(n.into()) & ADDR_MASK;
            }
            Inst::LoadPtr(ptr, n, value) => {
                let mask = (1 << (4 * n)) - 1;
                let ptr = &mut self.ptrs[ptr as usize];
                *ptr = *ptr & !mask | value;
            }
            Inst::LoadConst(r, n, value) => {
                for i in 0..n {
                    let nib = value >> (4 * i);
                    set_field(&mut self.regs[r as usize], Field::P, p.wrapping_add(i), nib);
                }
            }
            Inst::ToScratch(n, r) => self.scratch[n as usize] = self.regs[r as usize],
            Inst::FromScratch(r, n) => self.regs[r as usize] = self.scratch[n as usize],
            Inst::SwapScratch(r, n) => {
                std::mem::swap(&mut self.regs[r as usize], &mut self.scratch[n as usize]);
            }
            Inst::SetP(n) => self.p = n,
            Inst::IncP => {
                self.carry = p == 0xF;
                self.p = (p + 1) & 0xF;
            }
            Inst::DecP => {
                self.carry = p == 0;
                self.p = p.wrapping_sub(1) & 0xF;
            }
            Inst::PToC(n) => set_field(&mut self.regs[Reg::C as usize], Field::P, n, p.into()),
            Inst::CToP(n) => self.p = get_field(self.regs[Reg::C as usize], Field::P, n) as u8,
            Inst::SwapCP(n) => {
                self.p = get_field(self.regs[Reg::C as usize], Field::P, n) as u8;
                set_field(&mut self.regs[Reg::C as usize], Field::P, n, p.into());
            }
            Inst::AddPPlus1 => {
                let sum = self.address(Reg::C) + u32::from(p) + 1;
                self.carry = sum > ADDR_MASK;
                set_field(&mut self.regs[Reg::C as usize], Field::A, p, sum.into());
            }
            Inst::SetSt(n) => self.st |= 1 << n,
            Inst::ClearSt(n) => self.st &= !(1 << n),
            Inst::ClearAllSt => self.st &= 0xF000,
            Inst::CFromSt => {
                set_field(&mut self.regs[Reg::C as usize], Field::X, p, self.st.into());
            }
            Inst::StFromC => {
                self.st = self.st & 0xF000 | self.regs[Reg::C as usize] as u16 & 0xFFF;
            }
            Inst::SwapCSt => {
                let old = self.st;
                self.st = old & 0xF000 | self.regs[Reg::C as usize] as u16 & 0xFFF;
                set_field(&mut self.regs[Reg::C as usize], Field::X, p, old.into());
            }
            Inst::ClearHst(mask) => self.hst &= !mask,
            Inst::SetHex => self.decimal = false,
            Inst::SetDec => self.decimal = true,
            Inst::OutC => self.out = self.regs[Reg::C as usize] as u16 & 0xFFF,
            _ => return Err(Trap::Unimplemented(inst)),
        }
        self.pc &= ADDR_MASK;
        let cycles = match p {
            0 => cycles[usize::from(taken)],
            _ => inst.cycles(p, taken),
        };
        self.cycles += u64::from(cycles);
        Ok(())
    }

    /// Field A of a register.
    fn address(&self, r: Reg) -> u32 {
        self.regs[r as usize] as u32 & ADDR_MASK
    }

    fn push(&mut self, addr: u32) -> Result<(), Trap> {
        self.rstk.push(addr);
        if self.rstk.overflowed {
            Err(Trap::ReturnStackOverflow)
        } else {
            Ok(())
        }
    }

    fn pop(&mut self) -> Result<u32, Trap> {
        let addr = self.rstk.pop();
        if self.rstk.underflowed {
            Err(Trap::ReturnStackUnderflow)
        } else {
            Ok(addr)
        }
    }

    /// Calls `f` with each (memory offset, register nibble) of a transfer.
    fn each_nibble(&mut self, size: Size, mut f: impl FnMut(&mut Cpu, u32, u8)) {
        let (start, len) = match size {
            Size::Field(field) => field.span(self.p),
            Size::Nibs(n) => (0, n.into()),
        };
        (0..len).for_each(|i| f(self, i, (start + i) as u8));
    }

    fn alu(&mut self, op: Alu, field: Field) -> Result<(), Trap> {
        let p = self.p;
        let regs = self.regs;
        let get = |r: Reg| get_field(regs[r as usize], field, p);
        let bits = 4 * field.span(p).1;
        let max = u64::MAX >> (64 - bits);
        let decimal = self.decimal;
        if decimal {
            let operands = match op {
                Alu::Add(d, s) | Alu::Sub(d, s) | Alu::RevSub(d, s) => [get(d), get(s)],
                Alu::Inc(d) | Alu::Dec(d) | Alu::Neg(d) | Alu::Not(d) => [get(d), 0],
                _ => [0, 0],
            };
            if operands.iter().any(|value| !is_decimal(*value)) {
                return Err(Trap::NotDecimal);
            }
        }
        let add = |a: u64, b: u64| {
            if decimal {
                let (sum, carry) = add_decimal(a, b, bits / 4);
                return (sum, Some(carry));
            }
            let sum = u128::from(a) + u128::from(b);
            (sum as u64, Some(sum > u128::from(max)))
        };
        // The nines complement.
        let nines = |a: u64| (0x9999_9999_9999_9999 & max) - a;
        let sub = |a: u64, b: u64| {
            if decimal {
                // Adding the complement and 1 gives no carry if there is a borrow.
                let (sum, carry) = add_decimal(a, nines(b), bits / 4);
                let (sum, more) = add_decimal(sum, 1, bits / 4);
                return (sum, Some(!(carry || more)));
            }
            (a.wrapping_sub(b), Some(a < b))
        };

        let (dest, (value, carry)) = match op {
            Alu::Add(d, s) => (d, add(get(d), get(s))),
            Alu::Sub(d, s) => (d, sub(get(d), get(s))),
            Alu::RevSub(d, s) => (d, sub(get(s), get(d))),
            Alu::Inc(d) => (d, add(get(d), 1)),
            Alu::Dec(d) => (d, sub(get(d), 1)),
            // Carry is set if the field is not zero, just like a borrow.
            Alu::Neg(d) => (d, sub(0, get(d))),
            Alu::Not(d) if decimal => (d, (nines(get(d)), Some(false))),
            Alu::Not(d) => (d, (!get(d), Some(false))),
            Alu::Zero(d) => (d, (0, None)),
            Alu::Copy(d, s) => (d, (get(s), None)),
            Alu::Swap(a, b) => {
                set_field(&mut self.regs[b as usize], field, p, get(a));
                (a, (get(b), None))
            }
            Alu::Shl(d) => (d, (get(d) << 4, None)),
            Alu::Shr(d) => {
                self.hst |= if get(d) & 0xF != 0 { STICKY_BIT } else { 0 };
                (d, (get(d) >> 4, None))
            }
            Alu::And(d, s) => (d, (get(d) & get(s), None)),
            Alu::Or(d, s) => (d, (get(d) | get(s), None)),
        };
        set_field(&mut self.regs[dest as usize], field, p, value);
        self.carry = carry.unwrap_or(self.carry);
        Ok(())
    }

    fn test(&self, inst: Inst) -> bool {
        match inst {
            Inst::Test(cond, field) => {
                let get = |r: Reg| get_field(self.regs[r as usize], field, self.p);
                match cond {
                    Cond::Eq(a, b) => get(a) == get(b),
                    Cond::Ne(a, b) => get(a) != get(b),
                    Cond::Gt(a, b) => get(a) > get(b),
                    Cond::Lt(a, b) => get(a) < get(b),
                    Cond::Ge(a, b) => get(a) >= get(b),
                    Cond::Le(a, b) => get(a) <= get(b),
                    Cond::IsZero(r) => get(r) == 0,
                    Cond::NonZero(r) => get(r) != 0,
                }
            }
            Inst::TestP(n) => self.p == n,
            Inst::TestNotP(n) => self.p != n,
            Inst::TestHstClear(mask) => self.hst & mask == 0,
            Inst::TestStClear(n) => self.st & 1 << n == 0,
            Inst::TestStSet(n) => self.st & 1 << n != 0,
            _ => unreachable!("{inst} is not a test"),
        }
    }

    /// The value of D0 or D1.
    pub fn ptr(&self, ptr: Ptr) -> u32 {
        self.ptrs[ptr as usize]
    }
}

fn is_decimal(value: u64) -> bool {
    (0..16).all(|i| value >> (4 * i) & 0xF <= 9)
}

/// Adds numbers of so many decimal digits. Returns whether there was a carry.
fn add_decimal(a: u64, b: u64, digits: u32) -> (u64, bool) {
    let mut carry = 0;
    let mut sum = 0;
    for shift in (0..digits).map(|i| 4 * i) {
        let digit = (a >> shift & 0xF) + (b >> shift & 0xF) + carry;
        carry = u64::from(digit > 9);
        sum |= (digit - 10 * carry) << shift;
    }
    (sum, carry == 1)
}
