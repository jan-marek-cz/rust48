//! Emits assembly text for one function: frame slots, constants and labels.
//!
//! Register use: A and C hold operands, B is scratch, D is scratch that memory
//! accesses destroy. R0-R3 are scratch within one operation, R1 and R2 within one
//! memory access, R3 and R4 within one frame access. D1 is the stack pointer, and
//! D0 points to other memory during an access. P is 0 between operations. Values are zero-extended to 64 bits.

use std::fmt::{Display, Write};

/// Offsets beyond this are reached by arithmetic instead of `D1=D1+ 16` steps.
const MAX_STEPS: i64 = 9;

#[derive(Default)]
pub struct Emitter {
    text: String,
    /// Where D1 currently points, in nibbles from the frame base. Tracking it
    /// saves returning to the base after every access.
    cursor: i64,
    labels: usize,
}

/// The assembly name of a data register that can access memory.
#[derive(Clone, Copy, PartialEq)]
pub enum Reg {
    A,
    C,
}

impl Display for Reg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if *self == Reg::A { "A" } else { "C" })
    }
}

impl Emitter {
    pub fn finish(self) -> String {
        self.text
    }

    pub fn op(&mut self, line: impl Display) {
        writeln!(self.text, " {line}").unwrap();
    }

    pub fn ops(&mut self, lines: &[&str]) {
        lines.iter().for_each(|line| self.op(line));
    }

    pub fn label(&mut self, name: impl Display) {
        writeln!(self.text, "{name}:").unwrap();
    }

    pub fn new_label(&mut self) -> String {
        self.labels += 1;
        format!(".t{}", self.labels)
    }

    /// `test`, then a short jump to `label` if it holds.
    pub fn branch_if(&mut self, test: &str, label: &str) {
        self.op(test);
        self.op(format_args!("GOYES {label}"));
    }

    /// Reserves the frame. If the function makes calls, it also moves the return
    /// address from the hardware stack to the bottom of the frame: that stack
    /// has only 8 levels, and interrupts need some of them.
    pub fn enter(&mut self, nibbles: i64, calls: bool) {
        self.move_ptr(-nibbles);
        if calls {
            self.ops(&["C=RSTK", "DAT1=C A"]);
        }
    }

    /// Undoes `enter` and returns.
    pub fn leave(&mut self, nibbles: i64, calls: bool) {
        self.home();
        if calls {
            self.ops(&["C=DAT1 A", "RSTK=C"]);
        }
        self.move_ptr(nibbles);
        self.op("RTN");
    }

    /// Calls the function whose byte address is in C. There is no indirect
    /// GOSUB, so call a jump instead.
    pub fn call_c(&mut self) {
        let (jump, over) = (self.new_label(), self.new_label());
        self.op("C=C+C A");
        self.op(format_args!("GOSUB {jump}"));
        self.op(format_args!("GOTO {over}"));
        self.label(&jump);
        self.op("PC=C");
        self.label(&over);
    }

    /// Points D1 back at the frame base, as every block boundary expects.
    pub fn home(&mut self) {
        self.seek(0);
    }

    pub fn cursor(&self) -> i64 {
        self.cursor
    }

    fn seek(&mut self, offset: i64) {
        self.move_ptr(offset - self.cursor);
        self.cursor = offset;
    }

    /// Moves D1, keeping A and C. Destroys carry.
    fn move_ptr(&mut self, mut delta: i64) {
        let sign = if delta < 0 { '-' } else { '+' };
        if delta.abs() > 16 * MAX_STEPS {
            self.ops(&["R3=A", "R4=C", "AD1EX"]);
            self.op(format_args!("LC(5) #{:X}", delta.abs()));
            self.op(format_args!("A=A{sign}C A"));
            self.ops(&["D1=A", "A=R3", "C=R4"]);
            return;
        }
        while delta != 0 {
            let step = delta.abs().min(16);
            self.op(format_args!("D1=D1{sign} {step}"));
            delta -= step * delta.signum();
        }
    }

    /// Loads `bytes` (1 to 8) from the frame, zero-extended. Keeps the other
    /// register.
    pub fn load(&mut self, reg: Reg, offset: i64, bytes: u64) {
        self.seek(offset);
        if bytes < 8 {
            self.op(format_args!("{reg}=0 W"));
        }
        self.op(format_args!("{reg}=DAT1 {}", 2 * bytes));
    }

    pub fn store(&mut self, reg: Reg, offset: i64, bytes: u64) {
        self.seek(offset);
        self.op(format_args!("DAT1={reg} {}", 2 * bytes));
    }

    /// Sets C to a constant. Keeps carry.
    pub fn const_c(&mut self, value: u64) {
        let nibbles = (64 - value.leading_zeros()).div_ceil(4);
        if nibbles < 16 {
            self.op("C=0 W");
        }
        if nibbles > 0 {
            self.op(format_args!("LC({nibbles}) #{value:X}"));
        }
    }

    /// `A = A op C` on the low `bytes`, leaving the rest of A alone. Carry says
    /// whether the unsigned operation overflowed.
    pub fn narrow(&mut self, op: char, bytes: u64) {
        self.op(format_args!("P= {}", 2 * bytes - 1));
        self.op(format_args!("A=A{op}C WP"));
        self.op("P= 0");
    }

    /// `A = A ^ C`, destroying B. The CPU has no exclusive or.
    pub fn xor(&mut self) {
        self.ops(&["B=A W", "B=B&C W", "A=A!C W", "A=A-B W"]);
    }

    /// `A = A * C`, destroying B and C.
    pub fn multiply(&mut self) {
        let (again, skip, end) = (self.new_label(), self.new_label(), self.new_label());
        self.ops(&["B=A W", "A=0 W"]);
        self.label(&again);
        self.branch_if("?C=0 W", &end);
        // The sticky bit receives the bit that is shifted out.
        self.ops(&["SB=0", "CSRB"]);
        self.branch_if("?SB=0", &skip);
        self.op("A=A+B W");
        self.label(&skip);
        self.op("B=B+B W");
        self.op(format_args!("GOTO {again}"));
        self.label(&end);
    }

    /// Sets C to the number of bits set in A, destroying A.
    pub fn count_ones(&mut self) {
        let (again, end) = (self.new_label(), self.new_label());
        self.op("C=0 W");
        self.label(&again);
        self.branch_if("?A=0 W", &end);
        self.ops(&["SB=0", "ASRB"]);
        self.branch_if("?SB=0", &again);
        self.op("C=C+1 B");
        self.op(format_args!("GOTO {again}"));
        self.label(&end);
    }

    /// Sets C to the number of zeros above the highest bit set in A, a number
    /// of `bytes` bytes. Destroys A.
    pub fn leading_zeros(&mut self, bytes: u64) {
        let (again, end) = (self.new_label(), self.new_label());
        self.const_c(8 * bytes);
        self.label(&again);
        self.branch_if("?A=0 W", &end);
        self.ops(&["ASRB", "C=C-1 B"]);
        self.op(format_args!("GOTO {again}"));
        self.label(&end);
    }

    /// Negates `reg` if the top bit of `sign` is set. Destroys B.
    pub fn negate_if(&mut self, reg: Reg, sign: Reg) {
        let skip = self.new_label();
        self.op(format_args!("B={sign} W"));
        self.op("B=B+B W");
        self.op(format_args!("GONC {skip}"));
        self.op(format_args!("{reg}=-{reg} W"));
        self.label(&skip);
    }

    /// Divides A by C, both unsigned and of `bytes` bytes: the quotient goes to
    /// A, the remainder to C. Destroys B and D.
    pub fn divide(&mut self, bytes: u64) {
        let [again, zero, subtract, next, large, end] = [(); 6].map(|()| self.new_label());
        // Bits leave A at the top and enter the remainder in C, while quotient
        // bits enter A at the bottom.
        self.op("B=C W");
        (2 * bytes..16).for_each(|_| self.op("ASL W"));
        self.const_c(8 * bytes - 1);
        self.ops(&["D=C W", "C=0 W"]);
        self.label(&again);
        self.op("C=C+C W");
        self.op(format_args!("GOC {large}"));
        self.op("A=A+A W");
        self.op(format_args!("GONC {zero}"));
        self.op("C=C+1 W");
        self.label(&zero);
        self.branch_if("?C<B W", &next);
        self.label(&subtract);
        self.ops(&["C=C-B W", "A=A+1 W"]);
        self.label(&next);
        self.op("D=D-1 B");
        self.op(format_args!("GONC {again}"));
        self.op(format_args!("GOTO {end}"));
        // The remainder has a 65th bit, so it is larger than the divisor.
        self.label(&large);
        self.op("A=A+A W");
        self.op(format_args!("GONC {subtract}"));
        self.op("C=C+1 W");
        self.op(format_args!("GOTO {subtract}"));
        self.label(&end);
    }

    /// Sets C to 1 if `test` holds, else to 0.
    pub fn test_to_c(&mut self, test: &str) {
        let (yes, end) = (self.new_label(), self.new_label());
        self.branch_if(test, &yes);
        self.op("C=0 W");
        self.op(format_args!("GOTO {end}"));
        self.label(&yes);
        self.const_c(1);
        self.label(&end);
    }
}
