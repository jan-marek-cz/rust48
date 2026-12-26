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
    let source = ".global unused\n GOLONG missing\n.unsupported bad floats\n\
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
    let bad = ".global main\n GOLONG f\n.unsupported f floats are hard";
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
