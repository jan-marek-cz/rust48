* The program jumps here when it is done. D0 points at the state.
exit:
 SETHEX
 P= 0
 AD0EX
 R1=A
* After a panic, the stack stays as it was. Only the message is new.
 LC(5) #28
 A=A+C A
 D0=A
 C=DAT0 A
 ?C=0 A
 GOYES succeeded
 GOTO text
succeeded:
* Take the arguments off the stack. In R2 is the end of the results, in R3 how many.
 A=R1
 LC(5) #{from_state}
 A=A+C A
 D0=A
 D0=D0+ 16
 A=DAT0 A
 D0=D0+ 8
 C=DAT0 A
 C=C+C A
 R2=C
 D0=D0+ 8
 C=DAT0 A
 R3=C
 GOSBVL #{GETPTR}
 C=A A
 D=D+C A
 C=C+C A
 C=C+C A
 A=A+C A
 CD1EX
 C=C+A A
 D1=C
 GOSBVL #{SAVPTR}
* Put the results there. Each one is a complete object, from the next even address
* below its length. The memory that the program had is garbage now, but still there.
result:
 C=R3
 ?C=0 A
 GOYES text
 C=C-1 A
 R3=C
 A=R2
 D0=A
 D0=D0- 8
 C=DAT0 A
 R0=C
 A=A-C A
 LC(5) #8
 A=A-C A
 LC(5) #FFFFE
 A=A&C A
 R2=A
 C=R0
 GOSBVL #{GETTEMP}
 C=R0
 B=C A
 CD0EX
 R0=C
 D1=C
 A=R2
 D0=A
 GOSUB copynibbles
 A=R0
 GOSBVL #{GPPushA}
 GOSBVL #{SAVPTR}
 GOTO result
* The output comes last.
text:
 A=R1
 D0=A
 D0=D0+ 16
 C=DAT0 A
 C=C+C A
 R2=C
 D0=D0+ 16
 C=DAT0 A
 ?C#0 A
 GOYES string
 GOSBVL #{GETPTR}
 GOTO leave
string:
 C=C+C A
 R3=C
 LA(5) #A
 C=C+A A
 GOSBVL #{GETTEMP}
 CD0EX
 R0=C
 D1=C
 LC(5) #{DOCSTR}
 DAT1=C A
 D1=D1+ 5
 A=R3
 B=A A
 LC(5) #5
 A=A+C A
 DAT1=A A
 D1=D1+ 5
 A=R2
 D0=A
 GOSUB copynibbles
 A=R0
 GOSBVL #{GPPushA}
leave:
 A=DAT0 A
 D0=D0+ 5
 PC=(A)
*
* Copies as many nibbles as B says from D0 to D1.
copynibbles:
 B=B-1 A
 RTNC
 A=DAT0 1
 DAT1=A 1
 D0=D0+ 1
 D1=D1+ 1
 GOTO copynibbles
