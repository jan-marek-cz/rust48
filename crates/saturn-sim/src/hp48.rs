//! Runs HP 48 objects without the calculator's ROM.
//!
//! This only imitates what the loader in `saturn-asm` uses, as documented (see
//! docs/SOURCES.md), and is as unhelpful as that allows: routines leave garbage
//! in everything that they may change, and new memory is full of garbage. It
//! cannot show that the documentation is right.

use saturn_asm::hp48::{
    DOCODE, DOCOL, DOCSTR, GARBAGE, GP_PUSH_A, HEADER, MAKE_N, SAVPTR, SEMI, SHRINK,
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

/// Runs an RPL program made by `saturn_asm::hp48::object`, which is stored at
/// `address`, for at most `limit` cycles.
///
/// # Panics
///
/// If it breaks a rule of the calculator.
pub fn run(object: &[u8], address: u32, limit: u64) -> Result<Run, Trap> {
    assert!(address >= RAM);
    let mut cpu = Cpu::default();
    for (at, nibble) in (address..).zip(object) {
        cpu.mem.set_nibble(at, *nibble);
    }
    let prologs = [DOCOL, GARBAGE, DOCODE];
    for (at, prolog) in (address..).step_by(5).zip(prologs) {
        assert_eq!(cpu.mem.read(at, 5), prolog.into());
    }
    // The length counts itself.
    let code = address + 20;
    let semi = address + 15 + cpu.mem.read(address + 15, 5) as u32;
    assert_eq!(cpu.mem.read(semi, 5), SEMI.into());
    // A file always has whole bytes.
    let end = semi + 5;
    assert!(end + 1 >= address + object.len() as u32);

    // An odd address, because the calculator does not align objects either.
    let temporary = (end + 0x100) | 1;
    let return_stack = temporary + RETURN_STACK_SIZE;
    let free = DATA_STACK - return_stack;
    cpu.regs = [GARBAGE_WORD; 4];
    cpu.scratch = [GARBAGE_WORD; 5];
    // The state of RPL when it starts a code object.
    let state = [semi, DATA_STACK, return_stack, free / 5];
    cpu.ptrs = [state[0], state[1]];
    set(&mut cpu, Reg::B, state[2]);
    set(&mut cpu, Reg::D, state[3]);
    cpu.pc = code;
    // An object that is code itself: it starts with the address of what follows.
    cpu.mem.write(SEMI, 5, u64::from(SEMI) + 5);

    let mut rom = Rom {
        saved: None,
        temporary,
        string: None,
    };
    let mut return_levels = 0;
    // GPPushA leaves RPL's state in the registers, and RPL goes on at SEMI.
    while cpu.pc != SEMI + 5 {
        if cpu.cycles >= limit {
            return Err(Trap::CycleLimit);
        }
        let levels = cpu.rstk.depth();
        if cpu.pc >= RAM {
            return_levels = return_levels.max(levels);
            cpu.step()?;
            continue;
        }
        if !rom.call(&mut cpu, state) {
            // An error drops everything that is running.
            assert_eq!(cpu.mem.read(DATA_STACK - 5, 5), 0);
            return Ok(Run {
                outcome: Outcome::NoMemory,
                cycles: cpu.cycles,
                return_levels,
            });
        }
    }

    let (string, length) = rom.string.expect("the program must leave a string");
    assert_eq!(cpu.ptr(Ptr::D0), semi + 5);
    assert_eq!(cpu.ptr(Ptr::D1), DATA_STACK - 5);
    assert_eq!(cpu.mem.read(DATA_STACK - 5, 5), string.into());
    assert_eq!(get(&cpu, Reg::B), return_stack + length + 16);
    assert_eq!(get(&cpu, Reg::D), (free - length - 16) / 5 - 1);
    assert_eq!(cpu.p, 0);
    for (at, nibble) in (address..).zip(object) {
        assert_eq!(
            cpu.mem.nibble(at),
            *nibble,
            "the program changed its object"
        );
    }
    assert!(length.is_multiple_of(2));
    let bytes = (0..length / 2).map(|i| cpu.mem.read(string + 10 + 2 * i, 2) as u8);
    let text = String::from_utf8_lossy(&bytes.collect::<Vec<_>>()).into_owned();
    Ok(Run {
        outcome: Outcome::Output(text),
        cycles: cpu.cycles,
        return_levels,
    })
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
