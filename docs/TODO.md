# TODO

In the suggested order. How things work now is in [DESIGN.md](DESIGN.md).

## 1. Gaps in Rust

Ordinary code can run into these. The linker reports them, so nothing is miscompiled.

- [ ] Checked 64-bit multiplication. `hp48-rt` already had to avoid it.
- [ ] `saturating_add`, `saturating_sub` and `swap_bytes`
- [ ] Arithmetic on 128-bit integers. Casts and comparisons work.
- [ ] A real `compiler_builtins` replacement
- [ ] `f32` and `f64`
- [ ] Rare: trait upcasting, tail calls, coroutines, types aligned to more than 4 bytes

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
