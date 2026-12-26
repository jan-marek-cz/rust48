# Ferrosat plan

## Status

| Phase | Result | State |
| --- | --- | --- |
| 0. Foundations | rustc loads the backend and hands it real `no_std` code | done |
| 1. Assembler | documented instructions encode and decode | done |
| 2. Simulator | assembled programs run | done |
| 3. **Milestone 1** | `add`, then a loop, compiled and run in the simulator | done |
| 4. Wider Rust | memory, structs, enums, slices, calls into `core` | calls done |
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
even nibble address. The linker already aligns functions, because function
pointers are used the same way.

### Frames and calls

- Rust uses its own stack in RAM. The 8-level hardware return stack (RSTK) is
  shared with interrupts, so a non-leaf function moves its return address from
  RSTK to its frame on entry and puts it back before returning. Rust call depth
  is then limited by RAM only.
- D1 is the stack pointer and D0 the scratch pointer. The stack grows down.
- The return value and the arguments are the first slots below the caller's
  stack pointer, each aligned to 4 bytes. Passing them in registers can come later.
- Every register may be changed by a call. P must be 0 on entry and return.
- There is no indirect GOSUB. A call through a pointer is a GOSUB to a `PC=C`.
- `#[track_caller]` functions do not get the hidden location argument. Only the
  `caller_location` intrinsic would read it, and that is unsupported.
- Nothing checks for stack overflow yet.
- `extern "C"` means the same convention: the HP 48 has no platform C ABI, and
  rustc panics if asked for one on an unknown architecture (see `abi.rs`).

### Code generation

Every MIR local lives in the frame with its rustc layout. Each operation loads
A and C, computes, and stores the result. It is slow code but simple to verify,
and the simulator can test it differentially against host Rust. Register
allocation comes after correctness.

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

Baseline: `sum_to(100)` takes 78,334 cycles without overflow checks and 130,718
with them, so 780 to 1,300 cycles per iteration. Most of it is moving locals
between the frame and registers.

- Integer locals, constants, `+ - & | ^`, comparisons, shifts, casts, branches.
- Overflow checks and other panics jump to a trap the simulator reports.
- `add(a, b)` and `sum_to(n)` match host Rust over edge cases and random inputs,
  both with and without overflow checks.

### 4. Wider Rust

- References, places, structs, enums, slices, statics.
- Done: calls, function pointers, recursion of any depth, and linking against
  rlibs, including `core`. 734 of the 3,564 functions in its rlib compile.
- Closures, tail calls, dynamic dispatch, and the intrinsics without a fallback
  body.
- `panic!` and the UB checks in `core`, which need references to constants.
- Multiplication, division, and `memcpy`/`memset`/`memcmp` in a real
  `compiler_builtins` replacement.
- Branches are GOLONG and calls GOSUBL, which reach 32K nibbles. Relax them to
  shorter forms, and use GOVLNG, GOSBVL or trampolines beyond that range.

### 5. `hp48-rt` and hardware

- Save and restore the RPL registers, set up the Rust stack in memory obtained
  from the system, and keep interrupts working.
- Emit a transferable HP 48 binary with a relocation strategy: the system moves
  objects, while constants with function addresses are absolute.
- Check in an emulator with the user's own ROM, then on an HP 48G+.

## Risks

- **Speed and size.** A 4 MHz 4-bit CPU and 128 KB of RAM. Measure from
  milestone 1 with simulator cycle counts.
- **rustc changes.** Contained by the pin and by keeping the backend small.
- **Timing accuracy.** Cycle counts come from documentation and are not validated
  against hardware until phase 5.
