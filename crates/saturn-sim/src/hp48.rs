//! Runs HP 48 objects without the calculator's ROM.
//!
//! This only imitates what programs made by `saturn-asm` use, as documented (see
//! docs/SOURCES.md), and is as unhelpful as that allows: routines leave garbage
//! in everything that they may change, and new memory is full of garbage. It
//! cannot show that the documentation is right.

use saturn_asm::hp48::{
    ADDR_ADISP, ADDR_ATTNFLG, ADDR_KEYBUFFER, ADDR_KEYSTATE, ALLOW_INTR, ATTNFLGCLR,
    CLR_DA1_IS_STAT, CLR_DAS_OK, DEPTH, DISABLE_INTR, DOBINT, DOCMP, DOCODE, DOCOL, DOCSTR, DOHSTR,
    DOLIST, DOREAL, ERRJMP, ERRSET, ERRTRAP, FLUSHKEYS, GARBAGE, GET_TIME, GETPTR, GETTEMP,
    GP_PUSH_A, GPMEMERR, HEADER, IRAM, MAKE_N, POP_NUMBER, RECLAIMDISP, SAVPTR, SEMI, SHRINK,
    SKIPOB, TIMER1, TIMER1_CONTROL, TURNMENUOFF,
};
use saturn_asm::{Ptr, Reg};

use crate::{Cpu, Trap};

/// How a program ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// It left this string on the stack. This is also empty if it left none.
    Output(String),
    /// "Insufficient Memory". The stack is as before.
    NoMemory,
}

/// Something on the calculator's stack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Object {
    /// The lowest nibble is the first one in memory.
    Real(u64),
    /// The real and the imaginary part.
    Complex(u64, u64),
    /// A binary integer with up to 16 digits, the lowest first.
    Hex(Vec<u8>),
    Text(Vec<u8>),
    List(Vec<Object>),
    /// Of any other type that has a length, with the address of its prolog.
    Other(u32),
}

pub struct Run {
    pub outcome: Outcome,
    /// What is on the calculator's stack at the end. Level 1 is the last.
    pub stack: Vec<Object>,
    pub cycles: u64,
    /// How many of these the processor was asleep.
    pub asleep: u64,
    /// The most levels of the hardware return stack in use.
    pub return_levels: usize,
}

/// Interrupts need the other 3 of the 8 levels.
pub const MAX_RETURN_LEVELS: usize = 5;

/// The 128 KB of an HP 48G+ or GX start here.
const RAM: u32 = 0x80000;
const RAM_END: u32 = 0xC0000;
/// Where the data stack is, which grows down.
const DATA_STACK: u32 = RAM_END - 0x1000;
/// System variables, where an HP 48G has them.
const KEYSTATE: u32 = 0x8065C;
const KEYBUFFER: u32 = 0x80669;
const ADISP: u32 = 0x806D5;
const ATTNFLG: u32 = 0x807F7;
/// Programs can be anywhere from here on.
const PROGRAMS: u32 = 0x81000;
/// The graphics object with the text display. The system does not align it.
const ABUFF: u32 = DATA_STACK + 0x101;
/// Its contents, after the prolog, length, height and width.
const PIXELS: u32 = ABUFF + 20;
const DOGROB: u32 = 0x02B1E;

/// Of an HP 48G. Cycle counts are not checked against hardware yet.
pub const CYCLES_PER_SECOND: u64 = 4_000_000;
/// The system's clock when a program starts. The low 32 bits soon wrap.
const START_TICKS: u64 = 0x1_2345_FFFF_F000;

pub const ON: u8 = 45;
/// Which key each bit of the system's state of the keyboard belongs to, from the
/// lowest. There is no key 0.
#[rustfmt::skip]
const KEYSTATE_BITS: [u8; 49] = [
    // ON + SPC .   0 ' - 3        2 1 A right shift   * 6 5 4
    45, 49, 48, 47, 46, 13, 44, 43, 42, 41, 1, 40, 39, 38, 37, 36,
    // MTH, left shift, /, 9      8 7 SIN alpha       <= DEL EEX +/-
    7, 35, 34, 33, 32, 31, 19, 30, 29, 28, 27, 26,
    // ENTER 1/x y^x root         TAN COS right down  left EVAL STO NXT
    25, 24, 23, 22, 21, 20, 18, 17, 16, 15, 14, 12,
    // up VAR CST PRG             F E D C  B
    11, 10, 9, 8, 6, 5, 4, 3, 2,
];
/// The bits of `TIMER1_CONTROL`.
const OVER: u8 = 8;
const WAKE: u8 = 4;
const INTERRUPT: u8 = 2;
const RETURN_STACK_SIZE: u32 = 0x100;
/// How much is checked after the string.
const CANARY: u32 = 0x40;
const GARBAGE_WORD: u64 = 0xDEAD_BEEF_DEAD_BEEF;

/// The object in a file, one nibble per element.
pub fn object(file: &[u8]) -> Result<Vec<u8>, String> {
    let bytes = file
        .strip_prefix(HEADER)
        .ok_or("this is not an HP 48 binary file")?;
    Ok(bytes.iter().flat_map(|b| [b & 0xF, b >> 4]).collect())
}

/// What happens on the keyboard. Keys are numbered from 1 to 49, like in the
/// system: from left to right, then down.
#[derive(Clone, Copy, Debug)]
pub enum Event {
    Press(u8),
    Release(u8),
}

/// Runs an RPL program made by `saturn_asm::hp48::object`, which is stored at
/// `address`, for at most `limit` cycles.
///
/// # Panics
///
/// If it breaks a rule of the calculator.
pub fn run(object: &[u8], address: u32, limit: u64) -> Result<Run, Trap> {
    run_with(object, address, limit, &[], &[], &mut |_| ())
}

/// The same with objects on the stack, level 1 last, and with events at the given
/// cycles, in ascending order. Before each of them, and at the end, `look` gets the
/// display: 64 rows of 131 pixels.
pub fn run_with(
    object: &[u8],
    address: u32,
    limit: u64,
    stack: &[Object],
    events: &[(u64, Event)],
    look: &mut dyn FnMut(&Display),
) -> Result<Run, Trap> {
    assert!(address >= PROGRAMS);
    let mut cpu = Cpu::default();
    for (at, nibble) in (address..).zip(object) {
        cpu.mem.set_nibble(at, *nibble);
    }
    // An odd address, because the calculator does not align objects either.
    let mut temporary = (address + object.len() as u32 + 0x100) | 1;
    let mut top = DATA_STACK;
    for object in stack {
        top -= 5;
        cpu.mem.write(top, 5, temporary.into());
        temporary = store(&mut cpu, temporary, object) + 6;
    }
    let before: Vec<u8> = (address..temporary).map(|at| cpu.mem.nibble(at)).collect();
    let return_stack = temporary + RETURN_STACK_SIZE;
    let pointers = [
        (ADDR_ADISP, ADISP),
        (ADDR_KEYBUFFER, KEYBUFFER),
        (ADDR_ATTNFLG, ATTNFLG),
        // The highest nibble means nothing here, and the others nothing there.
        (ADDR_KEYSTATE, KEYSTATE ^ 0xF_0000),
        (IRAM, RAM | 0x5555),
    ];
    for (at, value) in pointers {
        cpu.mem.write(at, 5, value.into());
    }
    for (at, bits) in (SMALL_NUMBERS..).step_by(21).zip(small_numbers()) {
        store(&mut cpu, at, &Object::Real(bits));
    }
    let mut machine = Machine {
        cpu,
        rom: Rom {
            state: [0, top, return_stack, free(top, return_stack)],
            saved: false,
            temporary,
            string: None,
            canary: None,
            output: None,
            interrupts: true,
        },
        limit,
        asleep: 0,
        return_levels: 0,
        finished: false,
        events,
        held: Vec::new(),
        look,
        keys_flushed: true,
        display: DisplayState::Normal,
    };
    // Keys that were pressed before the program started.
    machine.press(1);
    machine.press(ON);
    machine.held.clear();
    machine.update_held();
    machine.keys_flushed = true;

    let result = machine.secondary(address)?;
    // A file always has whole bytes.
    let end = result.unwrap_or(address);
    assert!(result.is_none() || end + 1 >= address + object.len() as u32);
    assert!(machine.keys_flushed, "RPL would execute the keys");
    assert_ne!(machine.display, DisplayState::Changed);
    let cpu = &machine.cpu;
    for (at, nibble) in (address..).zip(&before) {
        let what = "the program changed an object that existed before";
        assert_eq!(cpu.mem.nibble(at), *nibble, "{what}");
    }
    let end = machine.rom.state[1];
    let addresses = (end..DATA_STACK).step_by(5).rev();
    let left: Vec<_> = addresses.map(|at| load(cpu, machine.read(at))).collect();
    let outcome = if result.is_none() {
        assert_eq!(left, stack, "after an error");
        Outcome::NoMemory
    } else if let Some(string) = machine.rom.output {
        assert_eq!(machine.read(end), string);
        let Some(Object::Text(text)) = left.last() else {
            panic!("the output is not a string");
        };
        Outcome::Output(String::from_utf8_lossy(text).into_owned())
    } else {
        Outcome::Output(String::new())
    };
    Ok(Run {
        outcome,
        stack: left,
        cycles: machine.cpu.cycles,
        asleep: machine.asleep,
        return_levels: machine.return_levels,
    })
}

/// `display[y][x]` is whether a pixel is dark.
pub type Display = [[bool; 131]; 64];

#[derive(Debug, PartialEq, Eq)]
enum DisplayState {
    /// The system is responsible for it.
    Normal,
    /// The program is, but it has not cleaned up.
    Changed,
}

struct Machine<'a> {
    cpu: Cpu,
    rom: Rom,
    limit: u64,
    asleep: u64,
    return_levels: usize,
    /// Whether the code object has run.
    finished: bool,
    events: &'a [(u64, Event)],
    held: Vec<u8>,
    look: &'a mut dyn FnMut(&Display),
    keys_flushed: bool,
    display: DisplayState,
}

/// What an RPL object did: the address after it, or nothing if there was an error.
type Executed = Result<Option<u32>, Trap>;

impl Machine<'_> {
    fn read(&self, address: u32) -> u32 {
        self.cpu.mem.read(address, 5) as u32
    }

    /// The address after an object, which is not run.
    fn skip(&self, at: u32) -> u32 {
        match self.read(at) {
            DOCOL => {
                let mut at = at + 5;
                while self.read(at) != SEMI {
                    at = self.skip(at);
                }
                at + 5
            }
            DOCODE => at + 5 + self.read(at + 5),
            _ => at + 5,
        }
    }

    fn secondary(&mut self, at: u32) -> Executed {
        assert_eq!(self.read(at), DOCOL);
        let mut at = at + 5;
        while self.read(at) != SEMI {
            let Some(next) = self.object(at)? else {
                return Ok(None);
            };
            at = next;
        }
        Ok(Some(at + 5))
    }

    fn object(&mut self, at: u32) -> Executed {
        match self.read(at) {
            DOCOL => return self.secondary(at),
            DOCODE => return self.code(at),
            ERRSET => {
                let trap = self.skip(at + 5);
                assert_eq!(self.read(trap), ERRTRAP);
                if self.object(at + 5)?.is_none() {
                    return self.object(trap + 5);
                }
                return Ok(Some(self.skip(trap + 5)));
            }
            ERRJMP => return Ok(None),
            GARBAGE => {}
            DEPTH => {
                let [_, top, ..] = self.rom.state;
                let depth = (DATA_STACK - top) / 5;
                let number = self.rom.allocate(&mut self.cpu, 10);
                self.cpu.mem.write(number, 5, DOBINT.into());
                self.cpu.mem.write(number + 5, 5, depth.into());
                self.rom.push(&mut self.cpu, number);
            }
            FLUSHKEYS => {
                self.cpu.mem.write(KEYBUFFER, 2, 0x33);
                self.keys_flushed = self.read(ATTNFLG) == 0;
            }
            ATTNFLGCLR => {
                self.cpu.mem.write(ATTNFLG, 5, 0);
                self.keys_flushed = self.cpu.mem.nibble(KEYBUFFER) == 3;
            }
            CLR_DA1_IS_STAT => {}
            RECLAIMDISP => self.make_display(56),
            TURNMENUOFF => {
                assert_eq!(self.display, DisplayState::Changed);
                self.make_display(64);
            }
            CLR_DAS_OK => self.display = DisplayState::Normal,
            word => panic!("{word:05X} is not a known RPL command"),
        }
        Ok(Some(at + 5))
    }

    fn make_display(&mut self, height: u64) {
        self.display = DisplayState::Changed;
        let mem = &mut self.cpu.mem;
        mem.write(ADISP, 5, ABUFF.into());
        let length = 34 * height;
        let header = [DOGROB.into(), length + 15, height, 131];
        for (at, value) in (ABUFF..).step_by(5).zip(header) {
            mem.write(at, 5, value);
        }
        let end = PIXELS + length as u32;
        (PIXELS..end).for_each(|at| mem.set_nibble(at, 0));
        (end..end + CANARY).for_each(|at| mem.set_nibble(at, garbage(at)));
    }

    fn look(&mut self) {
        if self.display == DisplayState::Changed {
            let mem = &self.cpu.mem;
            let pixel = |x: u32, y: u32| mem.nibble(PIXELS + 34 * y + x / 4) >> (x % 4) & 1 == 1;
            let row = |y| std::array::from_fn(|x| pixel(x as u32, y as u32));
            (self.look)(&std::array::from_fn(row));
        }
    }

    /// Like the interrupt handler, after it debounced the key.
    fn press(&mut self, key: u8) {
        self.held.push(key);
        self.update_held();
        self.keys_flushed = false;
        if key == ON {
            let count = self.cpu.mem.read(ATTNFLG, 5);
            self.cpu.mem.write(ATTNFLG, 5, count + 1);
            return;
        }
        let shift = |key: &u8| match *key {
            30 => 0x80,
            35 => 0x40,
            40 => 0xC0,
            _ => 0,
        };
        let shifts = self.held.iter().map(shift).fold(0, |a, b| a | b);
        let code = if shift(&key) != 0 {
            shift(&key)
        } else {
            shifts | key
        };
        let get = self.cpu.mem.nibble(KEYBUFFER);
        let put = self.cpu.mem.nibble(KEYBUFFER + 1);
        let next = (put + 1) % 16;
        // The calculator beeps if there is no space.
        if next != get {
            let at = KEYBUFFER + 2 + 2 * u32::from(put);
            self.cpu.mem.write(at, 2, code.into());
            self.cpu.mem.set_nibble(KEYBUFFER + 1, next);
        }
    }

    fn update_held(&mut self) {
        let held = |key: u8| self.held.contains(&key);
        let bits = KEYSTATE_BITS.iter().zip(0..);
        let state = bits.fold(0, |state, (key, bit)| {
            state | u64::from(*key != ON && held(*key)) << bit
        });
        self.cpu.mem.write(KEYSTATE, 13, state);
        // While a key is down, the system looks again and again. Otherwise it leaves the
        // timer alone, which keeps running.
        let control = if self.held.is_empty() {
            OVER
        } else {
            WAKE | INTERRUPT
        };
        self.cpu.mem.set_nibble(TIMER1_CONTROL, control);
        self.cpu.mem.set_nibble(TIMER1, 0);
    }

    /// Without interrupts. Returns when the timer or a key ends this.
    fn sleep(&mut self) -> u64 {
        let mem = &mut self.cpu.mem;
        let control = mem.nibble(TIMER1_CONTROL);
        let timer = mem.nibble(TIMER1);
        assert_eq!(control & (OVER | WAKE), WAKE, "nothing would wake it");
        if !self.held.is_empty() {
            assert_eq!(control & INTERRUPT, INTERRUPT, "the system needs that");
            assert_eq!(timer, 0, "the system would be late");
        }
        // It is over after 0, and the first step can come at once.
        let period = CYCLES_PER_SECOND / 16;
        let steps = self.cpu.cycles / period + 1 + u64::from(timer);
        mem.set_nibble(TIMER1_CONTROL, control | OVER);
        mem.set_nibble(TIMER1, 0xF);
        let is_key = |event: &&(u64, Event)| matches!(event.1, Event::Press(_));
        let key = self.events.iter().find(is_key);
        key.map_or(self.limit, |event| event.0).min(steps * period)
    }

    fn code(&mut self, at: u32) -> Executed {
        // The length counts itself.
        let next = at + 5 + self.read(at + 5);
        assert!(!self.finished);
        self.rom.state[0] = next;
        let state = self.rom.state;
        let cpu = &mut self.cpu;
        cpu.regs = [GARBAGE_WORD; 4];
        cpu.scratch = [GARBAGE_WORD; 5];
        // The state of RPL when it starts a code object.
        cpu.ptrs = [state[0], state[1]];
        set(cpu, Reg::B, state[2]);
        set(cpu, Reg::D, state[3]);
        cpu.pc = at + 10;
        // GPPushA leaves RPL's state in the registers, and RPL goes on with the next
        // object: here an object that is code itself, so it starts with the address
        // of what follows.
        let object = self.read(next);
        self.cpu.mem.write(object, 5, u64::from(object) + 5);

        while self.cpu.pc != object + 5 {
            if let Some(((cycle, event), rest)) = self.events.split_first()
                && self.rom.interrupts
                && self.cpu.cycles >= *cycle
            {
                self.look();
                self.events = rest;
                match *event {
                    Event::Press(key) => self.press(key),
                    Event::Release(key) => {
                        self.held.retain(|k| *k != key);
                        self.update_held();
                    }
                }
            }
            if self.cpu.cycles >= self.limit {
                self.look();
                return Err(Trap::CycleLimit);
            }
            let cpu = &mut self.cpu;
            // SHUTDN
            if cpu.pc >= RAM && cpu.mem.read(cpu.pc, 3) == 0x708 {
                assert_eq!(cpu.out & 0x1FF, 0x1FF, "some keys would not wake it");
                let end = if self.rom.interrupts {
                    self.events.first().map_or(self.limit, |event| event.0)
                } else {
                    self.sleep()
                };
                let cpu = &mut self.cpu;
                self.asleep += end.saturating_sub(cpu.cycles);
                cpu.cycles = cpu.cycles.max(end);
                cpu.pc += 3;
                continue;
            }
            let levels = cpu.rstk.depth();
            if cpu.pc >= RAM {
                self.return_levels = self.return_levels.max(levels);
                cpu.step()?;
                continue;
            }
            if cpu.pc == ALLOW_INTR {
                let control = cpu.mem.nibble(TIMER1_CONTROL);
                assert!(control & (WAKE | INTERRUPT) != WAKE, "it would wake again");
                if control & INTERRUPT != 0 {
                    self.update_held();
                }
            }
            let cpu = &mut self.cpu;
            if !self.rom.call(cpu) {
                // An error drops everything that is running.
                return Ok(None);
            }
        }
        self.finished = true;
        self.look();
        if self.display == DisplayState::Changed {
            let end = PIXELS + 34 * 64;
            for at in end..end + CANARY {
                assert_eq!(self.cpu.mem.nibble(at), garbage(at), "after the display");
            }
            assert_eq!(self.cpu.mem.read(PIXELS - 5, 5), 131, "before the display");
        }

        self.rom.check_canary(&self.cpu);
        self.rom.state[0] += 5;
        self.rom.check_registers(&self.cpu);
        assert_eq!(self.cpu.p, 0);
        assert!(self.rom.interrupts);
        assert!(!self.cpu.decimal, "RPL would crash");
        Ok(Some(next))
    }
}

/// How many pointers fit between the stacks.
fn free(top: u32, return_stack: u32) -> u32 {
    (top - return_stack) / 5
}

/// Where ROM has the numbers from 0 to 9, and after them those from -1 to -9.
const SMALL_NUMBERS: u32 = 0x2A2B4;

/// The numbers at `SMALL_NUMBERS`, in this order.
fn small_numbers() -> impl Iterator<Item = u64> {
    let positive = (0..10).map(|n| n << 56);
    positive.chain((1..10).map(|n| 9 << 60 | n << 56))
}

/// Writes an object, and returns the address after it.
fn store(cpu: &mut Cpu, at: u32, object: &Object) -> u32 {
    let mem = &mut cpu.mem;
    match object {
        Object::Real(value) => {
            mem.write(at, 5, DOREAL.into());
            mem.write(at + 5, 16, *value);
            at + 21
        }
        Object::Complex(real, imaginary) => {
            mem.write(at, 5, DOCMP.into());
            mem.write(at + 5, 16, *real);
            mem.write(at + 21, 16, *imaginary);
            at + 37
        }
        Object::Hex(digits) => {
            mem.write(at, 5, DOHSTR.into());
            mem.write(at + 5, 5, digits.len() as u64 + 5);
            (at + 10..)
                .zip(digits)
                .for_each(|(at, digit)| mem.set_nibble(at, *digit));
            at + 10 + digits.len() as u32
        }
        Object::Text(text) => {
            mem.write(at, 5, DOCSTR.into());
            mem.write(at + 5, 5, 2 * text.len() as u64 + 5);
            for (at, byte) in (at + 10..).step_by(2).zip(text) {
                mem.write(at, 2, u64::from(*byte));
            }
            at + 10 + 2 * text.len() as u32
        }
        Object::List(elements) => {
            mem.write(at, 5, DOLIST.into());
            let mut at = at + 5;
            for element in elements {
                let small = match element {
                    Object::Real(bits) => small_numbers().position(|small| small == *bits),
                    _ => None,
                };
                // Like the calculator does it, only the address of what is in ROM.
                at = if let Some(index) = small {
                    cpu.mem
                        .write(at, 5, u64::from(SMALL_NUMBERS) + 21 * index as u64);
                    at + 5
                } else {
                    store(cpu, at, element)
                };
            }
            cpu.mem.write(at, 5, SEMI.into());
            at + 5
        }
        Object::Other(prolog) => {
            mem.write(at, 5, u64::from(*prolog));
            mem.write(at + 5, 5, 5);
            at + 10
        }
    }
}

fn load(cpu: &Cpu, at: u32) -> Object {
    load_with_end(cpu, at).0
}

/// Also returns the address after the object.
fn load_with_end(cpu: &Cpu, at: u32) -> (Object, u32) {
    let mem = &cpu.mem;
    let length = || mem.read(at + 5, 5) as u32 - 5;
    match mem.read(at, 5) as u32 {
        DOREAL => (Object::Real(mem.read(at + 5, 16)), at + 21),
        DOCMP => {
            let [real, imaginary] = [at + 5, at + 21].map(|at| mem.read(at, 16));
            (Object::Complex(real, imaginary), at + 37)
        }
        DOHSTR => {
            let end = at + 10 + length();
            (
                Object::Hex((at + 10..end).map(|at| mem.nibble(at)).collect()),
                end,
            )
        }
        DOCSTR => {
            let end = at + 10 + length();
            assert!(length().is_multiple_of(2));
            let bytes = (at + 10..end).step_by(2);
            (
                Object::Text(bytes.map(|at| mem.read(at, 2) as u8).collect()),
                end,
            )
        }
        DOLIST => {
            let mut elements = Vec::new();
            let mut at = at + 5;
            loop {
                let first = mem.read(at, 5) as u32;
                if first == SEMI {
                    return (Object::List(elements), at + 5);
                }
                let numbers = SMALL_NUMBERS..SMALL_NUMBERS + 19 * 21;
                let element;
                (element, at) = if numbers.contains(&first) {
                    (load(cpu, first), at + 5)
                } else {
                    load_with_end(cpu, at)
                };
                elements.push(element);
            }
        }
        prolog => {
            // Those that tests use have a length.
            assert_eq!(
                length(),
                0,
                "an object at {at:05X} with the prolog {prolog:05X}"
            );
            (Object::Other(prolog), at + 10)
        }
    }
}

struct Rom {
    /// Of RPL: next object, stack, return stack, free.
    state: [u32; 4],
    /// Whether that is in memory.
    saved: bool,
    /// The end of the temporary objects.
    temporary: u32,
    /// The string that MAKE$N made, and the length of its body.
    string: Option<(u32, u32)>,
    /// Garbage after it, which the program must not change.
    canary: Option<u32>,
    /// The string on level 1, if the program put one there.
    output: Option<u32>,
    interrupts: bool,
}

impl Rom {
    /// Makes room for an object. The system adds 6 nibbles.
    fn allocate(&mut self, cpu: &mut Cpu, size: u32) -> u32 {
        let start = self.temporary;
        for at in start..start + size + 6 + CANARY {
            cpu.mem.set_nibble(at, garbage(at));
        }
        self.temporary += size + 6;
        self.state[2] += size + 6;
        self.count_free();
        start
    }

    fn count_free(&mut self) {
        self.state[3] = free(self.state[1], self.state[2]);
    }

    fn push(&mut self, cpu: &mut Cpu, object: u32) {
        self.state[1] -= 5;
        self.count_free();
        cpu.mem.write(self.state[1], 5, object.into());
    }

    fn check_canary(&mut self, cpu: &Cpu) {
        if let Some(start) = self.canary.take() {
            for at in start..start + CANARY {
                let what = "the program wrote after its memory";
                assert_eq!(cpu.mem.nibble(at), garbage(at), "{what}");
            }
        }
    }

    fn load_registers(&self, cpu: &mut Cpu) {
        cpu.ptrs = [self.state[0], self.state[1]];
        set(cpu, Reg::B, self.state[2]);
        set(cpu, Reg::D, self.state[3]);
    }

    fn check_registers(&self, cpu: &Cpu) {
        let registers = [
            cpu.ptr(Ptr::D0),
            cpu.ptr(Ptr::D1),
            get(cpu, Reg::B),
            get(cpu, Reg::D),
        ];
        assert_eq!(registers, self.state, "the state of RPL is wrong");
    }

    /// Imitates the routine at the program counter. Returns false for an error.
    fn call(&mut self, cpu: &mut Cpu) -> bool {
        assert_eq!(cpu.p, 0, "ROM routines expect P = 0");
        assert!(!cpu.decimal, "ROM routines expect hexadecimal mode");
        let all = [Reg::A, Reg::B, Reg::C, Reg::D];
        match cpu.pc {
            SAVPTR => {
                // The program may drop objects.
                let top = cpu.ptr(Ptr::D1);
                assert!((self.state[1]..=DATA_STACK).contains(&top));
                assert!((top - self.state[1]).is_multiple_of(5));
                let dropped = (top - self.state[1]) / 5;
                self.state[1] = top;
                // Rounding must not matter.
                self.state[3] += dropped;
                self.check_registers(cpu);
                self.saved = true;
                spoil(cpu, &[Reg::C, Reg::D], &[Ptr::D0]);
            }
            GETPTR => {
                assert!(self.saved, "SAVPTR comes first");
                spoil(cpu, &[Reg::C], &[]);
                self.load_registers(cpu);
            }
            POP_NUMBER => {
                self.check_registers(cpu);
                let number = cpu.mem.read(self.state[1], 5) as u32;
                assert_eq!(cpu.mem.read(number, 5), DOBINT.into());
                let number = cpu.mem.read(number + 5, 5) as u32;
                self.state[1] += 5;
                self.state[3] += 1;
                spoil(cpu, &[Reg::C], &[]);
                self.load_registers(cpu);
                set(cpu, Reg::A, number);
            }
            SKIPOB => {
                assert!(cpu.rstk.depth() <= MAX_RETURN_LEVELS - 2);
                let end = load_with_end(cpu, cpu.ptr(Ptr::D0)).1;
                spoil(cpu, &[Reg::A, Reg::C], &[]);
                cpu.ptrs[Ptr::D0 as usize] = end;
                cpu.st ^= 2;
            }
            GPMEMERR => {
                assert!(self.saved, "SAVPTR comes first");
                return false;
            }
            GETTEMP => {
                assert!(self.saved, "SAVPTR comes first");
                // Only the loader calls this, at the end. If the program called `exit`
                // from a function, nobody needs what is on the return stack below.
                let back = cpu.rstk.pop();
                cpu.rstk = Default::default();
                cpu.rstk.push(back);
                self.check_canary(cpu);
                let size = get(cpu, Reg::C);
                let left = 5 * self.state[3];
                assert!(size + 11 <= left, "garbage collection moves the program");
                let object = self.allocate(cpu, size);
                spoil(cpu, &all, &[Ptr::D1]);
                cpu.ptrs[Ptr::D0 as usize] = object;
            }
            MAKE_N => {
                assert!(self.saved, "SAVPTR comes first");
                let length = get(cpu, Reg::C);
                // The prolog, the length, and what the system adds.
                let size = length + 16;
                // It must also be possible to push the address.
                if size + 5 > self.state[1] - self.state[2] {
                    return false;
                }
                let string = self.allocate(cpu, size - 6);
                cpu.mem.write(string, 5, DOCSTR.into());
                cpu.mem.write(string + 5, 5, u64::from(length) + 5);
                self.string = Some((string, length));
                self.canary = Some(string + 10 + length);
                spoil(cpu, &all, &[Ptr::D1]);
                cpu.scratch[0] = GARBAGE_WORD & !0xF_FFFF | u64::from(string);
                cpu.ptrs[Ptr::D0 as usize] = string + 10;
                cpu.p = 7;
            }
            SHRINK => {
                assert!(self.saved, "SAVPTR comes first");
                self.check_canary(cpu);
                let (string, length) = self.string.as_mut().expect("there is no string");
                assert_eq!(cpu.scratch[0] as u32 & 0xF_FFFF, *string);
                let tail = cpu.ptr(Ptr::D0);
                let old = *string + 10 + *length;
                assert!((*string + 10..=old).contains(&tail));
                // Others use the memory from now on.
                (tail..old).for_each(|at| cpu.mem.set_nibble(at, 0xA));
                let less = old - tail;
                *length -= less;
                cpu.mem.write(*string + 5, 5, u64::from(*length) + 5);
                self.state[2] -= less;
                self.count_free();
                spoil(cpu, &all, &[Ptr::D0, Ptr::D1]);
            }
            GP_PUSH_A => {
                assert!(self.saved, "SAVPTR comes first");
                let object = get(cpu, Reg::A);
                spoil(cpu, &all, &[]);
                self.push(cpu, object);
                let is_text = matches!(load(cpu, object), Object::Text(_));
                self.output = is_text.then_some(object);
                self.load_registers(cpu);
            }
            DISABLE_INTR | ALLOW_INTR => {
                let allow = cpu.pc == ALLOW_INTR;
                assert_ne!(self.interrupts, allow);
                assert!(cpu.rstk.depth() <= MAX_RETURN_LEVELS);
                self.interrupts = allow;
                cpu.regs[Reg::C as usize] ^= 0xF_FFFF;
            }
            GET_TIME => {
                assert!(self.interrupts, "it would allow them");
                // It needs three more, and then interrupts need their share.
                assert!(cpu.rstk.depth() <= MAX_RETURN_LEVELS - 3);
                cpu.cycles += 2000;
                let ticks = START_TICKS + cpu.cycles * 8192 / CYCLES_PER_SECOND;
                spoil(cpu, &all, &[Ptr::D1]);
                cpu.regs[Reg::C as usize] = GARBAGE_WORD & !(u64::MAX >> 12) | ticks;
                cpu.p = 7;
            }
            pc => panic!("jump to {pc:05X}, which is not a known ROM routine"),
        }
        cpu.carry = !cpu.carry;
        cpu.pc = cpu.rstk.pop();
        true
    }
}

fn garbage(address: u32) -> u8 {
    (address * 7 + 5) as u8 & 0xF
}

fn spoil(cpu: &mut Cpu, regs: &[Reg], ptrs: &[Ptr]) {
    for reg in regs {
        cpu.regs[*reg as usize] = GARBAGE_WORD;
    }
    for ptr in ptrs {
        cpu.ptrs[*ptr as usize] = GARBAGE_WORD as u32 & 0xF_FFFF;
    }
}

fn get(cpu: &Cpu, reg: Reg) -> u32 {
    cpu.regs[reg as usize] as u32 & 0xF_FFFF
}

/// Only the address field: the rest of the register is garbage.
fn set(cpu: &mut Cpu, reg: Reg, value: u32) {
    cpu.regs[reg as usize] = GARBAGE_WORD & !0xF_FFFF | u64::from(value);
}
