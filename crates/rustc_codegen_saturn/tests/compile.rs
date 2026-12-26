//! Drives a real rustc with the Saturn backend.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

/// `rustc` configured for the Saturn target, writing to and linking from `out`.
fn rustc(out: &Path) -> Command {
    let krate = Path::new(env!("CARGO_MANIFEST_DIR"));
    // Cargo puts the dylib in the profile directory, somewhere above this test.
    let exe = env::current_exe().unwrap();
    let backend = exe
        .ancestors()
        .map(|dir| dir.join("librustc_codegen_saturn.so"))
        .find(|path| path.exists())
        .expect("backend dylib not found");
    let mut cmd = Command::new(env::var_os("RUSTC").unwrap_or("rustc".into()));
    cmd.args([
        "-Zunstable-options",
        "--edition=2024",
        "--crate-type=rlib",
        "-Copt-level=1",
    ])
    .arg(format!("-Zcodegen-backend={}", backend.display()))
    .arg("--target")
    .arg(krate.join("targets/saturn-hp48-none.json"))
    .arg("-L")
    .arg(out)
    .current_dir(out);
    cmd
}

fn run(cmd: &mut Command) -> String {
    let output = cmd.output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{cmd:?} failed:\n{stderr}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn milestone1_reaches_the_backend() {
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let sysroot = run(Command::new("rustc").args(["--print", "sysroot"]));
    let core = Path::new(sysroot.trim()).join("lib/rustlib/src/rust/library/core/src/lib.rs");

    // Metadata only: nothing from `core` is codegenned yet.
    run(rustc(&out)
        .args(["--crate-name=core", "--emit=metadata", "--cap-lints=allow"])
        .arg(core));
    run(rustc(&out)
        .arg("--emit=metadata")
        .arg(fixtures.join("compiler_builtins.rs")));
    let asm = out.join("milestone1.s");
    run(rustc(&out)
        .arg("--emit=asm")
        .arg("-o")
        .arg(&asm)
        .arg(fixtures.join("milestone1.rs")));

    let asm = std::fs::read_to_string(asm).unwrap();
    println!("{asm}");
    for symbol in ["add", "sum_to"] {
        assert!(
            asm.lines()
                .any(|l| l.split_whitespace().nth(1) == Some(symbol)),
            "{asm}"
        );
    }
}
