//! Makes objects for the HP 48 from programs.
//!
//! The sources of all addresses and formats are in docs/SOURCES.md.

use crate::{Relocation, link};

/// Entry points in ROM. HP promises that these stay the same in all versions.
pub const SAVPTR: u32 = 0x0679B;
pub const MAKE_N: u32 = 0x05B7D;
pub const SHRINK: u32 = 0x16671;
pub const GP_PUSH_A: u32 = 0x54266;
pub const GET_TIME: u32 = 0x0130E;
pub const DISABLE_INTR: u32 = 0x01115;
pub const ALLOW_INTR: u32 = 0x010E5;
pub const GETPTR: u32 = 0x067D2;
pub const POP_NUMBER: u32 = 0x06641;
pub const GETTEMP: u32 = 0x039BE;
pub const GPMEMERR: u32 = 0x065AA;
pub const SKIPOB: u32 = 0x03019;

/// Objects start with the address of their prolog.
pub const DOCOL: u32 = 0x02D9D;
pub const DOCODE: u32 = 0x02DCC;
pub const DOCSTR: u32 = 0x02A2C;
pub const DOBINT: u32 = 0x02911;
pub const DOREAL: u32 = 0x02933;
pub const DOCMP: u32 = 0x02977;
pub const DOHSTR: u32 = 0x02A4E;
pub const DOLIST: u32 = 0x02A74;
pub const SEMI: u32 = 0x0312B;
/// The RPL command that collects garbage.
pub const GARBAGE: u32 = 0x05F42;
/// Puts the number of objects on the stack there, as a DOBINT.
pub const DEPTH: u32 = 0x0314C;

// More RPL commands, for programs that use the display or keys.
/// Runs the next object. If that fails, the one after `ERRTRAP` runs.
pub const ERRSET: u32 = 0x04E5E;
pub const ERRTRAP: u32 = 0x04EB8;
/// Passes the error on.
pub const ERRJMP: u32 = 0x04ED1;
/// Forgets keys that were pressed, except ON.
pub const FLUSHKEYS: u32 = 0x00D71;
/// Forgets that ON was pressed.
pub const ATTNFLGCLR: u32 = 0x05068;
/// Stops the clock in the display.
pub const CLR_DA1_IS_STAT: u32 = 0x39531;
/// Shows the text display, clears it, and makes it 131 x 56 pixels.
pub const RECLAIMDISP: u32 = 0x130AC;
/// Removes the menu, and makes the text display 131 x 64 pixels.
pub const TURNMENUOFF: u32 = 0x4E2CF;
/// Lets the system draw everything again when the program ends.
pub const CLR_DAS_OK: u32 = 0x39144;

/// A nibble that counts down 16 times per second.
pub const TIMER1: u32 = 0x00137;
/// From the highest bit: it is over, that wakes the processor, that is an interrupt,
/// and an unknown one.
pub const TIMER1_CONTROL: u32 = 0x0012E;

/// Where ROM has the addresses of system variables, for all versions.
pub const ADDR_ADISP: u32 = 0x1265A + 2;
pub const ADDR_KEYBUFFER: u32 = 0x047DD + 2;
pub const ADDR_ATTNFLG: u32 = 0x4226A + 2;
/// Only the low four nibbles, the fifth is the one of `IRAM`.
pub const ADDR_KEYSTATE: u32 = 0x00D48 + 2;
/// Five nibbles, of which the highest is the highest of RAM addresses.
pub const IRAM: u32 = 0x0011F - 4;

/// Tells the calculator that a file is a binary object. It accepts any version in
/// place of the A.
pub const HEADER: &[u8; 8] = b"HPHP48-A";

const LOADER: &str = include_str!("hp48/loader.s");
/// The end of the loader, and what programs that use the stack have instead. They
/// also have more at its start and in the middle.
const EXIT: &str = include_str!("hp48/exit.s");
const STACK_EXIT: &str = include_str!("hp48/stack_exit.s");
const STACK_ENTER: &str = include_str!("hp48/stack_enter.s");
const STACK_NOTE: &str = include_str!("hp48/stack_note.s");
const RUNTIME: &str = include_str!("hp48/runtime.s");
const REAL: &str = include_str!("hp48/real.s");
/// The checks for stack overflow. They need `__hp48_state` and `__hp48_overflowed`.
pub const ENTER: &str = include_str!("hp48/enter.s");

/// Functions that need at most this many nibbles do not say so when they check the
/// stack, or do not check it if they call nothing.
pub const SMALL_FRAME: u32 = 128;
/// What the stack has below its limit: a small function can call another one.
const RESERVE: u32 = 2 * SMALL_FRAME;

/// How much memory a program gets, in bytes.
#[derive(Clone, Copy, Debug)]
pub struct Memory {
    pub stack: u32,
    /// The longest text that it can output.
    pub output: u32,
}

impl Default for Memory {
    fn default() -> Self {
        Memory {
            stack: 4096,
            output: 1024,
        }
    }
}

/// Links a program with a function `main`, and returns an RPL program that runs
/// it, one nibble per element. That leaves the output on the stack as a string. If
/// the program uses the stack itself, there is only a string if it is not empty.
pub fn object(sources: &[&str], memory: Memory) -> Result<Vec<u8>, String> {
    let runtime = replace(
        RUNTIME,
        &[
            ("{ADISP}", ADDR_ADISP),
            ("{KEYBUFFER}", ADDR_KEYBUFFER),
            ("{KEYSTATE}", ADDR_KEYSTATE),
            ("{ATTNFLG}", ADDR_ATTNFLG),
            ("{IRAM@}", IRAM),
            ("{GetTime++}", GET_TIME),
            ("{SKIPOB}", SKIPOB),
            ("{DisableIntr}", DISABLE_INTR),
            ("{AllowIntr}", ALLOW_INTR),
            ("{TIMERCTRL.1}", TIMER1_CONTROL),
            ("{TIMER1}", TIMER1),
        ],
    );
    let mut sources = sources.to_vec();
    sources.extend([&runtime, REAL, ENTER]);
    // The state must be there even if nothing refers to it.
    let program = link(&sources, &["__hp48_start", "__hp48_state"], 0)?;
    let state = program.symbols["__hp48_state"];
    let mut image = program.nibbles;
    let capacity = state as usize + 24;
    write(&mut image[capacity..capacity + 8], memory.output);
    let words = image.len().div_ceil(16);
    image.resize(16 * words, 0);

    let output = image.len() as u32;
    let limit = output + 2 * memory.output.next_multiple_of(4) + RESERVE;
    let end = limit + 2 * memory.stack.next_multiple_of(4);
    // Just below is where a function without a result finds its return address.
    let start = end - 8;
    for (name, address) in [("__hp48_stack_limit", limit), ("__hp48_stack_full", start)] {
        if let Some(at) = program.symbols.get(name) {
            // After the opcode of the first instruction. The loader relocates it.
            let at = *at as usize + 2;
            write(&mut image[at..at + 5], address);
        }
    }
    let stack = program.symbols.get("__hp48_stack").copied();
    // The large string, and room for all results: these come from the output buffer.
    // There they take at least 4 bytes and what they contain, and in memory less than
    // 1.5 times as much. The rest is for what the system adds.
    let room = end + 15 + 3 * memory.output + 100;
    let replacements = [
        ("{POP#}", POP_NUMBER),
        ("{GPMEMERR}", GPMEMERR),
        ("{GETPTR}", GETPTR),
        ("{GETTEMP}", GETTEMP),
        ("{DOCSTR}", DOCSTR),
        // The system counts in pointers.
        ("{room}", room.div_ceil(5)),
        ("{stack_state}", stack.unwrap_or(0)),
        // The distance can be negative.
        (
            "{from_state}",
            stack.unwrap_or(0).wrapping_sub(state) & 0xF_FFFF,
        ),
        ("{SAVPTR}", SAVPTR),
        ("{MAKE$N}", MAKE_N),
        ("{Shrink$}", SHRINK),
        ("{GPPushA}", GP_PUSH_A),
        // Up to 15 nibbles are for alignment.
        ("{total}", end + 15),
        ("{last_word}", words as u32 - 1),
        ("{state}", state),
        ("{output}", output),
        ("{stack}", start),
        ("{start}", program.symbols["__hp48_start"]),
    ];
    let [enter, note, exit] = match stack {
        Some(_) => [STACK_ENTER, STACK_NOTE, STACK_EXIT],
        None => ["", "", EXIT],
    };
    let loader = LOADER
        .replace("{enter stack}", enter)
        .replace("{note stack}", note)
        .replace("{exit}", exit);
    let loader = replace(&loader, &replacements);
    let mut code = link(&[&loader], &["loader"], 0)?.nibbles;
    code.extend(image);
    for bytes in [false, true] {
        table(&mut code, &program.relocations, bytes);
    }

    let has = |names: &[&str]| names.iter().any(|n| program.symbols.contains_key(*n));
    let mut before = Vec::new();
    let mut after = Vec::new();
    if has(&["__hp48_key", "__hp48_held", "__hp48_cancelled"]) {
        before.extend([FLUSHKEYS, ATTNFLGCLR]);
        after.extend([FLUSHKEYS, ATTNFLGCLR]);
    }
    if has(&["__hp48_show"]) {
        before.extend([CLR_DA1_IS_STAT, RECLAIMDISP, TURNMENUOFF]);
        after.push(CLR_DAS_OK);
    }
    // Makes room, and keeps MAKE$N from moving this program while it runs.
    before.push(GARBAGE);
    if stack.is_some() {
        before.push(DEPTH);
    }

    let mut object = Vec::new();
    let mut add = |values: &[u32]| values.iter().for_each(|v| push(&mut object, *v));
    let clean_up = !after.is_empty();
    if clean_up {
        add(&[DOCOL, ERRSET]);
    }
    add(&[DOCOL]);
    add(&before);
    add(&[DOCODE, code.len() as u32 + 5]);
    object.extend(code);
    let mut add = |values: &[u32]| values.iter().for_each(|v| push(&mut object, *v));
    add(&[SEMI]);
    if clean_up {
        add(&[ERRTRAP, DOCOL]);
        add(&after);
        add(&[ERRJMP, SEMI]);
        add(&after);
        add(&[SEMI]);
    }
    if object.len() >= 1 << 19 {
        return Err("the program is too large for an HP 48".into());
    }
    Ok(object)
}

/// The contents of a file to transfer to the calculator in binary mode.
pub fn file(object: &[u8]) -> Vec<u8> {
    let bytes = object
        .chunks(2)
        .map(|pair| pair[0] | pair.get(1).map_or(0, |high| high << 4));
    HEADER.iter().copied().chain(bytes).collect()
}

/// Fills in the numbers for names in braces.
fn replace(source: &str, replacements: &[(&str, u32)]) -> String {
    let mut source = source.to_owned();
    for (name, value) in replacements {
        source = source.replace(name, &format!("{value:X}"));
    }
    source
}

/// The table that `relocate` in the loader reads.
fn table(code: &mut Vec<u8>, relocations: &[Relocation], bytes: bool) {
    let mut last = 0;
    for relocation in relocations.iter().filter(|r| r.bytes == bytes) {
        let distance = relocation.at - last;
        assert_ne!(distance, 0, "the program starts with an address");
        last = relocation.at;
        if distance < 256 {
            code.extend([distance as u8 & 0xF, distance as u8 >> 4]);
        } else {
            code.extend([0, 0]);
            push(code, distance);
        }
    }
    code.extend([0; 7]);
}

/// Appends the five nibbles of an address.
fn push(nibbles: &mut Vec<u8>, value: u32) {
    let start = nibbles.len();
    nibbles.resize(start + 5, 0);
    write(&mut nibbles[start..], value);
}

fn write(nibbles: &mut [u8], value: u32) {
    for (i, nibble) in nibbles.iter_mut().enumerate() {
        *nibble = (value >> (4 * i)) as u8 & 0xF;
    }
}
