# Getting started

From nothing to a Rust program of your own on an HP 48.

**No program has run on a real calculator yet, only in the simulator and in Emu48 for
Android. A crash can erase the calculator's memory, so make a backup first.**

## What you need

- Linux on a PC (x86-64). Nothing else has been tried.
- About 2 GB of free disk space, most of it for Rust.
- `git`, a C compiler and [rustup](https://rustup.rs). For Ubuntu or Debian:

```sh
sudo apt install git build-essential curl
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

Open a new terminal after that, so that it finds `cargo`.

## Install rust48

```sh
git clone https://github.com/jan-marek-cz/rust48.git
cd rust48
rustup toolchain install
```

The last command installs the exact version of Rust that rust48 needs. Other Rust
projects keep theirs.

## Make a project

Still in `rust48`, with a directory of your choice. Its last part is the name of the
program:

```sh
./new-project.sh ../square
cd ../square
cargo run -- --push 12
```

The first run takes a little longer, because it also compiles Rust's `core` library. In
the end you see the calculator's stack:

```text
1: 144
```

`cargo run` starts the program in the simulator. What comes after `--`:

| Argument | Meaning |
| --- | --- |
| `--push 12` | puts a number on the stack first. Repeat it for more, level 1 last. |
| `--push abc` | the same with a string |
| `--push "(1,2)"` | the same with a complex number |
| `--push "#1Fh"` | the same with a binary integer, always in base 16 |
| `--push "{ 1 2 abc }"` | the same with a list, with spaces between its elements |
| `18 17 45` | presses these keys, one after the other, and shows the display. Keys are counted from the top left: 1 is A, 45 is ON, 49 is +. |

## Write your program

The program is in `src/main.rs`. The one from the template takes a number from the stack
and leaves its square:

```rust
#![no_std]
#![no_main]

use hp48_rt::Real;
use hp48_rt::stack::{self, Object};

#[unsafe(no_mangle)]
fn main() {
    let Some(Object::Real(number)) = stack::pop() else {
        panic!("no number on level 1");
    };
    let Some(number @ -30_000..=30_000) = number.to_int() else {
        panic!("{number} is not possible");
    };
    let number = number as i32;
    stack::push(Real::from(number * number));
}
```

`pop` returns an `Object`: `Real`, `Complex`, `Integer` (a binary integer like `#1Fh`),
`Text`, `List` or `Other`. A list is an iterator over its elements. `push` takes the same
types, and builds a list from any iterator:

```rust
stack::push((Real::from(1), Real::from(-2)));     // (1,-2)
stack::push(0x1F_u64);                            // #1Fh
stack::push(stack::list((1..=3).map(Real::from))); // { 1 2 3 }
stack::push(stack::list([&1_u64 as &dyn stack::Value, &"abc"])); // different types
```

`push` returns `false` if there is no space left for the object, or if a list contains an
`Object::Other`. A list from the stack can be pushed again as it is, whatever it contains.

Keep the first two lines and `#[unsafe(no_mangle)]`. There is no `std`, so no `String`,
`Vec` or files, but all of `core`: iterators, slices, `Option`, formatting.

| In `hp48_rt` | For |
| --- | --- |
| `print!`, `println!` | text, which is a string on level 1 at the end |
| `stack` | arguments and results: `pop`, `push`, `list`, `push_text`, `depth` |
| `Real` | the calculator's numbers, with 12 digits: `+`, `-`, `*`, `/`, `sqrt`, comparisons, `to_int`, `mantissa` and `exponent` |
| `keys` | the keyboard: `wait`, `next`, `is_down`, `Repeat` |
| `screen` | pixels, rectangles, pictures and text on the display |
| `ui` | forms with numbers, texts and choices, and dialogs: `Form`, `message`, `ask`, `choose` |
| `time` | the clock: `ticks`, `pause` |
| `exit` | ends the program from anywhere |

For the details, see the comments in `crates/hp48-rt/src`. The examples show most of it,
and [EXAMPLES.md](EXAMPLES.md) says how to run them:

| Example | Shows |
| --- | --- |
| `examples/hello` | text and a loop |
| `examples/planet` | a picture and text on the display |
| `examples/stack` | numbers, strings and lists from the stack |
| `examples/draw` | display and keys |
| `examples/form` | a form and dialogs |
| `examples/snake` | a game: time, random numbers, showing only what changed, a larger stack |
| `examples/hunt` | a 3D game: fixed point numbers, tables made by the compiler, scaled pictures |
| `examples/checks` | panics, `exit`, larger calculations |

Some Rust does not work yet, above all `f32` and `f64`. The compiler says so if a program
needs it. See [TODO.md](TODO.md).

## Put it on the calculator

Build it, and give the file an ending that emulators look for:

```sh
cargo build
cp target/saturn-hp48-none/debug/square square.hp
```

- **Emu48**, with a ROM of your own: choose "Load Object...", and store what that put on
  level 1 in a variable: `'SQUARE' STO`. Now `12 SQUARE` gives 144.
- **A calculator**: transfer the file with Kermit in binary mode. It arrives as a
  variable.

## If something goes wrong

- **`is not supported`** when building: the program uses something that the compiler
  cannot do yet. The message says what.
- **`panicked: overflow, bad index or similar`**: a check failed. It has no line number.
- **`panicked in core`**: Rust's library got something that it cannot handle. Set
  `opt-level = 1` in `Cargo.toml` to see the whole message.
- **`panicked: stack overflow`**: calls went too deep, or the functions have too many
  or too large local variables. The stack has 4096 bytes.
- **The end of the text is missing**: the output has 1024 bytes, and the rest is lost.
- To change both sizes, make a file `build.rs` next to `Cargo.toml`:

  ```rust
  fn main() {
      println!("cargo::rustc-link-arg-bins=--stack=8192");
      println!("cargo::rustc-link-arg-bins=--output=2000");
  }
  ```

- **After an update of rust48**: run `cargo build --workspace` there, and `cargo clean`
  in your project. Cargo does not notice that the compiler changed.
- **After moving rust48, or on another computer**: `rust48` in your project is a link
  to the old place, or is missing. Git ignores it, and nothing else in the project depends
  on the computer. Make a new one there:

  ```sh
  ln -sfn /path/to/rust48 rust48
  ```
