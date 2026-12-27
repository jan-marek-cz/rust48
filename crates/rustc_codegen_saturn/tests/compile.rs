//! Compiles fixtures with a real rustc and this backend, runs the result in the
//! simulator, and compares it with the same functions compiled for the host.

use std::env;
use std::fmt::Debug;
use std::panic::catch_unwind;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;

use saturn_asm::{Program, Ptr};
use saturn_sim::{Cpu, Trap, hp48};

#[path = "fixtures/abstractions.rs"]
mod abstractions;
#[path = "fixtures/calls.rs"]
mod calls;
#[path = "fixtures/integers.rs"]
mod integers;
#[path = "fixtures/loops.rs"]
mod loops;
#[path = "fixtures/memory.rs"]
mod memory;
#[path = "fixtures/milestone1.rs"]
mod milestone1;

const PANIC: &str = "__rust48_panic";
/// Stops the simulator with an illegal instruction (0E8x).
const RUNTIME: &str = ".global __rust48_panic\n GOVLNG #FFFF0\n\
                       .global __rust48_panic_in_core\n GOVLNG #FFFF0\n\
                       .global __hp48_overflowed\n GOVLNG #FFFF0\n\
                       .global __hp48_state\n BSS 8";

/// Directories with `core` and the other libraries, compiled by this backend.
static LIBS: LazyLock<PathBuf> = LazyLock::new(|| build_libs("debug", "0"));
/// The same, optimised: rustc then gives the backend quite different code.
static OPTIMISED: LazyLock<PathBuf> = LazyLock::new(|| build_libs("optimised", "2"));

/// The libraries and the optimisation level that go together.
const SETUPS: [(&LazyLock<PathBuf>, &str); 2] = [(&LIBS, "1"), (&OPTIMISED, "2")];

fn build_libs(name: &str, opt_level: &str) -> PathBuf {
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(&out).unwrap();
    let sysroot = run(Command::new("rustc").args(["--print", "sysroot"]));
    let core = Path::new(sysroot.trim()).join("lib/rustlib/src/rust/library/core/src/lib.rs");
    run(rustc(&out)
        .args(["--crate-name=core", "--cap-lints=allow"])
        .arg(format!("-Copt-level={opt_level}"))
        .arg(core));
    run(rustc(&out).arg(fixture("compiler_builtins")));
    run(rustc(&out).arg(fixture("upstream")));
    run(rustc(&out).arg(fixture("panic_handler")));
    out
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/{name}.rs"))
}

/// `rustc` configured for the Saturn target, writing to and linking from `dir`.
fn rustc(dir: &Path) -> Command {
    let mut cmd = rustc_for_programs(dir);
    cmd.arg("--crate-type=rlib");
    cmd
}

/// The same without a crate type.
fn rustc_for_programs(dir: &Path) -> Command {
    // Cargo puts the dylib in the profile directory, somewhere above this test.
    let exe = env::current_exe().unwrap();
    let backend = exe
        .ancestors()
        .map(|dir| dir.join("librustc_codegen_saturn.so"))
        .find(|path| path.exists())
        .expect("backend dylib not found");
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("targets/saturn-hp48-none.json");
    let mut cmd = Command::new("rustc");
    cmd.args(["-Zunstable-options", "-Zthreads=4", "--edition=2024"])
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
    compile_with(&LIBS, "1", name, entries, overflow_checks)
}

fn compile_with(
    libs: &Path,
    opt_level: &str,
    name: &str,
    entries: &[&str],
    overflow_checks: bool,
) -> Program {
    let asm = libs.join(format!("{name}-{overflow_checks}.s"));
    run(rustc(libs)
        .args(["--emit=asm", "-Zcrate-attr=no_std"])
        .arg(format!("-Copt-level={opt_level}"))
        .arg(format!("-Coverflow-checks={overflow_checks}"))
        .arg("-o")
        .arg(&asm)
        .arg(fixture(name)));
    let asm = std::fs::read_to_string(asm).unwrap();
    let mut entries = entries.to_vec();
    entries.push(PANIC);
    let libs = ["core", "upstream", "panic_handler"]
        .map(|name| std::fs::read(libs.join(format!("lib{name}.rlib"))).unwrap());
    let mut sources = vec![asm.as_str(), RUNTIME, saturn_asm::hp48::ENTER];
    for lib in &libs {
        sources.extend(saturn_asm::objects(lib).unwrap());
    }
    saturn_asm::link(&sources, &entries, 0x10000).unwrap()
}

type Function = (&'static str, fn(u32, u32) -> u32);

#[derive(Debug, PartialEq)]
enum Outcome {
    Returned(u64),
    Panicked,
}

/// Where the stack starts, growing down, and where it has to end.
const STACK: u32 = 0xF0000;
const STACK_END: u32 = 0xB0000;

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
        let end = program.origin + program.nibbles.len() as u32;
        assert!(end <= STACK_END, "the program overlaps the stack");
        (STACK_END..STACK).for_each(|addr| cpu.mem.set_nibble(addr, 0xA));
        Machine { program, cpu }
    }

    /// Calls a function whose arguments and result all have `bytes` bytes.
    fn call(&mut self, name: &str, args: &[u64], bytes: u64) -> Outcome {
        let cpu = &mut self.cpu;
        // Nothing may depend on what registers and memory held before.
        cpu.regs = [0xDEAD_BEEF_DEAD_BEEF; 4];
        cpu.scratch = [0xDEAD_BEEF_DEAD_BEEF; 5];
        cpu.carry = true;
        cpu.p = 0;
        cpu.rstk = Default::default();
        (STACK - 0x400..STACK).for_each(|addr| cpu.mem.set_nibble(addr, 0xA));
        // From the top down: the return value, the return address, which D1 points
        // at, and the arguments.
        let slot = 2 * bytes.next_multiple_of(4) as u32;
        let return_slot = STACK - slot - 8;
        cpu.ptrs[Ptr::D1 as usize] = return_slot;
        for (i, arg) in (1..).zip(args) {
            cpu.mem
                .write(return_slot - i * slot, 2 * bytes as u32, *arg);
        }
        match cpu.call(self.program.symbols[name], 50_000_000) {
            Ok(()) => {
                assert_eq!(
                    cpu.ptr(Ptr::D1),
                    return_slot,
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
    ($machine:ident, $all:path, $ty:ident, $unsigned:ident) => {{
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
        let every = |a: &$ty| (0..32).map(|b| (*a, b)).collect::<Vec<_>>();
        let numbers = (0..8).map(|_| random.next() as $ty);
        let numbers: Vec<_> = edges.into_iter().chain([!6, !99]).chain(numbers).collect();
        let constants: Vec<_> = numbers.iter().flat_map(every).collect();
        for (name, host) in $all {
            let is_constant = name.starts_with("constant");
            for &(a, b) in if is_constant { &constants } else { &inputs } {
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

/// Tests run at the same time, so all that expect panics install the same hook.
fn ignore_expected_panics() {
    std::panic::set_hook(Box::new(|info| {
        // Overflow in the host's version of a fixture is expected.
        if !info
            .location()
            .is_some_and(|l| l.file().contains("fixtures"))
        {
            eprintln!("{info}");
        }
    }));
}

#[test]
fn integers_match_the_host() {
    ignore_expected_panics();
    let mut entries = vec!["large_frame"];
    entries.extend(names(integers::u8::ALL));
    entries.extend(names(integers::i8::ALL));
    entries.extend(names(integers::u16::ALL));
    entries.extend(names(integers::i16::ALL));
    entries.extend(names(integers::u32::ALL));
    entries.extend(names(integers::i32::ALL));
    entries.extend(names(integers::u64::ALL));
    entries.extend(names(integers::i64::ALL));
    // As different threads, because this takes a while.
    std::thread::scope(|scope| {
        for (libs, opt_level) in SETUPS {
            let entries = &entries;
            scope.spawn(move || {
                check_integers(&compile_with(libs, opt_level, "integers", entries, true));
            });
        }
    });
}

fn check_integers(program: &Program) {
    let mut machine = Machine::new(program);
    check_type!(machine, integers::u8::ALL, u8, u8);
    check_type!(machine, integers::i8::ALL, i8, u8);
    check_type!(machine, integers::u16::ALL, u16, u16);
    check_type!(machine, integers::i16::ALL, i16, u16);
    check_type!(machine, integers::u32::ALL, u32, u32);
    check_type!(machine, integers::i32::ALL, i32, u32);
    check_type!(machine, integers::u64::ALL, u64, u64);
    check_type!(machine, integers::i64::ALL, i64, u64);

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
    for (libs, opt_level) in SETUPS {
        let program = compile_with(libs, opt_level, "calls", &entries, true);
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
}

#[test]
fn calls_cross_crates() {
    let program = compile("downstream", &["cross"], true);
    let result = Machine::new(&program).call("cross", &[3, 5], 4);
    // scale(3, 5) = 3 * 16 + 5 - 1 = 52, and scale(52, 2) = 833.
    assert_eq!(result, Outcome::Returned(833));
}

/// Compares functions with the host's version, for many inputs.
fn check_functions(fixture: &str, functions: &[Function]) {
    ignore_expected_panics();
    let mut random = Random(3);
    let mut inputs = vec![(0, 0), (1, 0), (0, 1), (u32::MAX, 0), (0, u32::MAX), (5, 5)];
    inputs.extend((0..100).map(|_| (random.next() as u32, random.next() as u32)));
    // Statics make results depend on earlier calls, so the host runs only once.
    let expect = |(name, host): &Function| {
        // Formatting takes millions of cycles.
        let count = if *name == "formatting" { 26 } else { 106 };
        let inputs = inputs[..count].iter();
        let results = inputs.map(|&(a, b)| {
            let result = match catch_unwind(|| host(a, b)) {
                Ok(value) => Outcome::Returned(value.into()),
                Err(_) => Outcome::Panicked,
            };
            (a, b, result)
        });
        (*name, results.collect::<Calls>())
    };
    let expected: Vec<_> = functions.iter().map(expect).collect();
    let entries = names(functions);
    std::thread::scope(|scope| {
        for (kind, libs, opt_level) in [("debug", &LIBS, "1"), ("optimised", &OPTIMISED, "2")] {
            let (entries, expected) = (&entries, &expected);
            scope.spawn(move || {
                let program = compile_with(libs, opt_level, fixture, entries, true);
                println!("{kind} {fixture}: {} bytes", program.nibbles.len() / 2);
                check_program(&program, kind, expected);
            });
        }
    });
}

/// Arguments and what the host did with them.
type Calls = Vec<(u32, u32, Outcome)>;

/// Every function has its own thread and machine.
fn check_program(program: &Program, kind: &str, expected: &[(&str, Calls)]) {
    std::thread::scope(|scope| {
        for (name, calls) in expected {
            scope.spawn(move || {
                let mut machine = Machine::new(program);
                for (a, b, expected) in calls {
                    let actual = machine.call(name, &[(*a).into(), (*b).into()], 4);
                    assert_eq!(actual, *expected, "{kind} {name}({a}, {b})");
                }
                let cycles = machine.cpu.cycles / calls.len() as u64;
                println!("{kind} {name}: {cycles} cycles");
            });
        }
    });
}

#[test]
fn abstractions_match_the_host() {
    let functions: [Function; 5] = [
        ("objects", abstractions::objects),
        ("closures", abstractions::closures),
        ("drops", abstractions::drops),
        ("adapters", abstractions::adapters),
        ("formatting", abstractions::formatting),
    ];
    check_functions("abstractions", &functions);
}

#[test]
fn loops_match_the_host() {
    let functions: [Function; 7] = [
        ("known_ranges", loops::known_ranges),
        ("unrelated_ranges", loops::unrelated_ranges),
        ("changing_ranges", loops::changing_ranges),
        ("nested", loops::nested),
        ("limits", loops::limits),
        ("captured", loops::captured),
        ("small_copies", loops::small_copies),
    ];
    check_functions("loops", &functions);
}

#[test]
fn memory_matches_the_host() {
    let functions: [Function; 18] = [
        ("long_copies", memory::long_copies),
        ("copied_iterator", memory::copied_iterator),
        ("cloned_iterator", memory::cloned_iterator),
        ("dead_stores", memory::dead_stores),
        ("aliases", memory::aliases),
        ("overlapping", memory::overlapping),
        ("references", memory::references),
        ("structs", memory::structs),
        ("arrays", memory::arrays),
        ("slices", memory::slices),
        ("iterators", memory::iterators),
        ("statics", memory::statics),
        ("enums", memory::enums),
        ("raw", memory::raw),
        ("comparisons", memory::comparisons),
        ("moves", memory::moves),
        ("locations", memory::locations),
        ("panics", memory::panics),
    ];
    check_functions("memory", &functions);
}

/// Compiles `source` like Cargo would, with `hp48-rt`, and runs it.
fn run_program(
    libs: &Path,
    opt_level: &str,
    source: &Path,
    name: &str,
    args: &[&str],
) -> hp48::Run {
    run_interactive(libs, opt_level, source, name, args, &[], &[], &mut |_| ())
}

/// The same with objects on the calculator's stack, keys, and a function that looks at
/// the display.
#[allow(clippy::too_many_arguments)]
fn run_interactive(
    libs: &Path,
    opt_level: &str,
    source: &Path,
    name: &str,
    args: &[&str],
    stack: &[hp48::Object],
    events: &[(u64, hp48::Event)],
    look: &mut dyn FnMut(&hp48::Display),
) -> hp48::Run {
    let out = libs.join(format!("{name}.hp48"));
    run(rustc_for_programs(libs)
        .args([
            "--crate-type=bin",
            "--extern=hp48_rt",
            "-Coverflow-checks=on",
        ])
        .arg(format!("-Copt-level={opt_level}"))
        .args(args)
        .arg("-o")
        .arg(&out)
        .arg(source));
    let file = std::fs::read(out).unwrap();
    let object = hp48::object(&file).unwrap();
    let run = hp48::run_with(&object, 0x81001, 100_000_000, stack, events, look).unwrap();
    println!("{name}: {} bytes, {} cycles", file.len(), run.cycles);
    assert!(
        run.return_levels <= hp48::MAX_RETURN_LEVELS,
        "{name}: {}",
        run.return_levels
    );
    run
}

#[test]
fn programs_for_the_calculator() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let hello = root.join("examples/hello/src/main.rs");
    let output = |text: &str| hp48::Outcome::Output(text.to_owned());
    std::thread::scope(|scope| {
        for (kind, libs, opt_level) in [("debug", &LIBS, "1"), ("optimised", &OPTIMISED, "2")] {
            let (root, hello) = (&root, &hello);
            scope.spawn(move || {
                run(rustc(libs)
                    .args(["--crate-name=hp48_rt", &format!("-Copt-level={opt_level}")])
                    .arg("-Coverflow-checks=on")
                    .arg(root.join("crates/hp48-rt/src/lib.rs")));
                let hello = run_program(libs, opt_level, hello, &format!("{kind}-hello"), &[]);
                let text = "Hello from Rust!\nPrimes: 2 3 5 7 11 13 17 19 23 29";
                assert_eq!(hello.outcome, output(text));

                let case = |case: &str, arg: &str| {
                    let cfg = format!("--cfg=case=\"{case}\"");
                    let name = format!("{kind}-{case}");
                    let mut args = vec![cfg.as_str()];
                    args.extend((!arg.is_empty()).then_some(arg));
                    run_program(libs, opt_level, &fixture("program"), &name, &args).outcome
                };
                assert_eq!(case("nothing", ""), output(""));
                assert_eq!(case("exit", ""), output("before"));
                let hp48::Outcome::Output(text) = case("message", "") else {
                    panic!("no output");
                };
                assert!(text.starts_with("before\npanicked at "), "{text}");
                assert!(text.ends_with("program.rs:28:5:\nnumber 42"), "{text}");
                let checked = "before\npanicked: overflow, bad index or similar";
                assert_eq!(case("overflow", ""), output(checked));
                // `core` blames the caller for this one, and itself for the other.
                let hp48::Outcome::Output(text) = case("unwrap", "") else {
                    panic!("no output");
                };
                assert!(text.contains("program.rs:54:"), "{text}");
                assert!(text.ends_with("on a `None` value"), "{text}");
                let hp48::Outcome::Output(text) = case("step", "") else {
                    panic!("no output");
                };
                if kind == "optimised" {
                    assert_eq!(text, "panicked in core");
                } else {
                    let place = "panicked at core/src/iter/adapters/step_by.rs:";
                    assert!(text.starts_with(place), "{text}");
                }
                assert_eq!(case("long", "-Clink-arg=--output=10"), output("0123456789"));
                let too_much = "-Clink-arg=--stack=200000";
                assert_eq!(case("nothing", too_much), hp48::Outcome::NoMemory);

                let check = |check: &str, args: &[&str]| {
                    let source = root.join(format!("examples/checks/src/bin/{check}.rs"));
                    let name = format!("{kind}-check-{check}");
                    run_program(libs, opt_level, &source, &name, args).outcome
                };
                // Too big for the calculator's memory if hardly optimised.
                if kind == "optimised" {
                    scope.spawn(move || arguments(root, libs, opt_level));
                    for stack in [1700, 1712, 1724] {
                        scope.spawn(move || overflow(libs, opt_level, stack));
                    }
                    interactive(libs, opt_level);
                    let text = "Run 1, 16 checks\nAll OK";
                    assert_eq!(check("math", &[]), output(text));
                }
                assert_eq!(check("exit", &[]), output("exit works"));
                let text = "1 to 20: 210\npanicked: stack overflow";
                assert_eq!(check("overflow", &[]), output(text));
                let text = "Before the bad index\npanicked: overflow, bad index or similar";
                assert_eq!(check("index", &[]), output(text));
                let text = check("message", &[]);
                let text = format!("{text:?}");
                assert!(text.contains("the answer is 42"), "{text}");
                // Without the directories above the crate's.
                let place = "panicked at checks/src/bin/message.rs:11:5";
                assert!(text.contains(place), "{text}");
                let stack = "-Clink-arg=--stack=130000";
                assert_eq!(check("nomem", &[stack]), hp48::Outcome::NoMemory);
            });
        }
    });
}

/// Goes deeper and deeper. At every depth, the program must either work or notice that
/// the stack is full. It may never overwrite anything.
fn overflow(libs: &Path, opt_level: &str, stack: u32) {
    let name = format!("deep-{stack}");
    let number = |n: u32| hp48::Object::Real(Real::new(n.into(), 0).unwrap().to_bits());
    let args = [
        "--cfg=case=\"deep\"",
        &format!("-Clink-arg=--stack={stack}"),
        // Just enough, so that the program's data is right below.
        "-Clink-arg=--output=65",
    ];
    let first = [number(0), number(0)];
    let source = fixture("program");
    let look = &mut |_: &hp48::Display| ();
    run_interactive(libs, opt_level, &source, &name, &args, &first, &[], look);
    let file = std::fs::read(libs.join(format!("{name}.hp48"))).unwrap();
    let object = hp48::object(&file).unwrap();
    for what in 0..8 {
        let mut works = 0;
        let mut fails = 0;
        for depth in 0..60 {
            let args = [number(what), number(depth)];
            let run = hp48::run_with(&object, 0x81001, 100_000_000, &args, &[], look).unwrap();
            assert!(run.return_levels <= hp48::MAX_RETURN_LEVELS);
            let Some(hp48::Object::Text(text)) = run.stack.last() else {
                panic!("no text: {:?}", run.stack);
            };
            let text = String::from_utf8(text.clone()).unwrap();
            let start = "0123456789012345678901234567890123456789 ";
            // These print the number down there.
            let result = match what {
                4 | 7 => (1..=depth).fold(1000, |x, n| x ^ n),
                _ => 1000,
            };
            if run.stack.len() == 1 {
                assert_eq!(text, format!("{start}{result}"), "{what} {depth}");
                assert_eq!(fails, 0, "{what} {depth}: less was too much");
                works += 1;
            } else {
                assert_eq!(
                    text,
                    format!("{start}panicked: stack overflow"),
                    "{what} {depth}"
                );
                assert_eq!(run.stack[..2], args);
                fails += 1;
            }
        }
        println!("{name} {what}: {works} work, {fails} do not");
        assert!(
            works > 0 && fails > 0,
            "{what}: {works} work, {fails} do not"
        );
    }
}

/// Draws slowly, but so simply that it must be right.
struct Model(hp48::Display);

impl Model {
    fn change(&mut self, x: i32, y: i32, new: impl Fn(bool) -> bool) {
        if (0..131).contains(&x) && (0..64).contains(&y) {
            let pixel = &mut self.0[y as usize][x as usize];
            *pixel = new(*pixel);
        }
    }

    fn set(&mut self, x: i32, y: i32, dark: bool) {
        self.change(x, y, |_| dark);
    }

    fn fill(&mut self, x: i32, y: i32, width: i32, height: i32, dark: bool) {
        for y in y..y + height {
            (x..x + width).for_each(|x| self.set(x, y, dark));
        }
    }

    fn invert(&mut self, x: i32, y: i32, width: i32, height: i32) {
        for y in y..y + height {
            (x..x + width).for_each(|x| self.change(x, y, |old| !old));
        }
    }

    fn draw(&mut self, x: i32, y: i32, rows: &[u8]) {
        for (y, row) in (y..).zip(rows) {
            let set = (0..8).filter(|bit| row >> bit & 1 == 1);
            set.for_each(|bit| self.set(x + bit, y, true));
        }
    }

    fn bars(&mut self, bars: &[Bar]) {
        for (i, bar) in (0..32).zip(bars) {
            for y in 0..56 {
                let above = 28 - bar.half;
                let pixels = match y {
                    _ if y < above || y >= 56 - above => 0,
                    _ if y == above || y == 55 - above => 0b1111,
                    _ => bar.pattern[y as usize % 2],
                };
                (0..4).for_each(|bit| self.set(4 * i + bit, y, pixels >> bit & 1 == 1));
            }
        }
    }

    fn picture(&mut self, picture: &Picture, x: i32, y: i32, size: u32, strips: u32) -> bool {
        let size = i64::from(size.min(512));
        let start = |at: i32, i: usize| i64::from(at) + ((i as i64 * size) >> 4);
        let mut any = false;
        for (i, row) in picture.0.iter().enumerate() {
            for (j, c) in row.iter().enumerate() {
                for y in start(y, i).max(0)..start(y, i + 1).min(56) {
                    for x in start(x, j).max(0)..start(x, j + 1).min(128) {
                        if *c != b' ' && strips >> (x / 4) & 1 == 1 {
                            any = true;
                            self.set(x as i32, y as i32, *c == b'#');
                        }
                    }
                }
            }
        }
        any
    }
}

/// The types of `hp48_rt::screen` for the model.
#[derive(Clone, Copy)]
struct Bar {
    half: i32,
    pattern: [u8; 2],
}

impl Bar {
    fn new(half: u32, pattern: [u8; 2]) -> Self {
        let half = half.clamp(1, 28) as i32;
        Bar { half, pattern }
    }
}

struct Picture([[u8; 16]; 16]);

impl Picture {
    fn new(text: [&[u8; 16]; 16]) -> Self {
        Picture(text.map(|row| *row))
    }

    fn with_border(self) -> Self {
        let mut new = self.0;
        for (y, row) in self.0.iter().enumerate() {
            for (x, _) in row.iter().enumerate().filter(|(_, c)| **c != b' ') {
                for (dx, dy) in [(0, 1), (2, 1), (1, 0), (1, 2)] {
                    let row = new.get_mut((y + dy).wrapping_sub(1));
                    let pixel = row.and_then(|row| row.get_mut((x + dx).wrapping_sub(1)));
                    if let Some(pixel @ b' ') = pixel {
                        *pixel = b'.';
                    }
                }
            }
        }
        Picture(new)
    }
}

const KEYS: [&str; 49] = [
    "A",
    "B",
    "C",
    "D",
    "E",
    "F",
    "Mth",
    "Prg",
    "Cst",
    "Var",
    "Up",
    "Nxt",
    "Quote",
    "Sto",
    "Eval",
    "Left",
    "Down",
    "Right",
    "Sin",
    "Cos",
    "Tan",
    "Sqrt",
    "Power",
    "Inverse",
    "Enter",
    "Negate",
    "Eex",
    "Del",
    "Backspace",
    "Alpha",
    "Seven",
    "Eight",
    "Nine",
    "Divide",
    "LeftShift",
    "Four",
    "Five",
    "Six",
    "Multiply",
    "RightShift",
    "One",
    "Two",
    "Three",
    "Subtract",
    "On",
    "Zero",
    "Point",
    "Space",
    "Add",
];

const TEXT: &str = "
##############
#....###.###.#
#.##.#.....#.#
##.#.##....#.#
##.#.#....#..#
#.##.#....#..#
#............#
####.###.#####
#..#.#.#.#####
##.#.#.#.#####
##.#.#.#.#####
####.###.#####
#........#####
##############
";

fn interactive(libs: &Path, opt_level: &str) {
    use hp48::Event::{Press, Release};

    let start = |case: &str, events: &[(u64, hp48::Event)]| {
        let cfg = format!("--cfg=case=\"{case}\"");
        let name = case.to_owned();
        let args = [cfg.as_str(), "-Clink-arg=--output=2000"];
        let mut last = None;
        let mut look = |display: &_| last = Some(*display);
        let source = fixture("interactive");
        let run = run_interactive(
            libs,
            opt_level,
            &source,
            &name,
            &args,
            &[],
            events,
            &mut look,
        );
        // Most of the time, there is nothing to do.
        if ["keys", "pause", "repeat"].contains(&case) {
            assert!(run.asleep > run.cycles / 2, "{case}: {}", run.asleep);
        }
        (run.outcome, last)
    };
    let output = |text: String| hp48::Outcome::Output(text);

    {
        let mut screen = Model([[false; 131]; 64]);
        fn b<T>(value: T) -> T {
            value
        }
        include!("fixtures/drawing.in");
        let (outcome, display) = start("drawing", &[]);
        assert_eq!(outcome, output(String::new()));
        let (display, expected) = (picture(&display.unwrap()), picture(&screen.0));
        assert!(display == expected, "{display}\nis not\n{expected}");
    }

    {
        let mut screen = Model([[false; 131]; 64]);
        fn b<T>(value: T) -> T {
            value
        }
        let bytes = |screen: &Model| {
            let rows = screen.0.iter().flat_map(|row| row.chunks(8));
            let byte = |pixels: &[bool]| {
                let pixels = pixels.iter().rev();
                pixels.fold(0, |byte, dark| byte << 1 | u8::from(*dark))
            };
            rows.map(byte).collect::<Vec<u8>>()
        };
        let mut sums = String::new();
        let mut report = |sum: u32| sums += &format!("{sum:x}\n");
        include!("fixtures/view.in");
        let (outcome, display) = start("view", &[]);
        assert_eq!(outcome, output(sums));
        assert_eq!(display.unwrap(), screen.0);
    }

    let (_, display) = start("text", &[]);
    let text = picture(&display.unwrap());
    let lines: Vec<_> = text.lines().take(14).map(|line| &line[..14]).collect();
    assert_eq!(lines.join("\n"), TEXT.trim());

    let rows = [0, 1, 7, 10, 11, 20, 21, 22, 30, 31, 32, 33, 62, 63];
    let (_, display) = start("rows", &[]);
    for (y, row) in display.unwrap().iter().enumerate() {
        assert_eq!(*row, [rows.contains(&y); 131], "{y}");
    }

    let (_, display) = start("edges", &[]);
    let mut screen = Model([[true; 131]; 64]);
    // From the font: rows of three pixels, the leftmost one is the highest bit.
    let boxes = 0o75557;
    let text = [0o55755, 0o20627, boxes, boxes, 0, boxes, 0o00360, boxes];
    #[rustfmt::skip]
    let places = [
        (-6, 0), (100, -3), (101, 8), (102, 14), (103, 20), (104, 26), (3, 61), (50, 64),
        (140, 30), (0, 40), (1, 46), (2, 52), (60, 58), (-40, 34),
    ];
    for (x, y) in places {
        for (x, glyph) in (x..).step_by(4).zip(text) {
            screen.fill(x, y, 4, 6, false);
            for i in (0..15).filter(|i| glyph >> (14 - i) & 1 == 1) {
                screen.set(x + i % 3, y + i / 3, true);
            }
        }
    }
    let (display, expected) = (picture(&display.unwrap()), picture(&screen.0));
    assert!(display == expected, "{display}\nis not\n{expected}");

    // The display and keys are the system's again after an error, too.
    let args = ["--cfg=case=\"text\"", "-Clink-arg=--stack=130000"];
    let (name, source) = ("big", fixture("interactive"));
    let run = run_program(libs, opt_level, &source, name, &args);
    assert_eq!(run.outcome, hp48::Outcome::NoMemory);

    let ms = |ms| ms * (hp48::CYCLES_PER_SECOND / 1000);
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let source = root.join("examples/planet/src/main.rs");
    // The README shows this program, and another one.
    let read = |path: &Path| {
        let text = std::fs::read_to_string(path).unwrap();
        text.replace("\r\n", "\n")
    };
    let readme = read(&root.join("README.md"));
    for path in [&source, &root.join("examples/stack/src/bin/average.rs")] {
        let code = read(path);
        assert!(
            readme.contains(&format!("```rust\n{code}```\n")),
            "{path:?}"
        );
    }
    let events = [(ms(15_000), Press(25))];
    let mut look = |_: &_| ();
    let name = "planet";
    let run = run_interactive(libs, opt_level, &source, name, &[], &[], &events, &mut look);
    assert_eq!(run.outcome, output("Goodbye!\n".into()));

    // One key every 0.4 s.
    let mut type_keys = |source: &Path, name: &str, keys: &[u8]| {
        let events: Vec<_> = (2..)
            .zip(keys)
            .flat_map(|(i, key)| {
                let time = ms(400) * i;
                [(time, Press(*key)), (time + ms(50), Release(*key))]
            })
            .collect();
        run_interactive(libs, opt_level, source, name, &[], &[], &events, &mut look)
    };
    #[rustfmt::skip]
    let keys = [
        // The form: a key that does nothing, +/-, backspace, down, left, down, 7 . . 5,
        // down, DEL, down twice, ENTER. Once more: up, ON.
        1, 26, 29, 17, 16, 17, 31, 47, 47, 37, 17, 28, 17, 17, 25, 11, 45,
        // The lists, with one item too far down and up.
        17, 17, 17, 17, 17, 17, 17, 17, 11, 25, 25, 45,
        // Yes, no, ON, and the message.
        25, 18, 18, 25, 45, 25,
    ];
    let run = type_keys(&fixture("dialogs"), "dialogs", &keys);
    let values = "12\n7.5\n0\n0.05\n2\n";
    let expected = format!(
        "1234567890\ntrue 9\n{values}false 10\n{values}\
         Some(7)\nSome(1)\nNone\nNone\ntrue\nfalse\nfalse\n"
    );
    assert_eq!(run.outcome, output(expected));

    #[rustfmt::skip]
    let keys = [
        // The text is full. Without ALPHA, arrows are arrows: down, right, up. ENTER.
        41, 17, 18, 11, 25,
        // DEL, ALPHA twice, A to N, backspace, ENTER.
        28, 30, 30, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 29, 25,
        // DEL, small letters from O to X, a capital Y, z, ALPHA, a space, 2, one small A.
        28, 30, 30, 35, 30, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 35, 26, 27, 30, 48, 42,
        30, 35, 1, 25,
    ];
    let run = type_keys(&fixture("letters"), "letters", &keys);
    let expected = "~ 1234567890123, 1\nABCDEFGHIJKLM, 1\nopqrstuvwxYz 2a, 1\n";
    assert_eq!(run.outcome, output(expected.into()));
    // ALPHA stays down for two letters.
    #[rustfmt::skip]
    let events = [
        (1000, Press(28)), (1050, Release(28)), (1500, Press(30)), (2000, Press(2)),
        (2050, Release(2)), (2500, Press(3)), (2550, Release(3)), (3000, Release(30)),
        (3500, Press(4)), (3550, Release(4)), (4000, Press(25)), (4050, Release(25)),
        (4500, Press(25)), (4550, Release(25)), (5000, Press(25)),
    ]
    .map(|(time, event)| (ms(time), event));
    let name = "letters";
    let mut look = |_: &_| ();
    let source = fixture(name);
    let run = run_interactive(libs, opt_level, &source, name, &[], &[], &events, &mut look);
    assert_eq!(run.outcome, output("BC, 0\n".repeat(3)));

    // 7.85 % for 10 years, paid yearly: 1480.2276. Without years there is only a message,
    // and after "no" the form continues.
    let form = root.join("examples/form/src/main.rs");
    #[rustfmt::skip]
    let keys = [
        29, 30, 20, 17, 17, 28, 31, 47, 32, 37, 17, 28, 25, 25, 41, 46, 17, 18, 25, 18, 25,
        25, 25,
    ];
    let run = type_keys(&form, "form", &keys);
    let payment = hp48::Object::Real(0x0148_0230_0000_0003);
    assert_eq!(run.stack, [hp48::Object::Text(b"CaT".into()), payment]);
    assert!(type_keys(&form, "form", &[45]).stack.is_empty());

    // Hits the wall, starts again, turns, pauses, and ends.
    #[rustfmt::skip]
    let keys = [(1000, 25), (8000, 25), (9000, 11), (9500, 25), (11000, 25), (11400, hp48::ON)];
    let events = keys.map(|(time, key)| [(ms(time), Press(key)), (ms(time + 50), Release(key))]);
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/snake/src/main.rs");
    let mut looks = Vec::new();
    let run = run_interactive(
        libs,
        opt_level,
        &source,
        "snake",
        &["-Clink-arg=--stack=6144"],
        &[],
        events.as_flattened(),
        &mut |display| looks.push(*display),
    );
    assert_eq!(run.outcome, output("Snake, best score: 0\n".into()));
    let dark = |display: &hp48::Display| display.as_flattened().iter().filter(|p| **p).count();
    // While it pauses, nothing changes. The snake is 4 cells long before and after.
    assert_eq!(looks[7], looks[8]);
    assert_eq!(dark(&looks[5]), dark(&looks[10]));
    assert!(looks[5] != looks[6] && looks[8] != looks[10]);

    // Starts, turns, walks, shoots, looks at the map, and ends.
    #[rustfmt::skip]
    let keys = [
        (500, 25, 50), (2000, 18, 900), (3200, 11, 1500), (5000, 25, 50), (6000, 28, 50),
        (8000, 25, 50), (10000, hp48::ON, 50),
    ];
    let events =
        keys.map(|(time, key, length)| [(ms(time), Press(key)), (ms(time + length), Release(key))]);
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/hunt/src/main.rs");
    let mut looks = Vec::new();
    let run = run_interactive(
        libs,
        opt_level,
        &source,
        "hunt",
        &["-Clink-arg=--stack=8192"],
        &[],
        events.as_flattened(),
        &mut |display| looks.push(*display),
    );
    let end = "Robot hunt, destroyed: 0\n";
    assert_eq!(run.outcome, output(end.into()));
    // The view, the map in the middle, and the same view again.
    let part = |i: usize, columns: std::ops::Range<usize>| -> Vec<_> {
        let rows = looks[i][..48].iter();
        rows.map(|row| row[columns.clone()].to_vec()).collect()
    };
    assert!(part(2, 0..128) != part(4, 0..128) && part(4, 0..128) != part(6, 0..128));
    assert_eq!(part(8, 0..128), part(12, 0..128));
    // The maze has a wall all around it.
    let map = part(10, 41..89);
    assert!(map[..3].concat().iter().all(|dark| *dark));
    assert!(map.iter().all(|row| row[..3] == [true; 3]));

    // One after the other.
    let mut events = Vec::new();
    let mut expected = String::new();
    let mut time = 1_000_000;
    let mut then = |events: &mut Vec<_>, event| {
        time += 400_000;
        events.push((time, event));
    };
    for (key, name) in (1..).zip(KEYS).filter(|(key, _)| *key != hp48::ON) {
        then(&mut events, Press(key));
        then(&mut events, Release(key));
        expected += &format!("{name} None true {}\n", name == "LeftShift");
    }
    // Shifts that are held.
    for (key, name) in [(35, "Left"), (30, "Alpha"), (40, "Right")] {
        then(&mut events, Press(key));
        then(&mut events, Press(25));
        then(&mut events, Release(25));
        then(&mut events, Release(key));
        let (shift, left) = (KEYS[key as usize - 1], name == "Left");
        expected += &format!("{shift} None true {left}\nEnter {name} true {left}\n");
    }
    then(&mut events, Press(hp48::ON));
    expected += "On None false false\n";
    assert_eq!(start("keys", &events).0, output(expected));

    let events = [
        (ms(300), Press(1)),
        (ms(310), Release(1)),
        (ms(900), Press(2)),
        (ms(1800), Release(2)),
        (ms(2100), Press(3)),
    ];
    for events in [&events[..], &[]] {
        let hp48::Outcome::Output(text) = start("pause", events).0 else {
            panic!("no output");
        };
        let mut lines = text.lines();
        for line in lines.by_ref().take(3) {
            let late: u32 = line.parse().unwrap();
            assert!(late < 100, "{text}");
        }
        let keys: Vec<_> = lines.collect();
        let expected = ["A false", "B false", "C true"];
        assert_eq!(keys, expected[..events.len().min(3)]);
    }

    // Down for 0.25 s, 1 s, and very shortly.
    let events = [
        (ms(1000), Press(1)),
        (ms(1250), Release(1)),
        (ms(2000), Press(2)),
        (ms(3000), Release(2)),
        (ms(4000), Press(3)),
        (ms(4001), Release(3)),
        (ms(5000), Press(hp48::ON)),
    ];
    let hp48::Outcome::Output(text) = start("repeat", &events).0 else {
        panic!("no output");
    };
    let numbers: Vec<u32> = text.lines().map(|line| line.parse().unwrap()).collect();
    assert_eq!((numbers[0], numbers[2]), (0, 0), "{text}");
    // After 0.3 s, and then 20 times per second.
    assert!((13..=15).contains(&numbers[1]), "{text}");
    assert!((4096..4200).contains(&numbers[3]), "{text}");

    // The queue has space for 15 keys, and ON comes first.
    let mut events: Vec<_> = (1..=20).map(|key| (300_000, Press(key))).collect();
    events.push((300_000, Press(hp48::ON)));
    let expected = ["On"].iter().chain(&KEYS[..15]);
    let expected = expected.map(|name| format!("{name}\n")).collect();
    assert_eq!(start("queue", &events).0, output(expected));
}

/// Real numbers for the calculator, which are the same here.
#[allow(dead_code)]
#[path = "../../hp48-rt/src/real.rs"]
mod real;

use real::Real;

#[test]
fn real_numbers() {
    let bits = |mantissa, exponent| Real::new(mantissa, exponent).map(Real::to_bits);
    // From the description of the format.
    assert_eq!(bits(0, 5), Some(0));
    assert_eq!(bits(1, 0), Some(0x0100_0000_0000_0000));
    assert_eq!(bits(-15, -1), Some(0x9150_0000_0000_0000));
    assert_eq!(bits(5, -1), Some(0x0500_0000_0000_0999));
    assert_eq!(bits(42, 1), Some(0x0420_0000_0000_0002));
    // Rounding, and the limits.
    assert_eq!(bits(1_234_567_890_125, 0), Some(0x0123_4567_8901_3012));
    assert_eq!(bits(1_234_567_890_124_999, 0), Some(0x0123_4567_8901_2015));
    assert_eq!(bits(999_999_999_999_500, 0), Some(0x0100_0000_0000_0015));
    assert_eq!(bits(1, 499), Some(0x0100_0000_0000_0499));
    assert_eq!(bits(1, 500), None);
    assert_eq!(bits(9_999_999_999_999, 487), None);
    assert_eq!(bits(1, -499), Some(0x0100_0000_0000_0501));
    assert_eq!(bits(9, -500), Some(0));
    assert_eq!(bits(1, i32::MAX), None);
    assert_eq!(bits(i64::MIN, i32::MIN), Some(0));

    let text = |mantissa, exponent| Real::new(mantissa, exponent).unwrap().to_string();
    assert_eq!(text(0, 0), "0");
    assert_eq!(text(-120, 0), "-120");
    assert_eq!(text(999_999_999_999, 0), "999999999999");
    assert_eq!(text(15, 11), "1.5E12");
    assert_eq!(text(1, 200), "1E200");
    assert_eq!(text(5, -2), "0.05");
    assert_eq!(text(-314_159, -5), "-3.14159");
    assert_eq!(text(1, -12), "0.000000000001");
    assert_eq!(text(12, -13), "1.2E-12");

    // Every number with up to three digits, and what is near it.
    for mantissa in (-999..1000).chain([i64::MIN, i64::MAX, 123_456_789_012]) {
        for exponent in -30..30 {
            let real = Real::new(mantissa, exponent).unwrap();
            assert_eq!(Real::new(real.mantissa(), real.exponent()), Some(real));
            let exact = |m: i64, e: i32| format!("{m}e{e}").parse::<f64>().unwrap();
            let (value, expected) = (real.to_string(), exact(mantissa, exponent));
            let error = (value.parse::<f64>().unwrap() - expected).abs();
            assert!(error <= expected.abs() * 5.1e-12, "{value} {expected}");
            assert_eq!(real.is_negative(), mantissa < 0);
            assert_eq!(Real::from_bits(real.to_bits()), real);
            let small = mantissa.unsigned_abs() < 1000;
            let whole = small.then(|| 10_i64.checked_pow(exponent.unsigned_abs()));
            if let Some(power) = whole {
                let expected = match power {
                    Some(power) if exponent >= 0 => mantissa.checked_mul(power),
                    Some(power) => (mantissa % power == 0).then_some(mantissa / power),
                    None => (mantissa == 0).then_some(0),
                };
                assert_eq!(real.to_int(), expected, "{mantissa}e{exponent}");
            }
        }
    }
    assert_eq!(Real::from(i32::MIN).to_int(), Some(i32::MIN.into()));
    assert_eq!(Real::from(u32::MAX).to_int(), Some(u32::MAX.into()));
}

/// Programs that take arguments from the calculator's stack and leave results.
fn arguments(root: &Path, libs: &Path, opt_level: &str) {
    use hp48::Object::{Complex, Hex, List, Other, Real as Number, Text};
    let run = |source: &Path, case: &str, args: &[&str], stack: &[_]| {
        let cfg = format!("--cfg=case=\"{case}\"");
        let args: Vec<_> = [cfg.as_str()].iter().chain(args).copied().collect();
        let name = format!("stack-{case}");
        run_interactive(
            libs,
            opt_level,
            source,
            &name,
            &args,
            stack,
            &[],
            &mut |_| (),
        )
    };
    let text = |text: &str| Text(text.into());
    let number = |mantissa, exponent| Number(Real::new(mantissa, exponent).unwrap().to_bits());
    // Library data.
    let other = Other(0x02B88);

    let source = &fixture("stack");
    let (a, b) = (number(-314_159, -5), number(1, -499));
    let stack = [a.clone(), text("abc"), other.clone(), text(""), b.clone()];
    let left = run(source, "all", &[], &stack).stack;
    let printed = "4 1E-499\n3 Ok(\"\")\n2 something else false\n1 Ok(\"abc\")\n0 -3.14159\n";
    assert_eq!(
        left,
        [b.clone(), text(""), text("abc"), a.clone(), text(printed)]
    );
    // Nothing to take, and nothing to leave.
    assert_eq!(run(source, "all", &[], &[]).stack, []);

    // Others keep what is not theirs.
    let stack = [other.clone(), a.clone()];
    let numbers = [2, 1, 0].map(|n| number(n, 0));
    let expected: Vec<_> = [other.clone()].into_iter().chain(numbers).collect();
    assert_eq!(run(source, "silent", &[], &stack).stack, expected);

    let expected = |message: &str| [other.clone(), a.clone(), text(message)];
    let left = run(source, "panic", &[], &stack).stack;
    let Some(Text(message)) = left.last() else {
        panic!("{left:?}");
    };
    let message = String::from_utf8_lossy(message);
    assert!(message.ends_with("-3.14159 is wrong"), "{message}");
    assert_eq!(left, expected(&message));

    // Every number takes 15 bytes, and dots fill the rest.
    for size in [89, 90, 91, 104] {
        let output = format!("-Clink-arg=--output={size}");
        let left = run(source, "full", &[&output], &stack).stack;
        let mut expected = stack.to_vec();
        expected.extend((0..size / 15).map(|i| number(i, 0)));
        let rest = ".".repeat(size as usize % 15);
        expected.extend((!rest.is_empty()).then(|| text(&rest)));
        assert_eq!(left, expected, "{size}");
    }

    let numbers = [number(-314_159, -5), number(35, -1)];
    let left = run(source, "real", &[], &numbers).stack;
    let results = [(35_841, -5), (-664_159, -5), (1_887_155, -6)].map(|(m, e)| number(m, e));
    let mut expected = results.to_vec();
    expected.push(number(-897_597_142_857, -12));
    expected.push(text("Less false 3.5 None None 0 1.87082869339 None"));
    assert_eq!(left, expected);
    let left = run(source, "real", &[], &[number(5, 0), number(1, 0)]).stack;
    assert_eq!(left[..2], [number(5, 0), number(1, 0)]);
    let Some(Text(message)) = left.last() else {
        panic!("{left:?}");
    };
    assert!(message.ends_with(b"the real number is too large"));

    let example = |name: &str| root.join(format!("examples/stack/src/bin/{name}.rs"));
    let bits = |mantissa, exponent| Real::new(mantissa, exponent).unwrap().to_bits();
    let complex = Complex(bits(15, -1), bits(-2, 0));
    let hex = |digits: &[u8]| Hex(digits.to_vec());
    for (object, printed) in [
        (complex.clone(), "(1.5,-2) "),
        (hex(&[]), "0h "),
        (hex(&[0xF, 1]), "1Fh "),
        (hex(&[7; 16]), "7777777777777777h "),
        (List(vec![number(25, -1)]), "[ 2.5 ] "),
    ] {
        let left = run(source, "types", &[], std::slice::from_ref(&object)).stack;
        // Binary integers get all their digits.
        let expected = match &object {
            Hex(digits) => {
                let mut digits = digits.clone();
                digits.resize(16, 0);
                Hex(digits)
            }
            other => other.clone(),
        };
        assert_eq!(left[0], expected);
        assert_eq!(left.last(), Some(&text(printed)));
    }
    let inner = List(vec![text("xy"), number(-9, 0), List(vec![])]);
    let elements = [
        // These two are in ROM.
        number(1, 0),
        number(0, 0),
        number(10, 0),
        other.clone(),
        // Not a binary integer.
        hex(&[3; 20]),
        inner.clone(),
        complex.clone(),
        hex(&[0xA; 16]),
        text(""),
    ];
    let list = List(elements.to_vec());
    let left = run(source, "types", &[], &[a.clone(), list.clone()]).stack;
    let mut supported = elements[1..].to_vec();
    supported.drain(2..4);
    let digits: Vec<_> = (0..16).collect();
    let mixed = vec![
        text("abc"),
        number(1, 0),
        Complex(bits(1, 0), bits(-1, 0)),
        hex(&digits),
        List(supported),
        List(vec![]),
    ];
    let printed = "[ 1 0 10 ? ? [ xy -9 [ ] ] (1.5,-2) AAAAAAAAAAAAAAAAh  ] ";
    let expected = [
        a.clone(),
        list,
        List(elements[1..].to_vec()),
        number(1, 0),
        List(mixed),
        text(printed),
    ];
    assert_eq!(left, expected);
    let left = run(
        &example("sort"),
        "sort",
        &[],
        &[List([3, 1, 20, -4, 1].map(|n| number(n, 0)).to_vec())],
    );
    let sorted = [-4, 1, 1, 3, 20].map(|n| number(n, 0));
    assert_eq!(left.stack, [List(sorted.to_vec())]);

    // An argument, but not enough memory: the stack stays as it is.
    let much = "-Clink-arg=--stack=130000";
    let nothing = run(source, "silent", &[much], &stack);
    assert_eq!(nothing.outcome, hp48::Outcome::NoMemory);

    for (from, to) in [(0, 2), (2, 3), (89, 97), (9_999, 10_007)] {
        let left = run(&example("prime"), "prime", &[], &[number(from, 0)]).stack;
        assert_eq!(left, [number(to, 0)]);
    }
    let numbers = [(1, 0), (25, -1), (-3, 0), (1, 1)].map(|(m, e)| number(m, e));
    let left = run(&example("average"), "average", &[], &numbers).stack;
    assert_eq!(left, [number(2_625, -3)]);
    // Half of 2.82842712475, rounded. The square root of 2 itself ends in 7.
    let half = 141_421_356_238;
    for (numbers, expected) in [
        ([2, -3, -35], [(5, 0), (-35, -1)]),
        ([1, 0, -2], [(half, -11), (-half, -11)]),
    ] {
        let numbers = numbers.map(|n| number(n, 0));
        let left = run(&example("quadratic"), "quadratic", &[], &numbers).stack;
        assert_eq!(left, expected.map(|(m, e)| number(m, e)));
    }
    let numbers = [1, 0, 1].map(|n| number(n, 0));
    let left = run(&example("quadratic"), "quadratic", &[], &numbers).stack;
    assert_eq!(left.len(), 4);
    let template = root.join("template/src/main.rs");
    let left = run(&template, "template", &[], &[number(-12, 0)]).stack;
    assert_eq!(left, [number(144, 0)]);
    let left = run(&example("reverse"), "reverse", &[], &[text("Saturn")]).stack;
    assert_eq!(left, [text("nrutaS")]);
    let left = run(
        &example("reverse"),
        "reverse",
        &[],
        std::slice::from_ref(&a),
    )
    .stack;
    assert_eq!(left.len(), 2);
    assert_eq!(left[0], a);
}

fn picture(display: &hp48::Display) -> String {
    let line = |row: &[bool; 131]| -> String {
        let pixels = row.iter().map(|dark| if *dark { '#' } else { '.' });
        pixels.chain(['\n']).collect()
    };
    display.iter().map(line).collect()
}
