//! Emits assembly text for one function: frame slots, constants and labels.
//!
//! Register use: A and C hold operands, B is scratch, D is scratch that memory
//! accesses destroy. R0 and R1 are scratch within one operation, R1 also within
//! one memory access. R2 and R3 hold locals, and only calls change them. Where
//! they hold none, long copies use them, too. R4 stays unused, because no source
//! says whether interrupts keep it. D1 is the stack pointer, and D0 points to
//! other memory. P is 0 between operations. Values are zero-extended to 64 bits.
//!
//! The emitter remembers which values A and C hold, so that loading them again
//! is free. All code goes through `op`, which forgets what an instruction
//! overwrites.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{Display, Write};

use saturn_asm::hp48::SMALL_FRAME;

/// Frame offsets from here on belong to locals without a slot, which only exist
/// in registers. If one has to be loaded after all, it goes to `spilled`: the
/// code is then wrong, and must be generated again with a slot for that local.
pub const VIRTUAL: i64 = 1 << 40;

/// Frame offsets from here on belong to locals that live in R2 or R3.
const HOMES: i64 = 1 << 41;

/// The registers that a function can use for locals, and their number.
pub const HOME_COUNT: usize = 2;

/// The frame offset that stands for one of these registers.
pub fn home(index: usize) -> i64 {
    HOMES + 32 * index as i64
}

/// The register that a frame offset stands for, if any.
fn home_at(offset: i64) -> Option<&'static str> {
    (offset >= HOMES).then(|| ["R2", "R3"][(offset - HOMES) as usize / 32])
}

/// What is known about the value of A or C.
#[derive(Clone)]
struct Contents {
    /// All bytes from this one on are zero.
    width: u64,
    /// Frame slots, as offset and size in bytes, that hold the same low bytes.
    slots: Vec<(i64, u64)>,
    constant: Option<u64>,
}

impl Default for Contents {
    fn default() -> Self {
        Contents {
            width: 8,
            slots: vec![],
            constant: None,
        }
    }
}

/// What the code after a jump may rely on.
#[derive(Clone, Default)]
pub struct State {
    /// Where D1 points, in nibbles from the frame base.
    pub cursor: i64,
    regs: [Contents; 2],
    /// D0 points this many nibbles after where the pointer in this slot does.
    pub d0: Option<(i64, i64)>,
}

impl State {
    /// Only what must be the same for every jump to a block.
    pub fn cursor_only(cursor: i64) -> Self {
        State {
            cursor,
            ..State::default()
        }
    }
}

/// How a function starts.
#[derive(Default)]
pub struct Entry {
    /// The size of its frame, with arguments and result.
    pub frame: i64,
    /// Where D1 points then.
    pub return_slot: i64,
    /// Whether to save the return address there. Functions that call others have to:
    /// it comes on the hardware stack, which has only 8 levels, and interrupts need
    /// some of them.
    pub save: bool,
    /// Whether it can call something that calls it again, so that it has to check
    /// for stack overflow.
    pub check: bool,
}

#[derive(Default)]
pub struct Emitter {
    text: String,
    pub state: State,
    /// Whether C holds nothing that is still needed, so that moving a pointer
    /// may destroy it.
    c_free: bool,
    /// Whether results should be zero-extended even if that takes extra code,
    /// because they stay in a register.
    pub clean: bool,
    /// Frame ranges that memory accesses through D0 may reach.
    pub exposed: Vec<(i64, i64)>,
    /// The same, during the current statement.
    exposed_now: Vec<(i64, i64)>,
    pub spilled: BTreeSet<i64>,
    /// The lowest frame offset that the code uses. It is negative if it calls others,
    /// whose arguments are below the frame.
    lowest: i64,
    entry: Entry,
    /// How many of the registers for locals this function uses, the first ones.
    pub homes: usize,
    labels: usize,
    /// The approximate size of the code in nibbles, for choosing between ways to
    /// write the same.
    pub size: usize,
    /// How often the current code runs, compared to the rest of the function.
    pub weight: i64,
    /// The size with these weights: what the code costs.
    pub cost: i64,
    /// Every move of D1 between two frame offsets, with its weight.
    pub moves: Vec<(i64, i64, i64)>,
    /// The shared routines that the code calls, by name.
    pub shared: BTreeMap<String, String>,
}

/// The assembly name of a data register that can access memory.
#[derive(Clone, Copy, PartialEq)]
pub enum Reg {
    A,
    C,
}

impl Reg {
    pub fn other(self) -> Reg {
        if self == Reg::A { Reg::C } else { Reg::A }
    }
}

impl Display for Reg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if *self == Reg::A { "A" } else { "C" })
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Ptr {
    D0,
    D1,
}

/// The size operand of a memory access. Named fields are shorter.
pub fn size(bytes: u64) -> String {
    match bytes {
        1 => "B".into(),
        8 => "W".into(),
        _ => (2 * bytes).to_string(),
    }
}

/// About how many nibbles an instruction has.
fn size_of_line(line: &str) -> usize {
    let (word, operand) = line.split_once(' ').unwrap_or((line, ""));
    match word {
        ".jump" | "GOTO" | ".call" => 4,
        ".branch" | "D0=(5)" | ".loadpointer" => 7,
        "GOYES" | "RTN" | "RSTK=C" | "C=RSTK" => 2,
        _ if word.starts_with("LC(") => 2 + usize::from(word.as_bytes()[3] - b'0'),
        _ if word.contains("DAT") => 3 + usize::from(!matches!(operand, "A" | "B")),
        _ if operand == "A" && !word.starts_with('?') => 2,
        _ => 3,
    }
}

/// The test that holds when `test` does not.
pub fn opposite(test: &str) -> String {
    let pairs = [("<=", ">"), (">=", "<"), ("#", "="), ("=", "#")];
    let more = [("<", ">="), (">", "<=")];
    let (from, to) = pairs
        .into_iter()
        .chain(more)
        .find(|(from, _)| test.contains(from))
        .expect("tests compare something");
    test.replacen(from, to, 1)
}

fn overlap(a: (i64, i64), b: (i64, i64)) -> bool {
    a.0 < b.1 && b.0 < a.1
}

fn range((offset, bytes): (i64, u64)) -> (i64, i64) {
    (offset, offset + 2 * bytes as i64)
}

impl Emitter {
    /// The code, and the shared routines that it needs.
    pub fn finish(self) -> (String, BTreeMap<String, String>) {
        let Entry {
            frame,
            return_slot,
            save,
            check,
        } = self.entry;
        // How far it goes below D1.
        let need = return_slot - self.lowest;
        let small = i64::from(SMALL_FRAME);
        // The routines are in `enter.s`.
        let large = |name| format!(" LC(5) #{need:X}\n .call {name}\n");
        let start = if save && need <= small {
            " .call __ferrosat_enter\n".into()
        } else if save {
            large("__ferrosat_enter_large")
        } else if check || frame - self.lowest > small {
            large("__ferrosat_check")
        } else {
            String::new()
        };
        (start + &self.text, self.shared)
    }

    /// Emits an instruction, and forgets what it overwrites.
    pub fn op(&mut self, line: impl Display) {
        let line = line.to_string();
        let is = |prefixes: &[&str]| prefixes.iter().any(|p| line.starts_with(p));
        if is(&["A=", "ASL", "ASR"]) {
            self.forget(Reg::A);
        } else if is(&["C=", "CSL", "CSR", "LC(", ".loadpointer "]) {
            self.forget(Reg::C);
        } else if is(&["D0="]) {
            self.state.d0 = None;
        } else if is(&["DAT0="]) {
            let exposed = [&self.exposed[..], &self.exposed_now].concat();
            exposed.into_iter().for_each(|range| self.overwrite(range));
        } else if !is(&[
            "B=", "BSR", "D=", "DSR", "R0=", "R1=", "R2=", "R3=", "R4=", "ST=C", "SB=0", "P= ",
            "?", "GOC ", "GONC ", "GOYES ", "GOTO ", "D1=", "DAT1=", "RSTK=", ".jump ", ".branch ",
        ]) {
            // Calls, exchanges and the like.
            self.forget(Reg::A);
            self.forget(Reg::C);
            self.state.d0 = None;
        }
        let size = size_of_line(&line);
        self.size += size;
        self.cost += size as i64 * self.weight;
        writeln!(self.text, " {line}").unwrap();
    }

    pub fn ops(&mut self, lines: &[&str]) {
        lines.iter().for_each(|line| self.op(line));
    }

    fn forget(&mut self, reg: Reg) {
        self.state.regs[reg as usize] = Contents::default();
        if reg == Reg::C {
            self.c_free = false;
        }
    }

    /// A place that can be reached in ways that are not known here, so nothing is
    /// known about the registers.
    pub fn label(&mut self, name: impl Display) {
        self.forget(Reg::A);
        self.forget(Reg::C);
        self.state.d0 = None;
        writeln!(self.text, "{name}:").unwrap();
    }

    /// A label for a jump over code that changes only C.
    fn label_after_c(&mut self, name: &str) {
        let (a, d0) = (self.state.regs[0].clone(), self.state.d0);
        self.label(name);
        self.state.regs[0] = a;
        self.state.d0 = d0;
    }

    /// Starts a block with what is known at the jumps to it.
    pub fn block(&mut self, name: impl Display, state: State) {
        self.label(name);
        self.state = state;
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

    /// Calls a routine that all functions share, which `body` writes. It must
    /// not call others: the hardware stack is small.
    pub fn call_shared(&mut self, name: &str, body: impl Fn(&mut Emitter)) {
        let name = format!("__saturn_{name}");
        self.op(format_args!(".call {name}"));
        self.shared.entry(name).or_insert_with(|| {
            let mut out = Emitter::default();
            body(&mut out);
            out.op("RTN");
            out.text
        });
    }

    /// Between statements: nothing in the registers is needed, except for
    /// locals that have no other place.
    pub fn new_statement(&mut self) {
        self.c_free = true;
        self.clean = false;
        self.exposed_now.clear();
    }

    /// Whether C can be overwritten.
    fn c_is_free(&self) -> bool {
        let slots = &self.state.regs[Reg::C as usize].slots;
        self.c_free && slots.iter().all(|slot| slot.0 < VIRTUAL)
    }

    /// Starts a function. `finish` writes the code for that, when it is known how
    /// much stack the function needs.
    pub fn enter(&mut self, entry: Entry) {
        self.state.cursor = entry.return_slot;
        self.entry = entry;
    }

    /// Notes that the code uses the stack down to this frame offset.
    pub fn reach(&mut self, offset: i64) {
        self.lowest = self.lowest.min(offset);
    }

    /// Undoes `enter` and returns.
    pub fn leave(&mut self) {
        self.new_statement();
        self.seek(self.entry.return_slot, Some(Reg::C));
        if self.entry.save {
            self.ops(&["C=DAT1 A", "RSTK=C"]);
        }
        self.op("RTN");
    }

    /// Calls the function whose byte address is in C. There is no indirect
    /// GOSUB, so call a jump instead.
    pub fn call_c(&mut self) {
        self.call_shared("call_c", |out| out.ops(&["C=C+C A", "PC=C"]));
    }

    pub fn cursor(&self) -> i64 {
        self.state.cursor
    }

    /// Points D1 at a frame offset. `dead` can be overwritten.
    pub fn seek(&mut self, offset: i64, dead: Option<Reg>) {
        assert!(offset < VIRTUAL, "this local has no slot");
        self.reach(offset);
        let c = self.c_is_free();
        let dead = if c { Some(Reg::C) } else { dead };
        if offset != self.state.cursor {
            self.moves.push((self.state.cursor, offset, self.weight));
        }
        self.move_ptr(Ptr::D1, offset - self.state.cursor, dead);
        self.c_free |= c;
        self.state.cursor = offset;
    }

    /// The number of nibbles it takes to move a pointer.
    pub fn move_cost(delta: i64, dead: Option<Reg>) -> i64 {
        let steps = 3 * ((delta.abs() + 15) / 16);
        steps.min(match dead {
            Some(Reg::C) => 15,
            Some(Reg::A) => 19,
            None => 21,
        })
    }

    /// Moves D0 or D1, keeping A and C, except for the one that is `dead`.
    /// Destroys carry.
    pub fn move_ptr(&mut self, ptr: Ptr, delta: i64, dead: Option<Reg>) {
        let name = if ptr == Ptr::D0 { "D0" } else { "D1" };
        let sign = if delta < 0 { '-' } else { '+' };
        let mut state = self.state.clone();
        if let Some((_, at)) = &mut state.d0
            && ptr == Ptr::D0
        {
            *at += delta;
        }
        let c_free = self.c_free;
        if Self::move_cost(delta, dead) < 3 * ((delta.abs() + 15) / 16) {
            // The addition leaves the rest of A alone, and the second exchange
            // restores its low digits.
            let (save, restore) = match dead {
                Some(Reg::C) => (None, None),
                Some(Reg::A) => (Some("A=C A"), Some("C=A A")),
                // Only the A field changes.
                None => (Some("RSTK=C"), Some("C=RSTK")),
            };
            save.into_iter().for_each(|op| self.op(op));
            self.op(format_args!("LC(5) #{:X}", delta.abs()));
            let exchange = format!("A{name}EX");
            self.op(&exchange);
            self.op(format_args!("A=A{sign}C A"));
            self.op(&exchange);
            restore.into_iter().for_each(|op| self.op(op));
            if let Some(reg) = dead {
                state.regs[reg as usize] = Contents::default();
            }
            self.c_free = c_free && dead != Some(Reg::C);
        } else {
            let mut left = delta.abs();
            while left > 0 {
                self.op(format_args!("{name}={name}{sign} {}", left.min(16)));
                left -= left.min(16);
            }
        }
        self.state = state;
    }

    /// After `reg` was set in a way that affects nothing else: restores what was
    /// known before.
    pub fn keep_other(&mut self, reg: Reg, before: State) {
        let changed = self.state.regs[reg as usize].clone();
        self.state = before;
        self.state.regs[reg as usize] = changed;
    }

    /// After saving and restoring a register: what it held before is still true.
    pub fn keep_value(&mut self, reg: Reg, before: State) {
        self.state.regs[reg as usize] = before.regs[reg as usize].clone();
    }

    pub fn keep_values(&mut self, before: State) {
        self.state.regs = before.regs;
    }

    /// Forgets what is known about slots in this frame range.
    fn overwrite(&mut self, changed: (i64, i64)) {
        for reg in &mut self.state.regs {
            reg.slots.retain(|slot| !overlap(range(*slot), changed));
        }
        if let Some((slot, _)) = self.state.d0
            && overlap(range((slot, 4)), changed)
        {
            self.state.d0 = None;
        }
    }

    /// Prepares for an access to this frame range through a pointer.
    pub fn expose(&mut self, within: (i64, i64)) {
        self.spill(within);
        self.overwrite(within);
        self.exposed_now.push(within);
    }

    /// Notes that this range has to exist in memory.
    fn spill(&mut self, within: (i64, i64)) {
        if within.0 >= VIRTUAL && within.0 < HOMES {
            self.spilled.insert(within.0);
        }
    }

    /// A register that holds the low `bytes` of a frame slot.
    pub fn held(&self, offset: i64, bytes: u64) -> Option<Reg> {
        [Reg::A, Reg::C].into_iter().find(|reg| {
            let slots = &self.state.regs[*reg as usize].slots;
            slots.iter().any(|s| s.0 == offset && s.1 >= bytes)
        })
    }

    /// Whether everything above the low `bytes` of a register is zero.
    pub fn is_clean(&self, reg: Reg, bytes: u64) -> bool {
        self.state.regs[reg as usize].width <= bytes
    }

    /// States that everything above the low `bytes` of a register is zero.
    pub fn assume_clean(&mut self, reg: Reg, bytes: u64) {
        let width = &mut self.state.regs[reg as usize].width;
        *width = bytes.min(*width);
    }

    pub fn copy_c_to_a(&mut self) {
        self.transfer(Reg::A);
    }

    /// Sets one register to the other.
    fn transfer(&mut self, to: Reg) {
        let from = to.other();
        self.op(format_args!("{to}={from} W"));
        self.state.regs[to as usize] = self.state.regs[from as usize].clone();
    }

    /// Loads `bytes` (1 to 8) from the frame, zero-extended. Keeps the other
    /// register.
    pub fn load(&mut self, reg: Reg, offset: i64, bytes: u64) {
        self.load_frame(reg, offset, bytes, true);
    }

    /// The same, but what is above these bytes may be garbage.
    pub fn load_raw(&mut self, reg: Reg, offset: i64, bytes: u64) {
        self.load_frame(reg, offset, bytes, false);
    }

    fn load_frame(&mut self, reg: Reg, offset: i64, bytes: u64, clean: bool) {
        for from in [reg, reg.other()] {
            let state = &self.state.regs[from as usize];
            let held = |s: &(i64, u64)| s.0 == offset && s.1 >= bytes;
            if state.slots.iter().any(held) && (!clean || state.width <= bytes) {
                if from != reg {
                    self.transfer(reg);
                }
                if reg == Reg::C {
                    self.c_free = false;
                }
                return;
            }
        }
        if let Some(home) = home_at(offset) {
            self.op(format_args!("{reg}={home}"));
            self.assume_clean(reg, bytes);
        } else if offset >= VIRTUAL {
            self.spilled.insert(offset);
            self.forget(reg);
        } else {
            self.seek(offset, Some(reg));
            self.fetch(reg, "DAT1", bytes, clean);
        }
        self.state.regs[reg as usize].slots.push((offset, bytes));
    }

    /// Loads from where D0 or D1 points.
    pub fn fetch(&mut self, reg: Reg, from: &str, bytes: u64, clean: bool) {
        if clean && !self.is_clean(reg, bytes) {
            self.op(format_args!("{reg}=0 W"));
            self.state.regs[reg as usize].width = 0;
        }
        let clean = self.is_clean(reg, bytes);
        self.op(format_args!("{reg}={from} {}", size(bytes)));
        if clean {
            self.state.regs[reg as usize].width = bytes;
        }
    }

    /// Loads a pointer's low 20 bits, all that addresses need.
    pub fn load_address(&mut self, reg: Reg, offset: i64) {
        if self.held(offset, 4).is_some() || offset >= VIRTUAL {
            self.load_raw(reg, offset, 4);
        } else {
            self.seek(offset, Some(reg));
            self.op(format_args!("{reg}=DAT1 A"));
        }
    }

    /// Stores into the frame, keeping both registers.
    pub fn store(&mut self, reg: Reg, offset: i64, bytes: u64) {
        self.c_free &= reg != Reg::C;
        let slot = (offset, bytes);
        if offset < VIRTUAL {
            let slots = &self.state.regs[reg as usize].slots;
            if slots.iter().any(|s| s.0 == offset && s.1 >= bytes) {
                return;
            }
            self.seek(offset, None);
            self.op(format_args!("DAT1={reg} {}", size(bytes)));
        } else if let Some(home) = home_at(offset) {
            self.zero_extend(reg, bytes);
            self.op(format_args!("{home}={reg}"));
        }
        self.overwrite(range(slot));
        self.state.regs[reg as usize].slots.push(slot);
    }

    /// Clears what is above the low `bytes`, if there may be anything. Destroys B.
    fn zero_extend(&mut self, reg: Reg, bytes: u64) {
        if self.is_clean(reg, bytes) {
            return;
        }
        let mut known = self.state.clone();
        self.op("B=0 W");
        self.op(format_args!("P= {}", 2 * bytes - 1));
        self.op(format_args!("B={reg} WP"));
        self.op("P= 0");
        self.op(format_args!("{reg}=B W"));
        let contents = &mut known.regs[reg as usize];
        contents.width = bytes;
        contents.slots.retain(|slot| slot.1 <= bytes);
        contents.constant = None;
        self.state = known;
    }

    /// Points D1 at a frame slot before loading what is to be stored there, when
    /// that costs less than afterwards.
    pub fn prepare_store(&mut self, offset: i64) {
        if offset < VIRTUAL {
            self.seek(offset, None);
        }
    }

    /// Copies 8 bytes whose halves are in registers. Returns whether they were.
    pub fn store_halves(&mut self, from: i64, to: i64, bytes: u64) -> bool {
        if bytes != 8 || from.max(to) >= HOMES {
            return false;
        }
        let (Some(low), Some(high)) = (self.held(from, 4), self.held(from + 8, 4)) else {
            return false;
        };
        // On the way to the first one, C may not be overwritten if it has the other.
        self.c_free &= low != Reg::C;
        self.store(high, to + 8, 4);
        self.store(low, to, 4);
        true
    }

    /// Copies values of up to 8 bytes between frame slots: from, to and size.
    /// None may overwrite what another one reads.
    pub fn copy_slots(&mut self, mut copies: Vec<(i64, i64, u64)>) {
        // Many loads before as many stores means fewer moves between the places.
        // Scratch registers are worth it if the places are not close.
        copies.retain(|&(from, to, bytes)| {
            if from == to {
                return false;
            }
            if let Some(reg) = self.held(from, bytes) {
                self.store(reg, to, bytes);
                return false;
            }
            !self.store_halves(from, to, bytes)
        });
        let far = |(from, to, _): &(i64, i64, u64)| *to < VIRTUAL && (from - to).abs() > 16;
        let free = &["R0", "R1", "R3", "R2"][..4 - self.homes];
        let batch = if copies.iter().all(far) {
            free.len() + 2
        } else {
            2
        };
        for batch in copies.chunks(batch) {
            let scratch = batch.len().saturating_sub(2);
            for (i, &(from, to, bytes)) in batch.iter().enumerate() {
                let reg = if i == scratch + 1 { Reg::C } else { Reg::A };
                self.load_frame(reg, from, bytes, to >= VIRTUAL);
                if i < scratch {
                    self.op(format_args!("{}=A", free[i]));
                }
            }
            for (i, &(_, to, bytes)) in batch.iter().enumerate().skip(scratch) {
                let reg = if i == scratch + 1 { Reg::C } else { Reg::A };
                self.store(reg, to, bytes);
            }
            // In the opposite order, because D1 is at the last one's end now.
            for (i, &(_, to, bytes)) in batch.iter().enumerate().take(scratch).rev() {
                self.c_free = true;
                self.op(format_args!("A={}", free[i]));
                self.store(Reg::A, to, bytes);
            }
        }
    }

    /// Sets C to a constant. Keeps carry.
    pub fn const_c(&mut self, value: u64) {
        self.c_free = false;
        let nibbles = (64 - value.leading_zeros()).div_ceil(4);
        let old = &self.state.regs[Reg::C as usize];
        if old.constant == Some(value) {
            return;
        }
        let known = old
            .constant
            .is_some_and(|old| old.checked_shr(4 * nibbles).unwrap_or(0) == 0);
        if value == 0 || nibbles < 16 && !known && 2 * old.width > nibbles.into() {
            self.op("C=0 W");
        }
        if nibbles > 0 {
            self.op(format_args!("LC({nibbles}) #{value:X}"));
        }
        self.state.regs[Reg::C as usize] = Contents {
            width: nibbles.div_ceil(2).into(),
            slots: vec![],
            constant: Some(value),
        };
    }

    /// Sets the low byte of C, and leaves the rest alone.
    pub fn const_byte(&mut self, value: u8) {
        self.op(format_args!("LC(2) #{value:02X}"));
    }

    /// Sets C to the byte address of a symbol, plus an offset in bytes.
    pub fn symbol_c(&mut self, symbol: &str, offset: u64) {
        if !self.is_clean(Reg::C, 2) {
            self.op("C=0 W");
        }
        self.op(format_args!(".loadpointer {symbol}+{offset}"));
        self.forget(Reg::C);
        self.assume_clean(Reg::C, 3);
    }

    /// `A = A op C` on the low `bytes`, leaving the rest of A alone. Carry says
    /// whether the unsigned operation overflowed.
    pub fn narrow(&mut self, op: char, bytes: u64) {
        self.on_low_bytes(&format!("A=A{op}C"), bytes);
    }

    /// Emits an operation that changes A, but only for the low `bytes`.
    pub fn on_low_bytes(&mut self, op: &str, bytes: u64) {
        let width = self.state.regs[Reg::A as usize].width;
        match bytes {
            1 => self.op(format_args!("{op} B")),
            8 => self.op(format_args!("{op} W")),
            _ => {
                self.op(format_args!("P= {}", 2 * bytes - 1));
                self.op(format_args!("{op} WP"));
                self.op("P= 0");
            }
        }
        self.assume_clean(Reg::A, width.max(bytes));
    }

    /// Emits an operation that changes A, for a result of `bytes` bytes. What is
    /// above may become garbage, unless `clean` is set.
    pub fn compute(&mut self, op: &str, bytes: u64) {
        if self.clean || bytes == 1 {
            self.on_low_bytes(op, bytes);
        } else {
            self.op(format_args!("{op} W"));
        }
    }

    /// `A = A ^ C`, destroying B. The CPU has no exclusive or.
    /// Only the low `bytes` of the result matter.
    pub fn xor(&mut self, bytes: u64) {
        let widths = [Reg::A, Reg::C].map(|r| self.state.regs[r as usize].width);
        let mut width = widths[0].max(widths[1]);
        match bytes {
            1 => {
                Self::xor_field(self, "B");
                width = widths[0].max(1);
            }
            2 | 4 if !self.clean || width <= bytes => {
                self.call_shared(&format!("xor{bytes}"), |out| {
                    out.op(format_args!("P= {}", 2 * bytes - 1));
                    out.xor_field("WP");
                    out.op("P= 0");
                });
                width = widths[0].max(bytes);
            }
            _ => self.call_shared("xor", |out| out.xor_field("W")),
        }
        self.assume_clean(Reg::A, width);
    }

    fn xor_field(&mut self, field: &str) {
        for op in ["B=A", "B=B&C", "A=A!C", "A=A-B"] {
            self.op(format_args!("{op} {field}"));
        }
    }

    /// Shifts a number of `bytes` bytes in A left by a constant. See `compute`.
    pub fn shift_left_clean(&mut self, count: u32, bytes: u64) {
        if !self.clean || matches!(bytes, 1 | 8) || count == 0 {
            let field = if bytes == 1 { "B" } else { "W" };
            let width = self.state.regs[Reg::A as usize].width;
            self.shift_left_by(count, field);
            if bytes == 1 || count == 0 {
                self.assume_clean(Reg::A, width.max(bytes));
            }
            return;
        }
        let width = self.state.regs[Reg::A as usize].width;
        self.op(format_args!("P= {}", 2 * bytes - 1));
        self.shift_left_by(count, "WP");
        self.op("P= 0");
        self.assume_clean(Reg::A, width.max(bytes));
    }

    /// `A = A * C`, destroying B, C and the lowest status bits. Only the low
    /// `bytes` of the operands matter, and the rest of the result is 0.
    pub fn multiply(&mut self, bytes: u64) {
        self.call_shared(&format!("multiply{bytes}"), |out| {
            out.multiply_inline(bytes);
        });
        self.assume_clean(Reg::A, bytes);
    }

    fn multiply_inline(&mut self, bytes: u64) {
        let field = if bytes == 8 { "W" } else { "WP" };
        if bytes < 8 {
            self.op(format_args!("P= {}", 2 * bytes - 1));
        }
        let (again, end) = (self.new_label(), self.new_label());
        self.op(format_args!("B=A {field}"));
        self.op("A=0 W");
        self.label(&again);
        self.branch_if(&format!("?C=0 {field}"), &end);
        // Four bits at a time.
        self.op("ST=C");
        for bit in 0..4 {
            let skip = self.new_label();
            self.branch_if(&format!("?ST=0 {bit}"), &skip);
            self.op(format_args!("A=A+B {field}"));
            self.label(&skip);
            self.op(format_args!("B=B+B {field}"));
        }
        self.op(format_args!("CSR {field}"));
        self.op(format_args!("GOTO {again}"));
        self.label(&end);
        if bytes < 8 {
            self.op("P= 0");
        }
    }

    /// `A = A * C` for signed numbers of less than 8 bytes, without anything above them.
    /// Returns a test for whether that overflowed.
    pub fn multiply_signed(&mut self, bytes: u64) -> &'static str {
        self.call_shared(&format!("multiply_signed{bytes}"), |out| {
            let p = format!("P= {}", 2 * bytes - 1);
            let positive = out.new_label();
            // Extend both. D gets the sign bit, and keeps it.
            out.op("D=C W");
            out.const_c(1 << (8 * bytes - 1));
            out.ops(&[&p, "A=A+C WP", "P= 0", "A=A-C W", "CDEX W"]);
            out.ops(&[&p, "C=C+D WP", "P= 0", "C=C-D W"]);
            // Multiplying takes longer the more digits C has.
            out.ops(&["B=C W", "B=B+B W"]);
            out.op(format_args!("GONC {positive}"));
            out.ops(&["C=-C W", "A=-A W"]);
            out.label(&positive);
            out.multiply_inline(8);
            // The exact product, plus the sign bit, must be from 0 to twice that bit.
            out.ops(&["C=D W", "A=A+C W", "B=A W", "A=A-C W", "C=C+C W"]);
        });
        "?B>=C W"
    }

    /// `A = A * C` for 64 bits, and C = 1 if that overflowed, else 0. Destroys B,
    /// D, and R0 if `signed`.
    pub fn multiply_overflowing(&mut self, signed: bool) {
        let name = if signed { "signed" } else { "unsigned" };
        self.call_shared(&format!("multiply_overflowing_{name}"), |out| {
            if signed {
                // Multiply the absolute values. R0 gets the sign of the result.
                out.op("R0=A");
                out.xor_field("S");
                out.op("AR0EX");
                out.negate_if(Reg::A, Reg::A);
                out.negate_if(Reg::C, Reg::C);
            }
            out.count_overflows();
            if signed {
                let [positive, overflow, fine] = [(); 3].map(|()| out.new_label());
                out.ops(&["C=R0", "C=C+C W"]);
                out.op(format_args!("GONC {positive}"));
                out.op("A=-A W");
                out.branch_if("?A=0 W", &fine);
                out.ops(&["C=A W", "C=C+C W"]);
                out.op(format_args!("GONC {overflow}"));
                out.op(format_args!("GOTO {fine}"));
                out.label(&positive);
                out.ops(&["C=A W", "C=C+C W"]);
                out.op(format_args!("GONC {fine}"));
                out.label(&overflow);
                out.op("D=D+1 B");
                out.label(&fine);
            }
            let end = out.new_label();
            out.op("C=0 W");
            out.branch_if("?D=0 B", &end);
            out.op("C=C+1 A");
            out.label(&end);
        });
        self.assume_clean(Reg::C, 1);
    }

    /// `A = A * C`, unsigned. The low byte of D is 0 if that did not overflow.
    fn count_overflows(&mut self) {
        let [ordered, again, skip, end] = [(); 4].map(|()| self.new_label());
        // The loop runs once for every bit of C, so that should be the smaller one.
        self.branch_if("?A>=C W", &ordered);
        self.op("ACEX W");
        self.label(&ordered);
        self.ops(&["B=A W", "A=0 W", "D=0 W"]);
        self.branch_if("?C=0 W", &end);
        self.label(&again);
        self.ops(&["SB=0", "CSRB"]);
        self.branch_if("?SB=0", &skip);
        self.op("A=A+B W");
        self.op(format_args!("GONC {skip}"));
        self.op("D=D+1 B");
        self.label(&skip);
        self.branch_if("?C=0 W", &end);
        // C is not 0, so B will be added again, at least once. If it loses a bit
        // here, that is an overflow. D counts up to 128 of them.
        self.op("B=B+B W");
        self.op(format_args!("GONC {again}"));
        self.op("D=D+1 B");
        self.op(format_args!("GOTO {again}"));
        self.label(&end);
    }

    /// `A = A op C` for unsigned numbers of `bytes` bytes, or the nearest limit if
    /// that overflows.
    pub fn saturating(&mut self, op: char, bytes: u64) {
        let clean = self.is_clean(Reg::A, bytes);
        let name = if op == '+' { "add" } else { "subtract" };
        self.call_shared(&format!("saturating_{name}{bytes}"), |out| {
            let end = out.new_label();
            out.op(format_args!("P= {}", 2 * bytes - 1));
            out.op(format_args!("A=A{op}C WP"));
            out.op(format_args!("GONC {end}"));
            out.op("A=0 WP");
            if op == '+' {
                out.op("A=A-1 WP");
            }
            out.label(&end);
            out.op("P= 0");
        });
        if clean {
            self.assume_clean(Reg::A, bytes);
        }
    }

    /// If C is not 0, a signed operation has overflowed. Then this replaces its
    /// wrapped result in A by the limit on the other side.
    pub fn saturate_signed(&mut self, bytes: u64) {
        let clean = self.is_clean(Reg::A, bytes);
        self.call_shared(&format!("saturate{bytes}"), |out| {
            let [end, lowest, flip] = [(); 3].map(|()| out.new_label());
            out.branch_if("?C=0 B", &end);
            out.op(format_args!("P= {}", 2 * bytes - 1));
            out.op("A=A+A WP");
            out.op(format_args!("GONC {lowest}"));
            out.ops(&["A=0 WP", "A=A-1 WP"]);
            out.op(format_args!("GOTO {flip}"));
            out.label(&lowest);
            out.op("A=0 WP");
            out.label(&flip);
            out.ops(&["LC(1) 8", "A=A+C P", "P= 0"]);
            out.label(&end);
        });
        if clean {
            self.assume_clean(Reg::A, bytes);
        }
    }

    /// Sets C to the bytes of A, a number of `bytes` bytes, in reverse order.
    /// Destroys A.
    pub fn swap_bytes(&mut self, bytes: u64) {
        // P counts up to 16, where it becomes 0 and sets carry.
        self.op(format_args!("P= {}", 16 - bytes));
        self.call_shared("swap_bytes", |out| {
            let again = out.new_label();
            out.op("C=0 W");
            out.label(&again);
            out.ops(&["CSL W", "CSL W", "C=A B", "ASR W", "ASR W", "P=P+1"]);
            out.op(format_args!("GONC {again}"));
        });
        self.assume_clean(Reg::C, bytes);
    }

    /// The same for bits. Destroys B, too.
    pub fn reverse_bits(&mut self, bytes: u64) {
        self.const_c(8 * bytes - 1);
        self.op("B=C B");
        self.call_shared("reverse_bits", |out| {
            let (again, skip) = (out.new_label(), out.new_label());
            out.op("C=0 W");
            out.label(&again);
            out.ops(&["C=C+C W", "SB=0", "ASRB"]);
            out.branch_if("?SB=0", &skip);
            out.op("C=C+1 B");
            out.label(&skip);
            out.op("B=B-1 B");
            out.op(format_args!("GONC {again}"));
        });
        self.assume_clean(Reg::C, bytes);
    }

    /// Sets C to the number of bits set in A, destroying A.
    pub fn count_ones(&mut self) {
        self.call_shared("count_ones", Self::count_ones_inline);
        self.assume_clean(Reg::C, 1);
    }

    fn count_ones_inline(&mut self) {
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
        self.const_c(8 * bytes);
        self.call_shared("leading_zeros", Self::leading_zeros_inline);
        self.assume_clean(Reg::C, 1);
    }

    fn leading_zeros_inline(&mut self) {
        let (again, end) = (self.new_label(), self.new_label());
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
        let clean = [Reg::A, Reg::C].map(|reg| self.is_clean(reg, bytes));
        self.call_shared(&format!("divide{bytes}"), |out| out.divide_inline(bytes));
        if clean == [true, true] {
            self.assume_clean(Reg::A, bytes);
            self.assume_clean(Reg::C, bytes);
        }
    }

    /// Shifts A left by the number of bits in B's low byte, which it destroys.
    pub fn shift_left(&mut self) {
        self.call_shared("shift_left", |out| out.shift_loop(&["A=A+A W"]));
    }

    /// The same to the right.
    pub fn shift_right(&mut self) {
        let width = self.state.regs[Reg::A as usize].width;
        self.call_shared("shift_right", |out| out.shift_loop(&["ASRB"]));
        self.assume_clean(Reg::A, width);
    }

    /// The same for a signed value whose sign bit has been flipped. C contains
    /// only that bit.
    pub fn shift_right_signed(&mut self) {
        self.call_shared("shift_right_signed", |out| {
            // Undo the flip by subtracting the sign bit's shifted position.
            out.op("D=C W");
            out.shift_loop(&["ASRB", "DSRB"]);
            out.ops(&["C=D W", "A=A-C W"]);
        });
    }

    fn shift_loop(&mut self, step: &[&str]) {
        let (again, end) = (self.new_label(), self.new_label());
        self.label(&again);
        self.op("B=B-1 B");
        self.op(format_args!("GOC {end}"));
        self.ops(step);
        self.op(format_args!("GOTO {again}"));
        self.label(&end);
    }

    fn divide_inline(&mut self, bytes: u64) {
        let [again, zero, subtract, next, large, end] = [(); 6].map(|()| self.new_label());
        let (skip, begin) = (self.new_label(), self.new_label());
        // Bits leave A at the top and enter the remainder in C, while quotient
        // bits enter A at the bottom.
        self.op("B=C W");
        (2 * bytes..16).for_each(|_| self.op("ASL W"));
        self.const_c(8 * bytes - 1);
        // Leading zeros would do nothing, so skip them.
        self.label(&skip);
        self.branch_if("?A#0 S", &begin);
        self.op("ASL W");
        (0..4).for_each(|_| self.op("C=C-1 B"));
        self.op(format_args!("GONC {skip}"));
        self.op("C=0 W");
        self.op(format_args!("GOTO {end}"));
        self.label(&begin);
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

    /// Sets C to 1 if `test` holds, else to 0. Keeps A.
    pub fn test_to_c(&mut self, test: &str) {
        // The jump goes to the next instruction, because all it is there for is
        // that tests set carry.
        let (next, end) = (self.new_label(), self.new_label());
        self.branch_if(test, &next);
        self.label_after_c(&next);
        self.op("C=0 W");
        self.carry_to_c(&end);
    }

    /// Adds carry to C, which is 0.
    pub fn carry_to_c(&mut self, end: &str) {
        self.op(format_args!("GONC {end}"));
        self.op("C=C+1 A");
        self.label_after_c(end);
        self.assume_clean(Reg::C, 1);
    }
}
