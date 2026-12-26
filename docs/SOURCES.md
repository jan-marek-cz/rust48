# Sources

Facts about the Saturn CPU come from these documents. No code was taken from
them or from any emulator, and the documents themselves are not in this repo.

| Document | Used for |
| --- | --- |
| HP, "SASM" Saturn assembler manual, [HTML edition](https://www.hpcalc.org/contents/1747/sasm.html) | opcodes and carry effects (opcode appendix), field select table, extended instructions |
| Same manual, [text edition](https://www.hpcalc.org/contents/4263/Hptools/doc/SASM.DOC) | cycle counts, instruction semantics |
| Jan Brittenson, ["HP 48SX MLDL"](https://literature.hpcalc.org/community/hp48sx-mldl.pdf), section 4.4 | cross-checks, branch bases, `PC=r` family |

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
- `r=PC`, `rPCEX`: MLDL says the value is the address of the instruction itself,
  SASM only says "current PC". The simulator refuses to run them until this is
  confirmed, and the backend must not use them.
