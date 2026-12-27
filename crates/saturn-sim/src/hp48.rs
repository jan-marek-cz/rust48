//! Runs HP 48 objects without the calculator's ROM.
//!
//! This only imitates what programs made by `saturn-asm` use, as documented (see
//! docs/SOURCES.md), and is as unhelpful as that allows: routines leave garbage
//! in everything that they may change, and new memory is full of garbage. It
//! cannot show that the documentation is right.

use saturn_asm::hp48::{
    ADDR_ADISP, ADDR_ATTNFLG, ADDR_KEYBUFFER, ADDR_KEYSTATE, ATTNFLGCLR, CLR_DA1_IS_STAT,
    CLR_DAS_OK, DOCODE, DOCOL, DOCSTR, ERRJMP, ERRSET, ERRTRAP, FLUSHKEYS, GARBAGE, GET_TIME,
    GP_PUSH_A, HEADER, IRAM, MAKE_N, RECLAIMDISP, SAVPTR, SEMI, SHRINK, TURNMENUOFF,
};
use saturn_asm::{Ptr, Reg};

use crate::{Cpu, Trap};

/// How a program ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// It left this string on the stack.
    Output(String),
    /// "Insufficient Memory". The stack is as before.
    NoMemory,
}

pub struct Run {
    pub outcome: Outcome,
    pub cycles: u64,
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
    run_with_keys(object, address, limit, &[], &mut |_| ())
}

/// The same with events at the given cycles, in ascending order. Before each of
/// them, and at the end, `look` gets the display: 64 rows of 131 pixels.
pub fn run_with_keys(
    object: &[u8],
    address: u32,
    limit: u64,
    events: &[(u64, Event)],
    look: &mut dyn FnMut(&Display),
) -> Result<Run, Trap> {
    assert!(address >= PROGRAMS);
    let mut cpu = Cpu::default();
    for (at, nibble) in (address..).zip(object) {
        cpu.mem.set_nibble(at, *nibble);
    }
    // An odd address, because the calculator does not align objects either.
    let temporary = (address + object.len() as u32 + 0x100) | 1;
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
    let mut machine = Machine {
        cpu,
        rom: Rom {
            saved: None,
            temporary,
            string: None,
        },
        state: [0, DATA_STACK, return_stack, (DATA_STACK - return_stack) / 5],
        limit,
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
    machine.keys_flushed = true;

    let result = machine.secondary(address)?;
    // A file always has whole bytes.
    let end = result.unwrap_or(address);
    assert!(result.is_none() || end + 1 >= address + object.len() as u32);
    assert!(machine.keys_flushed, "RPL would execute the keys");
    assert_ne!(machine.display, DisplayState::Changed);
    let cpu = &machine.cpu;
    for (at, nibble) in (address..).zip(object) {
        assert_eq!(
            cpu.mem.nibble(at),
            *nibble,
            "the program changed its object"
        );
    }
    let outcome = if result.is_some() {
        Outcome::Output(machine.output())
    } else {
        Outcome::NoMemory
    };
    Ok(Run {
        outcome,
        cycles: machine.cpu.cycles,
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
    /// Of RPL, between objects: next object (unused), stack, return stack, free.
    state: [u32; 4],
    limit: u64,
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
    }

    fn code(&mut self, at: u32) -> Executed {
        // The length counts itself.
        let next = at + 5 + self.read(at + 5);
        assert!(!self.finished);
        self.state[0] = next;
        let state = self.state;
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
            let levels = cpu.rstk.depth();
            if cpu.pc >= RAM {
                self.return_levels = self.return_levels.max(levels);
                cpu.step()?;
                continue;
            }
            if !self.rom.call(cpu, state) {
                // An error drops everything that is running.
                assert_eq!(cpu.mem.read(DATA_STACK - 5, 5), 0);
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

        let cpu = &self.cpu;
        let (string, length) = self.rom.string.expect("the program must leave a string");
        assert_eq!(cpu.ptr(Ptr::D0), next + 5);
        assert_eq!(cpu.ptr(Ptr::D1), DATA_STACK - 5);
        assert_eq!(cpu.mem.read(DATA_STACK - 5, 5), string.into());
        assert_eq!(get(cpu, Reg::B), state[2] + length + 16);
        assert_eq!(
            get(cpu, Reg::D),
            (DATA_STACK - state[2] - length - 16) / 5 - 1
        );
        assert_eq!(cpu.p, 0);
        Ok(Some(next))
    }

    /// The text in the string that the program left.
    fn output(&self) -> String {
        let (string, length) = self.rom.string.expect("the program must leave a string");
        assert!(length.is_multiple_of(2));
        let byte = |i| self.cpu.mem.read(string + 10 + 2 * i, 2) as u8;
        let bytes: Vec<u8> = (0..length / 2).map(byte).collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

struct Rom {
    /// The state of RPL while it is not in the registers.
    saved: Option<[u32; 4]>,
    /// The end of the temporary objects.
    temporary: u32,
    /// The last of these, and the length of its body.
    string: Option<(u32, u32)>,
}

impl Rom {
    /// Imitates the routine at the program counter. Returns false for an error.
    fn call(&mut self, cpu: &mut Cpu, initial: [u32; 4]) -> bool {
        assert_eq!(cpu.p, 0, "ROM routines expect P = 0");
        let all = [Reg::A, Reg::B, Reg::C, Reg::D];
        match cpu.pc {
            SAVPTR => {
                let state = [
                    cpu.ptr(Ptr::D0),
                    cpu.ptr(Ptr::D1),
                    get(cpu, Reg::B),
                    get(cpu, Reg::D),
                ];
                assert_eq!(state, initial, "the state of RPL was lost");
                self.saved = Some(state);
                spoil(cpu, &[Reg::C, Reg::D], &[Ptr::D0]);
            }
            MAKE_N => {
                let saved = self.saved.as_mut().expect("SAVPTR comes first");
                let length = get(cpu, Reg::C);
                // The prolog, the length, and what the system adds.
                let size = length + 16;
                // It must also be possible to push the address.
                if size + 5 > DATA_STACK - saved[2] {
                    return false;
                }
                let string = self.temporary;
                // Some more, which belongs to others.
                for at in string..string + size + CANARY {
                    cpu.mem.set_nibble(at, garbage(at));
                }
                cpu.mem.write(string, 5, DOCSTR.into());
                cpu.mem.write(string + 5, 5, u64::from(length) + 5);
                self.temporary += size;
                self.string = Some((string, length));
                saved[2] += size;
                saved[3] = (DATA_STACK - saved[2]) / 5;
                spoil(cpu, &all, &[Ptr::D1]);
                cpu.scratch[0] = GARBAGE_WORD & !0xF_FFFF | u64::from(string);
                cpu.ptrs[Ptr::D0 as usize] = string + 10;
                cpu.p = 7;
            }
            SHRINK => {
                let saved = self.saved.as_mut().expect("SAVPTR comes first");
                let (string, length) = self.string.as_mut().expect("there is no string");
                assert_eq!(cpu.scratch[0] as u32 & 0xF_FFFF, *string);
                let tail = cpu.ptr(Ptr::D0);
                let old = *string + 10 + *length;
                for at in old..old + CANARY {
                    let nibble = cpu.mem.nibble(at);
                    assert_eq!(nibble, garbage(at), "the program wrote after its memory");
                }
                assert!((*string + 10..=old).contains(&tail));
                // Others use the memory from now on.
                (tail..old).for_each(|at| cpu.mem.set_nibble(at, 0xA));
                let less = old - tail;
                *length -= less;
                cpu.mem.write(*string + 5, 5, u64::from(*length) + 5);
                saved[2] -= less;
                saved[3] = (DATA_STACK - saved[2]) / 5;
                spoil(cpu, &all, &[Ptr::D0, Ptr::D1]);
            }
            GP_PUSH_A => {
                let state = self.saved.take().expect("SAVPTR comes first");
                let object = get(cpu, Reg::A);
                spoil(cpu, &all, &[]);
                cpu.ptrs = [state[0], state[1] - 5];
                cpu.mem.write(state[1] - 5, 5, object.into());
                set(cpu, Reg::B, state[2]);
                set(cpu, Reg::D, state[3] - 1);
            }
            GET_TIME => {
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
