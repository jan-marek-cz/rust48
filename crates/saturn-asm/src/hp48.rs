//! Makes objects for the HP 48 from programs.
//!
//! The sources of all addresses and formats are in docs/SOURCES.md.

use crate::{Relocation, link};

/// Entry points in ROM. HP promises that these stay the same in all versions.
pub const SAVPTR: u32 = 0x0679B;
pub const MAKE_N: u32 = 0x05B7D;
pub const SHRINK: u32 = 0x16671;
pub const GP_PUSH_A: u32 = 0x54266;

/// Objects start with the address of their prolog.
pub const DOCOL: u32 = 0x02D9D;
pub const DOCODE: u32 = 0x02DCC;
pub const DOCSTR: u32 = 0x02A2C;
pub const SEMI: u32 = 0x0312B;
/// The RPL command that collects garbage.
pub const GARBAGE: u32 = 0x05F42;

/// Tells the calculator that a file is a binary object. It accepts any version in
/// place of the A.
pub const HEADER: &[u8; 8] = b"HPHP48-A";

const LOADER: &str = include_str!("hp48/loader.s");
const RUNTIME: &str = include_str!("hp48/runtime.s");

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
/// it, one nibble per element. That leaves the output on the stack as a string.
pub fn object(sources: &[&str], memory: Memory) -> Result<Vec<u8>, String> {
    let mut sources = sources.to_vec();
    sources.push(RUNTIME);
    // The state must be there even if nothing refers to it.
    let program = link(&sources, &["__hp48_start", "__hp48_state"], 0)?;
    let state = program.symbols["__hp48_state"];
    let mut image = program.nibbles;
    let capacity = state as usize + 24;
    write(&mut image[capacity..capacity + 8], memory.output);
    let words = image.len().div_ceil(16);
    image.resize(16 * words, 0);

    let output = image.len() as u32;
    let end = output + 2 * (memory.output + memory.stack).next_multiple_of(4);
    let replacements = [
        ("{SAVPTR}", format!("#{SAVPTR:X}")),
        ("{MAKE$N}", format!("#{MAKE_N:X}")),
        ("{Shrink$}", format!("#{SHRINK:X}")),
        ("{GPPushA}", format!("#{GP_PUSH_A:X}")),
        // Up to 15 nibbles are for alignment.
        ("{total}", format!("{:X}", end + 15)),
        ("{last_word}", format!("{:X}", words - 1)),
        ("{state}", format!("{state:X}")),
        ("{output}", format!("{output:X}")),
        // Just below is where a function without a result finds its return address.
        ("{stack}", format!("{:X}", end - 8)),
        ("{start}", format!("{:X}", program.symbols["__hp48_start"])),
    ];
    let mut loader = LOADER.to_owned();
    for (name, value) in replacements {
        loader = loader.replace(name, &value);
    }
    let mut code = link(&[&loader], &["loader"], 0)?.nibbles;
    code.extend(image);
    for bytes in [false, true] {
        table(&mut code, &program.relocations, bytes);
    }

    let mut object = Vec::new();
    push(&mut object, DOCOL);
    // Makes room, and keeps MAKE$N from moving this program while it runs.
    push(&mut object, GARBAGE);
    push(&mut object, DOCODE);
    push(&mut object, code.len() as u32 + 5);
    object.extend(code);
    push(&mut object, SEMI);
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
