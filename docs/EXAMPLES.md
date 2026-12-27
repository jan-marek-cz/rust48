# Examples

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

`examples/planet` draws a picture and waits for a key. In the simulator, 25 is ENTER:

```sh
cargo run -- 25
```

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

`examples/form` calculates the payments for a loan. Up and down select a field, digits,
the point and +/- type a number, backspace and DEL delete, and left and right change the
choice. ENTER asks whether to leave the name and the payment on the stack, and ON ends the
program. With the numbers it starts with, the payment is `188.71`.

Letters for the name need ALPHA, like in the calculator's own command line:

| Keys | Letters |
|---|---|
| ALPHA | one capital |
| ALPHA, left shift | one small letter |
| ALPHA twice | capitals until ALPHA is pressed again |
| then left shift, ALPHA | small letters, or capitals again |

Until ALPHA is pressed again, the arrow keys are letters, too. The bottom right of the
display shows what comes next.

`examples/snake` is a game. The arrow keys steer, ENTER starts and pauses, and ON ends it
and leaves the best score on the stack. It becomes faster with every piece of food.

`examples/hunt` is a 3D game in a maze, seen from inside. The arrow keys walk and turn,
ENTER shoots, DEL shows the map, and ON ends it. When all robots are destroyed, the exit
opens. There are three levels.

![Walking through a maze, seen from inside, and picking up a battery](images/hunt.gif)

This is from the simulator, at about the speed of a 48G.
