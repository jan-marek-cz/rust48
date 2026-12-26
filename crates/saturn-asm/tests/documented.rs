//! Checks the instruction tables against opcodes.txt, which was extracted
//! mechanically from HP's manual and does not share anything with `inst.rs`.

use std::collections::HashMap;

use saturn_asm::{Field, Inst, parse_inst};

/// Documented, but deliberately not implemented yet.
fn left_out(mnemonic: &str) -> bool {
    let contains = ["+CON", "-CON", ".F", "BIT=", "=HEX", "BUSC"];
    contains.iter().any(|s| mnemonic.contains(s))
        || [
            "?HS=0", "?MP=0", "?SB=0", "?SR=0", "?XM=0", "NOP3", "NOP4", "NOP5",
        ]
        .contains(&mnemonic)
}

fn to_hex(nibs: &[u8]) -> String {
    nibs.iter().map(|n| format!("{n:X}")).collect()
}

/// Concrete cases for one documented row: source text, opcode, field width.
fn expand(mnemonic: &str, operand: &str, opcode: &str) -> Vec<(String, String, u32)> {
    let code = |f: Field| if f == Field::A { 0xF } else { f as u32 };
    let width = |f: Field| f.span(0).1;
    let opcode = opcode.trim_end_matches('y');
    match operand {
        "-" => vec![(mnemonic.to_owned(), opcode.to_owned(), 0)],
        "A" | "B" | "W" => {
            let field = Field::ALL
                .into_iter()
                .find(|f| format!("{f:?}") == operand)
                .unwrap();
            vec![(
                format!("{mnemonic} {operand}"),
                opcode.to_owned(),
                width(field),
            )]
        }
        "fs" => Field::ALL
            .into_iter()
            // Field A has a row of its own, except where the code is "f".
            .filter(|f| *f != Field::A || opcode.contains('f'))
            .filter(|f| *f != Field::B || !mnemonic.contains("DAT"))
            .map(|f| {
                let opcode = opcode
                    .replace(['a', 'f'], &format!("{:X}", code(f)))
                    .replace('b', &format!("{:X}", code(f) + 8));
                (format!("{mnemonic} {f:?}"), opcode, width(f))
            })
            .collect(),
        "d" if opcode.contains('m') => (1..=16)
            .map(|n| {
                (
                    format!("{mnemonic} {n}"),
                    opcode.replace('m', &format!("{:X}", n - 1)),
                    n,
                )
            })
            .collect(),
        "d" => (0..=15)
            .map(|n| {
                (
                    format!("{mnemonic} {n}"),
                    opcode.replace('n', &format!("{n:X}")),
                    0,
                )
            })
            .collect(),
        "expr" => {
            // The digits are stored in reverse order.
            let digits = opcode.matches('n').count();
            let value = &"12345678"[..digits];
            let reversed: String = value.chars().rev().collect();
            let opcode = opcode.trim_end_matches('n').to_owned() + &reversed;
            vec![(format!("{mnemonic} #{value}"), opcode, 0)]
        }
        "label" => vec![],
        _ => panic!("unexpected operand {operand}"),
    }
}

#[test]
fn matches_the_manual() {
    let mut cases = 0;
    let mut forms = HashMap::new();
    for row in include_str!("opcodes.txt")
        .lines()
        .filter(|l| !l.starts_with('#'))
    {
        let row: Vec<&str> = row.split_whitespace().collect();
        let [mnemonic, operand, opcode, cycles] = row[..] else {
            panic!("bad row {row:?}")
        };
        if left_out(mnemonic) {
            continue;
        }
        for (text, opcode, d) in expand(mnemonic, operand, opcode) {
            let inst = parse_inst(&text).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(to_hex(&inst.encode()), opcode, "{text}");
            let nibs = inst.encode();
            assert_eq!(Inst::decode(&nibs), Some((inst, nibs.len())), "{text}");
            assert_eq!(parse_inst(&inst.to_string()), Ok(inst), "{text}");
            if let Some(other) = forms.insert(opcode.clone(), inst) {
                assert_eq!(other, inst, "{opcode} is ambiguous");
            }
            if cycles != "-" {
                let sum = |s: &str| s.parse().unwrap_or(d);
                let expected: u32 = cycles.split('+').map(sum).sum();
                assert_eq!(inst.cycles(0, true), expected, "cycles of {text}");
            }
            cases += 1;
        }
    }
    assert!(cases > 1500, "only {cases} cases were checked");
}

#[test]
fn everything_we_encode_is_documented() {
    let manual = include_str!("opcodes.txt");
    let documented: Vec<String> = manual
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| l.split_whitespace().collect::<Vec<_>>())
        .filter(|row| !left_out(row[0]))
        .flat_map(|row| expand(row[0], row[1], row[2]))
        .map(|case| case.1)
        .collect();
    for inst in Inst::enumerate() {
        let opcode = to_hex(&inst.encode());
        assert!(
            documented.contains(&opcode),
            "{inst} = {opcode} is not in the manual"
        );
    }
}
