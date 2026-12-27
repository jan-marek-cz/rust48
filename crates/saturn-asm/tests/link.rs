use saturn_asm::link;

fn hex(source: &str) -> Result<String, String> {
    let program = link(&[source], &["main"], 0)?;
    Ok(program.nibbles.iter().map(|n| format!("{n:X}")).collect())
}

#[test]
fn offsets_follow_the_manual() {
    // NOP4 and NOP5 are documented as 6300 and 64000: GOTO +3, and GOTO +4
    // padded with one nibble. RTNYES and RTNC are offset 0.
    assert_eq!(
        hex(".global main\n GOTO next\nnext:\n RTN").unwrap(),
        "630001"
    );
    assert_eq!(
        hex(".global main\n ?A=0 A\n RTNYES\n RTNC").unwrap(),
        "8A800400"
    );
    // GOYES counts from its own offset, GOSUB from the next instruction.
    assert_eq!(
        hex(".global main\n ?A=0 A\n GOYES x\nx:\n RTN").unwrap(),
        "8A82001"
    );
    assert_eq!(hex(".global main\nx:\n GOSUB x").unwrap(), "7CFF");
    assert_eq!(hex(".global main\nx:\n GOLONG x").unwrap(), "8CEFFF");
}

#[test]
fn links_only_what_is_reachable() {
    let source = ".global unused\n GOLONG missing\n.global bad\n.unsupported floats\n\
                  .global main\n P= 1\n GOSUBL callee\n RTN\n.global callee\n RTN";
    let program = link(&[source], &["main"], 0x100).unwrap();
    let names: Vec<_> = program
        .symbols
        .iter()
        .map(|(n, a)| (n.as_str(), *a))
        .collect();
    assert_eq!(names, [("callee", 0x10A), ("main", 0x100)]);
}

#[test]
fn reports_errors() {
    let error = |source| hex(source).unwrap_err();
    let bad = ".global main\n GOLONG f\n.global f\n.unsupported floats are hard";
    assert_eq!(
        error(bad),
        "f, referenced by main, is not supported: floats are hard"
    );
    assert!(error(".global main\n GOTO nowhere").contains("undefined symbol nowhere"));
    assert!(error(".global main\n A=C-A W").contains("unknown instruction"));
    assert!(error(".global main\n ?A=0 W\n RTN").contains("must be used together"));
    let far = format!(".global main\n GOC end\n{}end:\n", " RTN\n".repeat(80));
    assert!(error(&far).contains("out of range"));
}

#[test]
fn local_symbols_belong_to_one_source() {
    let main = ".global main\n GOSUBL helper\n GOSUBL other\n RTN\n.local helper\n P= 1\n RTN";
    let other = ".global other\n GOSUBL helper\n RTN\n.local helper\n P= 2\n RTN";
    let program = link(&[main, other], &["main"], 0).unwrap();
    assert_eq!(program.symbols.len(), 2);
    let text: String = program.nibbles.iter().map(|n| format!("{n:X}")).collect();
    assert!(text.contains("2101") && text.contains("2201"), "{text}");

    let error = link(&[" .global main\n GOSUBL helper", other], &["main"], 0).unwrap_err();
    assert_eq!(error, "undefined symbol helper, referenced by main");
    assert_eq!(
        link(&[main, main], &["main"], 0).unwrap_err(),
        "duplicate symbol main"
    );
}

#[test]
fn reads_archives() {
    let header = |name: &str, size: usize| {
        format!("{name:<16}{:<12}{:<6}{:<6}{:<8}{size:<10}`\n", 0, 0, 0, 644)
    };
    let names = "a.long.member.name.rcgu.o/\n";
    let mut file = format!("!<arch>\n{}{names}\n", header("//", names.len()));
    file += &format!("{}meta\n\n", header("lib.rmeta/", 5));
    file += &format!("{}* long", header("/0", 6));
    file += &format!("{}* short", header("b.rcgu.o/", 7));
    assert_eq!(
        saturn_asm::objects(file.as_bytes()).unwrap(),
        ["* long", "* short"]
    );
    assert!(saturn_asm::objects(b"ELF").is_err());
    assert!(saturn_asm::objects(&file.as_bytes()[..file.len() - 1]).is_err());
}

#[test]
fn data_objects() {
    let source = ".global main\n LC(5) table+3\n RTN\n\
                  .local table\n.align 4\n NIBHEX 1F\n BSS 2\n .pointer main+1";
    // main is 9 nibbles long, so the table is moved from 0x109 to 0x110.
    let program = link(&[source], &["main"], 0x100).unwrap();
    let text: String = program.nibbles.iter().map(|n| format!("{n:X}")).collect();
    assert_eq!(
        text,
        "343110001".to_owned() + "0000000" + "1F" + "00" + "18000000"
    );

    let units = ".global main\n GOSUBL x\n.local x\n RTN\n.unit\n.local x\n RTN";
    assert!(link(&[units], &["main"], 0).is_ok());
}

#[test]
fn flexible_branches_take_the_shortest_form() {
    // How `.branch`, `.jump` and `.call` are encoded over `n` nibbles of data.
    let forms = |n: u32| {
        ["branch end ?A=0 W", "jump end", "call end"].map(|item| {
            let source = format!(".global main\n .{item}\n BSS {n}\nend:\n RTN");
            let code = hex(&source).unwrap();
            code[..code.len() - n as usize - 2].to_owned()
        })
    };
    // The offsets count from the 4th, 2nd and 5th nibble, as for GOYES and co.
    assert_eq!(
        forms(0),
        ["9782 0".replace(' ', ""), "".into(), "7000".into()]
    );
    assert_eq!(forms(125)[0], "978F7");
    assert_eq!(forms(126)[0], "97C60".to_owned() + "6180");
    assert_eq!(forms(2044)[1..], ["6FF7", "7CF7"]);
    assert_eq!(forms(2050)[1..], ["8C6080", "8E2080"]);
    assert_eq!(forms(0x9000)[1..], ["8D70090", "8F70090"]);
    let back = ".global main\nend:\n BSS 200\n .branch end ?A<C A\n RTN";
    assert!(hex(back).unwrap().ends_with("01"));
}

#[test]
fn shared_symbols_may_repeat() {
    let unit = ".shared helper\n RTN\n";
    let main = format!(".global main\n .call helper\n RTN\n{unit}");
    assert!(link(&[&main, unit], &["main"], 0).is_ok());
    let clash = ".global helper\n RTN";
    assert!(link(&[&main, clash], &["main"], 0).is_err());
}

#[test]
fn jumps_on_carry_reach_any_distance() {
    let jump = |test: &str, n: u32| {
        let source = format!(".global main\n .branch end {test}\n BSS {n}\nend:\n RTN");
        let code = hex(&source).unwrap();
        code[..code.len() - n as usize - 2].to_owned()
    };
    // The offset counts from the second nibble.
    assert_eq!(jump("GOC", 0), "420");
    assert_eq!(jump("GONC", 0), "520");
    assert_eq!(jump("GOC", 125), "4F7");
    // Skip a GOTO in the opposite case.
    assert_eq!(jump("GOC", 126), "5606180");
    assert_eq!(jump("GONC", 126), "4606180");
    assert!(hex(".global main\n .branch main GOTO\n RTN").is_err());
}

#[test]
fn equal_functions_are_folded_if_allowed() {
    let link = |first: &str, second: &str| {
        let source = format!(
            ".global main\n .call a\n .call b\n RTN\n\
             .global a\n{first}.global b\n{second}\
             .local c\n.foldable\n P= 1\n RTN\n.local d\n.foldable\n P= 1\n RTN\n\
             .local e\n.foldable\n P= 2\n RTN"
        );
        let program = link(&[&source], &["main"], 0).unwrap();
        (
            program.symbols["a"] == program.symbols["b"],
            program.nibbles.len(),
        )
    };
    // `c` and `d` are equal, which makes `a` and `b` equal too.
    let calls = |name| format!(".foldable\n .call {name}\n RTN\n");
    let (same, folded) = link(&calls("c"), &calls("d"));
    assert!(same);
    assert!(!link(&calls("c"), &calls("e")).0);
    // Variables that happen to start with the same value are not the same.
    let (same, separate) = link(" BSS 8\n", " BSS 8\n");
    assert!(!same);
    assert_eq!((folded, separate), (10 + 6 + 4, 10 + 16));
}

/// Moves a program that was linked at address 0.
fn relocate(program: &saturn_asm::Program, base: u32) -> Vec<u8> {
    let mut nibbles = program.nibbles.clone();
    for relocation in &program.relocations {
        let field = &mut nibbles[relocation.at as usize..][..5];
        let old = field.iter().rev().fold(0, |v, n| v << 4 | u32::from(*n));
        let new = old + if relocation.bytes { base / 2 } else { base };
        for (i, nibble) in field.iter_mut().enumerate() {
            *nibble = (new >> (4 * i)) as u8 & 0xF;
        }
    }
    nibbles
}

#[test]
fn relocated_programs_are_like_linked_ones() {
    let source = "
.global main
 GOSBVL far
 GOVLNG far
 D0=(5) data+1
 D1=(5) data
 LC(5) data+2
 LC(5) #12345
 GOVLNG #12345
 .loadpointer data+3
 .call far
 .jump far
 .branch far ?A=0 W
 .branch near ?A=0 W
near:
 GOTO near
 BSS 40000
.global data
 .align 4
 .pointer main+1
 .pointer far
.global far
 .call main
 RTN";
    let at = |origin| link(&[source], &["main"], origin).unwrap();
    let program = at(0);
    // 6 explicit, 4 far jumps and calls, 2 in the data.
    assert_eq!(program.relocations.len(), 12);
    assert!(program.relocations.is_sorted_by_key(|r| r.at));
    assert_eq!(relocate(&program, 0x80010), at(0x80010).nibbles);
}
