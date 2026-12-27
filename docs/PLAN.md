# Ferrosat plan

## Status

| Phase | Result | State |
| --- | --- | --- |
| 0. Foundations | rustc loads the backend and hands it real `no_std` code | done |
| 1. Assembler | documented instructions encode and decode | done |
| 2. Simulator | assembled programs run | done |
| 3. **Milestone 1** | `add`, then a loop, compiled and run in the simulator | done |
| 4. Wider Rust | memory, structs, enums, slices, calls into `core` | mostly done |
| 5. Hardware | a program runs on a real HP 48G+ | not started |

## Rules

- License MIT OR Apache-2.0. Do not copy code from hp48xgcc or other GPL
  projects, including emulators.
- Never commit HP ROM files. Tests must not need one.
- Never guess an encoding. Each opcode table in `saturn-asm` cites the document
  it came from (see [SOURCES.md](SOURCES.md)). An instruction with no source is
  left out.

## Design

### Pipeline

    Rust -> MIR -> rustc_codegen_saturn -> assembly text -> saturn-asm -> nibbles
                                                               |-> saturn-sim
                                                               '-> HP 48 object

The backend implements `CodegenBackend` directly. `rustc_codegen_ssa`'s builder
interface assumes an LLVM-like SSA IR, which is a lot of surface for this CPU.

"Object files" and rlib members are assembly text. That avoids inventing a
relocatable nibble format, and every intermediate result is readable.

### Unsupported code

When the backend cannot compile a function it writes `.unsupported <reason>` as
its body instead of failing. The linker reports an error only if that symbol is
reachable. `core` can therefore be compiled long before all of it is supported,
and nothing is ever silently miscompiled.

### Pointers

A Rust pointer is 32 bits and holds a **byte** address. Generated code doubles it
to get a nibble address when loading D0 or D1. 2^20 nibbles are 2^19 bytes, so
the upper bits are always zero. Everything Rust can point to must start at an
even nibble address. The linker aligns functions, because function pointers are
used the same way.

### Memory

A place is a base (the frame, a pointer stored in the frame, or a symbol), a
fixed offset, and any number of array indices. Places in the frame are accessed
through D1, all others through D0. References are computed with 32 bits, but
addresses for D0 only with the 20 that the CPU has.

Constants and statics are data objects in the same assembly text. Statics are
part of the program image, so it has to run from RAM. Copies of up to 64 bytes
are unrolled, larger ones loop.

Bounds checks, overflow checks and the like jump straight to
`__ferrosat_panic`, without a message. `panic!` goes through `core` to the
program's `#[panic_handler]`, with message and location.

### Frames and calls

- Rust uses its own stack in RAM. The 8-level hardware return stack (RSTK) is
  shared with interrupts, so a non-leaf function moves its return address from
  RSTK to its frame on entry and puts it back before returning. Rust call depth
  is then limited by RAM only.
- D1 is the stack pointer and D0 the scratch pointer. The stack grows down.
- From the caller's frame down there are the return value, 4 bytes for the return
  address, and the arguments, each aligned to 4 bytes. D1 points at the return
  address's slot at the call and at the return. Passing arguments in registers
  can come later.
- Every register may be changed by a call. P must be 0 on entry and return.
- There is no indirect GOSUB. A call through a pointer calls a `PC=C`.
- `#[track_caller]` functions get a pointer to the location as a hidden last
  argument. Closures get the fields of their argument tuple one by one.
- Nothing checks for stack overflow yet.
- `extern "C"` means the same convention: the HP 48 has no platform C ABI, and
  rustc panics if asked for one on an unknown architecture (see `abi.rs`).

### Code generation

Each MIR operation loads A and C, computes, and stores the result. What makes the
code small is leaving out most of that:

- The emitter remembers what A, C and D0 hold, across jumps to blocks that can
  only be reached from one place. Loading the same thing again takes no code.
- Locals start out without a frame slot. If a use does not find such a local in a
  register, the function is generated again with a slot for it.
- Slots are shared by locals that are never in use at the same time, according to
  rustc's liveness analysis. Arguments and results of calls are computed in or
  used from the place that the call has for them, if nothing disturbs them there.
- Moving D1 is a third of all code. So one round records its moves, and the last
  one places the slots to make them short.
- A comparison at the end of a block is a test and a jump, without a `bool`.
- Loops, division, multiplication and signed overflow checks are routines that
  all functions share. They call nothing, and need one level of RSTK.
- The linker picks the shortest form of every jump and call that reaches, and
  folds functions and constants that are equal. Statics are never folded.
- Blocks that certainly lead to undefined behavior are treated as unreachable.

Integers up to 64 bits fit one 16-nibble register, so `u32` and `u64` take the
same path. Values are zero-extended in registers. P is 0 between operations,
which is also what the HP 48 system expects.

### Toolchain pin

`nightly-2026-12-20` (rustc 1.103.0). To move it: change `rust-toolchain.toml`,
fix the backend, run the tests, and commit all of it together.

## Phases

### 1. `saturn-asm`

- One `Inst` type shared by backend, assembler and simulator, using HP mnemonics.
- Encoder and decoder built from one table, so that they cannot disagree.
- Labels, relative jump ranges, constants, alignment, `.global`, `.unsupported`.
- Links only reachable functions.
- Tests: every encoding round-trips, plus examples taken from the documents.

### 2. `saturn-sim`

- Decode and execute from nibble memory, with cycle and instruction limits.
- Undocumented opcodes stop with an error. So do RSTK overflow and underflow,
  which real hardware ignores.

### 3. Milestone 1

`sum_to(100)` takes 30,017 cycles without overflow checks and 36,517 with them.
Before the work on code size, that was 78,334 and 130,718.

- Integer locals, constants, `+ - & | ^`, comparisons, shifts, casts, branches.
- Overflow checks and other panics jump to a trap the simulator reports.
- `add(a, b)` and `sum_to(n)` match host Rust over edge cases and random inputs,
  both with and without overflow checks.

### 4. Wider Rust

- Done: calls, recursion of any depth, function pointers, closures, trait
  objects, drops, references, structs, enums, arrays, slices, statics, `panic!`,
  multiplication, division, and linking against rlibs. 3,507 of the 3,564
  functions in `core`'s rlib compile, `core::fmt` included.
- Not done: floats, arithmetic on 128-bit integers other than casts and
  comparisons, checked 64-bit multiplication, `saturating_add` and
  `saturating_sub`, `swap_bytes`, trait upcasting, tail calls, coroutines, types
  aligned to more than 4 bytes.
- A real `compiler_builtins` replacement.
- **Size.** In bytes, everything that a function needs included, with `core` and
  the function at `-Copt-level=2`:

  | Test function | First version | Now |
  | --- | ---: | ---: |
  | `references` | 1,502 | 873 |
  | `enums` | 3,407 | 1,413 |
  | `adapters` (iterators, closures) | 13,036 | 5,110 |
  | `slices` (panics with formatted messages) | 29,986 | 10,020 |
  | `formatting` (numbers and `Debug`) | 136,404 | 42,051 |

  `-Copt-level=s` makes it larger, not smaller. What is left:
  - A third is still moving D1, and a quarter loads and stores. A real register
    allocator that also uses R0 to R4 is the next big step.
  - About a sixth of `formatting` is Unicode tables and their lookup.

- **Size without `core::fmt`.** Bytes again, for four builds of `core`. "No
  messages" is `-Cpanic=immediate-abort` for every crate, "small" is `core`'s
  feature `optimize_for_size`. The backend needs no changes for either, and its
  tests pass with both on. The last four rows print the same text to a hash with
  `core::fmt` and with [ufmt](https://github.com/japaric/ufmt) 0.2. That program
  takes 295 bytes without formatting.

  | Test function | Standard | No messages | Small | Both |
  | --- | ---: | ---: | ---: | ---: |
  | `slices` | 10,020 | 878 | 5,192 | 878 |
  | `adapters` | 5,110 | 3,926 | 5,110 | 3,926 |
  | `formatting` | 42,051 | 35,795 | 36,363 | 31,903 |
  | one `u32`, `core::fmt` | 13,851 | 10,362 | 7,934 | 6,380 |
  | one `u32`, ufmt | 643 | 643 | 643 | 643 |
  | numbers and a struct, `core::fmt` | 29,400 | 24,346 | 23,702 | 20,463 |
  | numbers and a struct, ufmt | 14,585 | 5,301 | 9,773 | 5,301 |

  ufmt needs "no messages" to stay small if a program prints hexadecimal numbers:
  the check of one slice range there otherwise brings in `core::fmt`. It has no padding, and types need its own
  `uDebug` and `uDisplay`. "Small" makes `core::fmt` print numbers up to 46 %
  slower.

  Decision: `core` keeps its panic messages by default. "No messages" stays an
  option for programs that need the space.

### 5. `hp48-rt` and hardware

Done. `examples/hello` and the five programs in `examples/checks` give the expected
results in the simulator and, on 2026-12-27, in Emu48 for Android with a real ROM:

- `rustc` links a `bin` crate straight into a file for the calculator, without a
  separate linker. `examples/hello` is a normal Cargo project.
- The file holds an RPL program, `:: GARBAGE CODE ... ENDCODE ;`. Its loader is
  position-independent. It allocates one string with `MAKE$N`, copies the program
  into that, adds the string's address to every absolute address, and calls
  `main`. So every run starts with fresh statics, and the stored object never
  changes.
- That string also contains the output buffer and the Rust stack, by default 1 KB
  and 4 KB. At the end the output moves to its start, the rest is cut off, and the
  string is on the calculator's stack. There is no second allocation, so nothing
  can collect the running program as garbage.
- `hp48-rt` has `print!`, `exit` and the panic handler. A panic leaves its message
  in the output. Checks that the compiler inserts have a fixed message.
- Interrupts stay enabled. They need 3 of the 8 return stack levels, and tests
  check that programs use at most 5.
- The simulator imitates the four ROM routines from their documentation, and
  fills with garbage everything that they may change.
- `hp48_rt::screen`: programs draw into a `Screen` of their own, 131 x 64 pixels,
  and `show` copies it to the text display. It has pixels, rectangles, small
  pictures, and text in a 3 x 5 font of our own. Graphics need no hardware registers:
  RPL commands around the program prepare the display and let the system draw it
  again, also after an error.
- `hp48_rt::keys`: the system's interrupt handler still handles the keyboard.
  `next` and `wait` take keys from its queue, `is_down` reads its table of keys, and
  ON is its counter for that key. So ON and C still stop a program that hangs.
- `hp48_rt::time`: the system's clock, 8192 ticks per second.
- `keys::Repeat`: repeats a key after 0.3 s. The system notices up to 1/16 s late that
  a key is up, so without this delay a short press moved the cursor in
  `examples/draw` by several pixels.
- The simulator has a keyboard, a display and a clock for tests. `examples/draw` also
  drew and ended properly in Emu48 with a real ROM. The clock and `Repeat` have only
  run in the simulator.

Next:

- Run `hello` and `examples/checks` on an HP 48G+.
- Run `examples/draw` with `Repeat` in the emulator.
- Run a stored program many times, and compare `MEM` before and after.
- Compare the simulator's cycle counts with the real time.

Not done:

- Programs cannot read values from the calculator's stack.
- Waiting for a key does not save power. While a key is down, the system's handler
  takes up to 75% of the time, according to its documentation.
- Drawing is slow: about 3 ms for a character, 0.4 ms for a byte of a filled
  area and 4 ms for `show`, if the simulator's cycle counts are right. Iterators and
  closures in inner loops stay calls, and values stay in memory between operations.
  Improving that in the backend would help all programs.
- A program is in memory twice while it runs, so about 60 KB is the most that fits
  a 48G+.
- Nothing notices a stack overflow. It overwrites the output, then the program.

## Risks

- **Speed and size.** A 4 MHz 4-bit CPU and 128 KB of RAM. Measure from
  milestone 1 with simulator cycle counts.
- **rustc changes.** Contained by the pin and by keeping the backend small.
- **Timing accuracy.** Cycle counts come from documentation and are not validated
  against hardware until phase 5.
