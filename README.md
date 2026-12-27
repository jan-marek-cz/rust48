# rust48

Rust compiler backend for the HP Saturn CPU (HP 48G/G+/GX). It compiles a `no_std`
subset of Rust to machine code for the calculator.

```rust
//! Says hello with a picture, and waits for a key.
#![no_std]
#![no_main]

use core::fmt::Write;
use hp48_rt::{keys, println, screen::Screen};

const CRAB: [&str; 13] = [
    " ## #           # ## ",
    "##  ## ##   ## ##  ##",
    "###### ##   ## ######",
    " ####   #   #   #### ",
    "  ##  #########  ##  ",
    "  #################  ",
    "   ###############   ",
    "     ####   ####     ",
    "  #################  ",
    " #   ###########   # ",
    "  ### ######### ###  ",
    " #   #         #   # ",
    "    #           #    ",
];

#[unsafe(no_mangle)]
fn main() {
    let mut screen = Screen::new();
    let _ = write!(screen.at(34, 4), "Hello from Rust!");

    // Every # becomes a dark square of 3 x 3 pixels.
    for (row, y) in CRAB.iter().zip((18..).step_by(3)) {
        for (c, x) in row.chars().zip((34..).step_by(3)) {
            if c == '#' {
                screen.fill(x, y, 3, 3, true);
            }
        }
    }

    screen.show();
    keys::wait();
    println!("Goodbye!");
}
```

![A crab, and the text "Hello from Rust!"](docs/images/crab.png)

That is all of [`examples/crab`](examples/crab/src/main.rs).

Forms and dialogs are ready to use. [`examples/form`](examples/form/src/main.rs)
calculates the payments for a loan:

![Typing a name and numbers into a form, and a dialog with a question](docs/images/form.gif)

Both pictures are from the simulator, which is part of this repository.

**The examples work in an emulator with a real ROM (Emu48 for Android), but no
program has run on a real calculator yet.** A crash can erase the calculator's memory, so
make a backup, and use an emulator first.

## Start

- [Getting started](docs/GETTING_STARTED.md): install it, and write a program of your own
- [Examples](docs/EXAMPLES.md): what they do, and how to run them. There are games, too
- [Design](docs/DESIGN.md): how it works
- [To do](docs/TODO.md): what is open

| Crate | Purpose |
| --- | --- |
| `crates/rustc_codegen_saturn` | rustc backend: MIR to Saturn assembly |
| `crates/saturn-asm` | assembler and linker |
| `crates/saturn-sim` | simulator for tests |
| `crates/hp48-rt` | runtime for programs: text, screen, forms, keys, stack, time |

`rust-toolchain.toml` pins the nightly and its components, so with rustup,
`cargo test --workspace` runs all tests.

## License

[MIT](LICENSE)
