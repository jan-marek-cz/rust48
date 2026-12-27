# rust48

Rust compiler backend for the HP Saturn CPU (HP 48G/G+/GX). It compiles a `no_std`
subset of Rust to machine code for the calculator.

```rust
//! Draws a planet with a ring, and waits for a key.
#![no_std]
#![no_main]

use core::fmt::Write;
use hp48_rt::{keys, println, screen::Screen};

#[unsafe(no_mangle)]
fn main() {
    let mut screen = Screen::new();
    let _ = write!(screen.at(34, 4), "Hello from Rust!");

    for y in -16..=16 {
        let (circle, ellipse) = (y * y, 12 * y * y);
        for x in -40..=40 {
            let planet = x * x + circle < 16 * 16;
            let ring = (26 * 26..40 * 40).contains(&(x * x + ellipse));
            // The upper half of the ring is behind the planet.
            let dark = if planet && (y < 0 || !ring) {
                (x + y) % 2 == 0
            } else {
                ring
            };
            screen.set(65 + x, 36 + y, dark);
        }
    }

    screen.show();
    keys::wait();
    println!("Goodbye!");
}
```

![A planet with a ring, and the text "Hello from Rust!"](docs/images/planet.png)

That is all of [`examples/planet`](examples/planet/src/main.rs).

Programs can also work with the calculator's stack and its decimal numbers. This is
[`average`](examples/stack/src/bin/average.rs):

```rust
//! Takes all numbers from the stack and leaves their average.
#![no_std]
#![no_main]

use hp48_rt::Real;
use hp48_rt::stack::{self, Object};

#[unsafe(no_mangle)]
fn main() {
    let mut sum = Real::ZERO;
    let mut count = 0;
    while let Some(object) = stack::pop() {
        let Object::Real(number) = object else {
            panic!("not a number on level {}", count + 1);
        };
        sum += number;
        count += 1;
    }
    if count == 0 {
        panic!("no numbers");
    }
    stack::push(sum / Real::from(count));
}
```

![The stack before, with 1, 2.5, -3 and 10, and after, with 2.625](docs/images/average.png)

This is a drawing of the stack with the simulator's result. The calculator shows it in its
own font.

Forms and dialogs are ready to use. [`examples/form`](examples/form/src/main.rs)
calculates the payments for a loan:

![A form with the amount, interest, years and a choice, and a dialog with a question](docs/images/form.png)

There is also a 3D game, [`examples/hunt`](examples/hunt/src/main.rs):

![Walking through a maze, seen from inside, and picking up a battery](docs/images/hunt.gif)

The pictures of the planet, the form and the game are from the simulator, which is part of
this repository. The game runs at about the speed of a 48G.

**The examples work in an emulator with a real ROM (Emu48 for Android), but no
program has run on a real calculator yet.** A crash can erase the calculator's memory, so
make a backup, and use an emulator first.

## Start

- [Getting started](docs/GETTING_STARTED.md): install it, and write a program of your own
- [Examples](docs/EXAMPLES.md): what they do, and how to run them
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
