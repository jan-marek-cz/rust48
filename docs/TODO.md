# TODO

In the suggested order. How things work now is in [DESIGN.md](DESIGN.md).

## 1. Gaps in Rust

Parts of normal Rust that the compiler cannot translate yet. If a program needs one, the
build stops with "is not supported" and says what. Nothing is miscompiled.

First, because ordinary code with whole numbers runs into them:

- [ ] Multiplication of 64-bit numbers with the overflow check, which is on by default:
      `a * b` with `i64` or `u64`. `hp48-rt` already had to avoid it.
- [ ] Addition and subtraction that stop at the limit: `a.saturating_add(b)`,
      `a.saturating_sub(b)`
- [ ] Reversing the order of bytes: `x.swap_bytes()`, `x.to_be_bytes()`

Later:

- [ ] `f32` and `f64`. The processor has no instructions for them, so they would be slow
      and large. Decide after arithmetic for `Real`, which may be the better choice for
      calculator programs: it has 12 decimal digits, like the calculator.
- [ ] A real `compiler_builtins` replacement, the support library that Rust expects.
      Programs do not use it directly.

Only if a program needs it:

- [ ] Arithmetic on `u128` and `i128`. Casts and comparisons work.
- [ ] Trait upcasting, tail calls, coroutines, types aligned to more than 4 bytes

## 2. Real numbers

- [ ] `+`, `-`, `*`, `/` and comparisons for `Real`. First check whether the ROM's
      routines are documented well enough to call them.
- [ ] Square root and other functions

## 3. More types on the stack

- [ ] Lists
- [ ] Complex numbers
- [ ] Binary integers

## 4. Smaller and faster

- [ ] Shorter function entry and exit, fewer moves of D1, repeated code only once.
      A guess is 5 to 15 %.
- [ ] Faster drawing. By the simulator's cycle counts, a character takes about 2 ms, a
      byte of a filled area 0.2 ms, and `show` 4 ms.
- [ ] Pass arguments in registers.
- [ ] Keep a program in memory only once while it runs. Now it is there twice, so about
      60 KB is the most that fits a 48G+.

## 5. Safety and power

- [ ] Notice a stack overflow. Now it overwrites the output, then the program.
- [ ] Sleep in `time::pause` and `Repeat`, not only in `keys::wait`.

## On a real HP 48G+

This needs the calculator. Make a backup first: a crash can erase its memory.

- [ ] Run the examples.
- [ ] Compare the simulator's cycle counts with the real time.
- [ ] Run a stored program many times, and compare `MEM` before and after. An emulator is
      enough for this one.
