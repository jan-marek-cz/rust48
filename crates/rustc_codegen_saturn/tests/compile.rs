//! Compiles fixtures with a real rustc and this backend, runs the result in the
//! simulator, and compares it with the same functions compiled for the host.

use std::env;
use std::fmt::Debug;
use std::panic::catch_unwind;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;

use saturn_asm::{Program, Ptr};
use saturn_sim::{Cpu, Trap};

#[path = "fixtures/calls.rs"]
mod calls;
#[path = "fixtures/integers.rs"]
mod integers;
#[path = "fixtures/milestone1.rs"]
mod milestone1;

const PANIC: &str = "__ferrosat_panic";
/// Stops the simulator with an illegal instruction (0E8x).
const RUNTIME: &str = ".global __ferrosat_panic\n GOVLNG #FFFF0";

/// A directory with `core` and the other libraries, compiled by this backend.
static LIBS: LazyLock<PathBuf> = LazyLock::new(|| {
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let sysroot = run(Command::new("rustc").args(["--print", "sysroot"]));
    let core = Path::new(sysroot.trim()).join("lib/rustlib/src/rust/library/core/src/lib.rs");
    run(rustc(&out)
        .args(["--crate-name=core", "--cap-lints=allow"])
        .arg(core));
    run(rustc(&out)
        .arg("--emit=metadata")
        .arg(fixture("compiler_builtins")));
    run(rustc(&out).arg(fixture("upstream")));
    out
});

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/{name}.rs"))
}

/// `rustc` configured for the Saturn target, writing to and linking from `dir`.
fn rustc(dir: &Path) -> Command {
    // Cargo puts the dylib in the profile directory, somewhere above this test.
    let exe = env::current_exe().unwrap();
    let backend = exe
        .ancestors()
        .map(|dir| dir.join("librustc_codegen_saturn.so"))
        .find(|path| path.exists())
        .expect("backend dylib not found");
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("targets/saturn-hp48-none.json");
    let mut cmd = Command::new("rustc");
    cmd.args([
        "-Zunstable-options",
        "-Zthreads=4",
        "--edition=2024",
        "--crate-type=rlib",
    ])
    .arg(format!("-Zcodegen-backend={}", backend.display()))
    .arg("--target")
    .arg(target)
    .arg("-L")
    .arg(dir)
    .current_dir(dir);
    cmd
}

fn run(cmd: &mut Command) -> String {
    let output = cmd.output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{cmd:?} failed:\n{stderr}");
    String::from_utf8(output.stdout).unwrap()
}

/// Compiles a fixture and links its functions `entries`.
fn compile(name: &str, entries: &[&str], overflow_checks: bool) -> Program {
    let asm = LIBS.join(format!("{name}-{overflow_checks}.s"));
    run(rustc(&LIBS)
        .args(["--emit=asm", "-Zcrate-attr=no_std", "-Copt-level=1"])
        .arg(format!("-Coverflow-checks={overflow_checks}"))
        .arg("-o")
        .arg(&asm)
        .arg(fixture(name)));
    let asm = std::fs::read_to_string(asm).unwrap();
    let mut entries = entries.to_vec();
    entries.push(PANIC);
    let core = std::fs::read(LIBS.join("libcore.rlib")).unwrap();
    let upstream = std::fs::read(LIBS.join("libupstream.rlib")).unwrap();
    let mut sources = saturn_asm::objects(&core).unwrap();
    sources.extend(saturn_asm::objects(&upstream).unwrap());
    sources.extend([&asm, RUNTIME]);
    saturn_asm::link(&sources, &entries, 0x10000).unwrap()
}

#[derive(Debug, PartialEq)]
enum Outcome {
    Returned(u64),
    Panicked,
}

struct Machine<'a> {
    program: &'a Program,
    cpu: Cpu,
}

impl<'a> Machine<'a> {
    fn new(program: &'a Program) -> Self {
        let mut cpu = Cpu::default();
        cpu.load(program);
        // An opcode that does not exist, where RUNTIME jumps on a panic.
        cpu.mem.write(0xFFFF0, 4, 0x08E0);
        (0x40000..0x80000).for_each(|addr| cpu.mem.set_nibble(addr, 0xA));
        Machine { program, cpu }
    }

    /// Calls a function whose arguments and result all have `bytes` bytes.
    fn call(&mut self, name: &str, args: &[u64], bytes: u64) -> Outcome {
        const STACK: u32 = 0x80000;
        let cpu = &mut self.cpu;
        // Nothing may depend on what registers and memory held before.
        cpu.regs = [0xDEAD_BEEF_DEAD_BEEF; 4];
        cpu.scratch = [0xDEAD_BEEF_DEAD_BEEF; 5];
        cpu.carry = true;
        cpu.p = 0;
        cpu.rstk = Default::default();
        (STACK - 0x400..STACK).for_each(|addr| cpu.mem.set_nibble(addr, 0xA));
        cpu.ptrs[Ptr::D1 as usize] = STACK;
        // The return value, then the arguments, below the stack pointer.
        let slot = 2 * bytes.next_multiple_of(4) as u32;
        for (i, arg) in (2..).zip(args) {
            cpu.mem.write(STACK - i * slot, 2 * bytes as u32, *arg);
        }
        match cpu.call(self.program.symbols[name], 1_000_000) {
            Ok(()) => {
                assert_eq!(
                    cpu.ptr(Ptr::D1),
                    STACK,
                    "{name} must restore the stack pointer"
                );
                assert_eq!(cpu.p, 0, "{name} must leave P at 0");
                assert_eq!(cpu.mem.read(STACK, 16), 0, "{name} wrote above its frame");
                Outcome::Returned(cpu.mem.read(STACK - slot, 2 * bytes as u32))
            }
            Err(Trap::IllegalInstruction) if cpu.pc == 0xFFFF0 => Outcome::Panicked,
            Err(trap) => panic!("{name}{args:X?} stopped at {:05X}: {trap:?}", cpu.pc),
        }
    }
}

/// xorshift64: reproducible "random" inputs.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

#[test]
fn milestone1() {
    for checks in [true, false] {
        let program = compile("milestone1", &["add", "sum_to"], checks);
        let mut machine = Machine::new(&program);
        let mut add = |a: u32, b: u32| machine.call("add", &[a.into(), b.into()], 4);
        assert_eq!(add(2, 3), Outcome::Returned(milestone1::add(2, 3).into()));
        assert_eq!(add(u32::MAX, 0), Outcome::Returned(u32::MAX.into()));
        let wrapped = if checks {
            Outcome::Panicked
        } else {
            Outcome::Returned(1)
        };
        assert_eq!(add(u32::MAX, 2), wrapped);
        for n in [0, 1, 2, 10, 100] {
            let expected = Outcome::Returned(milestone1::sum_to(n).into());
            assert_eq!(
                machine.call("sum_to", &[n.into()], 4),
                expected,
                "sum_to({n})"
            );
        }
        let before = machine.cpu.cycles;
        machine.call("sum_to", &[100], 4);
        println!("overflow checks {checks}: sum_to(100) takes {} cycles", {
            machine.cpu.cycles - before
        });
    }
}

/// Checks every operation on one type. The test itself is built with overflow
/// checks, so the host panics exactly when checked Saturn code should.
macro_rules! check_type {
    ($machine:ident, $ty:ident, $unsigned:ident) => {{
        let mut random = Random(0x9E37_79B9_7F4A_7C15);
        let edges = [
            0,
            1,
            2,
            7,
            100,
            $ty::MIN,
            $ty::MAX,
            $ty::MAX / 2,
            !0,
            $ty::MAX - 1,
        ];
        let mut inputs: Vec<($ty, $ty)> =
            edges.iter().flat_map(|a| edges.map(|b| (*a, b))).collect();
        inputs.extend((0..100).map(|_| (random.next() as $ty, random.next() as $ty)));
        for (name, host) in integers::$ty::ALL {
            for &(a, b) in &inputs {
                let expected = match catch_unwind(|| host(a, b)) {
                    Ok(value) => Outcome::Returned(value as $unsigned as u64),
                    Err(_) => Outcome::Panicked,
                };
                let args = [a as $unsigned as u64, b as $unsigned as u64];
                let actual = $machine.call(name, &args, size_of::<$ty>() as u64);
                assert_eq!(actual, expected, "{name}({a}, {b})");
            }
        }
    }};
}

fn names<T: Debug>(all: &[(&'static str, T)]) -> Vec<&'static str> {
    all.iter().map(|(name, _)| *name).collect()
}

#[test]
fn integers_match_the_host() {
    std::panic::set_hook(Box::new(|info| {
        // Overflow in the host's version of a fixture is expected.
        if !info
            .location()
            .is_some_and(|l| l.file().contains("fixtures"))
        {
            eprintln!("{info}");
        }
    }));
    let mut entries = vec!["large_frame"];
    entries.extend(names(integers::u8::ALL));
    entries.extend(names(integers::i8::ALL));
    entries.extend(names(integers::u16::ALL));
    entries.extend(names(integers::i16::ALL));
    entries.extend(names(integers::u32::ALL));
    entries.extend(names(integers::i32::ALL));
    entries.extend(names(integers::u64::ALL));
    entries.extend(names(integers::i64::ALL));
    let program = compile("integers", &entries, true);
    let mut machine = Machine::new(&program);
    check_type!(machine, u8, u8);
    check_type!(machine, i8, u8);
    check_type!(machine, u16, u16);
    check_type!(machine, i16, u16);
    check_type!(machine, u32, u32);
    check_type!(machine, i32, u32);
    check_type!(machine, u64, u64);
    check_type!(machine, i64, u64);

    let mut random = Random(42);
    for _ in 0..100 {
        let (a, b) = (random.next() as u32, random.next() as u32);
        let expected = Outcome::Returned(integers::large_frame(a, b).into());
        assert_eq!(
            machine.call("large_frame", &[a.into(), b.into()], 4),
            expected
        );
    }
}

#[test]
fn calls_match_the_host() {
    type Function = (&'static str, fn(u32, u32) -> u32);
    let functions: [Function; 6] = [
        ("mixed_sizes", calls::mixed_sizes),
        ("generics", calls::generics),
        ("pointers", calls::pointers),
        ("from_core", calls::from_core),
        ("large_caller", calls::large_caller),
        ("mutual", |a, b| calls::mutual(a % 40, b % 40)),
    ];
    let mut entries = names(&functions);
    entries.extend(["depth", "fibonacci"]);
    let program = compile("calls", &entries, true);
    let mut machine = Machine::new(&program);
    let mut check = |name, host: fn(u32, u32) -> u32, a: u32, b: u32| {
        let expected = Outcome::Returned(host(a, b).into());
        assert_eq!(
            machine.call(name, &[a.into(), b.into()], 4),
            expected,
            "{name}({a}, {b})"
        );
    };

    let mut random = Random(7);
    let mut inputs = vec![(0, 0), (1, 0), (0, 1), (u32::MAX, 0), (0, u32::MAX), (5, 5)];
    inputs.extend((0..100).map(|_| (random.next() as u32, random.next() as u32)));
    for (name, host) in functions {
        for &(a, b) in &inputs {
            let (a, b) = if name == "mutual" {
                (a % 40, b % 40)
            } else {
                (a, b)
            };
            check(name, host, a, b);
        }
    }
    for n in [0, 1, 7, 8, 9, 200] {
        check("depth", calls::depth, n, 5);
    }
    check("fibonacci", calls::fibonacci, 10, 0);
}

#[test]
fn calls_cross_crates() {
    let program = compile("downstream", &["cross"], true);
    let result = Machine::new(&program).call("cross", &[3, 5], 4);
    // scale(3, 5) = 3 * 16 + 5 - 1 = 52, and scale(52, 2) = 833.
    assert_eq!(result, Outcome::Returned(833));
}
