use saturn_asm::{Reg, link};
use saturn_sim::{Cpu, Trap};

/// Runs `body` as a function, after `setup`.
fn run(body: &str, setup: impl FnOnce(&mut Cpu)) -> Result<Cpu, Trap> {
    let program = link(&[&format!(".global main\n{body}")], &["main"], 0x1000).unwrap();
    let mut cpu = Cpu::default();
    cpu.load(&program);
    setup(&mut cpu);
    cpu.call(0x1000, 10_000).map(|()| cpu)
}

fn reg(cpu: &Cpu, r: Reg) -> u64 {
    cpu.regs[r as usize]
}

#[test]
fn arithmetic_stays_in_its_field() {
    let cpu = run(" P= 7\n A=A+C WP\n P= 0\n RTN", |cpu| {
        cpu.regs[0] = 0x1_FFFF_FFFF;
        cpu.regs[2] = 2;
    })
    .unwrap();
    assert_eq!((reg(&cpu, Reg::A), cpu.carry), (0x1_0000_0001, true));

    let cpu = run(" A=A-C B\n RTN", |cpu| {
        (cpu.regs[0], cpu.regs[2]) = (0x305, 6)
    })
    .unwrap();
    assert_eq!((reg(&cpu, Reg::A), cpu.carry), (0x3FF, true));
}

#[test]
fn carry_of_negate_and_complement() {
    let neg = |value| {
        let cpu = run(" C=-C W\n RTN", |cpu| cpu.regs[2] = value).unwrap();
        (reg(&cpu, Reg::C), cpu.carry)
    };
    assert_eq!(neg(0), (0, false));
    assert_eq!(neg(1), (u64::MAX, true));
    let cpu = run(" C=-C-1 A\n RTN", |cpu| cpu.carry = true).unwrap();
    assert_eq!((reg(&cpu, Reg::C), cpu.carry), (0xF_FFFF, false));
}

#[test]
fn loads_and_stores_are_little_endian() {
    let cpu = run(
        " D1=(5) #2000\n DAT1=C 8\n D1=D1+ 2\n A=DAT1 A\n RTN",
        |cpu| {
            cpu.regs[2] = 0x9_1234_5678;
            cpu.regs[0] = u64::MAX;
        },
    )
    .unwrap();
    assert_eq!(cpu.mem.read(0x2000, 9), 0x1234_5678);
    assert_eq!(reg(&cpu, Reg::A), 0xFFFF_FFFF_FFF2_3456);
}

#[test]
fn constants_load_at_p_and_wrap() {
    let cpu = run(" P= 15\n LC(2) #AB\n P= 0\n RTN", |_| ()).unwrap();
    assert_eq!(reg(&cpu, Reg::C), 0xB000_0000_0000_000A);
}

#[test]
fn right_shifts_set_the_sticky_bit() {
    let cpu = run(" ASRB\n RTN", |cpu| cpu.regs[0] = 6).unwrap();
    assert_eq!((reg(&cpu, Reg::A), cpu.hst), (3, 0));
    let cpu = run(" ASR W\n RTN", |cpu| cpu.regs[0] = 0x16).unwrap();
    assert_eq!((reg(&cpu, Reg::A), cpu.hst), (1, 2));
    // The bit stays set until it is cleared.
    let source = " ASRB\n ?SB=0\n RTNYES\n SB=0\n ?SB=0\n RTNYES\n A=0 A\n RTN";
    let cpu = run(source, |cpu| cpu.regs[0] = 3).unwrap();
    assert_eq!((reg(&cpu, Reg::A), cpu.hst), (1, 0));
}

#[test]
fn loops_and_counts_cycles() {
    // C=0 W is 19 and LC(2) 5. Each of the five rounds is 7 + 7; GONC takes 10
    // when taken, and 3 when C finally borrows. RTN is 9.
    let source = " C=0 W\n LC(2) 4\nagain:\n A=A+1 A\n C=C-1 A\n GONC again\n RTN";
    let cpu = run(source, |_| ()).unwrap();
    assert_eq!(reg(&cpu, Reg::A), 5);
    assert_eq!(cpu.cycles, 19 + 5 + 5 * (7 + 7) + 4 * 10 + 3 + 9);
}

#[test]
fn stops_on_what_compiled_code_must_not_do() {
    let trap = |body| run(body, |_| ()).err();
    assert_eq!(
        trap("again:\n GOSUB again"),
        Some(Trap::ReturnStackOverflow)
    );
    assert_eq!(trap(" C=RSTK\n RTN"), Some(Trap::ReturnStackUnderflow));
    assert_eq!(trap("again:\n GOTO again"), Some(Trap::CycleLimit));
    assert!(matches!(
        trap(" SETDEC\n RTN"),
        Some(Trap::Unimplemented(_))
    ));
}
#[test]
fn code_may_change_itself() {
    // P= 1, then RTN. The second time, the first instruction is P= 2.
    let mut cpu = Cpu::default();
    let write = |cpu: &mut Cpu, code: &[u8]| {
        for (addr, nibble) in (0x100..).zip(code) {
            cpu.mem.set_nibble(addr, *nibble);
        }
    };
    for p in [1, 2] {
        write(&mut cpu, &[2, p, 0, 1]);
        cpu.call(0x100, 1000).unwrap();
        assert_eq!(cpu.p, p);
    }
}
