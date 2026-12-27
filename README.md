# Ferrosat

Experimental Rust compiler backend for the HP Saturn CPU (HP 48G/G+/GX).

The goal is to compile a `no_std` subset of Rust to machine code that runs on a
real HP 48G+. See [docs/DESIGN.md](docs/DESIGN.md) for how it works
and [docs/TODO.md](docs/TODO.md) for what is open.

**To write a program of your own, start with
[docs/GETTING_STARTED.md](docs/GETTING_STARTED.md).**

| Crate | Purpose |
| --- | --- |
| `crates/rustc_codegen_saturn` | rustc backend: MIR to Saturn assembly |
| `crates/saturn-asm` | assembler |
| `crates/saturn-sim` | simulator for tests |
| `crates/hp48-rt` | startup code, HP 48 integration |

`rust-toolchain.toml` pins the nightly and its components, so with rustup:

```sh
cargo test --workspace
```

## Running the examples

`examples/hello` prints a few lines. Build the backend, then the program:

```sh
cargo build --workspace
cd examples/hello
cargo run
```

That makes `target/saturn-hp48-none/debug/hello`, a binary file for the HP 48, and runs
it in the simulator.

The examples are set up for small programs, with overflow checks and panic messages:
see `[profile.dev]` in `Cargo.toml` and `build-std-features` in `.cargo/config.toml`.
Copy both for a program of your own. `cargo build --release` leaves out the overflow
checks, which makes little difference. A program that prints only "panicked in core"
passed something to Rust's library that it cannot handle: build it with
`opt-level = 1` in `[profile.dev]` to see the whole message.

Cargo does not notice when the backend changes: run `cargo clean` in
`examples/hello` after that.

**The examples work in an emulator with a real ROM (Emu48 for Android), but no
program has run on a real calculator yet.** A crash can erase the calculator's memory, so
make a backup, and use an emulator first. In Emu48, use "Load Object...". After
loading the file into a variable, or transferring it with Kermit in binary mode,
evaluate the variable. The output is a string on level 1.

`examples/checks` has programs for what `hello` does not show. Build them the same
way, there. Expected results:

| File | On level 1 after EVAL |
|---|---|
| `math` | `Run 1, 16 checks` and `All OK`, every time |
| `message` | `Before the panic`, the place in the source, `the answer is 42` |
| `index` | `Before the bad index`, `panicked: overflow, bad index or similar` |
| `overflow` | `1 to 20: 210`, `panicked: stack overflow` |
| `exit` | `exit works` |
| `timer` | counts down for 10 s, then `81936 ticks` (about 81,920 are right) and the keys that were pressed |
| `nomem` | no text, but the error "Insufficient Memory" (needs a calculator with at most 128 KB) |

`examples/stack` takes arguments from the calculator's stack:

| File | Before | After |
|---|---|---|
| `prime` | `1000` | `1009`, the next prime |
| `average` | `1`, `2.5`, `-3`, `10` | `2.625`, the average of all numbers |
| `quadratic` | `2`, `-3`, `-35` | `5`, `-3.5`, the solutions of 2x² - 3x - 35 = 0 |
| `reverse` | `"Saturn"` | `"nrutaS"` |
| `sort` | `{ 3 1 20 -4 }` | `{ -4 1 3 20 }` |

With a wrong argument, that stays on the stack below the message. In the simulator,
`--push` puts something on the stack:

```sh
cargo run --bin prime -- --push 1000
```

`examples/draw` uses the screen and the keys: draw with the arrow keys, ENTER raises
and lowers the pen, DEL clears, ON quits. For the simulator, add numbers of keys to
press, counted from the top left. It prints the display at the end:

```sh
cargo run -- 18 17 45
```

`examples/snake` is a game. The arrow keys steer, ENTER starts and pauses, and ON ends it
and leaves the best score on the stack. It becomes faster with every piece of food.

`examples/hunt` is a 3D game in a maze, seen from inside. The arrow keys walk and turn,
ENTER shoots, DEL shows the map, and ON ends it. When all robots are destroyed, the exit
opens. There are three levels.

## License

MIT or Apache-2.0, at your option.
