# Ferrosat design

What is still open is in [TODO.md](TODO.md).

## Rules

- License MIT OR Apache-2.0. Do not copy code from hp48xgcc or other GPL
  projects, including emulators.
- Never commit HP ROM files. Tests must not need one.
- Never guess an encoding. Each opcode table in `saturn-asm` cites the document
  it came from (see [SOURCES.md](SOURCES.md)). An instruction with no source is
  left out.

## Pipeline

    Rust -> MIR -> rustc_codegen_saturn -> assembly text -> saturn-asm -> nibbles
                                                               |-> saturn-sim
                                                               '-> HP 48 object

The backend implements `CodegenBackend` directly. `rustc_codegen_ssa`'s builder
interface assumes an LLVM-like SSA IR, which is a lot of surface for this CPU.

"Object files" and rlib members are assembly text. That avoids inventing a
relocatable nibble format, and every intermediate result is readable.

## Unsupported code

When the backend cannot compile a function it writes `.unsupported <reason>` as
its body instead of failing. The linker reports an error only if that symbol is
reachable. `core` can therefore be compiled long before all of it is supported,
and nothing is ever silently miscompiled.

## Pointers

A Rust pointer is 32 bits and holds a **byte** address. Generated code doubles it
to get a nibble address when loading D0 or D1. 2^20 nibbles are 2^19 bytes, so
the upper bits are always zero. Everything Rust can point to must start at an
even nibble address. The linker aligns functions, because function pointers are
used the same way.

## Memory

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

With `-Copt-level=2` or more, panics whose location is inside `core` jump to
`__ferrosat_panic_in_core`, and `hp48-rt` prints "panicked in core". Their messages
say more about `core` than about the program, and brought the formatting code into
every program. Panics that `core` blames on its caller, like `unwrap`, slice ranges
and `RefCell` borrows, keep message and location. A few mistakes of the program
lose theirs, for example `step_by(0)` or an overflow in `pow`. Paths of source files start with the crate's
directory, for example `core/src/str/mod.rs`.

## Frames and calls

- Rust uses its own stack in RAM. The 8-level hardware return stack (RSTK) is
  shared with interrupts, so a non-leaf function moves its return address from
  RSTK to its frame on entry and puts it back before returning. Rust call depth
  is then limited by RAM only.
- D1 is the stack pointer and D0 the scratch pointer. The stack grows down.
- From the caller's frame down there are the return value, 4 bytes for the return
  address, and the arguments, each aligned to 4 bytes. D1 points at the return
  address's slot at the call and at the return. Passing arguments in registers
  can come later.
- Calls of functions that do not return are jumps, so that a panic does not fill
  the return stack.
- Every register may be changed by a call. P must be 0 on entry and return.
- There is no indirect GOSUB. A call through a pointer calls a `PC=C`.
- `#[track_caller]` functions get a pointer to the location as a hidden last
  argument. Closures get the fields of their argument tuple one by one.
- Every function that calls others checks for stack overflow first. The routine for
  that also saves the return address, so the check takes about 1 to 3 % more code and
  at most 3 % more time in the examples (see `enter.s`). Functions that need more than
  64 bytes say how much. Small ones that call nothing do not check, and the stack has
  128 bytes below its limit for them. An overflow is a panic that starts again at the
  top of the stack, because nobody returns. The arguments of a program stay.
- `extern "C"` means the same convention: the HP 48 has no platform C ABI, and
  rustc panics if asked for one on an unknown architecture (see `abi.rs`).

## Code generation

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
- Constants avoid these routines: multiplying doubles, adds and subtracts, and signed
  division and remainders by powers of two shift or mask, with a correction for negative
  numbers.
- The linker picks the shortest form of every jump and call that reaches, and
  folds functions and constants that are equal. Statics are never folded.
- The linker also moves equal sequences of instructions from all compiled functions to
  routines of their own (`outline.rs`). Common ends are reached by jumps. Others are
  subroutines and take a level of RSTK, so they must not call functions. In loops, only
  longer sequences move, and routines are placed between those who use them, because
  near calls are shorter.
- Blocks that certainly lead to undefined behavior are treated as unreachable.

- Two registers, R2 and R3, hold the locals that loops use most and that are not
  needed after a call. R4 is not used at all: no source says whether the system's
  interrupt handler keeps it.
- A checked operation jumps to the panic itself, without making a `bool`.

With `-Copt-level=2` or more, `optimize.rs` first improves the MIR. rustc's own
passes work on generic code and cannot be called for ours, and its options for more
inlining alone saved only 4 to 10 % of the time.

- Small functions are inlined, from the bottom up, after generics are filled in.
  `#[inline(never)]`, cold and recursive functions are not. Of the checks that debug
  builds make for unsafe functions, only the test is inlined, not the panic.
- Structs, tuples and enums are split into their fields. Copies, constants and
  jumps that lead to another test of the same thing go away.
- What earlier tests say about a number removes later ones: in `if i < n`, `i + 1`
  cannot overflow.

Integers up to 64 bits fit one 16-nibble register, so `u32` and `u64` take the
same path. Values are zero-extended in registers. P is 0 between operations,
which is also what the HP 48 system expects.

## Toolchain pin

`nightly-2026-12-20` (rustc 1.103.0). To move it: change `rust-toolchain.toml`,
fix the backend, run the tests, and commit all of it together.

## Rust support

These work: calls, recursion of any depth, function pointers, closures, trait
objects, drops, references, structs, enums, arrays, slices, statics, `panic!`,
arithmetic on integers up to 64 bits, and linking against rlibs. 3,526 of the 3,564
functions in `core`'s rlib compile, `core::fmt` included.

What is missing is in [TODO.md](TODO.md).

Random programs with loops, checked arithmetic, closures and arrays gave the same
results as on the host, over 30,000 calls at each of two optimization levels.

## Programs for the HP 48

All examples work in Emu48 for Android with a real ROM. None has run on a real
calculator yet.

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
- Drawing works on many pixels at once: `fill` and `invert` change up to 8 bytes of a row
  together, and text is drawn in runs of characters, for which one nibble is one
  character wide. Only what is partly outside is drawn pixel by pixel. `show_rows` is for
  programs that know which rows changed. In cycles of the simulator, of which a 48G has
  about 4 million per second:

  | What | Before | Now |
  | --- | ---: | ---: |
  | `fill` of the whole screen | 947,000 | 35,000 |
  | `fill` of 40 x 10 pixels | 64,000 | 8,100 |
  | 20 characters | 183,000 | 34,000 |
  | 20 characters, most of them outside | 1,316,000 | 138,000 |
  | `clear` | 47,000 | 7,300 |
  | `draw` with 8 x 8 pixels | 8,400 | 5,600 |
  | `show` | 14,900 | 14,100 |
- For 3D views, `bars` fills the first 56 rows with walls, 4 pixels wide each, and
  `picture` draws 16 x 16 pixels stretched to any size, with transparent pixels and
  hidden columns. Both are assembly code: in Rust, one stretched picture took 280,000
  cycles instead of 125,000. The test compares them with a simple model.
- `examples/hunt` follows one ray for each of the 32 bars from one line of the maze to the
  next, which needs only additions. Tables that the compiler makes with `f64` replace
  sines and all divisions. A view takes about 700,000 cycles in the simulator, so
  a 48G should show about 5 per second. While a key is down, it will be fewer, because
  the system then takes much of the time. Movement goes by the clock, so it is
  equally fast everywhere.
- `hp48_rt::keys`: the system's interrupt handler still handles the keyboard.
  `next` and `wait` take keys from its queue, `is_down` reads its table of keys, and
  ON is its counter for that key. So ON and C still stop a program that hangs.
- `hp48_rt::time`: the system's clock, 8192 ticks per second.
- `keys::Repeat`: repeats a key after 0.3 s. The system notices up to 1/16 s late that
  a key is up, so without this delay a short press moved the cursor in
  `examples/draw` by several pixels.
- `keys::wait` stops the processor with `SHUTDN` until an interrupt. The system's
  interrupt handler still does all the work. A key that arrives between the look at the
  queue and `SHUTDN` is not lost: the handler schedules an interrupt every 1/16 s
  while a key is down.
- `time::pause` and `Repeat` sleep, too, if there is at least 1/8 s left. A timer that
  counts 1/16 s wakes the processor, and the rest is a busy loop, so that the length is
  exact. While a key is down, the system uses the same timer, and the program never
  makes it wait longer. Interrupts are off for each sleep, at most 1/2 s, so that the
  system cannot change the timer just before it. It then handles what it missed.
- `hp48_rt::stack`: arguments and results on the calculator's stack: real and
  complex numbers, binary integers, strings and lists. Programs that use it get a different loader and exit. RPL's `DEPTH` runs
  before the program. Objects are only taken off the stack at the end, and not after a
  panic. Results wait in the output buffer as complete objects, and the exit code
  copies each into memory of its own. That needs the large string to stay where it is,
  so the loader first checks that there is so much memory that no garbage collection
  can happen. Without output, these programs leave no empty string.
  In a list, an element is either an object or the address of one in ROM, which the
  first 5 nibbles tell. ROM's `SKIPOB` finds the end of an object, so a list may
  contain types that `Object` has no variant for. To build a list, its iterator runs
  twice: first for the size, then to write the elements where they stay.
- `hp48_rt::Real` holds the calculator's real numbers: 12 decimal digits. It converts
  to and from integers with a power of 10, prints, compares and computes. `+`, `-`, `*`,
  `/` and `sqrt` are routines of our own in the CPU's decimal mode, see `real.s`. Entries for
  ROM routines exist, but they do not say how much of the return stack these need, and
  the one that rounds can jump to the system's error handling. On average, an addition
  takes 970 cycles, a multiplication 2,280, a division 3,120 and a square
  root 3,380. That is 0.2 to 0.9 ms.
  Results exactly in the middle are rounded away from zero. In Emu48 with a real ROM, the
  calculator's own `+` gave the same for 1 + 5E-12 and 1.00000000001 + 5E-12.
- The simulator has a keyboard, a display and a clock for tests. `examples/draw`,
  which uses all three, also works in Emu48 with a real ROM.

## Measurements

### Size

In bytes, everything that a function needs included, with `core` and
the function at `-Copt-level=2`, before the work on speed below:

| Test function | First version | After the work on size |
| --- | ---: | ---: |
| `references` | 1,502 | 873 |
| `enums` | 3,407 | 1,413 |
| `adapters` (iterators, closures) | 13,036 | 5,110 |
| `slices` (panics with formatted messages) | 29,986 | 10,020 |
| `formatting` (numbers and `Debug`) | 136,404 | 42,051 |

`-Copt-level=s` makes it larger, not smaller. About a sixth of `formatting` is
Unicode tables and their lookup.

### Speed

Simulator cycles before and after the MIR optimizer, registers for
locals, and faster checks and multiplication:

| Program | Before | After | |
| --- | ---: | ---: | ---: |
| loop over a range | 60,311 | 21,088 | -65 % |
| iterator chain with a sum | 219,590 | 88,400 | -60 % |
| insertion sort | 496,374 | 160,587 | -68 % |
| sieve | 112,428 | 81,228 | -28 % |
| 64-bit random numbers | 138,080 | 76,500 | -45 % |
| drawing 10 characters | 124,143 | 81,854 | -34 % |
| filling 131 x 6 pixels | 150,049 | 92,093 | -39 % |
| `examples/hello` | 1,678,430 | 1,071,271 | -36 % |
| `examples/checks`, `math` | 2,538,569 | 1,806,394 | -29 % |

The average of 19 programs is 38 % fewer cycles. Programs also got 7 to 11 %
smaller. The examples were built with debug assertions in `core`, unlike now.

### Arithmetic with constants

Cycles for one operation on `i32` with overflow checks, without the loop around it:

| Operation | Before | After |
| --- | ---: | ---: |
| `x / 2` | 4,150 | 180 |
| `x % 8` | 3,970 | 140 |
| `x / 10` | 4,150 | 3,210 |
| `x * 10` | 820 | 470 |
| `x * -5` | 4,420 | 470 |
| `x * y`, y negative | 4,880 | 2,290 |
| `x >> 4` | 500 | 110 |

Division also skips leading zeros now, so small numbers are faster: `200 % 10` with `u32`
went from 3,490 to 1,560. Printing numbers gains from that: `hello` takes 24 % fewer
cycles and `quadratic` 32 %. Sizes changed by less than 1 %.

### Compact settings

The examples' defaults: overflow checks, but no debug
assertions, and `core`'s feature `optimize_for_size`. Panic messages stay.

| Program | Bytes before | Bytes now | Cycles before | Cycles now |
| --- | ---: | ---: | ---: | ---: |
| `hello` | 28,080 | 10,980 | 1,071,271 | 737,028 |
| `math` | 35,868 | 15,099 | 1,806,394 | 1,350,539 |
| `message` | 27,189 | 10,407 | 665,135 | 298,414 |
| `draw` | 35,658 | 17,837 | | |

### Shorter panics

What the short text for panics inside `core`, and shorter
paths, changed after that:

| Program | Bytes before | Bytes now |
| --- | ---: | ---: |
| `exit` | 10,349 | 2,859 |
| `index` | 10,557 | 5,831 |
| `hello` | 10,980 | 6,301 |
| `message` | 10,407 | 8,769 |
| `math` | 15,099 | 11,708 |
| `draw` | 17,837 | 15,970 |

A program with a message of its own still needs the code that prints it.

### Repeated code only once

The sizes and times before include the check for stack overflow.

| Program | Bytes before | Bytes now | Cycles before | Cycles now |
| --- | ---: | ---: | ---: | ---: |
| `average` | 12,832 | 10,714 | 433,223 | 411,030 |
| `draw` | 16,198 | 13,596 | 5,135,903 | 5,145,648 |
| `exit` | 3,015 | 2,583 | 59,750 | 54,884 |
| `hello` | 6,473 | 5,401 | 690,083 | 698,574 |
| `index` | 6,003 | 4,960 | 153,996 | 143,000 |
| `math` | 11,904 | 9,675 | 1,536,815 | 1,529,099 |
| `message` | 8,965 | 7,221 | 283,092 | 272,161 |
| `overflow` | 5,859 | 4,816 | 261,059 | 259,489 |
| `prime` | 14,455 | 11,807 | 3,400,893 | 3,402,674 |
| `quadratic` | 14,081 | 11,686 | 490,999 | 468,266 |
| `reverse` | 11,927 | 9,887 | 213,307 | 191,063 |
| `sort` | 13,430 | 10,964 | 930,028 | 926,420 |

That is 17 % smaller, and 3 % faster on average, because the start of a program copies
less.

### Size without `core::fmt`

Bytes again, also before the work on speed, for four builds of `core`. "No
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
