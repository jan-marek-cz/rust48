//! The loader for the HP 48, with programs in assembly.

use saturn_asm::hp48::{self, Memory};
use saturn_sim::hp48::{MAX_RETURN_LEVELS, Outcome, object, run};

const LIMIT: u64 = 10_000_000;

/// Sets the output to "Hi", with the help of every kind of address, and calls
/// something that is far away.
const HI: &str = "
.global main
 C=RSTK
 DAT1=C A
* The program and the stack must be aligned to 4 bytes.
 CD1EX
 D1=C
 A=C A
 LC(5) text
 C=C!A A
 LA(5) #7
 C=C&A A
 ?C=0 A
 GOYES aligned
 NIBHEX 0E80
aligned:
 .call far
 D0=(5) pointer
 C=DAT0 A
 C=C+C A
 D0=C
 C=DAT0 8
 R0=C
 .loadpointer __hp48_state+8
 C=C+C A
 D0=C
 C=DAT0 A
 C=C+C A
 D0=C
 C=R0
 DAT0=C 4
 D0=(5) __hp48_state+32
 C=DAT0 A
 C=C+1 A
 C=C+1 A
 DAT0=C A
 C=DAT1 A
 RSTK=C
 RTN
 BSS 1000
 GOSBVL far
 BSS 40000
.global far
 RTN
.global pointer
 .align 4
 .pointer text
.global text
 .align 4
 NIBHEX 84960000
.global __hp48_panicked
 CD1EX
 LA(5) #7
 C=C&A A
 ?C#0 A
 GOYES wrong
 C=0 W
 C=P 0
 D0=(5) __hp48_state+32
 DAT0=C 8
 .jump __hp48_exit
wrong:
 NIBHEX 0E80";

#[test]
fn programs_run_at_any_address() {
    let nibbles = hp48::object(&[HI], Memory::default()).unwrap();
    for address in 0x81000..0x81020 {
        let run = run(&nibbles, address, LIMIT).unwrap();
        assert_eq!(run.outcome, Outcome::Output("Hi".into()));
        assert!(run.return_levels <= MAX_RETURN_LEVELS);
    }
}

#[test]
fn files_contain_the_object() {
    let nibbles = hp48::object(&[HI], Memory::default()).unwrap();
    let file = hp48::file(&nibbles);
    assert!(file.starts_with(b"HPHP48-"));
    // DOCOL, lowest nibble first.
    assert_eq!(file[8..10], [0x9D, 0x2D]);
    assert_eq!(object(&file).unwrap()[..nibbles.len()], nibbles);
    assert!(object(b"something else").is_err());
}

#[test]
fn panics_end_the_program() {
    // From inside a call, with D1 at an odd address.
    let source = HI.replace(".call far", "D1=D1- 5\n P= 3\n .call __ferrosat_panic");
    let nibbles = hp48::object(&[&source], Memory::default()).unwrap();
    let run = run(&nibbles, 0x81001, LIMIT).unwrap();
    assert_eq!(run.outcome, Outcome::Output(String::new()));
}

#[test]
fn too_little_memory_is_an_error() {
    let memory = Memory {
        stack: 100_000,
        output: 10,
    };
    let nibbles = hp48::object(&[HI], memory).unwrap();
    let run = run(&nibbles, 0x81000, LIMIT).unwrap();
    assert_eq!(run.outcome, Outcome::NoMemory);
}
