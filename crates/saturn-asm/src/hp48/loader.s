* The code object that runs a program. It is position-independent, because the
* system moves objects. `hp48.rs` fills in the names in braces.
*
* RPL keeps its state in D0, D1, B and D. SAVPTR saves that to RAM and GETPTR
* loads it again. Everything the program needs is one string object, which
* becomes the result in the end.
.global loader
 GOSBVL #{SAVPTR}
 LC(5) #{total}
* Does not return if there is not enough memory.
 GOSBVL #{MAKE$N}
 P= 0
* R0: the string. R1: the program in it, aligned to 16 nibbles.
 A=0 W
 AD0EX
 LC(5) #F
 A=A+C A
 ASR A
 ASL A
 R1=A
 D1=A
* R2: where the loader is.
 GOSUB here
here:
 C=RSTK
 A=C A
 LC(5) here
 A=A-C A
 R2=A
 LC(5) image
 A=A+C A
 D0=A
 LC(5) #{last_word}
 D=C A
copy:
 C=DAT0 W
 DAT1=C W
 D0=D0+ 16
 D1=D1+ 16
 D=D-1 A
 GONC copy
* First what holds nibble addresses, then what holds byte addresses.
 A=R1
 B=A W
 GOSUB relocate
 BSRB
 GOSUB relocate
* The state: exit code, string, output buffer. See `runtime.s`.
 A=R1
 LC(5) #{state}
 A=A+C A
 D1=A
 A=R2
 LC(5) exit
 C=C+A A
 DAT1=C A
 D1=D1+ 8
 C=R0
 DAT1=C A
 D1=D1+ 8
 A=R1
 LC(5) #{output}
 A=A+C A
 ASRB
 DAT1=A 8
* The stack.
 A=R1
 LC(5) #{stack}
 A=A+C A
 D1=A
 A=R1
 LC(5) #{start}
 A=A+C A
 PC=A
*
* Adds B to addresses. D0 points at the distances between them: a byte, or 0 and
* five nibbles. A distance of 0 is the end.
relocate:
 C=R1
 D1=C
next:
 A=0 A
 A=DAT0 B
 D0=D0+ 2
 ?A#0 A
 GOYES apply
 A=DAT0 A
 D0=D0+ 5
 ?A=0 A
 RTNYES
apply:
 CD1EX
 C=C+A A
 D1=C
 A=DAT1 A
 A=A+B A
 DAT1=A A
 GOTO next
*
* The program jumps here when it is done. D0 points at the state.
exit:
 SETHEX
 P= 0
 D0=D0+ 8
 A=DAT0 A
 R0=A
 LC(5) #A
 A=A+C A
 D1=A
 D0=D0+ 8
 C=DAT0 A
 C=C+C A
 B=C A
 D0=D0+ 16
 C=DAT0 A
 D=C A
 C=B A
 D0=C
* Move the output to the start of the string, over the program.
 GOTO moved
move:
 A=DAT0 B
 DAT1=A B
 D0=D0+ 2
 D1=D1+ 2
moved:
 D=D-1 A
 GONC move
* Cut off the rest.
 CD1EX
 D0=C
 GOSBVL #{Shrink$}
 A=R0
* This also loads the state of RPL. MAKE$N made sure that there is room.
 GOSBVL #{GPPushA}
 A=DAT0 A
 D0=D0+ 5
 PC=(A)
*
.global image
