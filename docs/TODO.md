# TODO

In the suggested order. How things work now is in [DESIGN.md](DESIGN.md).

## 1. Gaps in Rust

Parts of normal Rust that the compiler cannot translate yet. If a program needs one, the
build stops with "is not supported" and says what. Nothing is miscompiled.

- [ ] `f32` and `f64`. The processor has no instructions for them, so they would be slow
      and large. For calculator programs, `Real` may be the better choice: it has 12
      decimal digits, like the calculator.
- [ ] A real `compiler_builtins` replacement, the support library that Rust expects.
      Programs do not use it directly.

Only if a program needs it:

- [ ] Arithmetic on `u128` and `i128`. Casts and comparisons work.
- [ ] Trait upcasting, tail calls, coroutines, types aligned to more than 4 bytes

## 2. Real numbers

- [ ] Functions like sine and logarithm, if a program needs them

## 3. Smaller and faster

- [ ] Fewer moves of D1. Perhaps a few percent, now that repeated code is there only
      once.
- [ ] Division by powers of two for signed numbers, and checked multiplication by small
      constants, without the general routines. These take most of the time in simple
      drawing code.
- [ ] Pass arguments in registers.
- [ ] Keep a program in memory only once while it runs. Now it is there twice, so about
      60 KB is the most that fits a 48G+.

## 4. Safety and power

- [ ] Find out how much power sleeping saves on a real calculator.

## On a real HP 48G+

This needs the calculator. Make a backup first: a crash can erase its memory.

- [ ] Run the examples.
- [ ] Compare the simulator's cycle counts with the real time.
- [ ] Run a stored program many times, and compare `MEM` before and after. An emulator is
      enough for this one.
