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
