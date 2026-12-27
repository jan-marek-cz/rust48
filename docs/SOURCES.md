# Sources

Facts about the Saturn CPU come from these documents. No code was taken from
them or from any emulator, and the documents themselves are not in this repo.

| Document | Used for |
| --- | --- |
| HP, "SASM" Saturn assembler manual, [HTML edition](https://www.hpcalc.org/contents/1747/sasm.html) | opcodes and carry effects (opcode appendix), field select table, extended instructions |
| Same manual, [text edition](https://www.hpcalc.org/contents/4263/Hptools/doc/SASM.DOC) | cycle counts, instruction semantics |
| Jan Brittenson, ["HP 48SX MLDL"](https://literature.hpcalc.org/community/hp48sx-mldl.pdf), section 4.4 | cross-checks, branch bases, `PC=r` family |
| HP, ["RPLMAN"](https://www.hpcalc.org/details/1743) (also in the HP Tools), sections 3.1.15 to 3.1.17 | format of code, string and program objects |
| Jim Donnelly (HP), ["HP 48 Supported Entries"](https://www.hpcalc.org/hp48/programming/entries/48entry.zip) | addresses of ROM routines and prologs |
| ["48GX Entries (Modified)"](https://www.hpcalc.org/hp48/programming/entries/entries.zip) | what `SAVPTR`, `GETPTR`, `MAKE$N`, `Shrink$` and `GPPushA` expect, return and change |
| Jim Donnelly, ["Introduction to System RPL and Assembly Language"](https://www.hpcalc.org/hp48/docs/programming/jdsysasm.zip), chapters 10 and 11 | cross-check of these routines, file header, state of RPL |
| ["SX to GX"](https://www.hpcalc.org/hp48/docs/programming/sx2gx.txt), section on delay loops | the clock: what `GetTime++` returns and changes, and its return stack levels |
| "48GX Entries (Modified)" and Donnelly's book, sections 11.2 to 11.6 | the stack: `DEPTH`, `POP#`, `GETPTR`, `GETTEMP`, `GPMEMERR`, how to drop objects, and when garbage collection moves programs |
| RPLMAN, sections 3.1.4, 3.1.5 and 3.1.11 | format of binary integers, real numbers and strings |
| RPLMAN, sections 3.1.7, 3.1.12 and 3.1.18 | format of complex numbers, hex strings (the user's binary integers) and lists |
| "48GX Entries (Modified)" and "HP 48 Supported Entries" | `SKIPOB`, all prologs, and where ROM has the numbers from -9 to 9 |
| Donnelly's book, section 11.11.3, and Jan Brittenson's example in "HP48SX Keyboard Input", appendix A | sleeping with `SHUTDN` until a key is pressed |
| Donnelly's book, sections 11.11.1 and 11.11.3, and "HP 48 Supported Entries" | sleeping for a limited time: `TIMER1`, the bits of `TIMERCTRL.1`, `DisableIntr`, `AllowIntr` |
| Donnelly's book, sections 10.1.5 and 10.2.7, and "ML-TIPS" for complements | decimal mode |
| HP, ["HP48 RAM Entries"](https://www.hpcalc.org/hp48/programming/entries/ram_adr.zip) | how to find the variables for display and keys in every ROM version |
| Joe Ervin, ["HP48SX Keyboard Input"](https://www.hpcalc.org/hp48/docs/programming/input.zip) | the system's key queue, key codes, table of pressed keys, interrupt handler |
| Donnelly's book, chapters 6, 7 and 11 | display commands, second source for the table of pressed keys and the ON key |
| RPLMAN, sections 3.1.21, 16 and 20 | graphics objects, `ERRSET` and `ERRTRAP`, preparing the display |
| Mika Heiskanen in ["Safe Garbage Collection"](https://www.hpcalc.org/hp48/docs/programming/garbage2.txt) | why `GARBAGE` comes before `CODE` |

`crates/saturn-asm/tests/opcodes.txt` lists the documented opcodes. It was
extracted by script from the first two, so it is independent of the tables in
`inst.rs` that it tests.

## Discrepancies

- `D=C-D`: the text edition's dictionary gives `ED`/`BaD`, the opcodes of
  `B=C-B`. The HTML edition gives `EF`/`BaF`, which also fits the table's
  pattern and MLDL. We use `EF`/`BaF`.
- `PC=r`, `r=PC`, `rPCEX`: no source gives cycle counts. We use the 23 cycles of
  `PC=(r)` as an upper bound.
- `r=r+1`: MLDL says carry is not affected, both SASM editions say it is. We
  follow SASM.
- `P=P+1`: MLDL says carry is not affected, SASM says it is. We follow SASM.
- Interrupts: Donnelly's book reserves 2 levels of the return stack for them,
  ["Introduction to Saturn Assembly Language"](https://www.hpcalc.org/hp48/docs/programming/asm-text.zip)
  says 3. We leave 3 free.
- Sleeping: Brittenson's example also changes the detection of plug-in cards
  (`CARDCTL`) and executes `RSI`, Donnelly's does neither. We follow Donnelly, but keep
  interrupts on like Brittenson.
- `TIMER1`: Donnelly's book says that 5 is a delay of 5/16 s. If it is over after 0, as
  the simulator assumes, it is up to 6/16 s. `time::pause` is right in both cases.
- `r=PC`, `rPCEX`: MLDL says the value is the address of the instruction itself,
  SASM only says "current PC". The simulator refuses to run them until this is
  confirmed, and the backend must not use them.
